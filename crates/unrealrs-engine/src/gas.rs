//! The Gameplay Ability System's attributes and gameplay effects: the
//! `UAbilitySystemComponent` on an actor, its attribute sets
//! (`UAttributeSet`, `FGameplayAttributeData` with a base and a current
//! value), and gameplay effects (`UGameplayEffect`) applied to it.
//!
//! Rules from Unreal's documentation ("Gameplay Ability System", "Gameplay
//! Attributes and Attribute Sets", "Gameplay Effects"):
//!
//! - Instant effects, and each execution of a periodic effect, change an
//!   attribute's base value for good. Effects with a duration (`HasDuration`,
//!   `Infinite`) and no period change its current value while they are active.
//! - The current value is the base value with the active modifiers aggregated:
//!   `((Base + ΣAdd) × (1 + Σ(Multiply − 1))) / (1 + Σ(Divide − 1))`, or the
//!   latest `Override`. Modifiers of a stacked effect are scaled by its stacks.
//! - Effects grant tags to their target while active (granted tags), may be
//!   applied only when the target's tags meet their application requirements,
//!   are inhibited while the target's tags do not meet their ongoing
//!   requirements, and may make the target immune to effects with given tags.
//! - Stacking aggregates applications by source or by target up to a limit,
//!   refreshing the duration and resetting the period on each application as
//!   asked, and on expiry clears the stack, removes one stack or refreshes.
//!
//! Durations and periods run on world timers counted from the end of the frame
//! they start in (`World::set_timer_from_frame_end`); a period ending in the
//! frame the duration does executes first. Both were observed in UE
//! 5.8.4 (`conformance/unreal/probes/gas_*.ues`, see `conformance/unreal/README.md`).
//!
//! Abilities (`crate::abilities`) build on this module: costs and cooldowns
//! are gameplay effects.

use std::collections::BTreeMap;
use std::rc::Rc;

use crate::tags::{GameplayTag, GameplayTagContainer};
use crate::world::{ActorId, Component, TickGroup, TimerHandle, World};

// ---- attributes -----------------------------------------------------------

/// A bound of a [`Clamp`]: a number or another attribute's current value.
#[derive(Clone, Debug, PartialEq)]
pub enum ClampBound {
    Value(f64),
    Attribute(String),
}

/// Keeps an attribute within bounds: its current value in
/// `PreAttributeChange` and its base value in `PostGameplayEffectExecute`,
/// as the documentation recommends.
#[derive(Clone, Debug, PartialEq)]
pub struct Clamp {
    pub attribute: String,
    pub min: Option<ClampBound>,
    pub max: Option<ClampBound>,
}

/// What `PostGameplayEffectExecute` is told: an instant or periodic effect
/// changed an attribute's base value (`FGameplayEffectModCallbackData`).
#[derive(Clone, Debug)]
pub struct EffectExecuteData {
    pub effect: String,
    pub attribute: String,
    pub op: ModOp,
    /// The magnitude applied (scaled by the effect's stacks).
    pub magnitude: f64,
    pub target: ActorId,
    pub source: Option<ActorId>,
}

/// Rust hooks of an attribute set (the overridable `UAttributeSet` functions).
pub trait AttributeSetRules {
    /// `PreAttributeChange`: about to set `attribute`'s current value; may
    /// change `new_value` (to clamp it). Base values are not passed here.
    fn pre_attribute_change(&self, _set: &AttributeSet, _attribute: &str, _new_value: &mut f64) {}
    /// `PreAttributeBaseChange`: about to set a base value.
    fn pre_attribute_base_change(
        &self,
        _set: &AttributeSet,
        _attribute: &str,
        _new_value: &mut f64,
    ) {
    }
    /// `PostGameplayEffectExecute`: an instant or periodic effect has changed
    /// a base value; the set may change base values again (to clamp them).
    fn post_gameplay_effect_execute(&self, _set: &mut AttributeSet, _data: &EffectExecuteData) {}
}

/// The definition of an attribute set: its attributes and their starting
/// values, built-in clamps and optional Rust rules.
#[derive(Clone)]
pub struct AttributeSetDef {
    pub name: String,
    pub attributes: Vec<(String, f64)>,
    pub clamps: Vec<Clamp>,
    pub rules: Option<Rc<dyn AttributeSetRules>>,
}

impl AttributeSetDef {
    pub fn new(name: &str, attributes: &[(&str, f64)]) -> Self {
        Self {
            name: name.to_string(),
            attributes: attributes
                .iter()
                .map(|(n, v)| (n.to_string(), *v))
                .collect(),
            clamps: Vec::new(),
            rules: None,
        }
    }
}

