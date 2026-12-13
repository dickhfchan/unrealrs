//! The scene script's Gameplay Ability System commands: `attributeset`,
//! `effect` and `ability ... end` define assets in a small text format, and
//! `gas ...` gives actors ability system components, applies effects,
//! grants and activates abilities, sends gameplay events and dumps state.

use std::collections::HashMap;
use std::rc::Rc;

use unrealrs_core::json_str;

use crate::abilities::{
    self, AbilityDef, AbilityFactory, AbilityStep, GameplayAbility, GameplayEventData,
    InstancingPolicy, ScriptAbility, StepTarget,
};
use crate::gas::{
    self, AbilitySystemComponent, ApplyResult, AttributeSetDef, AttributeSetRules, Clamp,
    ClampBound, DurationPolicy, GameplayEffectDef, ModOp, Modifier, StackDurationRefresh,
    StackExpiration, StackPeriodReset, StackingType,
};
use crate::tags::{parse_tag_list, request, GameplayTagContainer};
use crate::world::{ActorId, World};

/// The script reference for these commands, as a literal for `concat!`.
#[macro_export]
macro_rules! gas_help {
    () => {
        "    attributeset <Set> <Attr>=<value> ... [clamp=<Attr>:<min>:<max> ...] [rules=<Rust>]
                         an attribute set; a clamp bound is a number, an attribute or
                         empty, and holds the current value (PreAttributeChange) and the
                         base value after an effect executes (PostGameplayEffectExecute)
    effect <Name> [duration=instant|infinite|<s>] [period=<s>] [periodiconapply=true|false]
          [mod=<Attr>:add|multiply|divide|multiplycompound|addfinal|override:<x> ...] [tags=<asset tags>]
          [grant=<Tags>] [require=<Tags>] [ignore=<Tags>]   (application requirements)
          [ongoingrequire=<Tags>] [ongoingignore=<Tags>] [immunity=<asset Tags>] [cue=<Tag>]
          [stacking=none|source|target] [stacklimit=<n>] [stackduration=refresh|never]
          [stackperiod=reset|never] [stackexpire=clear|single|refresh]
                         a gameplay effect (Tags: A,B.C)
    ability <Name> [tags=] [ownedtags=] [required=] [blocked=] [blockabilities=]
          [cancelabilities=] [cost=<Effect>] [cooldown=<Effect>]
          [instancing=peractor|perexecution] [retrigger=true] [trigger=<Tag>]
          [class=<Rust ability>] ... end
                         a gameplay ability; one step a line: commit | wait <s> |
                         waitevent <Tag> | apply <Effect> [target=owner|instigator|<Actor>] |
                         remove <Effect> | event <Tag> [target=] | cue <Tag> | log <text> |
                         endability | cancelability   (it ends after its last step)
    gas init <Actor> [sets=<Set>,...]       an AbilitySystemComponent with attribute sets
    gas apply <Target> <Effect> [source=<Actor>]   | gas remove <Target> <Effect> [stacks=<n>]
    gas grant <Actor> <Ability>             GiveAbility
    gas activate <Actor> <Ability> | gas activate <Actor> tag=<Tags>   TryActivateAbility(ByTag)
    gas cancel <Actor> <Ability> | gas cancel <Actor> tags=<Tags>
    gas event <Target> <Tag> [instigator=<Actor>] [magnitude=<x>]   SendGameplayEventToActor
    gas tag add|remove <Actor> <Tag>        loose gameplay tags
    gas setbase <Actor> <Attr> <value>      SetNumericAttributeBase
    gas dump [<Actor>]                      attributes, tags, effects and abilities as JSON
                         frames list \"Attr <Actor> <Attr> <current> <base>\" and
                         \"GASTags <Actor> <Tags>\" when they change, and EffectApplied,
                         EffectRemoved, AbilityActivated, AbilityEnded, AbilityFailed
                         and GameplayEvent events
"
    };
}

