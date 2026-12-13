//! Gameplay abilities (`UGameplayAbility`) on an ability system component
//! (see `crate::gas`): granting, activation by handle, by tag or by gameplay
//! event, costs and cooldowns as gameplay effects, the tag rules between
//! abilities, and latent ability tasks.
//!
//! Rules from Unreal's documentation ("Gameplay Abilities", "Gameplay Ability
//! System" overview, the `UGameplayAbility` and ability task API reference):
//!
//! - `CanActivateAbility` fails while the owner has any of the ability's
//!   `ActivationBlockedTags` or lacks one of its `ActivationRequiredTags`,
//!   while one of its ability tags is blocked by an active ability's
//!   `BlockAbilitiesWithTag`, while the owner has any tag its cooldown effect
//!   grants, while its cost effect would take an attribute below zero, and
//!   while an instanced-per-actor ability is already active (unless it
//!   retriggers, which ends the running activation first).
//! - On activation the owner gains the ability's `ActivationOwnedTags` until
//!   it ends, active abilities whose ability tags match its
//!   `CancelAbilitiesWithTag` are cancelled, and its `BlockAbilitiesWithTag`
//!   blocks others until it ends.
//! - `CommitAbility` checks the cost and cooldown again, then applies both
//!   effects to the owner.
//! - `InstancedPerActor` keeps one instance, reused for every activation;
//!   `InstancedPerExecution` makes one per activation, so several may run.
//! - Ability tasks are latent: `WaitDelay` (a world timer) and
//!   `WaitGameplayEvent` (an exact tag match by default) call back into the
//!   ability, which ends itself with `EndAbility` or is cancelled.
//! - Gameplay events (`SendGameplayEventToActor`) activate abilities that
//!   name the event's tag (or a parent of it) as a trigger, and reach the
//!   waiting tasks.
//!
//! Events: `AbilityActivated <Actor> <Ability>`, `AbilityEnded <Actor>
//! <Ability> ended|cancelled`, `AbilityFailed <Actor> <Ability>`,
//! `GameplayEvent <Actor> <Tag>`.

use std::rc::Rc;

use crate::gas::{
    after_tags_change, apply_effect, AbilitySystemComponent, ApplyResult, DurationPolicy,
    GameplayEffectDef, ModOp,
};
use crate::tags::{GameplayTag, GameplayTagContainer};
use crate::world::{ActorId, TimerHandle, World};

/// Makes a fresh ability object for an instance.
pub type AbilityFactory = Rc<dyn Fn() -> Box<dyn GameplayAbility>>;

/// `EGameplayAbilityInstancingPolicy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstancingPolicy {
    InstancedPerActor,
    InstancedPerExecution,
}

/// An ability's definition: its tags, cost, cooldown, instancing, triggers,
/// and the code it runs.
#[derive(Clone)]
pub struct AbilityDef {
    pub name: String,
    /// The ability's own tags (`AbilityTags` / `AssetTags`).
    pub ability_tags: GameplayTagContainer,
    pub activation_owned_tags: GameplayTagContainer,
    pub activation_required_tags: GameplayTagContainer,
    pub activation_blocked_tags: GameplayTagContainer,
    pub block_abilities_with_tag: GameplayTagContainer,
    pub cancel_abilities_with_tag: GameplayTagContainer,
    /// `CostGameplayEffectClass`: an instant effect.
    pub cost: Option<Rc<GameplayEffectDef>>,
    /// `CooldownGameplayEffectClass`: a duration effect whose granted tags
    /// mark the cooldown.
    pub cooldown: Option<Rc<GameplayEffectDef>>,
    pub instancing: InstancingPolicy,
    /// `bRetriggerInstancedAbility`.
    pub retrigger: bool,
    /// Gameplay event tags that activate it (`AbilityTriggers`, GameplayEvent).
    pub triggers: Vec<GameplayTag>,
    pub factory: AbilityFactory,
}