/// `FGameplayAttributeData`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AttributeValue {
    pub base: f64,
    pub current: f64,
}

/// An attribute set on an ability system component.
#[derive(Clone)]
pub struct AttributeSet {
    pub def: Rc<AttributeSetDef>,
    pub values: Vec<(String, AttributeValue)>,
    /// Each attribute's aggregated value before `PreAttributeChange`: the
    /// current value is set again only when this changes.
    aggregated: Vec<f64>,
}

impl AttributeSet {
    pub fn new(def: Rc<AttributeSetDef>) -> Self {
        let values = def
            .attributes
            .iter()
            .map(|(n, v)| {
                (
                    n.clone(),
                    AttributeValue {
                        base: *v,
                        current: *v,
                    },
                )
            })
            .collect::<Vec<_>>();
        let aggregated = values.iter().map(|(_, v)| v.current).collect();
        Self {
            def,
            values,
            aggregated,
        }
    }

    /// The attribute's base and current values.
    pub fn get(&self, attribute: &str) -> Option<AttributeValue> {
        self.values
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(attribute))
            .map(|(_, v)| *v)
    }

    fn slot(&mut self, attribute: &str) -> Option<&mut AttributeValue> {
        self.values
            .iter_mut()
            .find(|(n, _)| n.eq_ignore_ascii_case(attribute))
            .map(|(_, v)| v)
    }

    /// Sets a base value without hooks (for Rust rules clamping it).
    pub fn set_base(&mut self, attribute: &str, value: f64) {
        if let Some(v) = self.slot(attribute) {
            v.base = value;
        }
    }

    fn bound(&self, bound: &ClampBound) -> Option<f64> {
        match bound {
            ClampBound::Value(v) => Some(*v),
            ClampBound::Attribute(a) => self.get(a).map(|v| v.current),
        }
    }

    fn clamp(&self, attribute: &str, value: f64) -> f64 {
        let mut value = value;
        for c in self
            .def
            .clamps
            .iter()
            .filter(|c| c.attribute.eq_ignore_ascii_case(attribute))
        {
            if let Some(max) = c.max.as_ref().and_then(|b| self.bound(b)) {
                value = value.min(max);
            }
            if let Some(min) = c.min.as_ref().and_then(|b| self.bound(b)) {
                value = value.max(min);
            }
        }
        value
    }
}

// ---- gameplay effects -----------------------------------------------------

/// `EGameplayEffectDurationType`, with the duration of `HasDuration`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DurationPolicy {
    Instant,
    HasDuration(f64),
    Infinite,
}

/// `EGameplayModOp`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModOp {
    Add,
    Multiply,
    Divide,
    /// `MultiplyCompound`: multiplies the result, mods compounding.
    MultiplyCompound,
    /// `AddFinal`: added to the final result.
    AddFinal,
    Override,
}

impl ModOp {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text.to_ascii_lowercase().as_str() {
            "add" => Self::Add,
            "multiply" | "mul" => Self::Multiply,
            "divide" | "div" => Self::Divide,
            "multiplycompound" => Self::MultiplyCompound,
            "addfinal" => Self::AddFinal,
            "override" => Self::Override,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Add => "Add",
            Self::Multiply => "Multiply",
            Self::Divide => "Divide",
            Self::MultiplyCompound => "MultiplyCompound",
            Self::AddFinal => "AddFinal",
            Self::Override => "Override",
        }
    }
    /// The value after this op with `magnitude` is applied to `value` once.
    pub fn apply(self, value: f64, magnitude: f64) -> f64 {
        match self {
            Self::Add | Self::AddFinal => value + magnitude,
            Self::Multiply | Self::MultiplyCompound => value * magnitude,
            Self::Divide if magnitude != 0.0 => value / magnitude,
            Self::Divide => value,
            Self::Override => magnitude,
        }
    }
}

/// One modifier of an effect (`FGameplayModifierInfo`, scalar magnitude).
#[derive(Clone, Debug, PartialEq)]
pub struct Modifier {
    pub attribute: String,
    pub op: ModOp,
    pub magnitude: f64,
}

/// `EGameplayEffectStackingType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackingType {
    None,
    AggregateBySource,
    AggregateByTarget,
}

/// `EGameplayEffectStackingDurationPolicy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackDurationRefresh {
    RefreshOnSuccessfulApplication,
    NeverRefresh,
}