/// Named attribute sets, effects and abilities, and the Rust abilities and
/// attribute set rules scripts may name.
#[derive(Default)]
pub struct GasLibrary {
    pub sets: HashMap<String, Rc<AttributeSetDef>>,
    pub effects: HashMap<String, Rc<GameplayEffectDef>>,
    pub abilities: HashMap<String, Rc<AbilityDef>>,
    pub ability_classes: HashMap<String, AbilityFactory>,
    pub attribute_rules: HashMap<String, Rc<dyn AttributeSetRules>>,
}

impl GasLibrary {
    /// Registers a Rust ability for `ability <Name> class=<name>`.
    pub fn register_ability_class(
        &mut self,
        name: &str,
        factory: impl Fn() -> Box<dyn GameplayAbility> + 'static,
    ) {
        self.ability_classes
            .insert(name.to_ascii_lowercase(), Rc::new(factory));
    }
    /// Registers Rust attribute set rules for `attributeset ... rules=<name>`.
    pub fn register_attribute_rules(&mut self, name: &str, rules: Rc<dyn AttributeSetRules>) {
        self.attribute_rules
            .insert(name.to_ascii_lowercase(), rules);
    }
    pub fn effect(&self, name: &str) -> Result<Rc<GameplayEffectDef>, String> {
        self.effects
            .get(&name.to_ascii_lowercase())
            .cloned()
            .ok_or_else(|| format!("no effect '{name}'"))
    }
    pub fn ability(&self, name: &str) -> Result<Rc<AbilityDef>, String> {
        self.abilities
            .get(&name.to_ascii_lowercase())
            .cloned()
            .ok_or_else(|| format!("no ability '{name}'"))
    }
    pub fn set(&self, name: &str) -> Result<Rc<AttributeSetDef>, String> {
        self.sets
            .get(&name.to_ascii_lowercase())
            .cloned()
            .ok_or_else(|| format!("no attribute set '{name}'"))
    }
    pub fn clear(&mut self) {
        self.sets.clear();
        self.effects.clear();
        self.abilities.clear();
    }
}

fn number(key: &str, v: &str) -> Result<f64, String> {
    v.parse::<f64>()
        .ok()
        .filter(|x| x.is_finite())
        .ok_or_else(|| format!("{key}: expected a number, got '{v}'"))
}

fn flag(key: &str, v: &str) -> Result<bool, String> {
    crate::script::parse_flag(key, v)
}

fn tags(world: &World, v: &str) -> Result<GameplayTagContainer, String> {
    parse_tag_list(v, &world.gameplay_tag_registry)
}

/// `attributeset <Set> <Attr>=<value> ... [clamp=...] [rules=...]`.
pub fn define_attribute_set(
    lib: &mut GasLibrary,
    name: &str,
    pairs: &[(&str, &str)],
) -> Result<(), String> {
    let mut def = AttributeSetDef::new(name, &[]);
    for &(k, v) in pairs {
        match k {
            "clamp" => {
                let parts: Vec<&str> = v.split(':').collect();
                let [attr, min, max] = parts[..] else {
                    return Err(format!("clamp: expected <Attr>:<min>:<max>, got '{v}'"));
                };
                let bound = |b: &str| -> Option<ClampBound> {
                    if b.is_empty() {
                        None
                    } else {
                        Some(match b.parse::<f64>() {
                            Ok(x) => ClampBound::Value(x),
                            Err(_) => ClampBound::Attribute(b.to_string()),
                        })
                    }
                };
                def.clamps.push(Clamp {
                    attribute: attr.to_string(),
                    min: bound(min),
                    max: bound(max),
                });
            }
            "rules" => {
                def.rules = Some(
                    lib.attribute_rules
                        .get(&v.to_ascii_lowercase())
                        .cloned()
                        .ok_or_else(|| format!("no attribute set rules '{v}'"))?,
                )
            }
            attr => def.attributes.push((attr.to_string(), number(attr, v)?)),
        }
    }
    for c in &def.clamps {
        if !def
            .attributes
            .iter()
            .any(|(a, _)| a.eq_ignore_ascii_case(&c.attribute))
        {
            return Err(format!("clamp: no attribute '{}' in '{name}'", c.attribute));
        }
    }
    lib.sets.insert(name.to_ascii_lowercase(), Rc::new(def));
    Ok(())
}