impl AbilityDef {
    /// An ability running `factory`'s objects, with no tags, cost or cooldown.
    pub fn new(name: &str, factory: AbilityFactory) -> Self {
        Self {
            name: name.to_string(),
            ability_tags: GameplayTagContainer::new(),
            activation_owned_tags: GameplayTagContainer::new(),
            activation_required_tags: GameplayTagContainer::new(),
            activation_blocked_tags: GameplayTagContainer::new(),
            block_abilities_with_tag: GameplayTagContainer::new(),
            cancel_abilities_with_tag: GameplayTagContainer::new(),
            cost: None,
            cooldown: None,
            instancing: InstancingPolicy::InstancedPerActor,
            retrigger: false,
            triggers: Vec::new(),
            factory,
        }
    }
}

/// `FGameplayAbilitySpecHandle`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AbilitySpecHandle(pub u64);

/// `FGameplayEventData` (the parts used here).
#[derive(Clone, Debug, PartialEq)]
pub struct GameplayEventData {
    pub tag: GameplayTag,
    pub instigator: Option<ActorId>,
    pub target: Option<ActorId>,
    pub magnitude: f64,
}

/// Why an activation failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivationFailure {
    NoAbilitySystem,
    NotGranted,
    AlreadyActive,
    /// Activation required or blocked tags, or an ability tag is blocked.
    TagsBlocked,
    Cooldown,
    Cost,
    /// The ability's own `can_activate` said no.
    Refused,
}

impl ActivationFailure {
    pub fn name(self) -> &'static str {
        match self {
            Self::NoAbilitySystem => "no ability system",
            Self::NotGranted => "not granted",
            Self::AlreadyActive => "already active",
            Self::TagsBlocked => "blocked by tags",
            Self::Cooldown => "on cooldown",
            Self::Cost => "cannot pay the cost",
            Self::Refused => "refused",
        }
    }
}

/// An ability's code. Every function gets an [`AbilityContext`] to act on the
/// world and its owner, and to start tasks or end the ability.
pub trait GameplayAbility {
    /// `ActivateAbility`; `trigger` is the event that triggered it, if any.
    fn activate(&mut self, cx: &mut AbilityContext, trigger: Option<&GameplayEventData>);
    /// A `WaitDelay` task started with this `id` finished.
    fn on_delay(&mut self, _cx: &mut AbilityContext, _id: u32) {}
    /// A `WaitGameplayEvent` task started with this `id` received an event.
    fn on_gameplay_event(
        &mut self,
        _cx: &mut AbilityContext,
        _id: u32,
        _event: &GameplayEventData,
    ) {
    }
    /// `EndAbility` ran (`cancelled` for `CancelAbility`).
    fn on_end(&mut self, _cx: &mut AbilityContext, _cancelled: bool) {}
    /// An extra `CanActivateAbility` test.
    fn can_activate(&self, _world: &World, _owner: ActorId) -> bool {
        true
    }
}

enum TaskKind {
    Delay(TimerHandle),
    Event {
        tag: GameplayTag,
        only_once: bool,
        exact: bool,
    },
}

struct Task {
    id: u32,
    kind: TaskKind,
}

struct Instance {
    id: u64,
    /// Taken out while its code runs.
    ability: Option<Box<dyn GameplayAbility>>,
    active: bool,
    /// An end asked for from outside while its code ran (cancelled?).
    end_request: Option<bool>,
    tasks: Vec<Task>,
}

struct AbilitySpec {
    handle: AbilitySpecHandle,
    def: Rc<AbilityDef>,
    instances: Vec<Instance>,
}

/// The abilities granted to an ability system component.
#[derive(Default)]
pub(crate) struct AbilityState {
    specs: Vec<AbilitySpec>,
    next_instance: u64,
}

impl AbilityState {
    fn active_defs(&self) -> impl Iterator<Item = &Rc<AbilityDef>> {
        self.specs
            .iter()
            .flat_map(|s| s.instances.iter().filter(|i| i.active).map(|_| &s.def))
    }

    /// The `ActivationOwnedTags` of the active abilities.
    pub(crate) fn activation_owned_tags(&self) -> GameplayTagContainer {
        let mut tags = GameplayTagContainer::new();
        for def in self.active_defs() {
            for t in def.activation_owned_tags.iter() {
                tags.add_tag(t.clone());
            }
        }
        tags
    }