/// `EGameplayEffectStackingPeriodPolicy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackPeriodReset {
    ResetOnSuccessfulApplication,
    NeverReset,
}

/// `EGameplayEffectStackingExpirationPolicy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackExpiration {
    ClearEntireStack,
    RemoveSingleStackAndRefreshDuration,
    RefreshDuration,
}

/// A gameplay effect's definition (`UGameplayEffect`).
#[derive(Clone, Debug)]
pub struct GameplayEffectDef {
    pub name: String,
    pub duration: DurationPolicy,
    /// Seconds between executions; 0 for none. Periodic effects execute their
    /// modifiers as instant ones each period.
    pub period: f64,
    /// `bExecutePeriodicEffectOnApplication` (default true).
    pub execute_periodic_on_application: bool,
    pub modifiers: Vec<Modifier>,
    pub stacking: StackingType,
    /// `StackLimitCount` (0 means no limit).
    pub stack_limit: u32,
    pub stack_duration_refresh: StackDurationRefresh,
    pub stack_period_reset: StackPeriodReset,
    pub stack_expiration: StackExpiration,
    /// The effect's own tags (`AssetTags`).
    pub asset_tags: GameplayTagContainer,
    /// Tags its target has while it is active (`GrantedTags`).
    pub granted_tags: GameplayTagContainer,
    /// Application requirements: the target must have all of `require` and
    /// none of `ignore` for the effect to apply.
    pub application_require: GameplayTagContainer,
    pub application_ignore: GameplayTagContainer,
    /// Ongoing requirements: while unmet, the effect is inhibited (its
    /// modifiers and granted tags are off) but stays.
    pub ongoing_require: GameplayTagContainer,
    pub ongoing_ignore: GameplayTagContainer,
    /// While active, effects with any of these asset tags cannot be applied
    /// to its target (immunity).
    pub immunity_tags: GameplayTagContainer,
    /// A gameplay cue (logged only): `Executed` for instant and periodic
    /// executions, `OnActive` and `Removed` around a duration.
    pub cue: Option<GameplayTag>,
}

impl GameplayEffectDef {
    /// An effect with the given duration policy and nothing else.
    pub fn new(name: &str, duration: DurationPolicy) -> Self {
        Self {
            name: name.to_string(),
            duration,
            period: 0.0,
            execute_periodic_on_application: true,
            modifiers: Vec::new(),
            stacking: StackingType::None,
            stack_limit: 0,
            stack_duration_refresh: StackDurationRefresh::RefreshOnSuccessfulApplication,
            stack_period_reset: StackPeriodReset::ResetOnSuccessfulApplication,
            stack_expiration: StackExpiration::ClearEntireStack,
            asset_tags: GameplayTagContainer::new(),
            granted_tags: GameplayTagContainer::new(),
            application_require: GameplayTagContainer::new(),
            application_ignore: GameplayTagContainer::new(),
            ongoing_require: GameplayTagContainer::new(),
            ongoing_ignore: GameplayTagContainer::new(),
            immunity_tags: GameplayTagContainer::new(),
            cue: None,
        }
    }

    /// Adds a modifier.
    pub fn with_modifier(mut self, attribute: &str, op: ModOp, magnitude: f64) -> Self {
        self.modifiers.push(Modifier {
            attribute: attribute.to_string(),
            op,
            magnitude,
        });
        self
    }

    pub fn is_periodic(&self) -> bool {
        self.period > 0.0 && self.duration != DurationPolicy::Instant
    }
}

/// `FActiveGameplayEffectHandle`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ActiveEffectHandle(pub u64);

/// What applying an effect did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyResult {
    /// An instant effect executed.
    Executed,
    /// A new active effect, or a stack added to (or refreshed on) one.
    Active(ActiveEffectHandle),
    /// The target's tags do not meet the application requirements.
    RequirementsNotMet,
    /// An active effect on the target makes it immune.
    Immune,
    /// The target has no ability system component.
    NoAbilitySystem,
}

/// An effect active on a component (`FActiveGameplayEffect`).
#[derive(Clone, Debug)]
pub struct ActiveEffect {
    pub handle: ActiveEffectHandle,
    pub def: Rc<GameplayEffectDef>,
    pub source: Option<ActorId>,
    pub stacks: u32,
    /// Its ongoing tag requirements are not met.
    pub inhibited: bool,
    /// World time it ends at, for `HasDuration`.
    pub expires_at: Option<f64>,
    /// When it was applied, and its order among the component's effects.
    pub start_time: f64,
    duration_timer: Option<TimerHandle>,
    period_timer: Option<TimerHandle>,
}

