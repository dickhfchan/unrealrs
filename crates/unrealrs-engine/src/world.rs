use std::any::Any;
use std::collections::{BTreeSet, HashMap};

use unrealrs_core::{json_str, num, Json, Quat, Rotator, Transform, Value, Vector};

use crate::collision::{
    mesh_hit_better, overlapping_pairs, Aabb, Channel, CollisionResponse, Manifold, MeshContact,
    Querier, Responses, Shape, Solid,
};
use crate::gameplay::{
    self, CharacterMovementComponent, ObjectType, ProjectileMovementComponent, ShapeComponent,
};
use crate::tags::{GameplayTagContainer, GameplayTagRegistry};

/// A generational handle to an actor (the role `TWeakObjectPtr<AActor>` plays
/// in Unreal): it becomes invalid when the actor is destroyed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ActorId {
    index: u32,
    gen: u32,
}

/// The subset of `ETickingGroup` this runtime schedules, in execution order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TickGroup {
    PrePhysics,
    DuringPhysics,
    PostPhysics,
    PostUpdateWork,
}

impl TickGroup {
    pub const ALL: [TickGroup; 4] = [
        TickGroup::PrePhysics,
        TickGroup::DuringPhysics,
        TickGroup::PostPhysics,
        TickGroup::PostUpdateWork,
    ];

    /// The group's name without `TG_`.
    pub fn name(self) -> &'static str {
        match self {
            TickGroup::PrePhysics => "PrePhysics",
            TickGroup::DuringPhysics => "DuringPhysics",
            TickGroup::PostPhysics => "PostPhysics",
            TickGroup::PostUpdateWork => "PostUpdateWork",
        }
    }

    /// Parses a name as `name` writes it (case-insensitive, `TG_` optional).
    pub fn parse(text: &str) -> Option<TickGroup> {
        let t = text.strip_prefix("TG_").unwrap_or(text);
        TickGroup::ALL
            .into_iter()
            .find(|g| g.name().eq_ignore_ascii_case(t))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndPlayReason {
    Destroyed,
    Quit,
}

/// A behaviour as `T`, looking inside a script class's behaviour for the Rust
/// one it runs around (`Behavior::inner`).
fn downcast_behavior<T: Behavior>(b: &dyn Behavior) -> Option<&T> {
    let any: &dyn Any = b;
    match any.downcast_ref::<T>() {
        Some(t) => Some(t),
        None => downcast_behavior(b.inner()?),
    }
}

fn downcast_behavior_mut<T: Behavior>(b: &mut dyn Behavior) -> Option<&mut T> {
    let any: &mut dyn Any = b;
    if any.is::<T>() {
        let any: &mut dyn Any = b;
        return any.downcast_mut::<T>();
    }
    downcast_behavior_mut(b.inner_mut()?)
}

/// Per-class gameplay logic: the overridable `AActor` events.
/// Every hook has an empty default, like an actor that overrides nothing.
pub trait Behavior: Any {
    /// Runs once at spawn, before BeginPlay (`OnConstruction`). Add default components here.
    fn construct(&mut self, _me: ActorId, _world: &mut World) {}
    /// The Rust behaviour a script class's behaviour runs around, if this is one.
    fn inner(&self) -> Option<&dyn Behavior> {
        None
    }
    fn inner_mut(&mut self) -> Option<&mut dyn Behavior> {
        None
    }
    fn begin_play(&mut self, _me: ActorId, _world: &mut World) {}
    fn tick(&mut self, _me: ActorId, _world: &mut World, _dt: f64) {}
    fn end_play(&mut self, _me: ActorId, _world: &mut World, _reason: EndPlayReason) {}
    fn begin_overlap(&mut self, _me: ActorId, _other: ActorId, _world: &mut World) {}
    fn end_overlap(&mut self, _me: ActorId, _other: ActorId, _world: &mut World) {}
    /// A blocking collision with `hit.actor`. For the actor that was struck,
    /// `hit.actor` is the one that moved into it.
    fn hit(&mut self, _me: ActorId, _hit: &Hit, _world: &mut World) {}
    /// Damage was taken (`AActor::TakeDamage`, the `OnTakeAnyDamage` event):
    /// called by [`crate::damage::take_damage`] once its events are logged,
    /// with the damage taken and the kind of damage (generic, point, radial).
    /// Not called while this actor's own behaviour is running (it is checked
    /// out then), so an actor that damages itself does not hear of it.
    fn take_damage(
        &mut self,
        _me: ActorId,
        _damage: f64,
        _event: &crate::DamageEvent,
        _instigator: Option<ActorId>,
        _causer: Option<ActorId>,
        _world: &mut World,
    ) {
    }
    /// An AI pawn's perception sensed or lost a target
    /// (`UAIPerceptionComponent::OnTargetPerceptionUpdated`), as the
    /// `TargetPerceptionUpdated` event is logged.
    fn target_perception_updated(
        &mut self,
        _me: ActorId,
        _stimulus: &crate::perception::Stimulus,
        _world: &mut World,
    ) {
    }
    /// Reflected properties, for inspection and serialization.
    fn properties(&self) -> Vec<(&'static str, Value)> {
        Vec::new()
    }
    /// Sets a reflected property by name; returns false if there is no such property.
    fn set_property(&mut self, _name: &str, _value: &Value) -> bool {
        false
    }
    /// The reflected properties that replicate, with their conditions and
    /// RepNotify (`GetLifetimeReplicatedProps`; see `crate::net`).
    fn replicated_properties(&self) -> Vec<crate::net::RepProperty> {
        Vec::new()
    }
    /// A RepNotify (`OnRep_<Property>`): runs on a client after replication
    /// changed `property` (from `old`), and only for properties declared with
    /// a notify.
    fn on_rep(&mut self, _me: ActorId, _property: &str, _old: &Value, _world: &mut World) {}
    /// The RPCs (`UFUNCTION(Server|Client|NetMulticast)`) the class declares.
    fn rpcs(&self) -> Vec<crate::net::RpcDecl> {
        Vec::new()
    }
    /// Runs one of `rpcs` where it executes (the `_Implementation`).
    fn rpc(&mut self, _me: ActorId, _function: &str, _args: &[Value], _world: &mut World) {}
}

/// An `UActorComponent`.
///
/// While a component ticks it is checked out of its owner, so a
/// `World::component` lookup for that same component returns `None` during the call.
pub trait Component: Any {
    fn type_name(&self) -> &'static str;
    fn tick_group(&self) -> TickGroup {
        TickGroup::PrePhysics
    }
    /// Runs once when the owner begins play, for components it already has then.
    fn begin_play(&mut self, _owner: ActorId, _world: &mut World) {}
    fn tick(&mut self, _owner: ActorId, _world: &mut World, _dt: f64) {}
    /// Runs right after the simulated bodies have stepped, whatever the tick
    /// group, for components that follow them (a character on a simulated body).
    fn after_physics(&mut self, _owner: ActorId, _world: &mut World, _dt: f64) {}
    fn properties(&self) -> Vec<(&'static str, Value)> {
        Vec::new()
    }
    /// Sets a reflected property by name; returns false if it is unknown or the value is invalid.
    fn set_property(&mut self, _name: &str, _value: &Value) -> bool {
        false
    }
}

/// Implements `properties` and `set_property` from a list of fields. Use it
/// inside an `impl Behavior` or `impl Component` block; each field's type must
/// implement [`PropertyType`](unrealrs_core::PropertyType).
///
/// ```
/// use unrealrs_engine::{properties, Behavior};
/// struct Turret { range: f64, label: String }
/// impl Behavior for Turret {
///     properties! { "Range" => range, "Label" => label }
/// }
/// ```
#[macro_export]
macro_rules! properties {
    ($($name:literal => $field:ident $(. $sub:ident)*),* $(,)?) => {
        fn properties(&self) -> Vec<(&'static str, $crate::Value)> {
            vec![$(($name, $crate::PropertyType::to_value(&self.$field $(.$sub)*))),*]
        }
        fn set_property(&mut self, name: &str, value: &$crate::Value) -> bool {
            $(if name.eq_ignore_ascii_case($name) {
                return match $crate::PropertyType::from_value(value) {
                    Some(v) => {
                        self.$field $(.$sub)* = v;
                        true
                    }
                    None => false,
                };
            })*
            let _ = (name, value);
            false
        }
    };
}

/// The result of a line trace or sweep (`FHitResult`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// The actor that was hit.
    pub actor: ActorId,
    /// Fraction of the cast travelled before the hit, 0..=1. For a hit returned
    /// by `World::move_actor`, the fraction the actor actually moved.
    pub time: f64,
    /// Fraction of the cast travelled when the shapes touched: `time`, except in a
    /// hit returned by `World::move_actor`, which stops short of the contact.
    pub impact_time: f64,
    /// Where the trace point or swept sphere's centre was at the hit.
    pub location: Vector,
    /// Surface normal at the contact, pointing away from the hit shape.
    pub normal: Vector,
    /// Distance travelled before the hit, in cm.
    pub distance: f64,
    /// The cast began already inside the shape.
    pub start_penetrating: bool,
    /// For a hit on a triangle mesh, the triangle hit (Unreal's `FaceIndex`
    /// and, as `ImpactNormal`, its face normal turned toward the caster).
    pub face: Option<MeshFace>,
}

impl Hit {
    /// The normal a character judges whether it can walk on what it hit by:
    /// `normal`, except on the back of a mesh triangle, where it is the
    /// triangle's own face normal, pointing away. UE 5.8.4 judges a walkable
    /// surface by the hit's `ImpactNormal`, the face normal as wound: a
    /// character walking into a 20 degree ramp whose triangles face down is
    /// blocked by it as by a wall (`conformance/unreal/probes/mesh_back_walk.ues` `R*`).
    pub fn walk_normal(&self) -> Vector {
        match self.face {
            Some(face) if face.normal.dot(self.normal) < 0.0 => face.normal,
            _ => self.normal,
        }
    }
}

/// The triangle of a mesh a cast hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MeshFace {
    /// Its index among the mesh's triangles (`TriMesh::triangles`).
    pub index: usize,
    /// Its unit face normal as wound (`TriMesh`), whichever side the cast
    /// came from: Unreal's `ImpactNormal` for a triangle mesh hit.
    pub normal: Vector,
}

pub struct Actor {
    pub name: String,
    pub class: String,
    /// Relative to `parent` when attached, otherwise the world transform.
    pub relative: Transform,
    pub parent: Option<ActorId>,
    pub tags: Vec<String>,
    pub can_tick: bool,
    pub tick_group: TickGroup,
    /// Seconds until automatic destruction; 0 means live forever (`InitialLifeSpan`).
    pub life_span: f64,
    /// Spawned by the game framework at startup; left out of `World::save_json`.
    pub transient: bool,
    /// The object type of its shapes that set none, from the movement or
    /// body component it was given (see `World::default_object_type`).
    pub(crate) default_object: Channel,
    /// Whether damage reaches it (`bCanBeDamaged`; see `crate::damage`).
    pub can_be_damaged: bool,
    /// Not drawn (`SetActorHiddenInGame`); it still collides and ticks.
    pub hidden: bool,
    /// Its gameplay tags (what `IGameplayTagAssetInterface::GetOwnedGameplayTags`
    /// returns); unlike `tags`, only registered tags (see `crate::tags`).
    pub gameplay_tags: GameplayTagContainer,
    /// Actors whose tick this one's waits for (`AddTickPrerequisiteActor`).
    tick_prerequisites: Vec<ActorId>,
    /// The tick group running when it was spawned, if it was spawned while the
    /// frame ticked, and the last group it has ticked in since.
    spawned_during: Option<(TickGroup, Option<TickGroup>)>,
    /// Set if it was one of the first `FRONT_SPAWNS` actors spawned while the
    /// frame ticked: it then ticks ahead of the others in its group, the
    /// latest frame's first and one frame's in spawn order (see
    /// `World::tick_schedule`).
    ticks_first: Option<(std::cmp::Reverse<u64>, u64)>,
    components: Vec<Option<Box<dyn Component>>>,
    behavior: Option<Box<dyn Behavior>>,
    begun: bool,
    pending_kill: bool,
    /// The world transform at the start of the current frame.
    frame_start: Transform,
}

impl Actor {
    pub fn has_begun_play(&self) -> bool {
        self.begun
    }
}

struct Slot {
    gen: u32,
    actor: Option<Actor>,
}

struct ClassInfo {
    name: String,
    parent: Option<String>,
    factory: Factory,
}