    /// The tags active abilities block (`BlockAbilitiesWithTag`).
    pub(crate) fn blocked_ability_tags(&self) -> GameplayTagContainer {
        let mut tags = GameplayTagContainer::new();
        for def in self.active_defs() {
            for t in def.block_abilities_with_tag.iter() {
                tags.add_tag(t.clone());
            }
        }
        tags
    }

    fn spec(&self, handle: AbilitySpecHandle) -> Option<&AbilitySpec> {
        self.specs.iter().find(|s| s.handle == handle)
    }

    fn spec_mut(&mut self, handle: AbilitySpecHandle) -> Option<&mut AbilitySpec> {
        self.specs.iter_mut().find(|s| s.handle == handle)
    }

    fn instance_mut(&mut self, handle: AbilitySpecHandle, id: u64) -> Option<&mut Instance> {
        self.spec_mut(handle)?
            .instances
            .iter_mut()
            .find(|i| i.id == id)
    }
}

/// A granted ability's state, for inspection.
#[derive(Clone, Debug, PartialEq)]
pub struct AbilityInfo {
    pub handle: AbilitySpecHandle,
    pub name: String,
    /// How many activations are running.
    pub active: usize,
}

fn asc(world: &World, owner: ActorId) -> Option<&AbilitySystemComponent> {
    world.component::<AbilitySystemComponent>(owner)
}

fn asc_mut(world: &mut World, owner: ActorId) -> Option<&mut AbilitySystemComponent> {
    world.component_mut::<AbilitySystemComponent>(owner)
}

/// `GiveAbility`: grants an ability; an instanced-per-actor ability gets its
/// instance now. `None` if the actor has no ability system component.
pub fn give_ability(
    world: &mut World,
    owner: ActorId,
    def: Rc<AbilityDef>,
) -> Option<AbilitySpecHandle> {
    let asc = asc_mut(world, owner)?;
    let handle = AbilitySpecHandle(asc.next_handle());
    let mut instances = Vec::new();
    if def.instancing == InstancingPolicy::InstancedPerActor {
        asc.abilities.next_instance += 1;
        instances.push(Instance {
            id: asc.abilities.next_instance,
            ability: Some((def.factory)()),
            active: false,
            end_request: None,
            tasks: Vec::new(),
        });
    }
    asc.abilities.specs.push(AbilitySpec {
        handle,
        def,
        instances,
    });
    Some(handle)
}

/// `ClearAbility`: cancels it if active and takes it away.
pub fn clear_ability(world: &mut World, owner: ActorId, handle: AbilitySpecHandle) -> bool {
    cancel_ability(world, owner, handle);
    let Some(asc) = asc_mut(world, owner) else {
        return false;
    };
    let before = asc.abilities.specs.len();
    asc.abilities.specs.retain(|s| s.handle != handle);
    asc.abilities.specs.len() != before
}

/// The granted abilities, in grant order.
pub fn abilities(world: &World, owner: ActorId) -> Vec<AbilityInfo> {
    asc(world, owner).map_or_else(Vec::new, |a| {
        a.abilities
            .specs
            .iter()
            .map(|s| AbilityInfo {
                handle: s.handle,
                name: s.def.name.clone(),
                active: s.instances.iter().filter(|i| i.active).count(),
            })
            .collect()
    })
}

/// The handle of the first granted ability with this name.
pub fn find_ability(world: &World, owner: ActorId, name: &str) -> Option<AbilitySpecHandle> {
    asc(world, owner)?
        .abilities
        .specs
        .iter()
        .find(|s| s.def.name.eq_ignore_ascii_case(name))
        .map(|s| s.handle)
}

/// Whether an effect can be paid: no attribute it changes would go below zero
/// (`CanApplyAttributeModifiers`).
fn can_afford(asc: &AbilitySystemComponent, cost: &GameplayEffectDef) -> bool {
    cost.modifiers.iter().all(|m| {
        asc.attribute(&m.attribute)
            .is_none_or(|v| m.op.apply(v.current, m.magnitude) >= 0.0 || m.op == ModOp::Override)
    })
}

fn on_cooldown(asc: &AbilitySystemComponent, cooldown: &GameplayEffectDef) -> bool {
    !cooldown.granted_tags.is_empty() && asc.owned_tags().has_any(&cooldown.granted_tags)
}