// ---- the component --------------------------------------------------------

/// `UAbilitySystemComponent`: attribute sets, active effects, owned tags and
/// granted abilities (see `crate::abilities`). Add it with [`init_ability_system`].
pub struct AbilitySystemComponent {
    pub sets: Vec<AttributeSet>,
    pub effects: Vec<ActiveEffect>,
    /// Loose tags (`AddLooseGameplayTag`) and their counts.
    pub loose_tags: Vec<(GameplayTag, u32)>,
    pub(crate) abilities: crate::abilities::AbilityState,
    next_handle: u64,
    /// The attribute values and tags last reported as events.
    reported: BTreeMap<String, String>,
}

impl AbilitySystemComponent {
    pub fn new(sets: &[Rc<AttributeSetDef>]) -> Self {
        Self {
            sets: sets.iter().cloned().map(AttributeSet::new).collect(),
            effects: Vec::new(),
            loose_tags: Vec::new(),
            abilities: Default::default(),
            next_handle: 1,
            reported: BTreeMap::new(),
        }
    }

    pub(crate) fn next_handle(&mut self) -> u64 {
        let h = self.next_handle;
        self.next_handle += 1;
        h
    }

    /// An attribute's values, from whichever set has it.
    pub fn attribute(&self, name: &str) -> Option<AttributeValue> {
        self.sets.iter().find_map(|s| s.get(name))
    }

    fn set_index(&self, attribute: &str) -> Option<usize> {
        self.sets.iter().position(|s| s.get(attribute).is_some())
    }

    /// The tags the component owns: loose tags, the granted tags of active,
    /// uninhibited effects and the activation owned tags of active abilities
    /// (`GetOwnedGameplayTags`).
    pub fn owned_tags(&self) -> GameplayTagContainer {
        let mut tags = GameplayTagContainer::new();
        for (t, n) in &self.loose_tags {
            if *n > 0 {
                tags.add_tag(t.clone());
            }
        }
        for e in self.effects.iter().filter(|e| !e.inhibited) {
            for t in e.def.granted_tags.iter() {
                tags.add_tag(t.clone());
            }
        }
        for t in self.abilities.activation_owned_tags().iter() {
            tags.add_tag(t.clone());
        }
        tags
    }

    /// `HasMatchingGameplayTag`.
    pub fn has_matching_tag(&self, tag: &GameplayTag) -> bool {
        self.owned_tags().has_tag(tag)
    }

    /// The current value aggregated from `base` and the active modifiers:
    /// `((Base + ΣAdd) × (1 + Σ(Multiply − 1)) / (1 + Σ(Divide − 1)) × ΠMultiplyCompound) + ΣAddFinal`,
    /// or the latest `Override` (the formula of `EGameplayModOp`'s documentation).
    fn aggregate(&self, attribute: &str, base: f64) -> f64 {
        let (mut add, mut mul, mut div, mut compound, mut add_final) = (0.0, 0.0, 0.0, 1.0, 0.0);
        let mut over = None;
        for e in self
            .effects
            .iter()
            .filter(|e| !e.inhibited && !e.def.is_periodic())
        {
            let stacks = f64::from(e.stacks.max(1));
            for m in e
                .def
                .modifiers
                .iter()
                .filter(|m| m.attribute.eq_ignore_ascii_case(attribute))
            {
                let mag = m.magnitude * stacks;
                match m.op {
                    ModOp::Add => add += mag,
                    ModOp::Multiply => mul += mag - 1.0,
                    ModOp::Divide => div += mag - 1.0,
                    ModOp::MultiplyCompound => compound *= m.magnitude.powf(stacks),
                    ModOp::AddFinal => add_final += mag,
                    ModOp::Override => over = Some(m.magnitude),
                }
            }
        }
        if let Some(v) = over {
            return v;
        }
        let denominator = 1.0 + div;
        let mut v = (base + add) * (1.0 + mul);
        if denominator != 0.0 {
            v /= denominator;
        }
        v * compound + add_final
    }

    /// Recomputes the current values, calling `PreAttributeChange` for each
    /// attribute whose aggregated value changed (so a clamp against another
    /// attribute holds only when the clamped attribute itself changes).
    pub(crate) fn update_current_values(&mut self) {
        for si in 0..self.sets.len() {
            for ai in 0..self.sets[si].values.len() {
                let (name, value) = self.sets[si].values[ai].clone();
                let mut current = self.aggregate(&name, value.base);
                if current == self.sets[si].aggregated[ai] {
                    continue;
                }
                self.sets[si].aggregated[ai] = current;
                let set = &self.sets[si];
                current = set.clamp(&name, current);
                if let Some(rules) = set.def.rules.clone() {
                    rules.pre_attribute_change(set, &name, &mut current);
                }
                self.sets[si].values[ai].1.current = current;
            }
        }
    }