/// `effect <Name> ...`.
pub fn define_effect(
    world: &World,
    lib: &mut GasLibrary,
    name: &str,
    pairs: &[(&str, &str)],
) -> Result<(), String> {
    let mut def = GameplayEffectDef::new(name, DurationPolicy::Instant);
    for &(k, v) in pairs {
        match k {
            "duration" => {
                def.duration = match v {
                    "instant" => DurationPolicy::Instant,
                    "infinite" => DurationPolicy::Infinite,
                    _ => {
                        let d = number(k, v)?;
                        if d <= 0.0 {
                            return Err("duration: must be positive".into());
                        }
                        DurationPolicy::HasDuration(d)
                    }
                }
            }
            "period" => def.period = number(k, v)?.max(0.0),
            "periodiconapply" => def.execute_periodic_on_application = flag(k, v)?,
            "mod" => {
                let parts: Vec<&str> = v.split(':').collect();
                let [attr, op, mag] = parts[..] else {
                    return Err(format!("mod: expected <Attr>:<op>:<x>, got '{v}'"));
                };
                def.modifiers.push(Modifier {
                    attribute: attr.to_string(),
                    op: ModOp::parse(op).ok_or_else(|| {
                        format!(
                            "mod: expected add, multiply, divide, multiplycompound, addfinal or override, got '{op}'"
                        )
                    })?,
                    magnitude: number(k, mag)?,
                });
            }
            "tags" => def.asset_tags = tags(world, v)?,
            "grant" => def.granted_tags = tags(world, v)?,
            "require" => def.application_require = tags(world, v)?,
            "ignore" => def.application_ignore = tags(world, v)?,
            "ongoingrequire" => def.ongoing_require = tags(world, v)?,
            "ongoingignore" => def.ongoing_ignore = tags(world, v)?,
            "immunity" => def.immunity_tags = tags(world, v)?,
            "cue" => def.cue = Some(request(v, &world.gameplay_tag_registry)?),
            "stacking" => {
                def.stacking = match v {
                    "none" => StackingType::None,
                    "source" => StackingType::AggregateBySource,
                    "target" => StackingType::AggregateByTarget,
                    _ => {
                        return Err(format!(
                            "stacking: expected none, source or target, got '{v}'"
                        ))
                    }
                }
            }
            "stacklimit" => {
                def.stack_limit = v
                    .parse()
                    .map_err(|_| format!("stacklimit: expected a whole number, got '{v}'"))?
            }
            "stackduration" => {
                def.stack_duration_refresh = match v {
                    "refresh" => StackDurationRefresh::RefreshOnSuccessfulApplication,
                    "never" => StackDurationRefresh::NeverRefresh,
                    _ => {
                        return Err(format!(
                            "stackduration: expected refresh or never, got '{v}'"
                        ))
                    }
                }
            }
            "stackperiod" => {
                def.stack_period_reset = match v {
                    "reset" => StackPeriodReset::ResetOnSuccessfulApplication,
                    "never" => StackPeriodReset::NeverReset,
                    _ => return Err(format!("stackperiod: expected reset or never, got '{v}'")),
                }
            }
            "stackexpire" => {
                def.stack_expiration = match v {
                    "clear" => StackExpiration::ClearEntireStack,
                    "single" => StackExpiration::RemoveSingleStackAndRefreshDuration,
                    "refresh" => StackExpiration::RefreshDuration,
                    _ => {
                        return Err(format!(
                            "stackexpire: expected clear, single or refresh, got '{v}'"
                        ))
                    }
                }
            }
            _ => return Err(format!("unknown effect option '{k}'")),
        }
    }
    lib.effects.insert(name.to_ascii_lowercase(), Rc::new(def));
    Ok(())
}

fn step_target(v: &str) -> StepTarget {
    match v {
        "owner" | "self" => StepTarget::Owner,
        "instigator" => StepTarget::Instigator,
        name => StepTarget::Actor(name.to_string()),
    }
}