/// `CanActivateAbility`, without the instancing rule.
fn check(world: &World, owner: ActorId, def: &AbilityDef) -> Result<(), ActivationFailure> {
    let asc = asc(world, owner).ok_or(ActivationFailure::NoAbilitySystem)?;
    let tags = asc.owned_tags();
    if tags.has_any(&def.activation_blocked_tags)
        || !tags.has_all(&def.activation_required_tags)
        || def
            .ability_tags
            .has_any(&asc.abilities.blocked_ability_tags())
    {
        return Err(ActivationFailure::TagsBlocked);
    }
    if def.cooldown.as_ref().is_some_and(|c| on_cooldown(asc, c)) {
        return Err(ActivationFailure::Cooldown);
    }
    if def.cost.as_ref().is_some_and(|c| !can_afford(asc, c)) {
        return Err(ActivationFailure::Cost);
    }
    Ok(())
}

/// `TryActivateAbility`. Logs `AbilityActivated` or `AbilityFailed`.
pub fn try_activate(
    world: &mut World,
    owner: ActorId,
    handle: AbilitySpecHandle,
) -> Result<(), ActivationFailure> {
    activate_spec(world, owner, handle, None)
}

fn activate_spec(
    world: &mut World,
    owner: ActorId,
    handle: AbilitySpecHandle,
    trigger: Option<GameplayEventData>,
) -> Result<(), ActivationFailure> {
    let result = activate_inner(world, owner, handle, trigger);
    if let Err(e) = result {
        if e != ActivationFailure::NoAbilitySystem && e != ActivationFailure::NotGranted {
            let name = asc(world, owner)
                .and_then(|a| a.abilities.spec(handle))
                .map(|s| s.def.name.clone())
                .unwrap_or_default();
            let actor = world.actor_name(owner);
            world.log(format!("AbilityFailed {actor} {name}"));
        }
    }
    result
}

fn activate_inner(
    world: &mut World,
    owner: ActorId,
    handle: AbilitySpecHandle,
    trigger: Option<GameplayEventData>,
) -> Result<(), ActivationFailure> {
    let a = asc(world, owner).ok_or(ActivationFailure::NoAbilitySystem)?;
    let spec = a
        .abilities
        .spec(handle)
        .ok_or(ActivationFailure::NotGranted)?;
    let def = spec.def.clone();
    let running = spec.instances.iter().find(|i| i.active).map(|i| i.id);
    if def.instancing == InstancingPolicy::InstancedPerActor {
        if let Some(id) = running {
            if !def.retrigger {
                return Err(ActivationFailure::AlreadyActive);
            }
            check(world, owner, &def)?;
            end_instance(world, owner, handle, id, false);
        }
    }
    check(world, owner, &def)?;
    let refused = {
        let a = asc(world, owner).ok_or(ActivationFailure::NoAbilitySystem)?;
        let spec = a
            .abilities
            .spec(handle)
            .ok_or(ActivationFailure::NotGranted)?;
        match def.instancing {
            InstancingPolicy::InstancedPerActor => spec
                .instances
                .first()
                .and_then(|i| i.ability.as_ref())
                .is_some_and(|ab| !ab.can_activate(world, owner)),
            InstancingPolicy::InstancedPerExecution => false,
        }
    };
    if refused {
        return Err(ActivationFailure::Refused);
    }
    // The instance to run.
    let a = asc_mut(world, owner).ok_or(ActivationFailure::NoAbilitySystem)?;
    let id = match def.instancing {
        InstancingPolicy::InstancedPerActor => {
            let spec = a
                .abilities
                .spec_mut(handle)
                .ok_or(ActivationFailure::NotGranted)?;
            let inst = spec
                .instances
                .first_mut()
                .ok_or(ActivationFailure::NotGranted)?;
            inst.active = true;
            inst.end_request = None;
            inst.id
        }
        InstancingPolicy::InstancedPerExecution => {
            a.abilities.next_instance += 1;
            let id = a.abilities.next_instance;
            let spec = a
                .abilities
                .spec_mut(handle)
                .ok_or(ActivationFailure::NotGranted)?;
            spec.instances.push(Instance {
                id,
                ability: Some((def.factory)()),
                active: true,
                end_request: None,
                tasks: Vec::new(),
            });
            id
        }
    };
    let actor = world.actor_name(owner);
    world.log(format!("AbilityActivated {actor} {}", def.name));
    if !def.cancel_abilities_with_tag.is_empty() {
        cancel_abilities_with_tags(
            world,
            owner,
            &def.cancel_abilities_with_tag,
            Some((handle, id)),
        );
    }
    after_tags_change(world, owner);
    run_instance(world, owner, handle, id, |ability, cx| {
        ability.activate(cx, trigger.as_ref())
    });
    Ok(())
}