    /// Sets an attribute's base value (`SetNumericAttributeBase`), through
    /// `PreAttributeBaseChange`, and updates current values.
    pub fn set_base_value(&mut self, attribute: &str, value: f64) -> bool {
        let Some(si) = self.set_index(attribute) else {
            return false;
        };
        let mut value = value;
        if let Some(rules) = self.sets[si].def.rules.clone() {
            rules.pre_attribute_base_change(&self.sets[si], attribute, &mut value);
        }
        self.sets[si].set_base(attribute, value);
        self.update_current_values();
        true
    }

    /// Executes an effect's modifiers on base values, once (instant effects
    /// and each period of a periodic one).
    fn execute(
        &mut self,
        def: &GameplayEffectDef,
        stacks: u32,
        target: ActorId,
        source: Option<ActorId>,
    ) {
        for m in &def.modifiers {
            let Some(si) = self.set_index(&m.attribute) else {
                continue;
            };
            let magnitude = match m.op {
                ModOp::Add => m.magnitude * f64::from(stacks.max(1)),
                _ => m.magnitude,
            };
            let base = self.sets[si].get(&m.attribute).map_or(0.0, |v| v.base);
            let mut value = m.op.apply(base, magnitude);
            if let Some(rules) = self.sets[si].def.rules.clone() {
                rules.pre_attribute_base_change(&self.sets[si], &m.attribute, &mut value);
            }
            self.sets[si].set_base(&m.attribute, value);
            self.update_current_values();
            let data = EffectExecuteData {
                effect: def.name.clone(),
                attribute: m.attribute.clone(),
                op: m.op,
                magnitude,
                target,
                source,
            };
            // The documented place to clamp base values.
            let set = &mut self.sets[si];
            let clamped = set.clamp(&m.attribute, set.get(&m.attribute).map_or(0.0, |v| v.base));
            set.set_base(&m.attribute, clamped);
            if let Some(rules) = set.def.rules.clone() {
                rules.post_gameplay_effect_execute(set, &data);
            }
            self.update_current_values();
        }
    }

    /// Whether an effect with these asset tags is blocked by an immunity.
    fn is_immune_to(&self, def: &GameplayEffectDef) -> bool {
        self.effects
            .iter()
            .filter(|e| !e.inhibited)
            .any(|e| def.asset_tags.has_any(&e.def.immunity_tags))
    }

    /// Updates which effects are inhibited by their ongoing requirements,
    /// until no more change (granted tags can inhibit others). Returns the
    /// handles whose state changed.
    fn update_inhibition(&mut self) -> Vec<(ActiveEffectHandle, bool)> {
        let mut changed = Vec::new();
        for _ in 0..16 {
            let tags = self.owned_tags();
            let mut any = false;
            for e in &mut self.effects {
                let ok =
                    tags.has_all(&e.def.ongoing_require) && !tags.has_any(&e.def.ongoing_ignore);
                if e.inhibited == ok {
                    e.inhibited = !ok;
                    changed.push((e.handle, e.inhibited));
                    any = true;
                    break;
                }
            }
            if !any {
                break;
            }
        }
        self.update_current_values();
        changed
    }

    /// `GetActiveEffectsWithAllTags`-style lookup by definition name.
    pub fn effects_named(&self, name: &str) -> Vec<ActiveEffectHandle> {
        self.effects
            .iter()
            .filter(|e| e.def.name.eq_ignore_ascii_case(name))
            .map(|e| e.handle)
            .collect()
    }

    /// The seconds left on an effect with a duration.
    pub fn time_remaining(&self, handle: ActiveEffectHandle, now: f64) -> Option<f64> {
        self.effects
            .iter()
            .find(|e| e.handle == handle)?
            .expires_at
            .map(|t| (t - now).max(0.0))
    }
}

impl Component for AbilitySystemComponent {
    fn type_name(&self) -> &'static str {
        "AbilitySystemComponent"
    }
    fn tick_group(&self) -> TickGroup {
        TickGroup::PrePhysics
    }
}

// ---- world functions --------------------------------------------------------