fn parse_step(world: &World, lib: &GasLibrary, line: &str) -> Result<AbilityStep, String> {
    let mut words = line.split_whitespace();
    let verb = words.next().unwrap_or("");
    let rest: Vec<&str> = words.collect();
    let (pos, pairs): (Vec<&str>, Vec<(&str, &str)>) = {
        let mut pos = Vec::new();
        let mut pairs = Vec::new();
        for w in &rest {
            match w.split_once('=') {
                Some(p) => pairs.push(p),
                None => pos.push(*w),
            }
        }
        (pos, pairs)
    };
    let target = || -> Result<StepTarget, String> {
        match pairs[..] {
            [] => Ok(StepTarget::Owner),
            [("target", v)] => Ok(step_target(v)),
            _ => Err(format!("'{line}': only target= is allowed")),
        }
    };
    let reg = &world.gameplay_tag_registry;
    Ok(match (verb, pos.as_slice()) {
        ("log", _) => AbilityStep::Log(rest.join(" ")),
        ("commit", []) => AbilityStep::Commit,
        ("wait", [s]) => AbilityStep::Wait(number("wait", s)?),
        ("waitevent", [t]) => AbilityStep::WaitEvent(request(t, reg)?),
        ("apply", [e]) => AbilityStep::Apply {
            effect: lib.effect(e)?,
            target: target()?,
        },
        ("remove", [e]) => AbilityStep::Remove(lib.effect(e)?.name.clone()),
        ("event", [t]) => AbilityStep::Event {
            tag: request(t, reg)?,
            target: target()?,
        },
        ("cue", [t]) => AbilityStep::Cue(request(t, reg)?),
        ("endability", []) => AbilityStep::End,
        ("cancelability", []) => AbilityStep::Cancel,
        _ => return Err(format!("unknown ability step '{line}'")),
    })
}

/// `ability <Name> ...` with its step lines.
pub fn define_ability(
    world: &World,
    lib: &mut GasLibrary,
    name: &str,
    pairs: &[(String, String)],
    lines: &[String],
) -> Result<(), String> {
    let steps: Vec<AbilityStep> = lines
        .iter()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .map(|l| parse_step(world, lib, l))
        .collect::<Result<_, _>>()?;
    let steps = Rc::new(steps);
    let script_steps = steps.clone();
    let mut def = AbilityDef::new(
        name,
        Rc::new(move || Box::new(ScriptAbility::new(script_steps.clone()))),
    );
    for (k, v) in pairs {
        let v = v.as_str();
        match k.as_str() {
            "tags" => def.ability_tags = tags(world, v)?,
            "ownedtags" => def.activation_owned_tags = tags(world, v)?,
            "required" => def.activation_required_tags = tags(world, v)?,
            "blocked" => def.activation_blocked_tags = tags(world, v)?,
            "blockabilities" => def.block_abilities_with_tag = tags(world, v)?,
            "cancelabilities" => def.cancel_abilities_with_tag = tags(world, v)?,
            "cost" => {
                let e = lib.effect(v)?;
                if e.duration != DurationPolicy::Instant {
                    return Err(format!("cost: '{v}' must be an instant effect"));
                }
                def.cost = Some(e);
            }
            "cooldown" => {
                let e = lib.effect(v)?;
                if !abilities::is_cooldown_effect(&e) {
                    return Err(format!(
                        "cooldown: '{v}' must last (duration=) and grant tags (grant=)"
                    ));
                }
                def.cooldown = Some(e);
            }
            "instancing" => {
                def.instancing = match v {
                    "peractor" => InstancingPolicy::InstancedPerActor,
                    "perexecution" => InstancingPolicy::InstancedPerExecution,
                    _ => {
                        return Err(format!(
                            "instancing: expected peractor or perexecution, got '{v}'"
                        ))
                    }
                }
            }
            "retrigger" => def.retrigger = flag(k, v)?,
            "trigger" => def.triggers.push(request(v, &world.gameplay_tag_registry)?),
            "class" => {
                if !steps.is_empty() {
                    return Err("ability: class= takes no steps".into());
                }
                def.factory = lib
                    .ability_classes
                    .get(&v.to_ascii_lowercase())
                    .cloned()
                    .ok_or_else(|| format!("no Rust ability '{v}'"))?;
            }
            _ => return Err(format!("unknown ability option '{k}'")),
        }
    }
    lib.abilities
        .insert(name.to_ascii_lowercase(), Rc::new(def));
    Ok(())
}