/// `TryActivateAbilitiesByTag`: tries every granted ability whose tags have
/// all of `tags`; returns how many activated.
pub fn try_activate_by_tag(
    world: &mut World,
    owner: ActorId,
    tags: &GameplayTagContainer,
) -> usize {
    let handles: Vec<AbilitySpecHandle> = asc(world, owner).map_or_else(Vec::new, |a| {
        a.abilities
            .specs
            .iter()
            .filter(|s| !tags.is_empty() && s.def.ability_tags.has_all(tags))
            .map(|s| s.handle)
            .collect()
    });
    handles
        .into_iter()
        .filter(|h| try_activate(world, owner, *h).is_ok())
        .count()
}

/// `CancelAbilityHandle`: cancels every running activation of the ability.
pub fn cancel_ability(world: &mut World, owner: ActorId, handle: AbilitySpecHandle) {
    let ids: Vec<u64> = asc(world, owner)
        .and_then(|a| a.abilities.spec(handle))
        .map(|s| {
            s.instances
                .iter()
                .filter(|i| i.active)
                .map(|i| i.id)
                .collect()
        })
        .unwrap_or_default();
    for id in ids {
        end_instance(world, owner, handle, id, true);
    }
}

/// `CancelAbilities(WithTags)`: cancels the running abilities whose tags
/// match any of `tags`, except `except`.
pub fn cancel_abilities_with_tags(
    world: &mut World,
    owner: ActorId,
    tags: &GameplayTagContainer,
    except: Option<(AbilitySpecHandle, u64)>,
) {
    let targets: Vec<(AbilitySpecHandle, u64)> = asc(world, owner).map_or_else(Vec::new, |a| {
        a.abilities
            .specs
            .iter()
            .filter(|s| s.def.ability_tags.has_any(tags))
            .flat_map(|s| {
                s.instances
                    .iter()
                    .filter(|i| i.active)
                    .map(move |i| (s.handle, i.id))
            })
            .filter(|t| Some(*t) != except)
            .collect()
    });
    for (h, id) in targets {
        end_instance(world, owner, h, id, true);
    }
}

/// Ends a running instance from outside its code (cancel, retrigger).
fn end_instance(
    world: &mut World,
    owner: ActorId,
    handle: AbilitySpecHandle,
    id: u64,
    cancelled: bool,
) {
    let Some(inst) = asc_mut(world, owner).and_then(|a| a.abilities.instance_mut(handle, id))
    else {
        return;
    };
    if !inst.active {
        return;
    }
    if inst.ability.is_none() {
        // Its code is running now: it ends when that returns.
        inst.end_request = Some(cancelled);
        return;
    }
    run_instance(world, owner, handle, id, |_, cx| cx.end = Some(cancelled));
}