/// Gives the actor an ability system component with these attribute sets
/// (`InitAbilityActorInfo` with the actor as owner and avatar), or adds the
/// sets to the one it has. False if there is no such actor.
pub fn init_ability_system(
    world: &mut World,
    actor: ActorId,
    sets: &[Rc<AttributeSetDef>],
) -> bool {
    if let Some(asc) = world.component_mut::<AbilitySystemComponent>(actor) {
        for s in sets {
            if !asc
                .sets
                .iter()
                .any(|x| x.def.name.eq_ignore_ascii_case(&s.name))
            {
                asc.sets.push(AttributeSet::new(s.clone()));
            }
        }
        return true;
    }
    world.add_component(actor, AbilitySystemComponent::new(sets))
}

/// The actor's ability system component.
pub fn ability_system(world: &World, actor: ActorId) -> Option<&AbilitySystemComponent> {
    world.component::<AbilitySystemComponent>(actor)
}

/// The actor's ability system component, mutably.
pub fn ability_system_mut(
    world: &mut World,
    actor: ActorId,
) -> Option<&mut AbilitySystemComponent> {
    world.component_mut::<AbilitySystemComponent>(actor)
}

fn log_cue(world: &mut World, target: ActorId, cue: &Option<GameplayTag>, kind: &str) {
    if let Some(cue) = cue {
        let name = world.actor_name(target);
        world.log(format!("GameplayCue {name} {cue} {kind}"));
    }
}

/// Applies an effect to `target` (`ApplyGameplayEffectSpecToSelf`), from
/// `source` (the instigating actor, if any). Logs `EffectApplied <Target>
/// <Effect>` when it applies.
pub fn apply_effect(
    world: &mut World,
    target: ActorId,
    def: &Rc<GameplayEffectDef>,
    source: Option<ActorId>,
) -> ApplyResult {
    let Some(asc) = world.component::<AbilitySystemComponent>(target) else {
        return ApplyResult::NoAbilitySystem;
    };
    if asc.is_immune_to(def) {
        return ApplyResult::Immune;
    }
    let tags = asc.owned_tags();
    if !tags.has_all(&def.application_require) || tags.has_any(&def.application_ignore) {
        return ApplyResult::RequirementsNotMet;
    }
    let name = world.actor_name(target);
    if def.duration == DurationPolicy::Instant {
        if let Some(asc) = world.component_mut::<AbilitySystemComponent>(target) {
            asc.execute(def, 1, target, source);
        }
        world.log(format!("EffectApplied {name} {}", def.name));
        log_cue(world, target, &def.cue, "Executed");
        after_tags_change(world, target);
        return ApplyResult::Executed;
    }
    // Stacking onto an effect already there.
    let existing = match def.stacking {
        StackingType::None => None,
        kind => asc
            .effects
            .iter()
            .find(|e| {
                (Rc::ptr_eq(&e.def, def) || e.def.name.eq_ignore_ascii_case(&def.name))
                    && (kind == StackingType::AggregateByTarget || e.source == source)
            })
            .map(|e| e.handle),
    };
    if let Some(handle) = existing {
        add_stack(world, target, handle);
        world.log(format!("EffectApplied {name} {}", def.name));
        after_tags_change(world, target);
        return ApplyResult::Active(handle);
    }
    let now = world.time_seconds();
    let Some(asc) = world.component_mut::<AbilitySystemComponent>(target) else {
        return ApplyResult::NoAbilitySystem;
    };
    let handle = ActiveEffectHandle(asc.next_handle());
    let expires_at = match def.duration {
        DurationPolicy::HasDuration(d) => Some(now + d),
        _ => None,
    };
    asc.effects.push(ActiveEffect {
        handle,
        def: def.clone(),
        source,
        stacks: 1,
        inhibited: false,
        expires_at,
        start_time: now,
        duration_timer: None,
        period_timer: None,
    });
    // The period timer first: a period ending with the duration executes
    // before the effect goes (UE 5.8.4, `probes/gas_effects.ues`).
    start_period_timer(world, target, handle);
    start_duration_timer(world, target, handle);
    world.log(format!("EffectApplied {name} {}", def.name));
    log_cue(world, target, &def.cue, "OnActive");
    after_tags_change(world, target);
    let inhibited = effect(world, target, handle).is_some_and(|e| e.inhibited);
    if def.is_periodic() && def.execute_periodic_on_application && !inhibited {
        execute_period(world, target, handle);
    }
    ApplyResult::Active(handle)
}