/// How a class makes its actors' behaviour: Rust code, or a Blueprint script
/// class (`crate::blueprint`) around its nearest Rust ancestor's.
#[derive(Clone)]
enum Factory {
    Native(fn() -> Box<dyn Behavior>),
    Script(std::sync::Arc<crate::blueprint::ScriptClass>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimerHandle(u64);

type TimerFn = Box<dyn FnMut(&mut World)>;

struct Timer {
    handle: TimerHandle,
    owner: Option<ActorId>,
    remaining: f64,
    rate: f64,
    looping: bool,
    callback: Option<TimerFn>,
    /// Set outside the timer phase by `set_timer_from_frame_end`: the frame's
    /// timer phase passes it by once.
    skip_once: bool,
}

/// How a cast judges shallow contacts (see `World::cast_with`).
#[derive(Clone, Copy, Debug)]
struct CastMode {
    /// A contact the mover only slides along blocks.
    grazes_block: bool,
    /// Any move that closes on a shape it meets is blocked by it.
    closing: bool,
}

/// A function bound to a script actor's event dispatcher (`BindEvent`).
#[derive(Clone, Debug)]
pub(crate) struct DispatchBinding {
    pub source: ActorId,
    /// The dispatcher's name, lower case.
    pub dispatcher: String,
    pub target: ActorId,
    pub function: String,
}

#[derive(Clone, Debug)]
pub struct WorldSettings {
    /// cm/s², Unreal's default is -980.
    pub gravity_z: f64,
    /// Moving actors below this Z are destroyed (`KillZ`); see `World::check_still_in_world`.
    pub kill_z: f64,
    pub game_mode_class: Option<String>,
    pub default_pawn_class: String,
    /// `AGameMode::bDelayedStart`: the match waits for `StartMatch` (see `crate::framework`).
    pub delayed_start: bool,
    /// The seed of the world's random stream (`set seed=<n>`; see [`World::random`]).
    pub seed: u64,
}

impl Default for WorldSettings {
    fn default() -> Self {
        Self {
            gravity_z: -980.0,
            kill_z: -1_048_575.0,
            game_mode_class: None,
            default_pawn_class: "Pawn".to_string(),
            delayed_start: false,
            seed: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Event {
    pub frame: u64,
    pub time: f64,
    pub message: String,
}

/// How many of the actors spawned while the frame ticks go to the front of
/// their tick group from the frame after; the rest tick last, in spawn order.
/// UE 5.8.4, every group (`tick_spawn*.ues`): the first two spawned in a run
/// lead, whichever group spawned them and whichever they tick in, the later
/// frame's first and one frame's in spawn order (`tick_spawn_frames.ues`:
/// `N2` spawned the frame after `N1` ticks before it, `N3` on last). Why two
/// is not known: it looks like a list's free places being filled.
const FRONT_SPAWNS: u64 = 2;

/// `UWorld`: owns every actor and drives the frame.
pub struct World {
    slots: Vec<Slot>,
    free: Vec<u32>,
    classes: HashMap<String, ClassInfo>,
    component_types: HashMap<String, fn() -> Box<dyn Component>>,
    name_counters: HashMap<String, u32>,
    timers: Vec<Timer>,
    next_timer: u64,
    overlaps: BTreeSet<(ActorId, ActorId)>,
    time: f64,
    frame: u64,
    begun: bool,
    pub settings: WorldSettings,
    pub events: Vec<Event>,
    /// The navmesh's bounds and settings, and the mesh once built (`navmesh`).
    pub(crate) navigation: Option<crate::nav::Navigation>,
    /// Input actions and mapping contexts (see `crate::input`).
    pub input_assets: crate::input::InputAssets,
    /// Text game code shows the player (the stand-in for an `AHUD`'s text):
    /// listed in the frame JSON as `"hud"` when not empty.
    pub hud: String,
    /// `RestartLevel` was called: the session builds the level again from the
    /// start (see `Session::restart_if_asked`).
    pub restart_requested: bool,
    /// `OpenLevel` was called with this level: the session builds it, once
    /// this frame is done.
    pub open_level_requested: Option<String>,
    /// While above zero, a spawn does not begin play: its spawner adds its
    /// components and calls `finish_spawning`.
    pub(crate) defer_begin_play: u32,
    /// The step of the frame being ticked, or the last one (`GetWorldDeltaSeconds`).
    pub delta_seconds: f64,
    /// Blueprint structs, enums and data tables (see `crate::bp_types`).
    pub bp_types: crate::bp_types::BpTypes,
    /// Skeletons and bone clips (see `crate::skeleton`).
    pub skeletal: crate::skeleton::SkeletalLibrary,
    /// Particle effects (see `crate::particles`).
    pub particles: crate::particles::Particles,
    /// The level the session built this world as (`GetCurrentLevelName`),
    /// if the scene has `level` blocks.
    pub current_level: Option<String>,
    /// Save game slots (`SaveGameToSlot`), each its values by name, written
    /// as typed text (see `crate::blueprint`). They outlive the world: the
    /// session carries them into the next level.
    pub save_slots: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
    /// Where slots are written as `<slot>.sav` files, so they outlive the
    /// program too; `None` keeps them in memory.
    pub save_dir: Option<std::path::PathBuf>,
    /// Sounds played and on-screen widgets (see `crate::presentation`).
    pub presentation: crate::presentation::Presentation,
    /// Models read so far, by file name (see `crate::model`).
    pub models: crate::model::ModelCache,
    /// Navigation area classes and query filters (`navarea`, `navfilter`).
    pub(crate) nav_defs: crate::nav_areas::NavDefinitions,
    /// The valid gameplay tags (`UGameplayTagsManager`).
    pub gameplay_tag_registry: GameplayTagRegistry,
    /// Blackboard assets and behaviour trees defined so far (`blackboard`,
    /// `tree`), and the Rust tasks and services trees may use. Kept by the
    /// world, not the script session, so game code can run a scene's trees on
    /// pawns it spawns and a world factory can register Rust tasks for every
    /// way a scene is run (`run`, `mcp`, `play`).
    pub ai: crate::bt::AILibrary,
    /// The gameplay effects and abilities the script session has defined,
    /// by lower-case name, for Blueprint (`ApplyGameplayEffect`,
    /// `GrantAbility`).
    pub gas_effects: HashMap<String, std::rc::Rc<crate::gas::GameplayEffectDef>>,
    pub gas_abilities: HashMap<String, std::rc::Rc<crate::abilities::AbilityDef>>,
    /// The world's random numbers, for what Unreal leaves to chance (such as
    /// which player start `ChoosePlayerStart` picks): a deterministic stream
    /// seeded with `settings.seed`, so runs repeat. Reseed with [`World::set_seed`].
    pub random: crate::random::RandomStream,
    /// The tick group running now, while the frame ticks.
    ticking: Option<TickGroup>,
    /// Timers are being run (`tick_timers`).
    running_timers: bool,
    /// Actors spawned so far.
    spawn_count: u64,
    /// Actors spawned so far while the frame ticked.
    mid_frame_spawns: u64,
    /// Script timers set by function name (`SetTimerByFunctionName`): the
    /// actor, the function (lower case) and the timer.
    pub(crate) named_timers: Vec<(ActorId, String, TimerHandle)>,
    /// Script event dispatcher bindings (`BindEvent`), in the order bound.
    pub(crate) dispatch_bindings: Vec<DispatchBinding>,
    /// Replication state: roles, owners and settings (see `crate::net`).
    pub(crate) net: crate::net::WorldNet,
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl World {
    pub fn new() -> Self {
        let mut world = World {
            slots: Vec::new(),
            free: Vec::new(),
            classes: HashMap::new(),
            component_types: HashMap::new(),
            name_counters: HashMap::new(),
            timers: Vec::new(),
            next_timer: 1,
            overlaps: BTreeSet::new(),
            time: 0.0,
            frame: 0,
            begun: false,
            settings: WorldSettings::default(),
            events: Vec::new(),
            navigation: None,
            input_assets: crate::input::InputAssets::default(),
            hud: String::new(),
            restart_requested: false,
            open_level_requested: None,
            particles: crate::particles::Particles::default(),
            skeletal: crate::skeleton::SkeletalLibrary::default(),
            delta_seconds: 0.0,
            defer_begin_play: 0,
            bp_types: crate::bp_types::BpTypes::default(),
            current_level: None,
            save_slots: std::collections::BTreeMap::new(),
            save_dir: None,
            presentation: crate::presentation::Presentation::default(),
            models: crate::model::ModelCache::new(),
            nav_defs: crate::nav_areas::NavDefinitions::default(),
            gameplay_tag_registry: GameplayTagRegistry::default(),
            ai: crate::bt::AILibrary::default(),
            gas_effects: HashMap::new(),
            gas_abilities: HashMap::new(),
            random: crate::random::RandomStream::default(),
            ticking: None,
            running_timers: false,
            spawn_count: 0,
            mid_frame_spawns: 0,
            named_timers: Vec::new(),
            dispatch_bindings: Vec::new(),
            net: crate::net::WorldNet::default(),
        };
        gameplay::register_builtins(&mut world);
        world
    }

    pub fn time_seconds(&self) -> f64 {
        self.time
    }
    pub fn frame(&self) -> u64 {
        self.frame
    }
    pub fn has_begun_play(&self) -> bool {
        self.begun
    }
    /// Sets `settings.seed` and restarts the world's random stream from it.
    pub fn set_seed(&mut self, seed: u64) {
        self.settings.seed = seed;
        self.random = crate::random::RandomStream::new(seed);
    }
    pub fn log(&mut self, message: impl Into<String>) {
        self.events.push(Event {
            frame: self.frame,
            time: self.time,
            message: message.into(),
        });
    }

    // ---- classes (reflection-lite) ------------------------------------

    /// Registers a spawnable class. Names are case-insensitive, like `FName`.
    pub fn register_class(
        &mut self,
        name: &str,
        parent: Option<&str>,
        factory: fn() -> Box<dyn Behavior>,
    ) {
        self.classes.insert(
            name.to_ascii_lowercase(),
            ClassInfo {
                name: name.to_string(),
                parent: parent.map(str::to_string),
                factory: Factory::Native(factory),
            },
        );
    }

    /// Defines (or redefines) a Blueprint script class: actors spawned from
    /// then on run its events (see `crate::blueprint`). Its parent must be a
    /// known class; one already spawned keeps the definition it was spawned with.
    pub fn register_script_class(
        &mut self,
        class: crate::blueprint::ScriptClass,
    ) -> Result<(), String> {
        let parent = self
            .classes
            .get(&class.parent.to_ascii_lowercase())
            .ok_or_else(|| format!("unknown parent class '{}'", class.parent))?
            .name
            .clone();
        if self.class_is_a(&parent, &class.name) {
            return Err(format!("class '{}' cannot derive from itself", class.name));
        }
        if let Some(info) = self.classes.get(&class.name.to_ascii_lowercase()) {
            if matches!(info.factory, Factory::Native(_)) {
                return Err(format!("'{}' is a built-in class", class.name));
            }
        }
        self.classes.insert(
            class.name.to_ascii_lowercase(),
            ClassInfo {
                name: class.name.clone(),
                parent: Some(parent),
                factory: Factory::Script(std::sync::Arc::new(class)),
            },
        );
        Ok(())
    }

    /// Gives `other` (a client's world) this world's Blueprint script
    /// classes and types, so it can spawn the actors that replicate to it.
    pub(crate) fn share_scripts(&self, other: &mut World) {
        for (key, info) in &self.classes {
            if let Factory::Script(c) = &info.factory {
                other.classes.insert(
                    key.clone(),
                    ClassInfo {
                        name: info.name.clone(),
                        parent: info.parent.clone(),
                        factory: Factory::Script(c.clone()),
                    },
                );
            }
        }
        other.bp_types = self.bp_types.clone();
        other.gas_effects = self.gas_effects.clone();
        other.gas_abilities = self.gas_abilities.clone();
    }

    /// A Blueprint script class's definition, if `class` is one.
    pub(crate) fn script_class(
        &self,
        class: &str,
    ) -> Option<std::sync::Arc<crate::blueprint::ScriptClass>> {
        match &self.classes.get(&class.to_ascii_lowercase())?.factory {
            Factory::Script(c) => Some(c.clone()),
            Factory::Native(_) => None,
        }
    }

    /// The behaviour an actor of `class` starts with: a script class's
    /// around its nearest Rust ancestor's.
    fn make_behavior(&self, class: &str) -> Option<Box<dyn Behavior>> {
        let mut name = class.to_ascii_lowercase();
        let mut script = None;
        loop {
            let info = self.classes.get(&name)?;
            match &info.factory {
                Factory::Native(f) => {
                    let native = f();
                    return Some(match script {
                        Some(c) => Box::new(crate::blueprint::ScriptBehavior::new(c, native)),
                        None => native,
                    });
                }
                Factory::Script(c) => {
                    script.get_or_insert_with(|| c.clone());
                    name = info.parent.as_deref()?.to_ascii_lowercase();
                }
            }
        }
    }

    /// Registers a component type so `load_json` can create it by its `type_name`.
    pub fn register_component(&mut self, type_name: &str, factory: fn() -> Box<dyn Component>) {
        self.component_types.insert(type_name.to_string(), factory);
    }

    /// Registered classes as `(name, parent)`, sorted by name.
    pub fn classes(&self) -> Vec<(String, Option<String>)> {
        let mut v: Vec<_> = self
            .classes
            .values()
            .map(|c| (c.name.clone(), c.parent.clone()))
            .collect();
        v.sort();
        v
    }

    /// `UClass::IsChildOf`.
    pub fn class_is_a(&self, class: &str, ancestor: &str) -> bool {
        let mut cur = Some(class.to_ascii_lowercase());
        let target = ancestor.to_ascii_lowercase();
        while let Some(c) = cur {
            if c == target {
                return true;
            }
            cur = self
                .classes
                .get(&c)
                .and_then(|i| i.parent.as_ref())
                .map(|p| p.to_ascii_lowercase());
        }
        false
    }

    // ---- actor access --------------------------------------------------

    /// Whether the actor has had BeginPlay and so takes part in the frame.
    pub(crate) fn has_begun(&self, id: ActorId) -> bool {
        self.raw(id).is_some_and(|a| a.begun)
    }

    fn raw(&self, id: ActorId) -> Option<&Actor> {
        let slot = self.slots.get(id.index as usize)?;
        if slot.gen == id.gen {
            slot.actor.as_ref()
        } else {
            None
        }
    }
    fn raw_mut(&mut self, id: ActorId) -> Option<&mut Actor> {
        let slot = self.slots.get_mut(id.index as usize)?;
        if slot.gen == id.gen {
            slot.actor.as_mut()
        } else {
            None
        }
    }

    /// The actor, unless it is destroyed or pending destruction (`IsValid`).
    pub fn actor(&self, id: ActorId) -> Option<&Actor> {
        self.raw(id).filter(|a| !a.pending_kill)
    }
    pub fn actor_mut(&mut self, id: ActorId) -> Option<&mut Actor> {
        self.raw_mut(id).filter(|a| !a.pending_kill)
    }
    pub fn is_valid(&self, id: ActorId) -> bool {
        self.actor(id).is_some()
    }

    /// Whether the actor is being destroyed: marked, its EndPlay running,
    /// not yet gone. `is_valid` is false for it, but it still has its place.
    pub fn is_being_destroyed(&self, id: ActorId) -> bool {
        self.raw(id).is_some_and(|a| a.pending_kill)
    }

    /// All live actors in spawn-slot order.
    pub fn actor_ids(&self) -> Vec<ActorId> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.actor.as_ref().is_some_and(|a| !a.pending_kill))
            .map(|(i, s)| ActorId {
                index: i as u32,
                gen: s.gen,
            })
            .collect()
    }

    pub fn find_actor(&self, name: &str) -> Option<ActorId> {
        self.actor_ids().into_iter().find(|&id| {
            self.raw(id)
                .is_some_and(|a| a.name.eq_ignore_ascii_case(name))
        })
    }

    /// `GetAllActorsOfClass`, including subclasses.
    pub fn actors_of_class(&self, class: &str) -> Vec<ActorId> {
        self.actor_ids()
            .into_iter()
            .filter(|&id| {
                self.raw(id)
                    .is_some_and(|a| self.class_is_a(&a.class, class))
            })
            .collect()
    }

    /// Whether the actor's class is `ancestor` or derives from it.
    pub fn class_of_is_a(&self, id: ActorId, ancestor: &str) -> bool {
        self.actor(id)
            .is_some_and(|a| self.class_is_a(&a.class, ancestor))
    }

    /// The player controllers, in spawn order (`GetPlayerController(i)`).
    pub fn player_controllers(&self) -> Vec<ActorId> {
        self.actor_ids()
            .into_iter()
            .filter(|&id| {
                self.behavior::<crate::framework::PlayerController>(id)
                    .is_some()
            })
            .collect()
    }

    /// The player controller possessing `pawn`, if any.
    pub fn player_controller_of(&self, pawn: ActorId) -> Option<ActorId> {
        self.player_controllers().into_iter().find(|&pc| {
            self.behavior::<crate::framework::PlayerController>(pc)
                .is_some_and(|c| c.pawn == Some(pawn))
        })
    }

    /// What the first player sees, if there is a player controller with a
    /// pawn or a view target.
    pub fn player_view(&self) -> Option<crate::camera::ViewInfo> {
        self.player_controllers().into_iter().find_map(|pc| {
            self.behavior::<crate::framework::PlayerController>(pc)?
                .view(self)
        })
    }

    pub fn actor_name(&self, id: ActorId) -> String {
        self.raw(id)
            .map(|a| a.name.clone())
            .unwrap_or_else(|| "None".to_string())
    }

    // ---- spawning and destruction --------------------------------------

    fn unique_name(&mut self, class: &str, requested: Option<&str>) -> String {
        if let Some(name) = requested {
            if self.find_actor(name).is_none() {
                return name.to_string();
            }
        }
        let base = requested.unwrap_or(class).to_string();
        loop {
            let n = self
                .name_counters
                .entry(base.to_ascii_lowercase())
                .or_insert(0);
            let candidate = format!("{base}_{n}");
            *n += 1;
            if self.find_actor(&candidate).is_none() {
                return candidate;
            }
        }
    }

    /// `UWorld::SpawnActor`. Runs construction, and BeginPlay if the world is already playing.
    pub fn spawn(
        &mut self,
        class: &str,
        transform: Transform,
        name: Option<&str>,
    ) -> Result<ActorId, String> {
        self.spawn_deferred(class, transform, name, |_, _| {})
    }

    /// `UWorld::SpawnActorDeferred` and `FinishSpawning` in one: `init` runs on
    /// the new actor before its construction and BeginPlay, so game code can
    /// set its properties (`World::set_property`, `behavior_mut`) first, as
    /// a scene's `spawn` line does for actors spawned before play begins.
    /// With [`World::spawn`], an actor spawned during play has begun play
    /// before the caller can touch it.
    pub fn spawn_deferred(
        &mut self,
        class: &str,
        transform: Transform,
        name: Option<&str>,
        init: impl FnOnce(&mut World, ActorId),
    ) -> Result<ActorId, String> {
        let info = self
            .classes
            .get(&class.to_ascii_lowercase())
            .ok_or_else(|| format!("unknown class '{class}'"))?;
        let class_name = info.name.clone();
        let behavior = self
            .make_behavior(&class_name)
            .ok_or_else(|| format!("class '{class}' has no built-in ancestor"))?;
        let name = self.unique_name(&class_name, name);
        self.spawn_count += 1;
        let actor = Actor {
            name,
            class: class_name,
            relative: transform,
            parent: None,
            tags: Vec::new(),
            can_tick: true,
            tick_group: TickGroup::PrePhysics,
            life_span: 0.0,
            transient: false,
            default_object: Channel::WorldStatic,
            can_be_damaged: true,
            hidden: false,
            gameplay_tags: GameplayTagContainer::new(),
            tick_prerequisites: Vec::new(),
            spawned_during: self.ticking.map(|g| (g, None)),
            ticks_first: self.front_spawn(),
            components: Vec::new(),
            behavior: Some(behavior),
            begun: false,
            pending_kill: false,
            frame_start: transform,
        };
        let id = match self.free.pop() {
            Some(index) => {
                let slot = &mut self.slots[index as usize];
                slot.actor = Some(actor);
                ActorId {
                    index,
                    gen: slot.gen,
                }
            }
            None => {
                self.slots.push(Slot {
                    gen: 0,
                    actor: Some(actor),
                });
                ActorId {
                    index: (self.slots.len() - 1) as u32,
                    gen: 0,
                }
            }
        };
        init(self, id);
        self.with_behavior(id, |b, w| b.construct(id, w));
        // An actor a client spawns for a replicated one takes its role and
        // initial state before BeginPlay.
        crate::net::on_spawned(self, id);
        if self.begun && self.defer_begin_play == 0 {
            self.begin_play_actor(id);
        }
        Ok(id)
    }

    /// Begins play for an actor spawned while BeginPlay was held back
    /// (`defer_begin_play`), once its components are in place
    /// (`FinishSpawning`).
    pub(crate) fn finish_spawning(&mut self, id: ActorId) {
        if self.begun {
            self.begin_play_actor(id);
        }
    }

    /// `AActor::Destroy`: EndPlay runs now; the slot is reclaimed at end of frame.
    pub fn destroy(&mut self, id: ActorId) -> bool {
        self.destroy_with_reason(id, EndPlayReason::Destroyed, "Destroyed")
    }

    fn destroy_with_reason(&mut self, id: ActorId, reason: EndPlayReason, why: &str) -> bool {
        let Some(actor) = self.actor_mut(id) else {
            return false;
        };
        actor.pending_kill = true;
        let begun = actor.begun;
        let name = actor.name.clone();
        // A possessed pawn leaves its controller before its EndPlay (UE 5.8.4).
        crate::framework::on_destroyed(self, id);
        if begun {
            self.with_behavior(id, |b, w| b.end_play(id, w, reason));
        }
        self.log(format!("EndPlay {name} ({why})"));
        // Attached children are detached in place, keeping their world transform.
        let children: Vec<ActorId> = self
            .actor_ids()
            .into_iter()
            .filter(|&c| self.raw(c).is_some_and(|a| a.parent == Some(id)))
            .collect();
        for child in children {
            self.detach(child);
        }
        self.timers.retain(|t| t.owner != Some(id));
        true
    }

    fn collect_garbage(&mut self) {
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if slot.actor.as_ref().is_some_and(|a| a.pending_kill) {
                slot.actor = None;
                slot.gen += 1;
                self.free.push(index as u32);
            }
        }
        let slots = &self.slots;
        let alive = |id: ActorId| {
            slots
                .get(id.index as usize)
                .is_some_and(|s| s.gen == id.gen && s.actor.is_some())
        };
        self.overlaps.retain(|&(a, b)| alive(a) && alive(b));
    }

    // ---- behaviours and components -------------------------------------

    /// Runs `f` with the actor's behaviour checked out, so it can freely mutate the world.
    pub(crate) fn with_behavior(
        &mut self,
        id: ActorId,
        f: impl FnOnce(&mut dyn Behavior, &mut World),
    ) {
        let Some(mut behavior) = self.raw_mut(id).and_then(|a| a.behavior.take()) else {
            return;
        };
        f(behavior.as_mut(), self);
        if let Some(actor) = self.raw_mut(id) {
            actor.behavior = Some(behavior);
        }
    }

    /// Runs `f` with the actor's behaviour checked out and downcast to `T`;
    /// `None` if it is not a `T` or is already running.
    pub fn with_behavior_as<T: Behavior, R>(
        &mut self,
        id: ActorId,
        f: impl FnOnce(&mut T, &mut World) -> R,
    ) -> Option<R> {
        self.behavior::<T>(id)?;
        let mut result = None;
        self.with_behavior(id, |b, w| {
            if let Some(t) = downcast_behavior_mut::<T>(b) {
                result = Some(f(t, w));
            }
        });
        result
    }

    /// `AddTickPrerequisiteActor`: `id` ticks after `prerequisite` within a tick
    /// group, and no earlier than the group `prerequisite` ticks in (a tick
    /// "may be delayed" by its prerequisites, as `FTickFunction::TickGroup`'s
    /// documentation puts it). False if either is invalid or it would make a cycle.
    pub fn add_tick_prerequisite_actor(&mut self, id: ActorId, prerequisite: ActorId) -> bool {
        if id == prerequisite || !self.is_valid(prerequisite) || self.ticks_after(prerequisite, id)
        {
            return false;
        }
        let Some(actor) = self.actor_mut(id) else {
            return false;
        };
        if !actor.tick_prerequisites.contains(&prerequisite) {
            actor.tick_prerequisites.push(prerequisite);
        }
        true
    }

    /// `AddTickPrerequisiteComponent`. Here an actor's components tick with the
    /// actor, so this waits for the component's owner.
    pub fn add_tick_prerequisite_component(
        &mut self,
        id: ActorId,
        component_owner: ActorId,
    ) -> bool {
        self.add_tick_prerequisite_actor(id, component_owner)
    }

    /// `RemoveTickPrerequisiteActor`.
    pub fn remove_tick_prerequisite_actor(&mut self, id: ActorId, prerequisite: ActorId) {
        if let Some(actor) = self.actor_mut(id) {
            actor.tick_prerequisites.retain(|&p| p != prerequisite);
        }
    }

    /// The actor's tick prerequisites that are still alive.
    pub fn tick_prerequisites(&self, id: ActorId) -> Vec<ActorId> {
        self.actor(id).map_or(Vec::new(), |a| {
            a.tick_prerequisites
                .iter()
                .copied()
                .filter(|&p| self.is_valid(p))
                .collect()
        })
    }

    /// Whether `a` waits, directly or not, for `b`.
    fn ticks_after(&self, a: ActorId, b: ActorId) -> bool {
        let mut stack = vec![a];
        let mut seen = BTreeSet::new();
        while let Some(x) = stack.pop() {
            if !seen.insert(x) {
                continue;
            }
            for p in self.tick_prerequisites(x) {
                if p == b {
                    return true;
                }
                stack.push(p);
            }
        }
        false
    }

    /// For an actor being spawned: whether it ticks ahead of its group from the
    /// frame after (`ticks_first`), and the order among those that do.
    fn front_spawn(&mut self) -> Option<(std::cmp::Reverse<u64>, u64)> {
        if self.ticking.is_none() || self.mid_frame_spawns >= FRONT_SPAWNS {
            return None;
        }
        self.mid_frame_spawns += 1;
        Some((std::cmp::Reverse(self.frame), self.spawn_count))
    }

    /// The order actors tick in and the group each actor's own tick runs in,
    /// delayed to its prerequisites' groups (UE 5.8.4, `tick_prereq.ues`).
    ///
    /// The base order is spawn order, except that the first `FRONT_SPAWNS`
    /// actors spawned while the frame ticked go to the front (`ticks_first`).
    /// Each group is then walked in that
    /// order: an actor whose prerequisites in the same group have not ticked
    /// yet has them queued at once, ahead of the actors after it, and itself
    /// waits until the walk is done (A waiting for C, in A B C E, ticks C B E A).
    fn tick_schedule(&self, ids: &[ActorId]) -> (Vec<ActorId>, HashMap<ActorId, TickGroup>) {
        let mut base: Vec<ActorId> = ids.to_vec();
        let front = |id: &ActorId| self.raw(*id).is_some_and(|a| a.ticks_first.is_some());
        if base.iter().any(front) {
            let (mut first, rest): (Vec<ActorId>, Vec<ActorId>) = base.into_iter().partition(front);
            first.sort_by_key(|&id| self.raw(id).and_then(|a| a.ticks_first));
            first.extend(rest);
            base = first;
        }
        let mut groups: HashMap<ActorId, TickGroup> = base
            .iter()
            .filter_map(|&id| Some((id, self.raw(id)?.tick_group)))
            .collect();
        if !base.iter().any(|&id| {
            self.raw(id)
                .is_some_and(|a| !a.tick_prerequisites.is_empty())
        }) {
            return (base, groups);
        }
        let prereqs = |id: ActorId| -> Vec<ActorId> {
            self.raw(id).map_or(Vec::new(), |a| {
                a.tick_prerequisites
                    .iter()
                    .copied()
                    .filter(|p| ids.contains(p))
                    .collect()
            })
        };
        // Delay each actor to its prerequisites' groups, prerequisites first.
        let mut resolved: BTreeSet<ActorId> = BTreeSet::new();
        let mut left: Vec<ActorId> = base.clone();
        while !left.is_empty() {
            let next = left
                .iter()
                .position(|&id| prereqs(id).iter().all(|p| resolved.contains(p)))
                .unwrap_or(0);
            let id = left.remove(next);
            let group = prereqs(id)
                .iter()
                .filter_map(|p| groups.get(p).copied())
                .fold(groups[&id], TickGroup::max);
            groups.insert(id, group);
            resolved.insert(id);
        }
        let mut order = Vec::with_capacity(base.len());
        let mut queued: BTreeSet<ActorId> = BTreeSet::new();
        for group in TickGroup::ALL {
            let in_group = |id: ActorId| groups.get(&id) == Some(&group);
            let mut waiting = Vec::new();
            for &id in base.iter().filter(|&&id| in_group(id)) {
                if queued.contains(&id) {
                    continue;
                }
                let pending: Vec<ActorId> = prereqs(id)
                    .into_iter()
                    .filter(|&p| in_group(p) && !queued.contains(&p))
                    .collect();
                if pending.is_empty() {
                    queued.insert(id);
                    order.push(id);
                    continue;
                }
                // Queue the prerequisites (and theirs) now; this one waits.
                let mut stack: Vec<ActorId> = pending.into_iter().rev().collect();
                let mut guard = 0;
                while let Some(p) = stack.pop() {
                    guard += 1;
                    if queued.contains(&p) || guard > 4 * base.len() {
                        continue;
                    }
                    let deeper: Vec<ActorId> = prereqs(p)
                        .into_iter()
                        .filter(|&q| in_group(q) && !queued.contains(&q))
                        .collect();
                    if deeper.is_empty() {
                        queued.insert(p);
                        order.push(p);
                    } else {
                        stack.push(p);
                        stack.extend(deeper.into_iter().rev());
                    }
                }
                waiting.push(id);
            }
            for id in waiting {
                if queued.insert(id) {
                    order.push(id);
                }
            }
        }
        for &id in &base {
            if !queued.contains(&id) {
                order.push(id);
            }
        }
        (order, groups)
    }

    /// The actor's behaviour downcast to `T` (like `Cast<T>`). `None` while it is executing.
    /// The actor's behaviour, whatever its type; `None` while it runs.
    pub(crate) fn behavior_dyn(&self, id: ActorId) -> Option<&dyn Behavior> {
        self.raw(id)?.behavior.as_deref()
    }

    pub fn behavior<T: Behavior>(&self, id: ActorId) -> Option<&T> {
        downcast_behavior(self.actor(id)?.behavior.as_deref()?)
    }
    pub fn behavior_mut<T: Behavior>(&mut self, id: ActorId) -> Option<&mut T> {
        downcast_behavior_mut(self.actor_mut(id)?.behavior.as_deref_mut()?)
    }

    /// The reflected properties of an actor's behaviour (none while it runs).
    pub fn properties(&self, id: ActorId) -> Vec<(&'static str, Value)> {
        self.actor(id)
            .and_then(|a| a.behavior.as_ref())
            .map(|b| b.properties())
            .unwrap_or_default()
    }

    pub fn set_property(&mut self, id: ActorId, name: &str, value: &Value) -> bool {
        self.actor_mut(id)
            .and_then(|a| a.behavior.as_mut())
            .is_some_and(|b| b.set_property(name, value))
    }

    /// Sets a property on the first of the actor's components that has it and accepts the value.
    pub fn set_component_property(&mut self, id: ActorId, name: &str, value: &Value) -> bool {
        self.actor_mut(id).is_some_and(|a| {
            a.components
                .iter_mut()
                .flatten()
                .any(|c| c.set_property(name, value))
        })
    }

    pub fn add_component(&mut self, id: ActorId, component: impl Component) -> bool {
        match self.actor_mut(id) {
            Some(actor) => {
                let any: &dyn Any = &component;
                if any.is::<CharacterMovementComponent>() {
                    actor.default_object = Channel::Pawn;
                } else if any.is::<crate::physics::RigidBodyComponent>() {
                    actor.default_object = Channel::PhysicsBody;
                } else if any.is::<ProjectileMovementComponent>()
                    && actor.default_object == Channel::WorldStatic
                {
                    actor.default_object = Channel::WorldDynamic;
                }
                actor.components.push(Some(Box::new(component)));
                true
            }
            None => false,
        }
    }

    /// `FindComponentByClass`: the first component of type `T`.
    pub fn component<T: Component>(&self, id: ActorId) -> Option<&T> {
        self.actor(id)?.components.iter().flatten().find_map(|c| {
            let any: &dyn Any = c.as_ref();
            any.downcast_ref()
        })
    }
    /// Runs `f` with the actor's first `T` component checked out of the
    /// world (so `f` can use the world too), then puts it back; `None` if the
    /// actor has none (or it is checked out already, as while it ticks).
    pub fn with_component<T: Component, R>(
        &mut self,
        id: ActorId,
        f: impl FnOnce(&mut T, &mut World) -> R,
    ) -> Option<R> {
        let index = self.actor(id)?.components.iter().position(|c| {
            c.as_ref().is_some_and(|c| {
                let any: &dyn Any = c.as_ref();
                any.is::<T>()
            })
        })?;
        let mut component = self.actor_mut(id)?.components.get_mut(index)?.take()?;
        let result = {
            let any: &mut dyn Any = component.as_mut();
            any.downcast_mut::<T>().map(|t| f(t, self))
        };
        if let Some(slot) = self.raw_mut(id).and_then(|a| a.components.get_mut(index)) {
            *slot = Some(component);
        }
        result
    }

    pub fn component_mut<T: Component>(&mut self, id: ActorId) -> Option<&mut T> {
        self.actor_mut(id)?
            .components
            .iter_mut()
            .flatten()
            .find_map(|c| {
                let any: &mut dyn Any = c.as_mut();
                any.downcast_mut()
            })
    }

    /// Runs `f` on each of the actor's shape components; how many there were.
    pub fn for_each_shape_mut(
        &mut self,
        id: ActorId,
        mut f: impl FnMut(&mut ShapeComponent),
    ) -> usize {
        let Some(actor) = self.actor_mut(id) else {
            return 0;
        };
        let mut count = 0;
        for c in actor.components.iter_mut().flatten() {
            let any: &mut dyn Any = c.as_mut();
            if let Some(shape) = any.downcast_mut::<ShapeComponent>() {
                f(shape);
                count += 1;
            }
        }
        count
    }

    /// Turns all the actor's collision off or back on
    /// (`SetActorEnableCollision`): off, its shapes ignore everything; on,
    /// they respond as before.
    pub fn set_collision_enabled(&mut self, id: ActorId, enable: bool) {
        self.for_each_shape_mut(id, |s| {
            if enable {
                if let Some((response, channels)) = s.collision_off.take() {
                    s.response = response;
                    s.channel_responses = channels;
                }
            } else if s.collision_off.is_none() {
                s.collision_off = Some((s.response, std::mem::take(&mut s.channel_responses)));
                s.response = CollisionResponse::Ignore;
            }
        });
    }

    /// Whether the actor's collision is on (`GetActorEnableCollision`).
    pub fn collision_enabled(&self, id: ActorId) -> bool {
        !self
            .shapes(id)
            .iter()
            .any(|(s, _)| s.collision_off.is_some())
    }

    // ---- collision queries ---------------------------------------------

    /// The actor's collision shapes placed in world space.
    fn solids(&self, id: ActorId) -> Vec<(Solid, CollisionResponse)> {
        self.shapes(id)
            .into_iter()
            .filter_map(|(shape, placed)| {
                Some((Solid::new(&shape.shape, &placed?), shape.response))
            })
            .collect()
    }

    /// The actor's collision shapes placed in world space, each with how it
    /// responds to each channel.
    fn solid_responses(&self, id: ActorId) -> Vec<(Solid, Responses)> {
        let object = self.default_object_type(id);
        self.shapes(id)
            .into_iter()
            .filter_map(|(shape, placed)| {
                Some((
                    Solid::new(&shape.shape, &placed?),
                    Self::responses(shape, object),
                ))
            })
            .collect()
    }

    fn responses(shape: &ShapeComponent, object: Channel) -> Responses {
        Responses {
            response: shape.response,
            overrides: shape.channel_responses.clone(),
            object: shape.object_type.map_or(object, |o| match o {
                ObjectType::WorldStatic => Channel::WorldStatic,
                ObjectType::WorldDynamic => Channel::WorldDynamic,
                ObjectType::PhysicsBody => Channel::PhysicsBody,
                ObjectType::Pawn => Channel::Pawn,
            }),
        }
    }

    /// The object type of the actor's shapes that set none: a character's
    /// is `Pawn`, a simulated body's `PhysicsBody`, a projectile's or a
    /// moving platform's `WorldDynamic`, anything else's `WorldStatic`.
    /// (Recorded as the component is added: a component is checked out of
    /// its actor while it ticks.)
    fn default_object_type(&self, id: ActorId) -> Channel {
        self.actor(id)
            .map_or(Channel::WorldStatic, |a| a.default_object)
    }

    /// The query of the actor moving its own (root) shape.
    pub(crate) fn mover_query(&self, id: ActorId) -> Querier {
        let object = self.default_object_type(id);
        let root = self
            .shapes(id)
            .into_iter()
            .find(|(s, _)| s.name.is_empty())
            .map(|(s, _)| Self::responses(s, object));
        match root {
            Some(r) => Querier::Mover(r),
            None => Querier::Trace(Channel::Visibility),
        }
    }

    /// The actor's shape components with their world transforms, in order. A
    /// shape attached to another follows it; one whose parent chain is broken
    /// (a missing name, or a cycle from a loaded scene) has no transform.
    pub(crate) fn shapes(&self, id: ActorId) -> Vec<(&ShapeComponent, Option<Transform>)> {
        let Some(actor) = self.raw(id) else {
            return Vec::new();
        };
        let world = self.world_transform(id);
        let shapes: Vec<&ShapeComponent> = actor
            .components
            .iter()
            .flatten()
            .filter_map(|c| {
                let any: &dyn Any = c.as_ref();
                any.downcast_ref::<ShapeComponent>()
            })
            .collect();
        let placed = |start: &ShapeComponent| -> Option<Transform> {
            let mut chain = vec![start];
            while !chain[chain.len() - 1].attach_parent.is_empty() {
                let wanted = &chain[chain.len() - 1].attach_parent;
                let parent = shapes
                    .iter()
                    .find(|s| !s.name.is_empty() && s.name.eq_ignore_ascii_case(wanted))?;
                if chain.len() > shapes.len() {
                    return None;
                }
                chain.push(parent);
            }
            Some(
                chain
                    .iter()
                    .rev()
                    .fold(world, |parent, s| s.relative.compose(&parent)),
            )
        };
        shapes.iter().map(|s| (*s, placed(s))).collect()
    }

    /// The names of the actor's named shape components.
    pub fn shape_names(&self, id: ActorId) -> Vec<String> {
        self.shapes(id)
            .into_iter()
            .filter(|(s, _)| !s.name.is_empty())
            .map(|(s, _)| s.name.clone())
            .collect()
    }

    /// The actor's own shape (its first unnamed one, the root), in world space,
    /// if it blocks: the one swept when it moves. Shapes added to the actor are
    /// carried along without being swept, and an actor whose own shape does not
    /// block moves through everything (UE 5.8.4,
    /// `conformance/unreal/probes/attach_components.ues`).
    fn blocking_solid(&self, id: ActorId) -> Option<Solid> {
        let (shape, placed) = self
            .shapes(id)
            .into_iter()
            .find(|(s, _)| s.name.is_empty())?;
        if shape.response != CollisionResponse::Block {
            return None;
        }
        Some(Solid::new(&shape.shape, &placed?))
    }

    /// `LineTraceSingle`: the first blocking shape between `start` and `end`.
    pub fn line_trace(&self, start: Vector, end: Vector, ignore: &[ActorId]) -> Option<Hit> {
        self.sweep_sphere(start, end, 0.0, ignore)
    }

    /// `line_trace` as `id`'s own shape meets things (a character's floor
    /// checks), rather than along the Visibility channel.
    pub(crate) fn line_trace_as(
        &self,
        id: ActorId,
        start: Vector,
        end: Vector,
        ignore: &[ActorId],
    ) -> Option<Hit> {
        self.sweep_sphere_by(start, end, 0.0, ignore, &self.mover_query(id))
    }

    /// `SweepSingle` with a sphere: the first blocking shape a sphere of `radius`
    /// touches while its centre moves from `start` to `end`.
    pub fn sweep_sphere(
        &self,
        start: Vector,
        end: Vector,
        radius: f64,
        ignore: &[ActorId],
    ) -> Option<Hit> {
        self.sweep_sphere_by(
            start,
            end,
            radius,
            ignore,
            &Querier::Trace(Channel::Visibility),
        )
    }

    /// `sweep_sphere` by a query: along a trace channel, or as a shape moving.
    pub(crate) fn sweep_sphere_by(
        &self,
        start: Vector,
        end: Vector,
        radius: f64,
        ignore: &[ActorId],
        query: &Querier,
    ) -> Option<Hit> {
        let mover = Solid::Round {
            a: start,
            b: start,
            radius,
        };
        self.cast(&mover, start, end - start, ignore, false, query)
    }

    /// `SweepMulti` with a sphere (a line with `radius` 0): every shape that
    /// overlaps traces touches before the first blocking one, nearest first,
    /// then that blocking one (Unreal's multi traces report touches up to the
    /// first block and none past it). A touch's `Hit` is not a block.
    pub fn sweep_sphere_multi(
        &self,
        start: Vector,
        end: Vector,
        radius: f64,
        ignore: &[ActorId],
    ) -> Vec<(Hit, bool)> {
        let query = Querier::Trace(Channel::Visibility);
        self.sweep_sphere_multi_by(start, end, radius, ignore, &query)
    }

    /// `sweep_sphere_multi` by a query (see `sweep_sphere_by`).
    pub(crate) fn sweep_sphere_multi_by(
        &self,
        start: Vector,
        end: Vector,
        radius: f64,
        ignore: &[ActorId],
        query: &Querier,
    ) -> Vec<(Hit, bool)> {
        let block = self.sweep_sphere_by(start, end, radius, ignore, query);
        let limit = block.as_ref().map_or(1.0, |b| b.time);
        let mover = Solid::Round {
            a: start,
            b: start,
            radius,
        };
        let delta = end - start;
        let mut touches: Vec<Hit> = Vec::new();
        for id in self.actor_ids() {
            if ignore.contains(&id) || block.as_ref().is_some_and(|b| b.actor == id) {
                continue;
            }
            let nearest = self
                .solid_responses(id)
                .into_iter()
                .filter(|(_, responses)| query.meets(responses) == CollisionResponse::Overlap)
                .filter_map(|(solid, _)| solid.sweep(&mover, delta))
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if let Some((time, normal)) = nearest.filter(|(time, _)| *time <= limit) {
                touches.push(Hit {
                    actor: id,
                    time,
                    impact_time: time,
                    location: start + delta * time,
                    normal,
                    distance: delta.size() * time,
                    start_penetrating: time == 0.0,
                    face: None,
                });
            }
        }
        touches.sort_by(|a, b| a.time.total_cmp(&b.time));
        let mut hits: Vec<(Hit, bool)> = touches.into_iter().map(|h| (h, false)).collect();
        hits.extend(block.map(|b| (b, true)));
        hits
    }

    /// `SphereOverlapActors`: the actors with a shape that blocks or overlaps
    /// and touches a sphere of `radius` at `center`, in spawn order.
    pub fn sphere_overlap_actors(
        &self,
        center: Vector,
        radius: f64,
        ignore: &[ActorId],
    ) -> Vec<ActorId> {
        let sphere = Solid::Round {
            a: center,
            b: center,
            radius,
        };
        self.actor_ids()
            .into_iter()
            .filter(|id| !ignore.contains(id))
            .filter(|&id| {
                self.solids(id).iter().any(|(solid, response)| {
                    *response != CollisionResponse::Ignore && solid.overlaps(&sphere)
                })
            })
            .collect()
    }

    /// `SweepSingle` with any shape: the first blocking shape that `shape`,
    /// placed at `start`, touches while it slides (without rotating) to `end`.
    pub fn sweep_shape(
        &self,
        shape: &Shape,
        start: &Transform,
        end: Vector,
        ignore: &[ActorId],
    ) -> Option<Hit> {
        let mover = Solid::new(shape, start);
        self.cast(
            &mover,
            start.translation,
            end - start.translation,
            ignore,
            false,
            &Querier::Trace(Channel::Visibility),
        )
    }

    /// How far (cm) a mover may end up overlapping a shape and still count as
    /// only touching it.
    const TOUCHING: f64 = 1e-3;

    /// Whether `mover`, moved by `delta`, overlaps `solid` by more than `TOUCHING`
    /// (it still does after backing out that far along `normal`).
    fn ends_inside(solid: &Solid, mover: &Solid, delta: Vector, normal: Vector) -> bool {
        let backed_out = mover.translated(delta + normal * Self::TOUCHING);
        solid
            .sweep(&backed_out, delta)
            .is_some_and(|(time, _)| time == 0.0)
    }

    /// Sweeps `mover` by `delta`; `origin` is the point whose position `Hit::location` reports.
    fn cast(
        &self,
        mover: &Solid,
        origin: Vector,
        delta: Vector,
        ignore: &[ActorId],
        grazes_block: bool,
        query: &Querier,
    ) -> Option<Hit> {
        let mode = CastMode {
            grazes_block,
            closing: false,
        };
        self.cast_with(mover, origin, delta, ignore, mode, query)
    }

    /// `cast`; with `closing`, any move that closes on a shape it meets is
    /// blocked by it, however shallow the angle (see `move_actor_closing`).
    fn cast_with(
        &self,
        mover: &Solid,
        origin: Vector,
        delta: Vector,
        ignore: &[ActorId],
        mode: CastMode,
        query: &Querier,
    ) -> Option<Hit> {
        let CastMode {
            grazes_block,
            closing,
        } = mode;
        let swept = mover.aabb().union(&mover.translated(delta).aabb());
        let mut best: Option<Hit> = None;
        for id in self.actor_ids() {
            if ignore.contains(&id) {
                continue;
            }
            for (whole, responses) in self.solid_responses(id) {
                if query.meets(&responses) != CollisionResponse::Block
                    || !swept.overlaps(&whole.aabb())
                {
                    continue;
                }
                // A mesh is cast against triangle by triangle, each judged
                // as a shape of its own, the first kept (on a tie, one met on
                // its face over one met on an edge, `mesh_hit_better`).
                let parts: Vec<(Option<usize>, Solid)> = match whole.mesh_parts_along(mover, delta)
                {
                    Some(tris) => tris.into_iter().map(|(i, t)| (Some(i), t)).collect(),
                    None => vec![(None, whole.clone())],
                };
                let mut mesh_best: Option<(f64, MeshContact)> = None;
                for (face, solid) in parts {
                    let Some((time, normal)) = solid.sweep(mover, delta) else {
                        continue;
                    };
                    // A contact the mover only slides along or moves away from does not
                    // block it: a capsule grazing a ledge's corner as it steps down, or
                    // leaving a wall it rests against. (A cast that starts inside a shape
                    // reports a normal straight back along `delta`, so it still blocks.)
                    // At an exactly tangent contact the solved normal carries rounding
                    // error (about 2e-4 seen), hence the tolerance of about 0.03 degrees;
                    // UE 5.8.4 does count a move closing on a wall at 0.056 degrees as a hit
                    // (`examples/walk.ues`, frame 121), and so does this.
                    // A move that really does go into the shape at such a shallow angle
                    // (ending more than `TOUCHING` inside it) still blocks, so as not to
                    // leave the mover stuck inside.
                    // With `grazes_block`, a contact the mover only slides along does block.
                    let along = normal.dot(delta);
                    let grazes = grazes_block && along.abs() <= 5e-4 * delta.size();
                    let closes = closing && time > 0.0 && along < 0.0;
                    if along > -5e-4 * delta.size()
                        && !closes
                        && !grazes
                        && !(time > 0.0 && Self::ends_inside(&solid, mover, delta, normal))
                    {
                        continue;
                    }
                    let face = match face {
                        Some(index) => {
                            let n = whole.mesh_face_normal(index).unwrap_or(normal);
                            let contact = MeshContact::of(&solid, normal, n);
                            if !mesh_hit_better(time, contact, mesh_best) {
                                continue;
                            }
                            mesh_best = Some((time, contact));
                            // A line trace's face normal is turned toward the
                            // tracer; a swept shape's is the face's as wound
                            // (UE 5.8.4, `mesh_back_walk.ues`: characters walk on
                            // a floor of triangles facing down, which their floor
                            // checks' line traces find, but are blocked by a ramp
                            // of them as by a wall).
                            let point = matches!(mover, Solid::Round { a, b, radius } if a == b && *radius == 0.0);
                            let n = if point && n.dot(normal) < 0.0 { -n } else { n };
                            Some(MeshFace { index, normal: n })
                        }
                        None => None,
                    };
                    let replaces = match best {
                        None => true,
                        // A better triangle of the same mesh replaces the one kept.
                        Some(b) if face.is_some() && b.actor == id && b.face.is_some() => true,
                        Some(b) => time < b.time,
                    };
                    if replaces {
                        best = Some(Hit {
                            actor: id,
                            time,
                            impact_time: time,
                            location: origin + delta * time,
                            normal,
                            distance: delta.size() * time,
                            start_penetrating: time == 0.0,
                            face,
                        });
                    }
                }
            }
        }
        best
    }

    /// Sweeps the actor's first blocking shape by `delta` from where it stands,
    /// without moving it. The hit's distance is the exact distance to contact.
    /// Where the actor's own blocking shape would overlap other blocking
    /// shapes if it stood at `location`: each as the actor overlapped, the
    /// unit normal pointing out of it, and how deep (cm), deepest first.
    pub fn penetrations(&self, id: ActorId, location: Vector) -> Vec<(ActorId, Vector, f64)> {
        let Some(solid) = self.blocking_solid(id) else {
            return Vec::new();
        };
        let moved = solid.translated(location - self.location(id));
        let bounds = moved.aabb();
        let query = self.mover_query(id);
        let mut found = Vec::new();
        for other in self.actor_ids() {
            if other == id {
                continue;
            }
            for (s, responses) in self.solid_responses(other) {
                if query.meets(&responses) != CollisionResponse::Block
                    || !bounds.overlaps(&s.aabb())
                {
                    continue;
                }
                if let Some((normal, depth)) = moved.penetration(&s) {
                    found.push((other, normal, depth));
                }
            }
        }
        found.sort_by(|a, b| b.2.total_cmp(&a.2));
        found
    }

    /// Where the actor's blocking shapes, as they stand, overlap other
    /// blocking shapes: each as the actor overlapped, the index of the
    /// actor's own shape and of the other's among their shapes, and the
    /// contact points. Shapes within `reach` count, their points that far
    /// short of touching.
    pub(crate) fn body_manifolds(
        &self,
        id: ActorId,
        reach: f64,
    ) -> Vec<(ActorId, usize, usize, Manifold)> {
        let mut found = Vec::new();
        // A pair is in contact if each blocks the other's object type.
        for (i, (solid, mine)) in self.solid_responses(id).into_iter().enumerate() {
            if mine.response != CollisionResponse::Block && mine.overrides.is_empty() {
                continue;
            }
            let bounds = solid.aabb();
            let bounds = Aabb {
                min: bounds.min - Vector::ONE * reach,
                max: bounds.max + Vector::ONE * reach,
            };
            for other in self.actor_ids() {
                if other == id {
                    continue;
                }
                for (j, (s, theirs)) in self.solid_responses(other).into_iter().enumerate() {
                    if mine.between(&theirs) != CollisionResponse::Block
                        || !bounds.overlaps(&s.aabb())
                    {
                        continue;
                    }
                    if let Some(m) = solid.manifold(&s, reach) {
                        found.push((other, i, j, m));
                    }
                }
            }
        }
        found
    }

    pub fn sweep_actor(&self, id: ActorId, delta: Vector) -> Option<Hit> {
        let solid = self.blocking_solid(id)?;
        self.cast(
            &solid,
            self.location(id),
            delta,
            &[id],
            false,
            &self.mover_query(id),
        )
    }

    /// The actor's own blocking shape as a character's floor checks see it: a
    /// capsule stood upright at the same place, whatever the actor's rotation.
    /// UE 5.8.4 keeps a tilted character at its upright standing height on the
    /// ground (52.15 cm for a 20/50 capsule pitched 20-90 degrees, rolled 30 or
    /// 60, or both) while its moves sweep the tilted capsule: walking into a wall
    /// pitched 60 degrees it stops 46.08 cm from the wall, `30 sin 60 + 20 + 0.10`
    /// (`conformance/unreal/probes/tilted.ues`).
    fn floor_solid(&self, id: ActorId) -> Option<Solid> {
        match self.blocking_solid(id)? {
            Solid::Round { a, b, radius } => {
                let mid = (a + b) * 0.5;
                let half = Vector::new(0.0, 0.0, (b - a).size() * 0.5);
                Some(Solid::Round {
                    a: mid - half,
                    b: mid + half,
                    radius,
                })
            }
            other => Some(other),
        }
    }

    /// Whether the actor's own blocking shape is a capsule that is not upright,
    /// so that its floor checks (`floor_solid`) see a different shape from the
    /// one its moves sweep.
    pub fn is_tilted(&self, id: ActorId) -> bool {
        match (self.blocking_solid(id), self.floor_solid(id)) {
            (Some(Solid::Round { a, b, .. }), Some(Solid::Round { a: ua, b: ub, .. })) => {
                (a - ua).size() > 1e-9 || (b - ub).size() > 1e-9
            }
            _ => false,
        }
    }

    /// The height of the lowest point of the actor's own blocking shape, as it
    /// is placed (tilted or not).
    pub fn shape_bottom(&self, id: ActorId) -> Option<f64> {
        Some(self.blocking_solid(id)?.aabb().min.z)
    }

    /// A character's floor sweep: the actor's upright shape (`floor_solid`) swept
    /// by `delta` from where it stands. With `grazes_block`, a shape it only
    /// slides along, touching it side on (such as a step's edge passing a
    /// capsule's straight side), blocks it too; a character's floor check after a
    /// step-up counts such a contact (UE 5.8.4,
    /// `conformance/unreal/probes/step_touch.ues`).
    ///
    /// An upright capsule that starts inside something (a tilted character lying
    /// on the floor, whose upright capsule would be buried) is swept again from
    /// its radius higher, and the hit's distance measured from where it stands,
    /// so it is negative; if that start is inside too, the distance is minus the
    /// radius. UE 5.8.4 lifts such a character by its radius plus the 2.15 cm
    /// floor gap per floor check until it stands clear (capsules 5/50 to 30/100
    /// lying on a floor: 7.15, 12.15, 22.15 and 32.15 cm a check,
    /// `conformance/unreal/probes/tilted_buried.ues`).
    pub fn sweep_floor(&self, id: ActorId, delta: Vector, grazes_block: bool) -> Option<Hit> {
        let solid = self.floor_solid(id)?;
        let location = self.location(id);
        let query = self.mover_query(id);
        let hit = self.cast(&solid, location, delta, &[id], grazes_block, &query)?;
        let Solid::Round { radius, .. } = solid else {
            return Some(hit);
        };
        if !hit.start_penetrating || !self.buried(&solid, location, id) {
            return Some(hit);
        }
        let up = Vector::new(0.0, 0.0, radius);
        let hit = self.cast(
            &solid.translated(up),
            location + up,
            delta - up,
            &[id],
            grazes_block,
            &query,
        )?;
        Some(Hit {
            distance: hit.distance - radius,
            ..hit
        })
    }

    /// A character's floor sweep with its upright capsule narrowed by `inset` cm
    /// of radius, its bottom kept where it is, swept `reach` cm straight down.
    /// Returns the hit and the height of the contact point. `None` for a shape
    /// that is not round, or an inset that leaves no radius.
    pub fn sweep_floor_narrowed(&self, id: ActorId, inset: f64, reach: f64) -> Option<(Hit, f64)> {
        let Solid::Round { a, b, radius } = self.floor_solid(id)? else {
            return None;
        };
        if inset >= radius {
            return None;
        }
        let (low, high) = if a.z <= b.z { (a, b) } else { (b, a) };
        let narrowed_radius = radius - inset;
        let narrowed = Solid::Round {
            a: low - Vector::new(0.0, 0.0, inset),
            b: high + Vector::new(0.0, 0.0, inset),
            radius: narrowed_radius,
        };
        let location = self.location(id);
        let hit = self.cast(
            &narrowed,
            location,
            Vector::new(0.0, 0.0, -reach),
            &[id],
            false,
            &self.mover_query(id),
        )?;
        let contact_z = low.z - inset - hit.distance - hit.normal.z * narrowed_radius;
        Some((hit, contact_z))
    }

    /// Whether `solid` (the actor's, at `location`) overlaps a blocking shape
    /// below it by more than `TOUCHING`, rather than only touching it.
    fn buried(&self, solid: &Solid, location: Vector, id: ActorId) -> bool {
        let up = Vector::new(0.0, 0.0, Self::TOUCHING);
        self.cast(
            &solid.translated(up),
            location + up,
            -up,
            &[id],
            false,
            &self.mover_query(id),
        )
        .is_some_and(|hit| hit.time == 0.0)
    }

    /// Whether `hit` met an edge or corner of a box or convex hull (its normal is
    /// none of the hit shape's face normals), rather than a flat face or a round shape.
    pub fn hit_on_edge(&self, hit: &Hit) -> bool {
        if let Some(face) = hit.face {
            return face.normal.dot(hit.normal).abs() <= 1.0 - 1e-6;
        }
        self.solids(hit.actor).iter().any(|(solid, response)| {
            *response == CollisionResponse::Block && solid.contact_on_edge(hit.normal)
        })
    }

    /// How far (cm), horizontally, the point where the actor's own shape touched
    /// what `hit` reports is from the actor's location: for a capsule, its end
    /// nearer the surface, pushed out by its radius along `-hit.normal`. `None`
    /// for other shapes.
    pub fn contact_offset(&self, id: ActorId, hit: &Hit) -> Option<f64> {
        let Solid::Round { a, b, radius } = self.blocking_solid(id)? else {
            return None;
        };
        let end = if a.dot(hit.normal) <= b.dot(hit.normal) {
            a
        } else {
            b
        };
        let contact = end - hit.normal * radius - self.location(id);
        Some(Vector::new(contact.x, contact.y, 0.0).size())
    }

    /// The radius of the actor's own shape if it is a capsule or sphere.
    pub fn round_radius(&self, id: ActorId) -> Option<f64> {
        match self.blocking_solid(id)? {
            Solid::Round { radius, .. } => Some(radius),
            Solid::Box { .. } | Solid::Convex { .. } | Solid::Mesh(_) => None,
        }
    }

    /// A line trace straight down for up to `reach` cm, from the lowest point of
    /// the actor's first blocking shape, below its location. The hit's distance
    /// is measured from that lowest point.
    pub fn line_trace_below(&self, id: ActorId, reach: f64) -> Option<Hit> {
        let solid = self.floor_solid(id)?;
        let location = self.location(id);
        let start = Vector::new(location.x, location.y, solid.aabb().min.z);
        self.line_trace_as(id, start, start - Vector::new(0.0, 0.0, reach), &[id])
    }

    /// The height of the contact point of a hit from sweeping the actor's round
    /// blocking shape (a capsule or sphere) straight down. `None` for other shapes.
    pub fn sweep_contact_z(&self, id: ActorId, hit: &Hit) -> Option<f64> {
        match self.floor_solid(id)? {
            Solid::Round { a, b, radius } => {
                Some(a.z.min(b.z) - hit.distance - hit.normal.z * radius)
            }
            Solid::Box { .. } | Solid::Convex { .. } | Solid::Mesh(_) => None,
        }
    }

    /// For a hit from sweeping the actor's round blocking shape (a capsule or
    /// sphere) straight down: how far inside the shape's rim the contact is,
    /// horizontally, the contact's height, and what a line straight down finds just past the contact,
    /// away from the shape's axis: the top of a platform whose edge was hit, or
    /// the slope itself if a slope was. The line starts level with the actor's
    /// location and reaches `reach` cm below the shape. `None` for other shapes.
    pub fn surface_past_contact(
        &self,
        id: ActorId,
        hit: &Hit,
        reach: f64,
    ) -> Option<(f64, f64, Option<Hit>)> {
        let solid = self.floor_solid(id)?;
        let Solid::Round { radius, .. } = solid else {
            return None;
        };
        let contact_z = self.sweep_contact_z(id, hit)?;
        let side = Vector::new(hit.normal.x, hit.normal.y, 0.0);
        let sin = side.size().min(1.0);
        let inset = radius * (1.0 - sin);
        let outward = if sin > 1e-9 {
            side / -sin
        } else {
            Vector::ZERO
        };
        let location = self.location(id);
        let past = location + outward * (radius * sin + Self::PAST_CONTACT);
        let start = Vector::new(past.x, past.y, location.z);
        let end = Vector::new(past.x, past.y, solid.aabb().min.z - reach);
        Some((inset, contact_z, self.line_trace_as(id, start, end, &[id])))
    }

    /// How far past a contact (cm) `surface_past_contact` looks.
    const PAST_CONTACT: f64 = 0.1;

    /// `AActor::CheckStillInWorld`: destroys the actor if it is below `KillZ`.
    /// Movement components call it at the start of their tick, so an actor is
    /// destroyed on the frame after the one that carried it below `KillZ`, and
    /// one that never moves is never destroyed. Both match UE 5.8.4 recordings
    /// (`examples/walk.ues`, `conformance/unreal/probes/floor_band.ues`), for
    /// characters and projectiles alike (`killz_movers.ues`). A simulated body
    /// is checked after the physics step too, so it goes in the same frame.
    pub fn check_still_in_world(&mut self, id: ActorId) -> bool {
        if !self.is_valid(id) {
            return false;
        }
        if self.location(id).z < self.settings.kill_z {
            self.destroy_with_reason(id, EndPlayReason::Destroyed, "FellOutOfWorld");
            return false;
        }
        true
    }

    /// How far (cm) a swept move that is blocked stops short of the contact, back
    /// along the move, for a move of `length` cm: a tenth of the move, at least
    /// 0.1 and at most 1 cm, plus a thousandth of the move. UE 5.8.4 stops
    /// projectiles and characters this far short whatever the speed, angle of
    /// approach or shape (`conformance/unreal/probes/blocked_projectile.ues`,
    /// `blocked_pullback.ues`: moves of 0.3 to 1000 cm a frame stop 0.1003 to
    /// 2.0 cm short, a move of 10 cm 1.01 cm short).
    pub fn blocked_move_pullback(length: f64) -> f64 {
        (0.1 * length).clamp(0.1, 1.0) + 0.001 * length
    }

    /// A blocked move that would advance less than this (cm) toward the contact
    /// does not move at all (UE 5.8.4, moves of 0.5, 1 and 10 cm: advances of
    /// 0.000399 cm are not made, 0.0005 are, `conformance/unreal/probes/blocked_pullback.ues`;
    /// walking, 0.000347 is not made and 0.000400 is, `blocked_walk.ues`).
    pub(crate) const MIN_BLOCKED_ADVANCE: f64 = 0.0004;

    /// `AddActorWorldOffset`. With `sweep`, the actor's first blocking shape is
    /// swept along `delta` and, if something blocks it, the actor stops
    /// `blocked_move_pullback` short of the contact, back along `delta` (and does
    /// not move if that is behind where it started, or less than
    /// `MIN_BLOCKED_ADVANCE` ahead). The hit is returned with `time`, `location`
    /// and `distance` describing where the actor stopped, so `1 - time` is the
    /// share of the move left over. Without `sweep` the actor teleports.
    pub fn move_actor(&mut self, id: ActorId, delta: Vector, sweep: bool) -> Option<Hit> {
        self.move_actor_with(id, delta, sweep, false, &[id])
    }

    /// How far clear (cm) of what it was inside a shape ends up when it is
    /// pushed out (UE 5.8.4, `conformance/unreal/probes/penetration.ues`:
    /// characters and bouncing projectiles 5, 8 or 30 cm into a wall end
    /// 0.125 cm from its face, whatever the depth).
    pub(crate) const DEPENETRATION_CLEARANCE: f64 = 0.125;

    /// The deepest overlap of the actor's own blocking shape, as it stands,
    /// with another blocking shape deeper than `TOUCHING` and whose push-out
    /// direction `keep` accepts: the other actor, the unit normal to push out
    /// along and the depth.
    pub(crate) fn start_penetration(
        &self,
        id: ActorId,
        keep: impl Fn(Vector) -> bool,
    ) -> Option<(ActorId, Vector, f64)> {
        self.penetrations(id, self.location(id))
            .into_iter()
            .find(|&(_, normal, depth)| depth > Self::TOUCHING && keep(normal))
    }

    /// Pushes the actor out of the overlaps `start_penetration` finds, each
    /// along its normal to `DEPENETRATION_CLEARANCE` clear, deepest first, a
    /// few times over for overlaps the pushes make. Returns the first overlap
    /// pushed out of, if any.
    pub(crate) fn depenetrate(
        &mut self,
        id: ActorId,
        keep: impl Fn(Vector) -> bool,
    ) -> Option<(ActorId, Vector, f64)> {
        let mut first = None;
        for _ in 0..4 {
            let Some(found) = self.start_penetration(id, &keep) else {
                break;
            };
            let (_, normal, depth) = found;
            let at = self.location(id);
            self.set_location(id, at + normal * (depth + Self::DEPENETRATION_CLEARANCE));
            first.get_or_insert(found);
        }
        first
    }

    /// `SetActorLocation` with sweep, as a scene's `move ... sweep=true` makes
    /// it: `move_actor`, except that shapes the actor starts inside and moves
    /// out of (along their push-out normal) do not block it. Starting inside a
    /// shape and moving along or into it, it does not move (UE 5.8.4,
    /// `penetration.ues` `M*`: 5 cm into a wall, moves straight or diagonally
    /// away are made in full, moves along and into it not at all, and hit).
    pub fn move_actor_leaving(&mut self, id: ActorId, delta: Vector) -> Option<Hit> {
        let mut leaving: Vec<ActorId> = self
            .penetrations(id, self.location(id))
            .into_iter()
            .filter(|&(_, normal, depth)| depth > Self::TOUCHING && normal.dot(delta) > 0.0)
            .map(|(other, _, _)| other)
            .collect();
        leaving.push(id);
        self.move_actor_with(id, delta, true, false, &leaving)
    }

    /// `SetActorLocationAndRotation`: `move_actor_leaving` (or a teleport
    /// without `sweep`), and the actor takes `rotation`. The sweep is of the
    /// shape as it stands, without turning, and of its own shape only (UE
    /// 5.8.4, `conformance/unreal/probes/sweep_shapes.ues`: a bar moved 100 cm
    /// at a wall while turning 45 degrees stops where its unturned tips meet
    /// the wall, one turning -90 from across the move goes the whole way into
    /// it, one turning 90 degrees in place through a post is not stopped, and
    /// a blocking box attached 60 cm ahead of a moved sphere passes into the
    /// wall the sphere stops at).
    pub fn move_actor_turning(
        &mut self,
        id: ActorId,
        delta: Vector,
        rotation: Quat,
        sweep: bool,
    ) -> Option<Hit> {
        let hit = if sweep {
            self.move_actor_leaving(id, delta)
        } else {
            self.move_actor(id, delta, false)
        };
        let mut transform = self.world_transform(id);
        transform.rotation = rotation;
        self.set_world_transform(id, transform);
        hit
    }

    /// `move_actor` with a sweep that is blocked by whatever it closes on, at
    /// any angle: a swimmer sinking onto the bottom as it swims along it
    /// meets it however shallow its descent (UE 5.8.4, `swim_basics.ues`
    /// `Over`: descents of 1e-4 of the move still hit the bottom).
    pub(crate) fn move_actor_closing(&mut self, id: ActorId, delta: Vector) -> Option<Hit> {
        self.move_actor_with(id, delta, true, true, &[id])
    }

    fn move_actor_with(
        &mut self,
        id: ActorId,
        delta: Vector,
        sweep: bool,
        closing: bool,
        ignore: &[ActorId],
    ) -> Option<Hit> {
        let start = self.location(id);
        let hit = match self.blocking_solid(id) {
            Some(solid) if sweep => self.cast_with(
                &solid,
                start,
                delta,
                ignore,
                CastMode {
                    grazes_block: false,
                    closing,
                },
                &self.mover_query(id),
            ),
            _ => None,
        };
        let Some(hit) = hit else {
            self.set_location(id, start + delta);
            return None;
        };
        let length = delta.size();
        let mut travelled = hit.distance - Self::blocked_move_pullback(length);
        if travelled < Self::MIN_BLOCKED_ADVANCE {
            travelled = 0.0;
        }
        let time = if length > 0.0 {
            travelled / length
        } else {
            0.0
        };
        let location = start + delta * time;
        self.set_location(id, location);
        Some(Hit {
            time,
            location,
            distance: travelled,
            ..hit
        })
    }

    /// Logs a simulated body's contact with `other` as a hit (with "Simulation
    /// Generates Hit Events"), `normal` out of `other`, and dispatches
    /// `Behavior::hit` to the body alone.
    pub(crate) fn notify_body_hit(&mut self, body: ActorId, other: ActorId, normal: Vector) {
        self.log(format!(
            "Hit {} {}",
            self.actor_name(body),
            self.actor_name(other)
        ));
        let hit = Hit {
            actor: other,
            time: 0.0,
            impact_time: 0.0,
            location: self.location(body),
            normal,
            distance: 0.0,
            start_penetrating: false,
            face: None,
        };
        self.with_behavior(body, |b, w| b.hit(body, &hit, w));
    }

    /// Logs a blocking hit and dispatches `Behavior::hit` to both actors.
    pub(crate) fn notify_hit(&mut self, mover: ActorId, hit: &Hit) {
        let other = hit.actor;
        self.log(format!(
            "Hit {} {}",
            self.actor_name(mover),
            self.actor_name(other)
        ));
        self.with_behavior(mover, |b, w| b.hit(mover, hit, w));
        let reverse = Hit {
            actor: mover,
            normal: -hit.normal,
            ..*hit
        };
        self.with_behavior(other, |b, w| b.hit(other, &reverse, w));
    }

    // ---- transforms and attachment -------------------------------------

    /// `GetActorTransform`: world space, following the attachment chain.
    pub fn world_transform(&self, id: ActorId) -> Transform {
        match self.raw(id) {
            None => Transform::IDENTITY,
            Some(a) => match a.parent.filter(|&p| self.raw(p).is_some()) {
                Some(p) => a.relative.compose(&self.world_transform(p)),
                None => a.relative,
            },
        }
    }

    pub fn set_world_transform(&mut self, id: ActorId, transform: Transform) {
        let parent = self
            .raw(id)
            .and_then(|a| a.parent)
            .filter(|&p| self.raw(p).is_some());
        let relative = match parent {
            Some(p) => transform.relative_to(&self.world_transform(p)),
            None => transform,
        };
        if let Some(actor) = self.raw_mut(id) {
            actor.relative = relative;
        }
    }

    /// The actor's world transform as it was when the current frame began
    /// (before anything ticked), or at the start of the last frame between frames.
    pub fn frame_start_transform(&self, id: ActorId) -> Transform {
        self.raw(id).map_or(Transform::IDENTITY, |a| a.frame_start)
    }

    pub fn location(&self, id: ActorId) -> Vector {
        self.world_transform(id).translation
    }
    pub fn set_location(&mut self, id: ActorId, location: Vector) {
        let mut t = self.world_transform(id);
        t.translation = location;
        self.set_world_transform(id, t);
    }

    /// `AttachToActor` with the KeepWorld rule. Refuses to create a cycle.
    pub fn attach(&mut self, child: ActorId, parent: ActorId) -> bool {
        if !self.is_valid(child) || !self.is_valid(parent) {
            return false;
        }
        let mut cur = Some(parent);
        while let Some(c) = cur {
            if c == child {
                return false;
            }
            cur = self.raw(c).and_then(|a| a.parent);
        }
        let world = self.world_transform(child);
        let relative = world.relative_to(&self.world_transform(parent));
        if let Some(actor) = self.raw_mut(child) {
            actor.parent = Some(parent);
            actor.relative = relative;
        }
        true
    }

    /// `DetachFromActor` with the KeepWorld rule.
    pub fn detach(&mut self, child: ActorId) {
        let world = self.world_transform(child);
        if let Some(actor) = self.raw_mut(child) {
            actor.parent = None;
            actor.relative = world;
        }
    }

    // ---- timers --------------------------------------------------------

    /// `FTimerManager::SetTimer`. A timer with an owner is cleared when the owner is destroyed.
    pub fn set_timer(
        &mut self,
        owner: Option<ActorId>,
        rate: f64,
        looping: bool,
        callback: impl FnMut(&mut World) + 'static,
    ) -> TimerHandle {
        let handle = TimerHandle(self.next_timer);
        self.next_timer += 1;
        self.timers.push(Timer {
            handle,
            owner,
            remaining: rate,
            rate,
            looping,
            callback: Some(Box::new(callback)),
            skip_once: false,
        });
        handle
    }

    /// Like `set_timer`, but the time counts from the end of the frame it is
    /// set in, as for the timers of UE 5.8.4's ability system (effect
    /// durations and periods, `WaitDelay`): a timer of k frames set in frame F,
    /// or by a script command before frame F, fires in frame F + k
    /// (`conformance/unreal/probes/gas_*.ues`). One set by another timer's
    /// callback already counts from the end of its frame.
    pub fn set_timer_from_frame_end(
        &mut self,
        owner: Option<ActorId>,
        rate: f64,
        looping: bool,
        callback: impl FnMut(&mut World) + 'static,
    ) -> TimerHandle {
        let handle = self.set_timer(owner, rate, looping, callback);
        if !self.running_timers {
            if let Some(t) = self.timers.iter_mut().find(|t| t.handle == handle) {
                t.skip_once = true;
            }
        }
        handle
    }

    pub fn clear_timer(&mut self, handle: TimerHandle) {
        self.timers.retain(|t| t.handle != handle);
    }

    pub fn is_timer_active(&self, handle: TimerHandle) -> bool {
        self.timers.iter().any(|t| t.handle == handle)
    }

    fn tick_timers(&mut self, dt: f64) {
        self.running_timers = true;
        self.run_timers(dt);
        self.running_timers = false;
    }

    fn run_timers(&mut self, dt: f64) {
        let handles: Vec<TimerHandle> = self.timers.iter().map(|t| t.handle).collect();
        for handle in handles {
            let Some(timer) = self.timers.iter_mut().find(|t| t.handle == handle) else {
                continue;
            };
            if timer.skip_once {
                timer.skip_once = false;
                continue;
            }
            timer.remaining -= dt;
            // A looping timer fires once per elapsed period, even several times in one frame.
            let mut fires = 0;
            while let Some(timer) = self.timers.iter_mut().find(|t| t.handle == handle) {
                if timer.remaining > 1e-9 || fires >= 1024 {
                    break;
                }
                let Some(mut callback) = timer.callback.take() else {
                    break;
                };
                let looping = timer.looping && timer.rate > 0.0;
                callback(self);
                fires += 1;
                // The callback may have cleared this timer.
                let Some(timer) = self.timers.iter_mut().find(|t| t.handle == handle) else {
                    break;
                };
                if looping {
                    timer.remaining += timer.rate;
                    timer.callback = Some(callback);
                } else {
                    self.timers.retain(|t| t.handle != handle);
                    break;
                }
            }
        }
    }

    // ---- frame ---------------------------------------------------------

    fn begin_play_actor(&mut self, id: ActorId) {
        let Some(actor) = self.actor_mut(id) else {
            return;
        };
        if actor.begun {
            return;
        }
        actor.begun = true;
        self.with_behavior(id, |b, w| b.begin_play(id, w));
        let count = self.actor(id).map_or(0, |a| a.components.len());
        for index in 0..count {
            // Checked out while it runs, as in `run_tick_group`.
            let Some(mut component) = self
                .actor_mut(id)
                .and_then(|a| a.components.get_mut(index))
                .and_then(Option::take)
            else {
                continue;
            };
            component.begin_play(id, self);
            if let Some(slot) = self.raw_mut(id).and_then(|a| a.components.get_mut(index)) {
                *slot = Some(component);
            }
        }
    }

    /// Starts play: spawns the GameMode (if configured), then dispatches BeginPlay to every actor.
    pub fn begin_play(&mut self) {
        if self.begun {
            return;
        }
        if let Some(class) = self.settings.game_mode_class.clone() {
            match self.spawn(&class, Transform::IDENTITY, None) {
                Ok(id) => {
                    if let Some(actor) = self.actor_mut(id) {
                        actor.transient = true;
                    }
                }
                Err(e) => self.log(format!("GameMode not spawned: {e}")),
            }
        }
        self.begun = true;
        for id in self.actor_ids() {
            self.begin_play_actor(id);
        }
    }

    /// Ends play for every actor (`EEndPlayReason::Quit`).
    pub fn end_play(&mut self) {
        for id in self.actor_ids() {
            self.destroy_with_reason(id, EndPlayReason::Quit, "Quit");
        }
        self.collect_garbage();
        self.timers.clear();
        self.begun = false;
    }

    fn run_after_physics(&mut self, ids: &[ActorId], dt: f64) {
        for &id in ids {
            if !self.actor(id).is_some_and(|a| a.begun) {
                continue;
            }
            let count = self.actor(id).map_or(0, |a| a.components.len());
            for index in 0..count {
                let Some(mut component) = self
                    .actor_mut(id)
                    .and_then(|a| a.components.get_mut(index))
                    .and_then(|slot| slot.take())
                else {
                    continue;
                };
                component.after_physics(id, self, dt);
                if let Some(slot) = self.raw_mut(id).and_then(|a| a.components.get_mut(index)) {
                    *slot = Some(component);
                }
            }
        }
    }

    fn run_tick_group(
        &mut self,
        ids: &[ActorId],
        groups: &HashMap<ActorId, TickGroup>,
        group: TickGroup,
        dt: f64,
    ) {
        for &id in ids {
            let Some(actor) = self.actor(id) else {
                continue;
            };
            if !actor.begun {
                continue;
            }
            let actor_group = groups.get(&id).copied().unwrap_or(actor.tick_group);
            if actor.can_tick && actor_group == group {
                self.with_behavior(id, |b, w| b.tick(id, w, dt));
            }
            let count = self.actor(id).map_or(0, |a| a.components.len());
            for index in 0..count {
                // Check the component out while it runs so it can mutate the world.
                let Some(slot) = self.actor_mut(id).and_then(|a| a.components.get_mut(index))
                else {
                    break;
                };
                if !slot.as_ref().is_some_and(|c| c.tick_group() == group) {
                    continue;
                }
                let Some(mut component) = slot.take() else {
                    continue;
                };
                component.tick(id, self, dt);
                if let Some(slot) = self.raw_mut(id).and_then(|a| a.components.get_mut(index)) {
                    *slot = Some(component);
                }
            }
        }
    }

    /// Actors spawned while the frame ticks tick in that frame, at the end of
    /// their own group or of the group after the one that spawned them,
    /// whichever is later (UE 5.8.4, `tick_spawn.ues`: spawned during
    /// PrePhysics, a PrePhysics actor ticks after the DuringPhysics ones and a
    /// PostPhysics actor after the other PostPhysics ones; spawned during
    /// PostPhysics, both tick after PostUpdateWork). Their components tick
    /// with them, and in their own groups after that.
    fn run_spawned_this_frame(&mut self, group: TickGroup, dt: f64) {
        let next = |g: TickGroup| match g {
            TickGroup::PrePhysics => TickGroup::DuringPhysics,
            TickGroup::DuringPhysics => TickGroup::PostPhysics,
            TickGroup::PostPhysics | TickGroup::PostUpdateWork => TickGroup::PostUpdateWork,
        };
        // Actors these spawn in the last group also tick; the bound stops runaway chains.
        for _ in 0..64 {
            let due: Vec<(ActorId, Option<TickGroup>)> = self
                .actor_ids()
                .into_iter()
                .filter_map(|id| {
                    let a = self.raw(id)?;
                    let (spawned, last) = a.spawned_during?;
                    let ready = a.tick_group.max(next(spawned)) <= group;
                    (a.begun && ready && last.is_none_or(|l| l < group)).then_some((id, last))
                })
                .collect();
            if due.is_empty() {
                return;
            }
            for (id, last) in due {
                if let Some(actor) = self.raw_mut(id) {
                    actor.spawned_during = actor.spawned_during.map(|(s, _)| (s, Some(group)));
                }
                let first = last.is_none();
                if first && self.actor(id).is_some_and(|a| a.can_tick) {
                    self.with_behavior(id, |b, w| b.tick(id, w, dt));
                }
                self.tick_components(id, dt, |g| if first { g <= group } else { g == group });
            }
        }
    }

    /// Ticks the actor's components whose group passes `which`.
    fn tick_components(&mut self, id: ActorId, dt: f64, which: impl Fn(TickGroup) -> bool) {
        let count = self.actor(id).map_or(0, |a| a.components.len());
        for index in 0..count {
            let Some(slot) = self.actor_mut(id).and_then(|a| a.components.get_mut(index)) else {
                break;
            };
            if !slot.as_ref().is_some_and(|c| which(c.tick_group())) {
                continue;
            }
            let Some(mut component) = slot.take() else {
                continue;
            };
            component.tick(id, self, dt);
            if let Some(slot) = self.raw_mut(id).and_then(|a| a.components.get_mut(index)) {
                *slot = Some(component);
            }
        }
    }

    fn update_overlaps(&mut self) {
        let shapes: Vec<(ActorId, Vec<(Solid, Responses)>)> = self
            .actor_ids()
            .into_iter()
            .filter(|&id| self.raw(id).is_some_and(|a| a.begun))
            .map(|id| (id, self.solid_responses(id)))
            .filter(|(_, solids)| !solids.is_empty())
            .collect();
        // Broad phase: only actors whose bounding boxes overlap are tested shape by shape.
        let bounds: Vec<Aabb> = shapes
            .iter()
            .map(|(_, solids)| {
                let first = solids[0].0.aabb();
                solids[1..]
                    .iter()
                    .fold(first, |all, (solid, _)| all.union(&solid.aabb()))
            })
            .collect();
        // A pair overlaps when the weaker of each shape's response to the
        // other's object type is Overlap, and they touch.
        let touching = |a: &[(Solid, Responses)], b: &[(Solid, Responses)]| {
            a.iter().any(|(sa, ra)| {
                b.iter()
                    .any(|(sb, rb)| ra.between(rb) == CollisionResponse::Overlap && sa.overlaps(sb))
            })
        };
        let mut current = BTreeSet::new();
        for (i, j) in overlapping_pairs(&bounds) {
            if touching(&shapes[i].1, &shapes[j].1) {
                current.insert((shapes[i].0, shapes[j].0));
            }
        }
        let began: Vec<_> = current.difference(&self.overlaps).copied().collect();
        let ended: Vec<_> = self.overlaps.difference(&current).copied().collect();
        self.overlaps = current;
        for (a, b) in ended {
            if self.is_valid(a) && self.is_valid(b) {
                self.log(format!(
                    "EndOverlap {} {}",
                    self.actor_name(a),
                    self.actor_name(b)
                ));
                self.with_behavior(a, |x, w| x.end_overlap(a, b, w));
                self.with_behavior(b, |x, w| x.end_overlap(b, a, w));
            }
        }
        for (a, b) in began {
            if self.is_valid(a) && self.is_valid(b) {
                self.log(format!(
                    "BeginOverlap {} {}",
                    self.actor_name(a),
                    self.actor_name(b)
                ));
                self.with_behavior(a, |x, w| x.begin_overlap(a, b, w));
                self.with_behavior(b, |x, w| x.begin_overlap(b, a, w));
            }
        }
    }

    /// Whether two actors are currently overlapping (`IsOverlappingActor`).
    pub fn are_overlapping(&self, a: ActorId, b: ActorId) -> bool {
        self.overlaps.contains(&(a.min(b), a.max(b)))
    }

    /// Advances one frame. Actors spawned while it ticks tick in it too, late
    /// (see `run_spawned_this_frame`).
    pub fn tick(&mut self, dt: f64) {
        self.tick_with(dt, |_| {});
    }

    /// `tick`, with `dispatch` run once the frame has started and before
    /// anything ticks: where a net driver takes in what has arrived
    /// (`UNetDriver::TickDispatch`).
    fn tick_particles(&mut self, dt: f64) {
        let attached: Vec<Option<(Vector, Rotator)>> = self
            .particles
            .emitters
            .iter()
            .map(|e| {
                let actor = e.attached.filter(|&a| self.is_valid(a))?;
                let t = self.world_transform(actor);
                Some((t.translation, t.rotation.rotator()))
            })
            .collect();
        let gravity = self.settings.gravity_z;
        self.particles.tick(dt, gravity, &attached);
    }

    pub(crate) fn tick_with(&mut self, dt: f64, dispatch: impl FnOnce(&mut World)) {
        if !self.begun {
            self.begin_play();
        }
        self.frame += 1;
        self.delta_seconds = dt;
        self.time += dt;
        let ids = self.actor_ids();
        for &id in &ids {
            let start = self.world_transform(id);
            if let Some(actor) = self.raw_mut(id) {
                actor.frame_start = start;
            }
        }
        dispatch(self);
        let ids = self.actor_ids();
        crate::input::process_players(self, dt);
        let (order, groups) = self.tick_schedule(&ids);
        self.ticking = Some(TickGroup::PrePhysics);
        self.run_tick_group(&order, &groups, TickGroup::PrePhysics, dt);
        self.run_spawned_this_frame(TickGroup::PrePhysics, dt);
        crate::physics::step_bodies(self, dt);
        // A simulated body the step carried below `KillZ` is destroyed at once,
        // in the same frame (`killz_movers.ues` `BSphere`, `BBox`), not on the
        // next frame as a movement component's actor is.
        for id in self.actor_ids() {
            if self
                .component::<crate::physics::RigidBodyComponent>(id)
                .is_some()
            {
                self.check_still_in_world(id);
            }
        }
        self.run_after_physics(&ids, dt);
        self.update_overlaps();
        for group in [TickGroup::DuringPhysics, TickGroup::PostPhysics] {
            self.ticking = Some(group);
            self.run_tick_group(&order, &groups, group, dt);
            self.run_spawned_this_frame(group, dt);
        }
        self.tick_timers(dt);
        self.tick_particles(dt);
        self.presentation.tick_sounds(dt);
        self.ticking = Some(TickGroup::PostUpdateWork);
        self.run_tick_group(&order, &groups, TickGroup::PostUpdateWork, dt);
        self.run_spawned_this_frame(TickGroup::PostUpdateWork, dt);
        self.ticking = None;
        crate::skeleton::tick(self, dt);
        for id in self.actor_ids() {
            if let Some(actor) = self.raw_mut(id) {
                actor.spawned_during = None;
            }
        }
        for &id in &ids {
            let expired = match self.actor_mut(id) {
                Some(a) if a.life_span > 0.0 => {
                    a.life_span -= dt;
                    a.life_span <= 1e-9
                }
                Some(_) => false,
                None => continue,
            };
            if expired {
                self.destroy_with_reason(id, EndPlayReason::Destroyed, "LifeSpanExpired");
            }
        }
        self.collect_garbage();
    }

    // ---- inspection ----------------------------------------------------

    /// One compact JSON line with every actor's world location and rotation,
    /// for recording a run frame by frame and comparing it with another.
    pub fn frame_json(&self) -> String {
        self.frame_json_with(None)
    }

    /// `frame_json` plus `"events"`: the overlap and hit events logged from
    /// index `first` of `events` on, as Unreal's `OnActorBeginOverlap`,
    /// `OnActorEndOverlap` and `OnActorHit` report them
    /// (`"BeginOverlap A B"`, `"EndOverlap A B"`, `"Hit A B"`), and the requests
    /// and results of AI moves (`"MoveRequest Pawn RequestSuccessful"`,
    /// `"MoveCompleted Pawn Success"`).
    pub fn frame_json_since(&self, first: usize) -> String {
        self.frame_json_with(Some(first))
    }

    fn frame_json_with(&self, first_event: Option<usize>) -> String {
        let actors: Vec<String> = self
            .actor_ids()
            .into_iter()
            .filter_map(|id| {
                let actor = self.raw(id)?;
                // Controllers have no place in the world worth recording.
                if self.class_is_a(&actor.class, "Controller") {
                    return None;
                }
                let t = self.world_transform(id);
                let r = t.rotation.rotator();
                Some(format!(
                    "{}:{{\"loc\":{},\"rot\":[{},{},{}]}}",
                    json_str(&actor.name),
                    t.translation.to_json(),
                    num(r.pitch),
                    num(r.yaw),
                    num(r.roll)
                ))
            })
            .collect();
        // Named shapes follow the actors, as `Actor.Name`.
        let shapes = self.actor_ids().into_iter().flat_map(|id| {
            let owner = self.actor_name(id);
            self.shapes(id)
                .into_iter()
                .filter(|(s, _)| !s.name.is_empty())
                .filter_map(move |(s, t)| {
                    let t = t?;
                    let r = t.rotation.rotator();
                    Some(format!(
                        "{}:{{\"loc\":{},\"rot\":[{},{},{}]}}",
                        json_str(&format!("{owner}.{}", s.name)),
                        t.translation.to_json(),
                        num(r.pitch),
                        num(r.yaw),
                        num(r.roll)
                    ))
                })
                .collect::<Vec<_>>()
        });
        let cameras = crate::camera::camera_entries(self);
        let actors: Vec<String> = actors.into_iter().chain(shapes).chain(cameras).collect();
        let events = first_event.map_or(String::new(), |first| {
            let listed: Vec<String> = self
                .events
                .get(first..)
                .unwrap_or_default()
                .iter()
                .filter(|e| {
                    let kind = e.message.split(' ').next().unwrap_or("");
                    matches!(
                        kind,
                        "BeginOverlap"
                            | "EndOverlap"
                            | "Hit"
                            | "MoveRequest"
                            | "MoveCompleted"
                            | "ConstraintBroken"
                            | "TakeAnyDamage"
                            | "TakePointDamage"
                            | "TakeRadialDamage"
                            | "BPCall"
                            | "TagValid"
                            | "TagMatch"
                            | "TagCheck"
                            | "TagList"
                            | "MatchState"
                            | "Possess"
                            | "UnPossess"
                            | "ElapsedTime"
                            | "FindPlayerStart"
                            | "BeginPlay"
                            | "Tick"
                            | "BTActive"
                            | "BTLog"
                            | "ServiceTick"
                            | "TargetPerceptionUpdated"
                            | "NetSpawn"
                            | "OnRep"
                            | "RPC"
                            | "RPCDropped"
                            | "Attr"
                            | "GASTags"
                            | "EffectApplied"
                            | "EffectRemoved"
                            | "AbilityActivated"
                            | "AbilityEnded"
                            | "AbilityFailed"
                            | "GameplayEvent"
                            | "MontageStarted"
                            | "MontageBlendedIn"
                            | "MontageBlendingOut"
                            | "MontageEnded"
                            | "AnimNotify"
                            | "AnimNotifyBegin"
                            | "AnimNotifyEnd"
                    )
                })
                .map(|e| json_str(&e.message))
                .collect();
            format!(",\"events\":[{}]", listed.join(","))
        });
        let mut extra = String::new();
        if let Some(view) = self.player_view() {
            extra.push_str(&format!(",\"view\":{}", view.to_json()));
        }
        if !self.hud.is_empty() {
            extra.push_str(&format!(",\"hud\":{}", json_str(&self.hud)));
        }
        format!(
            "{{\"frame\":{},\"time\":{},\"actors\":{{{}}}{}{}}}",
            self.frame,
            num(self.time),
            actors.join(","),
            events,
            extra
        )
    }

    /// The whole world state as JSON (world-space transforms, rotation as pitch/yaw/roll).
    /// Numbers are rounded to 1e-4.
    pub fn to_json(&self) -> String {
        self.serialize(true)
    }

    /// Like `to_json`, but without transient actors, for `load_json` to read back.
    pub fn save_json(&self) -> String {
        self.serialize(false)
    }

    fn serialize(&self, include_transient: bool) -> String {
        let props = |list: Vec<(&'static str, Value)>| -> String {
            let items: Vec<String> = list
                .iter()
                .map(|(k, v)| match (k, v) {
                    // A triangle mesh's corners are kept for `save`; to look at
                    // (`dump`, `inspect`), a long list is only counted.
                    (&"MeshTriangles", Value::Str(soup))
                        if include_transient && soup.len() > 600 =>
                    {
                        let n = soup.split(';').count() / 3;
                        format!("{}:{}", json_str(k), json_str(&format!("{n} triangles")))
                    }
                    _ => format!("{}:{}", json_str(k), v.to_json()),
                })
                .collect();
            format!("{{{}}}", items.join(","))
        };
        let saved = |a: &Actor| include_transient || !a.transient;
        let mut actors = Vec::new();
        for id in self.actor_ids() {
            let Some(a) = self.raw(id).filter(|a| saved(a)) else {
                continue;
            };
            let t = self.world_transform(id);
            let r = t.rotation.rotator();
            let components: Vec<String> = a
                .components
                .iter()
                .flatten()
                .map(|c| {
                    format!(
                        "{{\"type\":{},\"properties\":{}}}",
                        json_str(c.type_name()),
                        props(c.properties())
                    )
                })
                .collect();
            let parent = match a.parent.and_then(|p| self.raw(p)).filter(|p| saved(p)) {
                Some(p) => json_str(&p.name),
                None => "null".to_string(),
            };
            let tags: Vec<String> = a.tags.iter().map(|t| json_str(t)).collect();
            // Only actors with gameplay tags list them, so other scenes read as before.
            let gameplay_tags = if a.gameplay_tags.is_empty() {
                String::new()
            } else {
                let names: Vec<String> =
                    a.gameplay_tags.iter().map(|t| json_str(t.name())).collect();
                format!(",\"gameplay_tags\":[{}]", names.join(","))
            };
            let prerequisites: Vec<String> = self
                .tick_prerequisites(id)
                .into_iter()
                .filter_map(|p| self.raw(p).filter(|p| saved(p)))
                .map(|p| json_str(&p.name))
                .collect();
            let gameplay_tags = if prerequisites.is_empty() {
                gameplay_tags
            } else {
                format!(
                    "{gameplay_tags},\"tick_prerequisites\":[{}]",
                    prerequisites.join(",")
                )
            };
            actors.push(format!(
                "    {{\"name\":{},\"class\":{},\"location\":{},\"rotation\":[{},{},{}],\"scale\":{},\"parent\":{},\"tags\":[{}]{},\"life_span\":{},\"properties\":{},\"components\":[{}]}}",
                json_str(&a.name),
                json_str(&a.class),
                t.translation.to_json(),
                num(r.pitch),
                num(r.yaw),
                num(r.roll),
                t.scale.to_json(),
                parent,
                tags.join(","),
                gameplay_tags,
                num(a.life_span),
                props(a.behavior.as_ref().map(|b| b.properties()).unwrap_or_default()),
                components.join(",")
            ));
        }
        let game_mode = match &self.settings.game_mode_class {
            Some(class) => json_str(class),
            None => "null".to_string(),
        };
        // Settings beyond the original four are written only when they are not the defaults.
        let mut extra = String::new();
        if !self.gameplay_tag_registry.is_empty() {
            let names: Vec<String> = self
                .gameplay_tag_registry
                .explicit_tags()
                .iter()
                .map(|t| json_str(t))
                .collect();
            extra.push_str(&format!(",\"gameplay_tags\":[{}]", names.join(",")));
        }
        if self.settings.delayed_start {
            extra.push_str(",\"delayed_start\":true");
        }
        if self.settings.seed != 0 {
            extra.push_str(&format!(",\"seed\":{}", self.settings.seed));
        }
        // On-screen widgets, for an agent inspecting what the player sees.
        let widgets = if include_transient && !self.presentation.widgets.is_empty() {
            format!(",\n  \"widgets\":{}", self.presentation.widgets_json())
        } else {
            String::new()
        };
        format!(
            "{{\n  \"frame\":{},\n  \"time\":{},\n  \"settings\":{{\"gravity_z\":{},\"kill_z\":{},\"game_mode\":{},\"default_pawn_class\":{}{}}},\n  \"actors\":[\n{}\n  ]{}\n}}",
            self.frame,
            num(self.time),
            num(self.settings.gravity_z),
            num(self.settings.kill_z),
            game_mode,
            json_str(&self.settings.default_pawn_class),
            extra,
            actors.join(",\n"),
            widgets
        )
    }

    /// Adds the actors of a `save_json` document to this world and adopts its
    /// settings. Only allowed before play begins. Nothing is added on error.
    /// Returns the number of actors loaded.
    pub fn load_json(&mut self, text: &str) -> Result<usize, String> {
        if self.begun {
            return Err("a scene can only be loaded before play begins".to_string());
        }
        let doc = Json::parse(text)?;
        let actors = doc
            .get("actors")
            .and_then(Json::as_array)
            .ok_or("scene has no 'actors' array")?;
        let mut settings = self.settings.clone();
        if let Some(s) = doc.get("settings") {
            if let Some(g) = s.get("gravity_z").and_then(Json::as_f64) {
                settings.gravity_z = g;
            }
            if let Some(k) = s.get("kill_z").and_then(Json::as_f64) {
                settings.kill_z = k;
            }
            if let Some(class) = s.get("game_mode").and_then(Json::as_str) {
                if !self.class_is_a(class, "GameModeBase") {
                    return Err(format!("'{class}' is not a GameModeBase class"));
                }
                settings.game_mode_class = Some(class.to_string());
            }
            if let Some(class) = s.get("default_pawn_class").and_then(Json::as_str) {
                if !self.class_is_a(class, "Actor") {
                    return Err(format!("unknown class '{class}'"));
                }
                settings.default_pawn_class = class.to_string();
            }
            if let Some(seed) = s.get("seed").and_then(Json::as_f64) {
                if seed < 0.0 || seed.fract() != 0.0 || seed > 9.007_199_254_740_992e15 {
                    return Err("'seed' must be a whole number from 0".to_string());
                }
                settings.seed = seed as u64;
            }
            if let Some(d) = s.get("delayed_start") {
                settings.delayed_start = match d {
                    Json::Bool(b) => *b,
                    _ => return Err("'delayed_start' must be true or false".to_string()),
                };
            }
        }
        let mut registry = self.gameplay_tag_registry.clone();
        for tag in doc
            .get("settings")
            .and_then(|s| s.get("gameplay_tags"))
            .and_then(Json::as_array)
            .unwrap_or(&[])
        {
            registry.register(tag.as_str().ok_or("gameplay tags must be strings")?)?;
        }
        let registry_before = std::mem::replace(&mut self.gameplay_tag_registry, registry);
        let mut spawned = Vec::new();
        let result = self.load_actors(actors, &mut spawned);
        if let Err(e) = result {
            for &id in &spawned {
                if let Some(actor) = self.raw_mut(id) {
                    actor.pending_kill = true;
                }
            }
            self.collect_garbage();
            self.gameplay_tag_registry = registry_before;
            return Err(e);
        }
        if settings.seed != self.settings.seed {
            self.random = crate::random::RandomStream::new(settings.seed);
        }
        self.settings = settings;
        Ok(spawned.len())
    }

    fn load_actors(&mut self, actors: &[Json], spawned: &mut Vec<ActorId>) -> Result<(), String> {
        let vec3 = |actor: &Json, key: &str, default: Vector| -> Result<Vector, String> {
            match actor.get(key) {
                None => Ok(default),
                Some(j) => match Value::from_json(j) {
                    Some(Value::Vector(v)) => Ok(v),
                    _ => Err(format!("actor field '{key}' must be [x,y,z]")),
                },
            }
        };
        let mut by_name: HashMap<&str, ActorId> = HashMap::new();
        let mut parents: Vec<(ActorId, &str)> = Vec::new();
        let mut prerequisites: Vec<(ActorId, &str)> = Vec::new();
        for json in actors {
            let class = json
                .get("class")
                .and_then(Json::as_str)
                .ok_or("actor has no 'class'")?;
            let name = json.get("name").and_then(Json::as_str);
            let rotation = vec3(json, "rotation", Vector::ZERO)?;
            let scale = vec3(json, "scale", Vector::ONE)?;
            if scale.x == 0.0 || scale.y == 0.0 || scale.z == 0.0 {
                return Err("actor scale components must be non-zero".to_string());
            }
            let transform = Transform::new(
                Rotator::new(rotation.x, rotation.y, rotation.z),
                vec3(json, "location", Vector::ZERO)?,
                scale,
            );
            let id = self.spawn(class, transform, name)?;
            spawned.push(id);
            if let Some(name) = name {
                by_name.insert(name, id);
            }
            if let Some(parent) = json.get("parent").and_then(Json::as_str) {
                parents.push((id, parent));
            }
            for p in json
                .get("tick_prerequisites")
                .and_then(Json::as_array)
                .unwrap_or(&[])
            {
                prerequisites.push((id, p.as_str().ok_or("tick prerequisites must be names")?));
            }
            let components = self.load_components(json)?;
            let label = self.actor_name(id);
            let actor = self.raw_mut(id).ok_or("actor vanished while loading")?;
            // Saved components replace the ones construction added, so none are duplicated.
            actor.components = components;
            actor.life_span = json
                .get("life_span")
                .and_then(Json::as_f64)
                .unwrap_or(0.0)
                .max(0.0);
            actor.tags = json
                .get("tags")
                .and_then(Json::as_array)
                .unwrap_or(&[])
                .iter()
                .filter_map(|t| t.as_str().map(str::to_string))
                .collect();
            let mut gameplay_tags = GameplayTagContainer::new();
            for tag in json
                .get("gameplay_tags")
                .and_then(Json::as_array)
                .unwrap_or(&[])
            {
                let name = tag.as_str().ok_or("gameplay tags must be strings")?;
                gameplay_tags.add_tag(crate::tags::request(name, &self.gameplay_tag_registry)?);
            }
            let actor = self.raw_mut(id).ok_or("actor vanished while loading")?;
            actor.gameplay_tags = gameplay_tags;
            for (key, value) in json
                .get("properties")
                .and_then(Json::as_object)
                .unwrap_or(&[])
            {
                let set = Value::from_json(value).is_some_and(|v| self.set_property(id, key, &v));
                if !set {
                    return Err(format!("cannot set property '{key}' on actor '{label}'"));
                }
            }
        }
        for (child, parent) in parents {
            let parent_id = by_name
                .get(parent)
                .copied()
                .ok_or_else(|| format!("parent '{parent}' is not in the scene"))?;
            if !self.attach(child, parent_id) {
                return Err(format!("attaching to '{parent}' would create a cycle"));
            }
        }
        for (id, name) in prerequisites {
            let p = by_name
                .get(name)
                .copied()
                .ok_or_else(|| format!("tick prerequisite '{name}' is not in the scene"))?;
            if !self.add_tick_prerequisite_actor(id, p) {
                return Err(format!("tick prerequisite '{name}' would create a cycle"));
            }
        }
        Ok(())
    }

    fn load_components(&self, actor: &Json) -> Result<Vec<Option<Box<dyn Component>>>, String> {
        let mut components = Vec::new();
        for json in actor
            .get("components")
            .and_then(Json::as_array)
            .unwrap_or(&[])
        {
            let kind = json
                .get("type")
                .and_then(Json::as_str)
                .ok_or("component has no 'type'")?;
            let factory = self
                .component_types
                .get(kind)
                .ok_or_else(|| format!("unknown component type '{kind}'"))?;
            let mut component = factory();
            for (key, value) in json
                .get("properties")
                .and_then(Json::as_object)
                .unwrap_or(&[])
            {
                let set = Value::from_json(value).is_some_and(|v| component.set_property(key, &v));
                if !set {
                    return Err(format!("cannot set property '{key}' on a {kind}"));
                }
            }
            components.push(Some(component));
        }
        Ok(components)
    }
}