/// Runs `f` on an instance's ability with a context, then ends the instance
/// if it asked to end or was asked to from outside.
fn run_instance(
    world: &mut World,
    owner: ActorId,
    handle: AbilitySpecHandle,
    id: u64,
    f: impl FnOnce(&mut dyn GameplayAbility, &mut AbilityContext),
) {
    let Some(a) = asc_mut(world, owner) else {
        return;
    };
    let Some(def) = a.abilities.spec(handle).map(|s| s.def.clone()) else {
        return;
    };
    let Some(inst) = a.abilities.instance_mut(handle, id) else {
        return;
    };
    let Some(mut ability) = inst.ability.take() else {
        return;
    };
    let mut cx = AbilityContext {
        world,
        owner,
        spec: handle,
        instance: id,
        def,
        end: None,
    };
    f(ability.as_mut(), &mut cx);
    let external = asc_mut(cx.world, owner)
        .and_then(|a| a.abilities.instance_mut(handle, id))
        .and_then(|i| i.end_request.take());
    let end = cx.end.or(external);
    if let Some(cancelled) = end {
        cx.end = None;
        ability.on_end(&mut cx, cancelled);
        finish(cx.world, owner, handle, id, cancelled, &cx.def);
    }
    if let Some(inst) = asc_mut(world, owner).and_then(|a| a.abilities.instance_mut(handle, id)) {
        inst.ability = Some(ability);
    }
    // An ended per-execution instance goes.
    if let Some(spec) = asc_mut(world, owner).and_then(|a| a.abilities.spec_mut(handle)) {
        if spec.def.instancing == InstancingPolicy::InstancedPerExecution {
            spec.instances.retain(|i| i.active);
        }
    }
}

/// The bookkeeping of `EndAbility`: tasks end, tags and blocks go.
fn finish(
    world: &mut World,
    owner: ActorId,
    handle: AbilitySpecHandle,
    id: u64,
    cancelled: bool,
    def: &AbilityDef,
) {
    let Some(inst) = asc_mut(world, owner).and_then(|a| a.abilities.instance_mut(handle, id))
    else {
        return;
    };
    inst.active = false;
    let tasks = std::mem::take(&mut inst.tasks);
    for t in tasks {
        if let TaskKind::Delay(timer) = t.kind {
            world.clear_timer(timer);
        }
    }
    let actor = world.actor_name(owner);
    let how = if cancelled { "cancelled" } else { "ended" };
    world.log(format!("AbilityEnded {actor} {} {how}", def.name));
    after_tags_change(world, owner);
}

/// `SendGameplayEventToActor` / `HandleGameplayEvent`: logs `GameplayEvent
/// <Actor> <Tag>`, gives the event to the tasks waiting for it and activates
/// the abilities it triggers. Returns how many abilities it activated.
pub fn send_gameplay_event(world: &mut World, target: ActorId, event: GameplayEventData) -> usize {
    if asc(world, target).is_none() {
        return 0;
    }
    let actor = world.actor_name(target);
    world.log(format!("GameplayEvent {actor} {}", event.tag));
    // The waiting tasks, found before any ability activates.
    let ev = &event.tag;
    let waiting: Vec<(AbilitySpecHandle, u64, u32, bool)> =
        asc(world, target).map_or_else(Vec::new, |a| {
            a.abilities
                .specs
                .iter()
                .flat_map(|s| {
                    s.instances.iter().filter(|i| i.active).flat_map(move |i| {
                        i.tasks.iter().filter_map(move |t| match &t.kind {
                            TaskKind::Event {
                                tag,
                                only_once,
                                exact,
                            } => {
                                let hit = if *exact {
                                    ev == tag
                                } else {
                                    ev.matches_tag(tag)
                                };
                                hit.then_some((s.handle, i.id, t.id, *only_once))
                            }
                            TaskKind::Delay(_) => None,
                        })
                    })
                })
                .collect()
        });
    let triggered: Vec<AbilitySpecHandle> = asc(world, target).map_or_else(Vec::new, |a| {
        a.abilities
            .specs
            .iter()
            .filter(|s| s.def.triggers.iter().any(|t| event.tag.matches_tag(t)))
            .map(|s| s.handle)
            .collect()
    });
    for (handle, id, task, only_once) in waiting {
        if only_once {
            if let Some(inst) =
                asc_mut(world, target).and_then(|a| a.abilities.instance_mut(handle, id))
            {
                inst.tasks.retain(|t| t.id != task);
            }
        }
        let e = event.clone();
        run_instance(world, target, handle, id, |ab, cx| {
            ab.on_gameplay_event(cx, task, &e)
        });
    }
    triggered
        .into_iter()
        .filter(|h| activate_spec(world, target, *h, Some(event.clone())).is_ok())
        .count()
}

/// What an ability's code acts through: the world, its owner, and calls that
/// change the ability's own state.
pub struct AbilityContext<'w> {
    pub world: &'w mut World,
    /// The owner and avatar actor.
    pub owner: ActorId,
    pub spec: AbilitySpecHandle,
    instance: u64,
    def: Rc<AbilityDef>,
    end: Option<bool>,
}