fn effect(world: &World, target: ActorId, handle: ActiveEffectHandle) -> Option<&ActiveEffect> {
    world
        .component::<AbilitySystemComponent>(target)?
        .effects
        .iter()
        .find(|e| e.handle == handle)
}

fn effect_mut(
    world: &mut World,
    target: ActorId,
    handle: ActiveEffectHandle,
) -> Option<&mut ActiveEffect> {
    world
        .component_mut::<AbilitySystemComponent>(target)?
        .effects
        .iter_mut()
        .find(|e| e.handle == handle)
}

fn add_stack(world: &mut World, target: ActorId, handle: ActiveEffectHandle) {
    let now = world.time_seconds();
    let Some(e) = effect_mut(world, target, handle) else {
        return;
    };
    if e.def.stack_limit == 0 || e.stacks < e.def.stack_limit {
        e.stacks += 1;
    }
    let def = e.def.clone();
    let reset_period = def.is_periodic()
        && def.stack_period_reset == StackPeriodReset::ResetOnSuccessfulApplication;
    // The period timer before the duration's, as on application.
    if reset_period {
        start_period_timer(world, target, handle);
    }
    if def.stack_duration_refresh == StackDurationRefresh::RefreshOnSuccessfulApplication {
        if let DurationPolicy::HasDuration(d) = def.duration {
            if let Some(e) = effect_mut(world, target, handle) {
                e.expires_at = Some(now + d);
            }
            start_duration_timer(world, target, handle);
        }
    }
    if let Some(asc) = world.component_mut::<AbilitySystemComponent>(target) {
        asc.update_current_values();
    }
    // A reset period starts again with an execution, as on application
    // (observed in UE 5.8.4, `probes/gas_stacking.ues` Gash).
    if reset_period {
        let inhibited = effect(world, target, handle).is_none_or(|e| e.inhibited);
        if def.execute_periodic_on_application && !inhibited {
            execute_period(world, target, handle);
        }
    }
}

/// (Re)starts the timer that ends an effect with a duration.
fn start_duration_timer(world: &mut World, target: ActorId, handle: ActiveEffectHandle) {
    let Some(e) = effect(world, target, handle) else {
        return;
    };
    let DurationPolicy::HasDuration(d) = e.def.duration else {
        return;
    };
    if let Some(old) = e.duration_timer {
        world.clear_timer(old);
    }
    let timer = world.set_timer_from_frame_end(Some(target), d, false, move |w| {
        on_duration_expired(w, target, handle)
    });
    if let Some(e) = effect_mut(world, target, handle) {
        e.duration_timer = Some(timer);
    }
}

/// (Re)starts a periodic effect's period timer.
fn start_period_timer(world: &mut World, target: ActorId, handle: ActiveEffectHandle) {
    let Some(e) = effect(world, target, handle) else {
        return;
    };
    if !e.def.is_periodic() {
        return;
    }
    let period = e.def.period;
    if let Some(old) = e.period_timer {
        world.clear_timer(old);
    }
    let timer = world.set_timer_from_frame_end(Some(target), period, true, move |w| {
        let inhibited = effect(w, target, handle).is_none_or(|e| e.inhibited);
        if !inhibited {
            execute_period(w, target, handle);
        }
    });
    if let Some(e) = effect_mut(world, target, handle) {
        e.period_timer = Some(timer);
    }
}

fn execute_period(world: &mut World, target: ActorId, handle: ActiveEffectHandle) {
    let Some(e) = effect(world, target, handle) else {
        return;
    };
    let (def, stacks, source) = (e.def.clone(), e.stacks, e.source);
    if let Some(asc) = world.component_mut::<AbilitySystemComponent>(target) {
        asc.execute(&def, stacks, target, source);
    }
    log_cue(world, target, &def.cue, "Executed");
}

fn on_duration_expired(world: &mut World, target: ActorId, handle: ActiveEffectHandle) {
    let now = world.time_seconds();
    let Some(e) = effect_mut(world, target, handle) else {
        return;
    };
    e.duration_timer = None;
    let def = e.def.clone();
    match def.stack_expiration {
        StackExpiration::ClearEntireStack => {}
        StackExpiration::RemoveSingleStackAndRefreshDuration if e.stacks > 1 => {
            e.stacks -= 1;
            if let DurationPolicy::HasDuration(d) = def.duration {
                e.expires_at = Some(now + d);
            }
            start_duration_timer(world, target, handle);
            if let Some(asc) = world.component_mut::<AbilitySystemComponent>(target) {
                asc.update_current_values();
            }
            return;
        }
        StackExpiration::RemoveSingleStackAndRefreshDuration => {}
        StackExpiration::RefreshDuration => {
            if let DurationPolicy::HasDuration(d) = def.duration {
                e.expires_at = Some(now + d);
            }
            start_duration_timer(world, target, handle);
            return;
        }
    }
    remove_effect(world, target, handle, None);
}