fn find(world: &World, name: &str) -> Result<ActorId, String> {
    world
        .find_actor(name)
        .ok_or_else(|| format!("no actor named '{name}'"))
}

fn with_asc(world: &World, name: &str) -> Result<ActorId, String> {
    let id = find(world, name)?;
    if world.component::<AbilitySystemComponent>(id).is_none() {
        return Err(format!("'{name}' has no ability system (gas init {name})"));
    }
    Ok(id)
}

/// The `gas` command.
pub fn command(
    world: &mut World,
    lib: &GasLibrary,
    positional: &[&str],
    pairs: &[(&str, &str)],
) -> Result<Vec<String>, String> {
    let no_pairs = || match pairs.first() {
        Some((k, _)) => Err(format!("gas: unexpected argument '{k}='")),
        None => Ok(()),
    };
    let mut out = Vec::new();
    match positional {
        ["init", actor] => {
            let id = find(world, actor)?;
            let mut sets = Vec::new();
            for &(k, v) in pairs {
                match k {
                    "sets" => {
                        for s in v.split(',').filter(|s| !s.is_empty()) {
                            sets.push(lib.set(s)?);
                        }
                    }
                    _ => return Err(format!("gas init: unexpected argument '{k}='")),
                }
            }
            gas::init_ability_system(world, id, &sets);
        }
        ["apply", target, effect] => {
            let id = with_asc(world, target)?;
            let def = lib.effect(effect)?;
            let mut source = None;
            for &(k, v) in pairs {
                match k {
                    "source" => source = Some(find(world, v)?),
                    _ => return Err(format!("gas apply: unexpected argument '{k}='")),
                }
            }
            match gas::apply_effect(world, id, &def, source) {
                ApplyResult::RequirementsNotMet => out.push(format!(
                    "{effect} not applied to {target}: requirements not met"
                )),
                ApplyResult::Immune => {
                    out.push(format!("{effect} not applied to {target}: immune"))
                }
                _ => {}
            }
        }
        ["remove", target, effect] => {
            let id = with_asc(world, target)?;
            let def = lib.effect(effect)?;
            let mut stacks = None;
            for &(k, v) in pairs {
                match k {
                    "stacks" => {
                        stacks =
                            Some(v.parse().map_err(|_| {
                                format!("stacks: expected a whole number, got '{v}'")
                            })?)
                    }
                    _ => return Err(format!("gas remove: unexpected argument '{k}='")),
                }
            }
            let handles = world
                .component::<AbilitySystemComponent>(id)
                .map(|a| a.effects_named(&def.name))
                .unwrap_or_default();
            for h in handles {
                gas::remove_effect(world, id, h, stacks);
            }
        }
        ["grant", actor, ability] => {
            no_pairs()?;
            let id = with_asc(world, actor)?;
            abilities::give_ability(world, id, lib.ability(ability)?);
        }
        ["activate", actor] => {
            let id = with_asc(world, actor)?;
            let [("tag", v)] = pairs else {
                return Err("gas activate: give an ability or tag=".into());
            };
            let set = tags(world, v)?;
            abilities::try_activate_by_tag(world, id, &set);
        }
        ["activate", actor, ability] => {
            no_pairs()?;
            let id = with_asc(world, actor)?;
            let handle = abilities::find_ability(world, id, ability)
                .ok_or_else(|| format!("'{actor}' has not been granted '{ability}'"))?;
            if let Err(e) = abilities::try_activate(world, id, handle) {
                out.push(format!("{ability} on {actor} failed: {}", e.name()));
            }
        }
        ["cancel", actor] => {
            let id = with_asc(world, actor)?;
            let [("tags", v)] = pairs else {
                return Err("gas cancel: give an ability or tags=".into());
            };
            let set = tags(world, v)?;
            abilities::cancel_abilities_with_tags(world, id, &set, None);
        }
        ["cancel", actor, ability] => {
            no_pairs()?;
            let id = with_asc(world, actor)?;
            let handle = abilities::find_ability(world, id, ability)
                .ok_or_else(|| format!("'{actor}' has not been granted '{ability}'"))?;
            abilities::cancel_ability(world, id, handle);
        }
        ["event", target, tag] => {
            let id = with_asc(world, target)?;
            let tag = request(tag, &world.gameplay_tag_registry)?;
            let mut event = GameplayEventData {
                tag,
                instigator: None,
                target: Some(id),
                magnitude: 0.0,
            };
            for &(k, v) in pairs {
                match k {
                    "instigator" => event.instigator = Some(find(world, v)?),
                    "magnitude" => event.magnitude = number(k, v)?,
                    _ => return Err(format!("gas event: unexpected argument '{k}='")),
                }
            }
            abilities::send_gameplay_event(world, id, event);
        }
        ["tag", op @ ("add" | "remove"), actor, tag] => {
            no_pairs()?;
            let id = with_asc(world, actor)?;
            let tag = request(tag, &world.gameplay_tag_registry)?;
            gas::add_loose_tag(world, id, tag, *op == "add");
        }
        ["setbase", actor, attr, value] => {
            no_pairs()?;
            let id = with_asc(world, actor)?;
            let value = number("setbase", value)?;
            let ok =
                gas::ability_system_mut(world, id).is_some_and(|a| a.set_base_value(attr, value));
            if !ok {
                return Err(format!("'{actor}' has no attribute '{attr}'"));
            }
        }
        ["dump"] => {
            no_pairs()?;
            out.push(dump_json(world, None));
        }
        ["dump", actor] => {
            no_pairs()?;
            let id = with_asc(world, actor)?;
            out.push(dump_json(world, Some(id)));
        }
        _ => return Err("gas: see the script reference for its forms".into()),
    }
    Ok(out)
}