impl AbilityContext<'_> {
    /// The ability's definition.
    pub fn def(&self) -> &AbilityDef {
        &self.def
    }

    /// `CommitAbility`: checks the cost and cooldown again and applies them.
    /// False (nothing applied) if either fails.
    pub fn commit(&mut self) -> bool {
        let Some(a) = asc(self.world, self.owner) else {
            return false;
        };
        if self
            .def
            .cooldown
            .as_ref()
            .is_some_and(|c| on_cooldown(a, c))
            || self.def.cost.as_ref().is_some_and(|c| !can_afford(a, c))
        {
            return false;
        }
        for effect in [self.def.cooldown.clone(), self.def.cost.clone()]
            .into_iter()
            .flatten()
        {
            apply_effect(self.world, self.owner, &effect, Some(self.owner));
        }
        true
    }

    /// `EndAbility`, once the current call returns.
    pub fn end_ability(&mut self) {
        self.end.get_or_insert(false);
    }

    /// `CancelAbility`, once the current call returns.
    pub fn cancel_ability(&mut self) {
        self.end = Some(true);
    }

    /// Whether the ability is ending after this call.
    pub fn is_ending(&self) -> bool {
        self.end.is_some()
    }

    fn add_task(&mut self, task: Task) {
        if let Some(inst) = asc_mut(self.world, self.owner)
            .and_then(|a| a.abilities.instance_mut(self.spec, self.instance))
        {
            inst.tasks.push(task);
        }
    }

    /// `UAbilityTask_WaitDelay`: `on_delay(id)` after `seconds`.
    pub fn wait_delay(&mut self, seconds: f64, id: u32) {
        let (owner, spec, instance) = (self.owner, self.spec, self.instance);
        let timer =
            self.world
                .set_timer_from_frame_end(Some(owner), seconds.max(0.0), false, move |w| {
                    if let Some(inst) =
                        asc_mut(w, owner).and_then(|a| a.abilities.instance_mut(spec, instance))
                    {
                        inst.tasks.retain(|t| t.id != id);
                    }
                    run_instance(w, owner, spec, instance, |ab, cx| ab.on_delay(cx, id));
                });
        self.add_task(Task {
            id,
            kind: TaskKind::Delay(timer),
        });
    }

    /// `UAbilityTask_WaitGameplayEvent` on the owner: `on_gameplay_event(id)`
    /// for each event of `tag` (only that tag when `exact`, else children
    /// too), until the first if `only_once`.
    pub fn wait_gameplay_event(&mut self, tag: GameplayTag, id: u32, only_once: bool, exact: bool) {
        self.add_task(Task {
            id,
            kind: TaskKind::Event {
                tag,
                only_once,
                exact,
            },
        });
    }

    /// `ApplyGameplayEffectToOwner`.
    pub fn apply_effect_to_owner(&mut self, effect: &Rc<GameplayEffectDef>) -> ApplyResult {
        apply_effect(self.world, self.owner, effect, Some(self.owner))
    }

    /// `ApplyGameplayEffectToTarget`.
    pub fn apply_effect_to_target(
        &mut self,
        effect: &Rc<GameplayEffectDef>,
        target: ActorId,
    ) -> ApplyResult {
        apply_effect(self.world, target, effect, Some(self.owner))
    }

    /// `SendGameplayEventToActor`, with the owner as instigator.
    pub fn send_gameplay_event(&mut self, target: ActorId, tag: GameplayTag, magnitude: f64) {
        send_gameplay_event(
            self.world,
            target,
            GameplayEventData {
                tag,
                instigator: Some(self.owner),
                target: Some(target),
                magnitude,
            },
        );
    }

    /// `ExecuteGameplayCue` on the owner (logged as `GameplayCue <Actor> <Tag> Executed`).
    pub fn execute_cue(&mut self, tag: &GameplayTag) {
        let name = self.world.actor_name(self.owner);
        self.world.log(format!("GameplayCue {name} {tag} Executed"));
    }
}

// ---- abilities written in the scene script --------------------------------