/// Removes an active effect (`RemoveActiveGameplayEffect`): `stacks` of its
/// stacks, or all of them with `None`. Logs `EffectRemoved <Target> <Effect>`
/// when it goes. False if there is no such effect.
pub fn remove_effect(
    world: &mut World,
    target: ActorId,
    handle: ActiveEffectHandle,
    stacks: Option<u32>,
) -> bool {
    let Some(asc) = world.component_mut::<AbilitySystemComponent>(target) else {
        return false;
    };
    let Some(index) = asc.effects.iter().position(|e| e.handle == handle) else {
        return false;
    };
    if let Some(n) = stacks {
        let e = &mut asc.effects[index];
        if n < e.stacks {
            e.stacks -= n;
            asc.update_current_values();
            return true;
        }
    }
    let e = asc.effects.remove(index);
    asc.update_current_values();
    for timer in [e.duration_timer, e.period_timer].into_iter().flatten() {
        world.clear_timer(timer);
    }
    let name = world.actor_name(target);
    world.log(format!("EffectRemoved {name} {}", e.def.name));
    log_cue(world, target, &e.def.cue, "Removed");
    after_tags_change(world, target);
    true
}

/// Removes every active effect of this definition name; returns how many.
pub fn remove_effects_named(world: &mut World, target: ActorId, name: &str) -> usize {
    let handles = world
        .component::<AbilitySystemComponent>(target)
        .map(|a| a.effects_named(name))
        .unwrap_or_default();
    handles
        .into_iter()
        .filter(|h| remove_effect(world, target, *h, None))
        .count()
}

/// After the owned tags may have changed: effects' ongoing requirements, and
/// abilities that react to tags.
pub(crate) fn after_tags_change(world: &mut World, target: ActorId) {
    if let Some(asc) = world.component_mut::<AbilitySystemComponent>(target) {
        asc.update_inhibition();
    }
}

/// `AddLooseGameplayTag` / `RemoveLooseGameplayTag` (count 1).
pub fn add_loose_tag(world: &mut World, actor: ActorId, tag: GameplayTag, add: bool) -> bool {
    let Some(asc) = world.component_mut::<AbilitySystemComponent>(actor) else {
        return false;
    };
    match asc.loose_tags.iter_mut().find(|(t, _)| *t == tag) {
        Some((_, n)) if add => *n += 1,
        Some((_, n)) => *n = n.saturating_sub(1),
        None if add => asc.loose_tags.push((tag, 1)),
        None => {}
    }
    asc.loose_tags.retain(|(_, n)| *n > 0);
    after_tags_change(world, actor);
    true
}

/// Formats an attribute value as events list it: up to three decimals.
pub fn format_value(v: f64) -> String {
    let s = format!("{:.3}", v + 0.0);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".to_string()
    } else {
        s.to_string()
    }
}

/// Logs, for every ability system component, the attributes and tags that
/// changed since the last call: `Attr <Actor> <Attribute> <current> <base>`
/// and `GASTags <Actor> <Tag,...|->`. The scene script calls it after every
/// frame, as the recorder samples Unreal's after every frame.
pub fn report_changes(world: &mut World) {
    let mut lines = Vec::new();
    for id in world.actor_ids() {
        let name = world.actor_name(id);
        let Some(asc) = world.component_mut::<AbilitySystemComponent>(id) else {
            continue;
        };
        let mut now: Vec<(String, String)> = Vec::new();
        for set in &asc.sets {
            for (attr, v) in &set.values {
                now.push((
                    format!("attr:{attr}"),
                    format!(
                        "Attr {name} {attr} {} {}",
                        format_value(v.current),
                        format_value(v.base)
                    ),
                ));
            }
        }
        let tags = asc.owned_tags().sorted_names();
        let tags = if tags.is_empty() {
            "-".to_string()
        } else {
            tags.join(",")
        };
        now.push(("tags".to_string(), format!("GASTags {name} {tags}")));
        for (key, line) in now {
            if asc.reported.get(&key) != Some(&line) {
                asc.reported.insert(key, line.clone());
                lines.push(line);
            }
        }
    }
    for line in lines {
        world.log(line);
    }
}