/// Every ability system component (or one) as JSON: attributes (base and
/// current), owned tags, active effects (stacks, seconds left, inhibited) and
/// granted abilities (how many activations run).
pub fn dump_json(world: &World, only: Option<ActorId>) -> String {
    let now = world.time_seconds();
    let entries: Vec<String> = world
        .actor_ids()
        .into_iter()
        .filter(|id| only.is_none_or(|o| o == *id))
        .filter_map(|id| {
            let asc = world.component::<AbilitySystemComponent>(id)?;
            let attrs: Vec<String> = asc
                .sets
                .iter()
                .flat_map(|s| s.values.iter())
                .map(|(n, v)| {
                    format!(
                        "{}:{{\"base\":{},\"current\":{}}}",
                        json_str(n),
                        gas::format_value(v.base),
                        gas::format_value(v.current)
                    )
                })
                .collect();
            let tags: Vec<String> = asc
                .owned_tags()
                .sorted_names()
                .iter()
                .map(|t| json_str(t))
                .collect();
            let effects: Vec<String> = asc
                .effects
                .iter()
                .map(|e| {
                    let left = asc
                        .time_remaining(e.handle, now)
                        .map_or("null".to_string(), gas::format_value);
                    format!(
                        "{{\"name\":{},\"stacks\":{},\"remaining\":{},\"inhibited\":{}}}",
                        json_str(&e.def.name),
                        e.stacks,
                        left,
                        e.inhibited
                    )
                })
                .collect();
            let abilities: Vec<String> = abilities::abilities(world, id)
                .iter()
                .map(|a| format!("{{\"name\":{},\"active\":{}}}", json_str(&a.name), a.active))
                .collect();
            Some(format!(
                "{}:{{\"attributes\":{{{}}},\"tags\":[{}],\"effects\":[{}],\"abilities\":[{}]}}",
                json_str(&world.actor_name(id)),
                attrs.join(","),
                tags.join(","),
                effects.join(","),
                abilities.join(",")
            ))
        })
        .collect();
    format!("{{{}}}", entries.join(","))
}