/// Who a script ability step acts on.
#[derive(Clone, Debug, PartialEq)]
pub enum StepTarget {
    Owner,
    /// The instigator of the event that triggered the ability (else the owner).
    Instigator,
    Actor(String),
}

/// One step of a script ability.
#[derive(Clone, Debug)]
pub enum AbilityStep {
    /// `CommitAbility`; ends the ability if it fails.
    Commit,
    /// `WaitDelay`.
    Wait(f64),
    /// `WaitGameplayEvent` (exact tag, once).
    WaitEvent(GameplayTag),
    Apply {
        effect: Rc<GameplayEffectDef>,
        target: StepTarget,
    },
    /// Removes the owner's active effects of this name.
    Remove(String),
    Event {
        tag: GameplayTag,
        target: StepTarget,
    },
    Cue(GameplayTag),
    /// Logs `AbilityLog <Actor> <Ability> <text>`.
    Log(String),
    End,
    Cancel,
}

/// An ability that runs its steps in order, waiting at latent ones, and ends
/// after the last.
pub struct ScriptAbility {
    steps: Rc<Vec<AbilityStep>>,
    pc: usize,
    trigger: Option<GameplayEventData>,
}

impl ScriptAbility {
    pub fn new(steps: Rc<Vec<AbilityStep>>) -> Self {
        Self {
            steps,
            pc: 0,
            trigger: None,
        }
    }

    fn target(&self, cx: &AbilityContext, target: &StepTarget) -> Option<ActorId> {
        match target {
            StepTarget::Owner => Some(cx.owner),
            StepTarget::Instigator => Some(
                self.trigger
                    .as_ref()
                    .and_then(|t| t.instigator)
                    .unwrap_or(cx.owner),
            ),
            StepTarget::Actor(name) => cx.world.find_actor(name),
        }
    }

    fn run(&mut self, cx: &mut AbilityContext) {
        while let Some(step) = self.steps.get(self.pc).cloned() {
            self.pc += 1;
            match step {
                AbilityStep::Commit => {
                    if !cx.commit() {
                        cx.end_ability();
                        return;
                    }
                }
                AbilityStep::Wait(s) => {
                    cx.wait_delay(s, self.pc as u32);
                    return;
                }
                AbilityStep::WaitEvent(tag) => {
                    cx.wait_gameplay_event(tag, self.pc as u32, true, true);
                    return;
                }
                AbilityStep::Apply { effect, target } => {
                    if let Some(t) = self.target(cx, &target) {
                        apply_effect(cx.world, t, &effect, Some(cx.owner));
                    }
                }
                AbilityStep::Remove(name) => {
                    crate::gas::remove_effects_named(cx.world, cx.owner, &name);
                }
                AbilityStep::Event { tag, target } => {
                    if let Some(t) = self.target(cx, &target) {
                        cx.send_gameplay_event(t, tag, 0.0);
                    }
                }
                AbilityStep::Cue(tag) => cx.execute_cue(&tag),
                AbilityStep::Log(text) => {
                    let actor = cx.world.actor_name(cx.owner);
                    let name = cx.def.name.clone();
                    cx.world.log(format!("AbilityLog {actor} {name} {text}"));
                }
                AbilityStep::End => {
                    cx.end_ability();
                    return;
                }
                AbilityStep::Cancel => {
                    cx.cancel_ability();
                    return;
                }
            }
            if cx.is_ending() {
                return;
            }
        }
        cx.end_ability();
    }
}

impl GameplayAbility for ScriptAbility {
    fn activate(&mut self, cx: &mut AbilityContext, trigger: Option<&GameplayEventData>) {
        self.pc = 0;
        self.trigger = trigger.cloned();
        self.run(cx);
    }
    fn on_delay(&mut self, cx: &mut AbilityContext, _id: u32) {
        self.run(cx);
    }
    fn on_gameplay_event(&mut self, cx: &mut AbilityContext, _id: u32, _event: &GameplayEventData) {
        self.run(cx);
    }
}

/// Whether a cooldown effect is usable as one: it lasts and grants tags.
pub fn is_cooldown_effect(def: &GameplayEffectDef) -> bool {
    def.duration != DurationPolicy::Instant && !def.granted_tags.is_empty()
}
