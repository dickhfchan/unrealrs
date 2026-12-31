//! Unreal's replication model, headless: a server world and client worlds in
//! one process, joined by an in-memory net driver with latency and packet loss.
//! Not wire-compatible with Unreal; only the documented rules are modelled.
//!
//! From Unreal's public networking documentation (Networking Overview, Actor
//! Role and RemoteRole, Property Replication, Remote Procedure Calls, Actor
//! Relevancy and Priority, Actor Network Dormancy, `FRepMovement` and
//! `UCharacterMovementComponent` API pages); nothing here was recorded in
//! Unreal:
//!
//! - Roles. The server has authority over every actor (`ROLE_Authority`).
//!   A replicated actor (`bReplicates`) is spawned on each client it is
//!   relevant to as a `ROLE_SimulatedProxy`, or a `ROLE_AutonomousProxy` on
//!   the client that owns it when it is a pawn or that client's player
//!   controller; its `RemoteRole` there is `ROLE_Authority`. An actor a
//!   client spawns itself is that client's authority, with no remote role.
//! - Ownership. An actor's `Owner` chain ending at the player controller of a
//!   connection makes that connection its owner; a player controller owns
//!   itself.
//! - Properties replicate from server to clients when they change, subject to
//!   their condition (`COND_InitialOnly`, `COND_OwnerOnly`, `COND_SkipOwner`,
//!   `COND_SimulatedOnly`, `COND_AutonomousOnly`, `COND_InitialOrOwner`), at
//!   most `NetUpdateFrequency` times a second. A RepNotify runs on the client
//!   after the new values are in, when the value differs from the client's
//!   (or always, with `REPNOTIFY_Always`); for a newly replicated actor before
//!   its BeginPlay. Property updates are unreliable: a lost one is sent again
//!   with the then current values.
//! - Movement (`bReplicateMovement`): location, rotation and velocity, with
//!   `FRepMovement`'s default quantization (whole centimetres, whole cm/s,
//!   rotation in byte components). A simulated proxy is smoothed: it moves
//!   with the replicated velocity and the error between where it was and
//!   where it was told to be fades over `NetworkSimulatedSmoothLocationTime`
//!   (0.1 s), or is snapped beyond `NetworkNoSmoothUpdateDistance` (384 cm).
//! - RPCs: `Server` (called on the owning client, runs on the server; on a
//!   client that does not own the actor it is dropped with Unreal's warning),
//!   `Client` (called on the server, runs on the owning client; on the server
//!   if no client owns it) and `NetMulticast` (called on the server, runs on
//!   the server and every client the actor is open on). Called where they
//!   would run, they run locally. Reliable RPCs arrive once and in order;
//!   unreliable ones are lost with their packet.
//! - Relevancy, in the documented order: `bAlwaysRelevant`; owned by the
//!   viewer's controller, or being it or its pawn; `bOnlyRelevantToOwner`;
//!   `bNetUseOwnerRelevancy` and attachment take the owner's or parent's;
//!   else within `NetCullDistanceSquared` of the viewer (the connection's
//!   pawn, or its controller). An actor irrelevant for `RelevantTimeout`
//!   (5 s) is destroyed on that client, and spawned again when relevant.
//!   `NetPriority` orders the actors in an update (there is no bandwidth limit).
//! - Dormancy: `DORM_DormantAll` and `DORM_Initial` actors send no updates
//!   (and are not closed for irrelevance) until `FlushNetDormancy`.
//!
//! Each frame: the server receives what has arrived, ticks, runs its local
//! RPCs and sends to each client; then each client receives, ticks, smooths
//! its proxies and sends its server RPCs. A packet is lost with the given
//! probability, drawn from a seeded generator, so a run is repeatable. A
//! sender learns of a loss one round trip later and sends reliable data
//! again then.

use std::collections::{BTreeMap, HashMap};

use unrealrs_core::{json_str, Rotator, Transform, Value, Vector};

use crate::collision::{CollisionResponse, Shape};
use crate::gameplay::{CharacterMovementComponent, ObjectType, ShapeComponent};
use crate::world::{ActorId, Behavior, World};

/// `NetDriver`'s `RelevantTimeout`: seconds an actor may be irrelevant to a
/// client before its channel closes and the client destroys it.
pub const RELEVANT_TIMEOUT: f64 = 5.0;
/// `AActor::NetCullDistanceSquared`'s default (150 m).
pub const DEFAULT_NET_CULL_DISTANCE_SQUARED: f64 = 225_000_000.0;
/// `UCharacterMovementComponent::NetworkSimulatedSmoothLocationTime`'s default.
pub const DEFAULT_SMOOTH_LOCATION_TIME: f64 = 0.1;
/// `UCharacterMovementComponent::NetworkNoSmoothUpdateDistance`'s default:
/// errors larger than this are snapped, not smoothed.
pub const NO_SMOOTH_UPDATE_DISTANCE: f64 = 384.0;

const EPS: f64 = 1e-9;

/// `ENetRole`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum NetRole {
    None,
    SimulatedProxy,
    AutonomousProxy,
    Authority,
}

impl NetRole {
    /// Unreal's name, `ROLE_...`.
    pub fn name(self) -> &'static str {
        match self {
            NetRole::None => "ROLE_None",
            NetRole::SimulatedProxy => "ROLE_SimulatedProxy",
            NetRole::AutonomousProxy => "ROLE_AutonomousProxy",
            NetRole::Authority => "ROLE_Authority",
        }
    }
}

/// `ENetMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetMode {
    Standalone,
    DedicatedServer,
    Client,
}

impl NetMode {
    /// Unreal's name, `NM_...`.
    pub fn name(self) -> &'static str {
        match self {
            NetMode::Standalone => "NM_Standalone",
            NetMode::DedicatedServer => "NM_DedicatedServer",
            NetMode::Client => "NM_Client",
        }
    }
}

/// `ELifetimeCondition`: who a replicated property is sent to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepCondition {
    None,
    InitialOnly,
    OwnerOnly,
    SkipOwner,
    SimulatedOnly,
    AutonomousOnly,
    InitialOrOwner,
    Never,
}

impl RepCondition {
    fn passes(self, initial: bool, owner: bool, role: NetRole) -> bool {
        match self {
            RepCondition::None => true,
            RepCondition::InitialOnly => initial,
            RepCondition::OwnerOnly => owner,
            RepCondition::SkipOwner => !owner,
            RepCondition::SimulatedOnly => role == NetRole::SimulatedProxy,
            RepCondition::AutonomousOnly => role == NetRole::AutonomousProxy,
            RepCondition::InitialOrOwner => initial || owner,
            RepCondition::Never => false,
        }
    }
}

/// One replicated property (`DOREPLIFETIME_CONDITION_NOTIFY`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RepProperty {
    /// The reflected property's name (see `properties!`).
    pub name: &'static str,
    pub condition: RepCondition,
    /// Whether it has a RepNotify (`ReplicatedUsing`): `Behavior::on_rep`.
    pub notify: bool,
    /// `REPNOTIFY_Always`: notify even when the value did not change.
    pub notify_always: bool,
}

impl RepProperty {
    /// `Replicated`, sent to everyone, without a notify.
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            condition: RepCondition::None,
            notify: false,
            notify_always: false,
        }
    }
    /// With a lifetime condition.
    pub const fn condition(mut self, condition: RepCondition) -> Self {
        self.condition = condition;
        self
    }
    /// `ReplicatedUsing`: `on_rep` runs when it changes.
    pub const fn notify(mut self) -> Self {
        self.notify = true;
        self
    }
    /// `ReplicatedUsing` with `REPNOTIFY_Always`.
    pub const fn notify_always(mut self) -> Self {
        self.notify = true;
        self.notify_always = true;
        self
    }
}

/// Where an RPC runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RpcKind {
    Server,
    Client,
    NetMulticast,
}

/// An RPC a class declares (`UFUNCTION(Server, Reliable)` and so on).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RpcDecl {
    pub name: &'static str,
    pub kind: RpcKind,
    pub reliable: bool,
}

impl RpcDecl {
    pub const fn new(name: &'static str, kind: RpcKind, reliable: bool) -> Self {
        Self {
            name,
            kind,
            reliable,
        }
    }
}

/// RPCs every actor has, so scripts can use them: `ServerInput x,y,z` sets
/// a character's `walk=` input on the server (unreliable, as movement input
/// is), and the `...Log` ones only log that they ran.
const BUILTIN_RPCS: [RpcDecl; 7] = [
    RpcDecl::new("ServerInput", RpcKind::Server, false),
    RpcDecl::new("ServerLog", RpcKind::Server, true),
    RpcDecl::new("ServerLogUnreliable", RpcKind::Server, false),
    RpcDecl::new("ClientLog", RpcKind::Client, true),
    RpcDecl::new("ClientLogUnreliable", RpcKind::Client, false),
    RpcDecl::new("MulticastLog", RpcKind::NetMulticast, true),
    RpcDecl::new("MulticastLogUnreliable", RpcKind::NetMulticast, false),
];

/// `ENetDormancy` (without `DORM_DormantPartial`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dormancy {
    Never,
    Awake,
    DormantAll,
    Initial,
}

impl Dormancy {
    fn parse(text: &str) -> Option<Self> {
        let t = text.strip_prefix("DORM_").unwrap_or(text);
        Some(match t.to_ascii_lowercase().as_str() {
            "never" => Dormancy::Never,
            "awake" => Dormancy::Awake,
            "dormantall" => Dormancy::DormantAll,
            "initial" => Dormancy::Initial,
            _ => return None,
        })
    }
    fn dormant(self) -> bool {
        matches!(self, Dormancy::DormantAll | Dormancy::Initial)
    }
}

/// An actor's replication settings, by their `AActor` names.
#[derive(Clone, Debug, PartialEq)]
pub struct NetSettings {
    /// `bReplicates`.
    pub replicates: bool,
    /// `bReplicateMovement`.
    pub replicate_movement: bool,
    /// `bAlwaysRelevant`.
    pub always_relevant: bool,
    /// `bOnlyRelevantToOwner`.
    pub only_relevant_to_owner: bool,
    /// `bNetUseOwnerRelevancy`.
    pub use_owner_relevancy: bool,
    /// `NetCullDistanceSquared`, cm².
    pub cull_distance_squared: f64,
    /// `NetUpdateFrequency`, updates a second.
    pub update_frequency: f64,
    /// `NetPriority`.
    pub priority: f64,
    /// `NetDormancy`.
    pub dormancy: Dormancy,
}

impl NetSettings {
    /// The defaults for a class: pawns, player controllers, player states,
    /// game states and `ReplicatedActor` replicate; pawns their movement too;
    /// a player controller only to its owner; player and game states always.
    pub fn for_class(world: &World, class: &str) -> Self {
        let is = |c: &str| world.class_is_a(class, c);
        let pawn = is("Pawn");
        let pc = is("PlayerController");
        let state = is("PlayerState") || is("GameStateBase");
        let replicated = is("ReplicatedActor");
        Self {
            replicates: pawn || pc || state || replicated,
            replicate_movement: pawn || replicated,
            always_relevant: state,
            only_relevant_to_owner: pc,
            use_owner_relevancy: false,
            cull_distance_squared: DEFAULT_NET_CULL_DISTANCE_SQUARED,
            update_frequency: if is("PlayerState") { 1.0 } else { 100.0 },
            priority: if pawn || pc { 3.0 } else { 1.0 },
            dormancy: Dormancy::Awake,
        }
    }
}

/// Movement as `FRepMovement` carries it, quantized.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Movement {
    location: Vector,
    rotation: Rotator,
    velocity: Vector,
}

impl Movement {
    fn quantized(location: Vector, rotation: Rotator, velocity: Vector) -> Self {
        let whole = |v: Vector| Vector::new(v.x.round(), v.y.round(), v.z.round());
        let byte = |deg: f64| {
            let b = (deg * 256.0 / 360.0).round().rem_euclid(256.0);
            b * 360.0 / 256.0
        };
        Self {
            location: whole(location),
            rotation: Rotator::new(
                byte(rotation.pitch),
                byte(rotation.yaw),
                byte(rotation.roll),
            ),
            velocity: whole(velocity),
        }
    }
}

/// A client's smoothing of a simulated proxy toward its replicated movement.
#[derive(Clone, Copy, Debug)]
struct Smooth {
    base: Vector,
    velocity: Vector,
    offset: Vector,
    received: f64,
}

/// One actor's replication state in one world.
#[derive(Clone, Debug)]
struct ActorNet {
    settings: NetSettings,
    /// Its role in this world (on a client, as replicated).
    role: NetRole,
    owner: Option<ActorId>,
    /// Its network id, on a client for a replicated actor.
    net_id: Option<u32>,
    /// `FlushNetDormancy` asked for one more update.
    flush: bool,
    smooth: Option<Smooth>,
    /// On the server, the time stamp of the owning client's last move.
    ack: Option<f64>,
}

/// A copy of a shape, sent with an actor's spawn so the client's copy collides alike.
#[derive(Clone, Debug)]
struct ShapeSnapshot {
    shape: Shape,
    relative: Transform,
    response: CollisionResponse,
    name: String,
    attach_parent: String,
    object_type: Option<ObjectType>,
    channel_responses: Vec<(crate::collision::Channel, CollisionResponse)>,
}

/// What a client applies to an actor it spawns for a replicated one.
#[derive(Clone, Debug)]
struct PendingSpawn {
    net_id: u32,
    role: NetRole,
    owner: Option<ActorId>,
    settings: NetSettings,
    shapes: Vec<ShapeSnapshot>,
    props: Vec<(String, Value)>,
    movement: Option<Movement>,
    player_controller: bool,
    /// The client time it is taken in at (the frame starting).
    received: f64,
    /// A character's movement settings (its `CharacterMovementComponent`'s
    /// properties), for a client that predicts it.
    character: Option<Vec<(&'static str, Value)>>,
}

/// A call waiting for the net driver to route or run it.
#[derive(Clone, Debug)]
struct RpcCall {
    actor: ActorId,
    decl: RpcDecl,
    function: String,
    args: Vec<Value>,
}

/// A world's replication state (part of `World`).
#[derive(Debug)]
pub(crate) struct WorldNet {
    mode: NetMode,
    actors: BTreeMap<ActorId, ActorNet>,
    outbox: Vec<RpcCall>,
    pending: Option<PendingSpawn>,
    /// On the server, each client's player controller.
    connections: Vec<ActorId>,
    /// On a client, its own player controller.
    local_controller: Option<ActorId>,
}

impl Default for WorldNet {
    fn default() -> Self {
        Self {
            mode: NetMode::Standalone,
            actors: BTreeMap::new(),
            outbox: Vec::new(),
            pending: None,
            connections: Vec::new(),
            local_controller: None,
        }
    }
}

// ---- queries and settings --------------------------------------------------

/// `GetNetMode`.
pub fn net_mode(world: &World) -> NetMode {
    world.net.mode
}

/// The actor's replication settings (its class's defaults until changed).
pub fn settings(world: &World, id: ActorId) -> NetSettings {
    match world.net.actors.get(&id) {
        Some(a) => a.settings.clone(),
        None => world
            .actor(id)
            .map(|a| NetSettings::for_class(world, &a.class))
            .unwrap_or_else(|| NetSettings::for_class(world, "Actor")),
    }
}

fn entry(world: &mut World, id: ActorId) -> Option<&mut ActorNet> {
    if !world.is_valid(id) {
        return None;
    }
    if !world.net.actors.contains_key(&id) {
        let settings = settings(world, id);
        world.net.actors.insert(
            id,
            ActorNet {
                settings,
                role: NetRole::Authority,
                owner: None,
                net_id: None,
                flush: false,
                smooth: None,
                ack: None,
            },
        );
    }
    world.net.actors.get_mut(&id)
}

/// The actor's replication settings, to change; `None` for an invalid actor.
pub fn settings_mut(world: &mut World, id: ActorId) -> Option<&mut NetSettings> {
    entry(world, id).map(|a| &mut a.settings)
}

/// `GetLocalRole`.
pub fn role(world: &World, id: ActorId) -> NetRole {
    world
        .net
        .actors
        .get(&id)
        .map_or(NetRole::Authority, |a| a.role)
}

/// `GetRemoteRole`.
pub fn remote_role(world: &World, id: ActorId) -> NetRole {
    if world.net.mode == NetMode::Client {
        return match world.net.actors.get(&id) {
            Some(a) if a.net_id.is_some() => NetRole::Authority,
            _ => NetRole::None,
        };
    }
    server_remote_role(world, id)
}

fn server_remote_role(world: &World, id: ActorId) -> NetRole {
    if !settings(world, id).replicates {
        return NetRole::None;
    }
    let owned = owning_controller(world, id).is_some();
    let controlled = world.class_of_is_a(id, "Pawn") || world.class_of_is_a(id, "PlayerController");
    if owned && controlled {
        NetRole::AutonomousProxy
    } else {
        NetRole::SimulatedProxy
    }
}

/// `HasAuthority`.
pub fn has_authority(world: &World, id: ActorId) -> bool {
    role(world, id) == NetRole::Authority
}

/// `GetOwner`.
pub fn owner(world: &World, id: ActorId) -> Option<ActorId> {
    world
        .net
        .actors
        .get(&id)
        .and_then(|a| a.owner)
        .filter(|&o| world.is_valid(o))
}

/// `SetOwner`. A pawn owned by a client's player controller is that
/// client's autonomous proxy.
pub fn set_owner(world: &mut World, id: ActorId, new_owner: Option<ActorId>) {
    if let Some(a) = entry(world, id) {
        a.owner = new_owner;
    }
}

/// The player controller of a connection (`client` counts from 0), on the server.
pub fn connection_controller(world: &World, client: usize) -> Option<ActorId> {
    world.net.connections.get(client).copied()
}

/// On a client, its own player controller.
pub fn local_controller(world: &World) -> Option<ActorId> {
    world.net.local_controller
}

/// The connection's (server) or this client's (client) player controller at
/// the end of the actor's owner chain.
fn owning_controller(world: &World, id: ActorId) -> Option<ActorId> {
    let mut current = Some(id);
    for _ in 0..64 {
        let c = current?;
        if world.net.connections.contains(&c) || world.net.local_controller == Some(c) {
            return Some(c);
        }
        current = owner(world, c);
    }
    None
}

/// The client (from 0) whose connection owns the actor, on the server.
pub fn owning_connection(world: &World, id: ActorId) -> Option<usize> {
    let pc = owning_controller(world, id)?;
    world.net.connections.iter().position(|&c| c == pc)
}

/// On a client, whether this client owns the actor.
pub fn is_owned_locally(world: &World, id: ActorId) -> bool {
    world.net.local_controller.is_some() && owning_controller(world, id).is_some()
}

/// `FlushNetDormancy`: a dormant actor sends one more update.
pub fn flush_dormancy(world: &mut World, id: ActorId) {
    if let Some(a) = entry(world, id) {
        a.flush = true;
    }
}

/// `SetNetDormancy`.
pub fn set_dormancy(world: &mut World, id: ActorId, dormancy: Dormancy) {
    if let Some(s) = settings_mut(world, id) {
        s.dormancy = dormancy;
    }
}

// ---- RPCs ------------------------------------------------------------------

fn find_rpc(world: &World, id: ActorId, function: &str) -> Option<RpcDecl> {
    let declared = world.behavior_dyn(id).map(|b| b.rpcs()).unwrap_or_default();
    declared
        .into_iter()
        .chain(BUILTIN_RPCS)
        .find(|d| d.name.eq_ignore_ascii_case(function))
}

/// Calls an RPC on an actor. It is routed (or run here) when the world's
/// net driver next updates, which for a standalone world is never: use
/// `run_local_rpcs` there. Errors if the actor has no such RPC.
pub fn call_rpc(
    world: &mut World,
    id: ActorId,
    function: &str,
    args: Vec<Value>,
) -> Result<(), String> {
    if !world.is_valid(id) {
        return Err("no such actor".into());
    }
    let decl = find_rpc(world, id, function)
        .ok_or_else(|| format!("'{}' has no RPC named '{function}'", world.actor_name(id)))?;
    world.net.outbox.push(RpcCall {
        actor: id,
        decl,
        function: decl.name.to_string(),
        args,
    });
    Ok(())
}

/// Calls an RPC by its declaration: for a behaviour calling its own RPC,
/// which is busy (taken out of the world) while it runs.
pub(crate) fn call_declared_rpc(world: &mut World, id: ActorId, decl: RpcDecl, args: Vec<Value>) {
    world.net.outbox.push(RpcCall {
        actor: id,
        decl,
        function: decl.name.to_string(),
        args,
    });
}

/// Runs every queued RPC here, as a standalone game does.
pub fn run_local_rpcs(world: &mut World) {
    for _ in 0..1000 {
        let calls = std::mem::take(&mut world.net.outbox);
        if calls.is_empty() {
            return;
        }
        for call in calls {
            execute_rpc(world, call.actor, &call.function, &call.args);
        }
    }
}

fn args_text(args: &[Value]) -> String {
    args.iter()
        .map(|a| match a {
            Value::Str(s) => s.clone(),
            other => other.to_json(),
        })
        .map(|s| format!(" {s}"))
        .collect()
}

/// Runs an RPC's implementation on this world's copy of the actor.
fn execute_rpc(world: &mut World, id: ActorId, function: &str, args: &[Value]) {
    if !world.is_valid(id) {
        return;
    }
    let name = world.actor_name(id);
    world.log(format!("RPC {name} {function}{}", args_text(args)));
    // A character its client predicts moves by the client's moves instead.
    let predicted = world.net.actors.get(&id).is_some_and(|a| a.ack.is_some());
    if function == "ServerInput" && !predicted {
        if let (Some(Value::Vector(v)), Some(cmc)) = (
            args.first(),
            world.component_mut::<CharacterMovementComponent>(id),
        ) {
            cmc.walk_input = *v;
        }
    }
    world.with_behavior(id, |b, w| b.rpc(id, function, args, w));
}

fn drop_rpc(world: &mut World, id: ActorId, function: &str) {
    // Unreal's warning for a Server RPC called on an actor the client does not own.
    let name = world.actor_name(id);
    world.log(format!(
        "RPCDropped No owning connection for actor {name}. Function {function} will not be processed."
    ));
}

/// Runs the world's queued RPCs that run here and returns those that go to
/// another world: on the server, Client and NetMulticast ones; on a client,
/// Server ones it owns.
fn route_outbox(world: &mut World) -> Vec<RpcCall> {
    let mut remote = Vec::new();
    for _ in 0..1000 {
        let calls = std::mem::take(&mut world.net.outbox);
        if calls.is_empty() {
            break;
        }
        for call in calls {
            let id = call.actor;
            if !world.is_valid(id) {
                continue;
            }
            let replicates = settings(world, id).replicates;
            match (world.net.mode, call.decl.kind) {
                (NetMode::Standalone, _)
                | (NetMode::Client, RpcKind::Client | RpcKind::NetMulticast) => {
                    execute_rpc(world, id, &call.function, &call.args);
                }
                (NetMode::DedicatedServer, RpcKind::Server) => {
                    execute_rpc(world, id, &call.function, &call.args);
                }
                (NetMode::DedicatedServer, RpcKind::Client) => {
                    if replicates && owning_connection(world, id).is_some() {
                        remote.push(call);
                    } else {
                        execute_rpc(world, id, &call.function, &call.args);
                    }
                }
                (NetMode::DedicatedServer, RpcKind::NetMulticast) => {
                    execute_rpc(world, id, &call.function, &call.args);
                    if replicates {
                        remote.push(call);
                    }
                }
                (NetMode::Client, RpcKind::Server) => {
                    let replicated = world
                        .net
                        .actors
                        .get(&id)
                        .is_some_and(|a| a.net_id.is_some());
                    if !replicated {
                        execute_rpc(world, id, &call.function, &call.args);
                    } else if is_owned_locally(world, id) {
                        remote.push(call);
                    } else {
                        drop_rpc(world, id, &call.function);
                    }
                }
            }
        }
    }
    remote
}

// ---- the built-in replicated class -------------------------------------------

/// `ReplicatedActor`: an actor with replicated properties for scripts:
/// `Health` (RepNotify), `Ammo` (owner only, RepNotify), `Team` (initial
/// only, RepNotify), `Score` (skip owner) and `Note` (not replicated).
#[derive(Default)]
pub struct ReplicatedActor {
    pub health: f64,
    pub ammo: i64,
    pub team: String,
    pub score: f64,
    pub note: String,
}

impl Behavior for ReplicatedActor {
    crate::properties! {
        "Health" => health,
        "Ammo" => ammo,
        "Team" => team,
        "Score" => score,
        "Note" => note,
    }
    fn replicated_properties(&self) -> Vec<RepProperty> {
        vec![
            RepProperty::new("Health").notify(),
            RepProperty::new("Ammo")
                .condition(RepCondition::OwnerOnly)
                .notify(),
            RepProperty::new("Team")
                .condition(RepCondition::InitialOnly)
                .notify(),
            RepProperty::new("Score").condition(RepCondition::SkipOwner),
        ]
    }
}

/// Registers `ReplicatedActor`.
pub(crate) fn register(world: &mut World) {
    world.register_class("ReplicatedActor", Some("Actor"), || {
        Box::new(ReplicatedActor::default())
    });
}

// ---- spawning replicated actors on clients ------------------------------------

/// Called by `World::spawn` after construction: an actor a client spawns for
/// a replicated one takes its role, shapes and initial properties here,
/// before its BeginPlay.
pub(crate) fn on_spawned(world: &mut World, id: ActorId) {
    let Some(p) = world.net.pending.take() else {
        return;
    };
    world.net.actors.insert(
        id,
        ActorNet {
            settings: p.settings,
            role: p.role,
            owner: p.owner,
            net_id: Some(p.net_id),
            flush: false,
            smooth: p.movement.map(|m| Smooth {
                base: m.location,
                velocity: m.velocity,
                offset: Vector::ZERO,
                received: p.received,
            }),

            ack: None,
        },
    );
    if p.player_controller {
        world.net.local_controller = Some(id);
    }
    for s in p.shapes {
        let mut shape = ShapeComponent::new(s.shape).with_response(s.response);
        shape.relative = s.relative;
        shape.name = s.name;
        shape.attach_parent = s.attach_parent;
        shape.object_type = s.object_type;
        shape.channel_responses = s.channel_responses;
        world.add_component(id, shape);
    }
    let name = world.actor_name(id);
    world.log(format!("NetSpawn {name} {}", p.role.name()));
    apply_props(world, id, &p.props);
}

/// Sets replicated values on a client's actor, then runs the RepNotifies.
fn apply_props(world: &mut World, id: ActorId, props: &[(String, Value)]) {
    let Some(behavior) = world.behavior_dyn(id) else {
        return;
    };
    let decls = behavior.replicated_properties();
    let current = behavior.properties();
    let mut notifies = Vec::new();
    for (name, value) in props {
        let old = current
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone());
        if !world.set_property(id, name, value) {
            continue;
        }
        if let Some(d) = decls.iter().find(|d| d.name.eq_ignore_ascii_case(name)) {
            if d.notify && (d.notify_always || old.as_ref() != Some(value)) {
                notifies.push((d.name, old, value.clone()));
            }
        }
    }
    let actor = world.actor_name(id);
    for (property, old, value) in notifies {
        let shown = match &value {
            Value::Str(s) => json_str(s),
            v => v.to_json(),
        };
        world.log(format!("OnRep {actor} {property} {shown}"));
        let old = old.unwrap_or(Value::Bool(false));
        world.with_behavior(id, |b, w| b.on_rep(id, property, &old, w));
    }
}

// ---- the in-memory net driver -----------------------------------------------

/// Packet conditions (in the spirit of Unreal's `PktLag` and `PktLoss`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NetConditions {
    /// One-way delay, seconds, each way.
    pub latency: f64,
    /// Chance (0 to 1) that a packet is lost.
    pub loss: f64,
    /// Seconds a simulated proxy's error is smoothed over (0 snaps).
    pub smoothing: f64,
    /// Client-side prediction of autonomous characters: the client moves
    /// its own character at once and sends each move; the server moves it
    /// with them and corrects the client when it strays.
    pub predict: bool,
}

impl Default for NetConditions {
    fn default() -> Self {
        Self {
            latency: 0.0,
            loss: 0.0,
            smoothing: DEFAULT_SMOOTH_LOCATION_TIME,
            predict: false,
        }
    }
}

/// A seeded generator (xorshift64*), for packet loss.
#[derive(Clone, Debug)]
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next_f64(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[derive(Clone, Debug)]
enum Msg {
    Spawn {
        net_id: u32,
        class: String,
        name: String,
        transform: Transform,
        spawn: Box<PendingSpawn>,
        owner_net: Option<u32>,
    },
    Update {
        net_id: u32,
        props: Vec<(String, Value)>,
        movement: Option<Movement>,
        /// The owner's network id, when it changed.
        owner_net: Option<Option<u32>>,
        role: Option<NetRole>,
        /// To a predicting owner: the time stamp of its last move the
        /// server has moved by, which `movement` is the result of.
        ack: Option<f64>,
    },
    /// A predicting client's move (`ServerMove`): its time stamp and input.
    Move {
        net_id: u32,
        time: f64,
        input: Vector,
    },
    Destroy {
        net_id: u32,
    },
    Rpc {
        net_id: u32,
        function: String,
        args: Vec<Value>,
    },
}

#[derive(Clone, Debug)]
struct Item {
    seq: Option<u32>,
    msg: Msg,
}

#[derive(Debug)]
struct Packet {
    sent: f64,
    arrive: f64,
    lost: bool,
    delivered: bool,
    resolved: bool,
    items: Vec<Item>,
}

/// One direction of a connection: reliable messages are numbered,
/// delivered in order and sent again when lost.
#[derive(Debug, Default)]
struct Link {
    pending: Vec<Item>,
    next_seq: u32,
    in_flight: Vec<Packet>,
    expected: u32,
    held: BTreeMap<u32, Msg>,
}

impl Link {
    fn send(&mut self, msg: Msg, reliable: bool) {
        let seq = reliable.then(|| {
            self.next_seq += 1;
            self.next_seq - 1
        });
        self.pending.push(Item { seq, msg });
    }

    fn flush(&mut self, now: f64, conditions: &NetConditions, rng: &mut Rng) {
        if self.pending.is_empty() {
            return;
        }
        let lost = conditions.loss > 0.0 && rng.next_f64() < conditions.loss;
        self.in_flight.push(Packet {
            sent: now,
            arrive: now + conditions.latency,
            lost,
            delivered: false,
            resolved: false,
            items: std::mem::take(&mut self.pending),
        });
    }

    /// The messages that have arrived by `now` (at the earliest the frame
    /// after they were sent), reliable ones in order.
    fn receive(&mut self, now: f64) -> Vec<Msg> {
        let mut out = Vec::new();
        for packet in &mut self.in_flight {
            // Never in the frame it was sent: the far end has taken in
            // that frame's packets already.
            if packet.lost
                || packet.delivered
                || packet.arrive > now + EPS
                || packet.sent > now - EPS
            {
                continue;
            }
            packet.delivered = true;
            for item in &packet.items {
                match item.seq {
                    None => out.push(item.msg.clone()),
                    Some(s) if s == self.expected => {
                        out.push(item.msg.clone());
                        self.expected += 1;
                        while let Some(m) = self.held.remove(&self.expected) {
                            out.push(m);
                            self.expected += 1;
                        }
                    }
                    Some(s) if s > self.expected => {
                        self.held.insert(s, item.msg.clone());
                    }
                    Some(_) => {}
                }
            }
        }
        self.in_flight
            .retain(|p| !(p.resolved && (p.delivered || p.lost)));
        out
    }

    /// Packets whose fate the sender learns by `now` (a round trip after
    /// sending): returns the messages acknowledged and the unreliable ones
    /// lost; lost reliable ones are queued to be sent again.
    fn resolve(&mut self, now: f64, latency: f64) -> (Vec<Msg>, Vec<Msg>) {
        let (mut acked, mut lost, mut resend) = (Vec::new(), Vec::new(), Vec::new());
        for packet in &mut self.in_flight {
            if packet.resolved || packet.sent + 2.0 * latency > now + EPS {
                continue;
            }
            packet.resolved = true;
            for item in &packet.items {
                if !packet.lost {
                    acked.push(item.msg.clone());
                } else if item.seq.is_some() {
                    resend.push(item.clone());
                } else {
                    lost.push(item.msg.clone());
                }
            }
        }
        self.in_flight
            .retain(|p| !(p.resolved && (p.delivered || p.lost)));
        resend.append(&mut self.pending);
        self.pending = resend;
        (acked, lost)
    }
}

/// What the server last sent a client about one actor.
#[derive(Debug)]
struct Channel {
    net_id: u32,
    open_acked: bool,
    shadow: HashMap<String, Value>,
    owner_sent: Option<Option<u32>>,
    role_sent: Option<NetRole>,
    movement_sent: Option<Movement>,
    last_relevant: f64,
    /// The move time stamp last acknowledged to this (owning) connection.
    ack_sent: Option<f64>,
}

#[derive(Debug)]
struct ServerConnection {
    controller: ActorId,
    link: Link,
    channels: BTreeMap<ActorId, Channel>,
}

/// A client: its world, and what it has heard from the server.
pub struct ClientWorld {
    pub world: World,
    up: Link,
    actors: BTreeMap<u32, ActorId>,
    /// Events of `world` already reported by the script session.
    pub(crate) events_reported: usize,
    /// Events of `world` already written to frame logs.
    pub(crate) events_logged: usize,
    /// Each predicted character's moves not yet acknowledged, oldest first.
    saved: BTreeMap<ActorId, Vec<SavedMove>>,
    /// How many times the server corrected this client's prediction.
    pub corrections: u32,
}

/// A move a client predicted (`FSavedMove_Character`): its time stamp, the
/// frame's length and input, and where it left the character.
#[derive(Clone, Copy, Debug)]
struct SavedMove {
    time: f64,
    dt: f64,
    input: Vector,
    location: Vector,
}

/// The most a predicted position may be off before the server's is taken:
/// `MAXPOSITIONERRORSQUARED` is 3 cm².
const MAX_POSITION_ERROR: f64 = 1.732_050_807_568_877_2;

/// The most saved moves kept per character (`MaxSavedMoveCount` is 96).
const MAX_SAVED_MOVES: usize = 96;

#[derive(Debug, Clone, Copy)]
struct ServerActor {
    net_id: u32,
    next_update: f64,
}

/// A dedicated server's net driver and its clients, all in this process.
/// The server's world is kept by the caller (`step` takes it).
pub struct NetSession {
    pub conditions: NetConditions,
    pub clients: Vec<ClientWorld>,
    connections: Vec<ServerConnection>,
    rng: Rng,
    next_net_id: u32,
    server_actors: BTreeMap<ActorId, ServerActor>,
}

impl NetSession {
    /// Makes `server` a dedicated server with `clients` clients, each world
    /// made by `make_world`; each client gets a player controller on the
    /// server, named `PC_client<N>`, that replicates to it.
    pub fn new(
        server: &mut World,
        clients: usize,
        conditions: NetConditions,
        seed: u64,
        make_world: fn() -> World,
    ) -> Result<Self, String> {
        server.net.mode = NetMode::DedicatedServer;
        let mut session = NetSession {
            conditions,
            clients: Vec::new(),
            connections: Vec::new(),
            rng: Rng::new(seed),
            next_net_id: 1,
            server_actors: BTreeMap::new(),
        };
        for i in 0..clients {
            let name = format!("PC_client{}", i + 1);
            let pc = server.spawn("PlayerController", Transform::IDENTITY, Some(&name))?;
            if let Some(a) = server.actor_mut(pc) {
                a.transient = true;
            }
            server.net.connections.push(pc);
            let mut world = make_world();
            world.net.mode = NetMode::Client;
            server.share_scripts(&mut world);
            session.clients.push(ClientWorld {
                world,
                up: Link::default(),
                actors: BTreeMap::new(),
                events_reported: 0,
                events_logged: 0,
                saved: BTreeMap::new(),
                corrections: 0,
            });
            session.connections.push(ServerConnection {
                controller: pc,
                link: Link::default(),
                channels: BTreeMap::new(),
            });
        }
        Ok(session)
    }

    /// The client's world (`client` counts from 0).
    pub fn client(&self, client: usize) -> Option<&World> {
        self.clients.get(client).map(|c| &c.world)
    }

    /// The client's world, to change (`client` counts from 0).
    pub fn client_mut(&mut self, client: usize) -> Option<&mut World> {
        self.clients.get_mut(client).map(|c| &mut c.world)
    }

    /// The actor on a client that stands for `server_actor`, if it has one.
    pub fn client_actor(&self, client: usize, server_actor: ActorId) -> Option<ActorId> {
        let net_id = self.server_actors.get(&server_actor)?.net_id;
        let c = self.clients.get(client)?;
        c.actors
            .get(&net_id)
            .copied()
            .filter(|&id| c.world.is_valid(id))
    }

    /// Advances the server and every client one frame of `dt` seconds.
    pub fn step(&mut self, server: &mut World, dt: f64) {
        server.tick_with(dt, |server| {
            let now = server.time_seconds();
            for c in 0..self.clients.len() {
                for msg in self.clients[c].up.receive(now) {
                    match msg {
                        Msg::Rpc {
                            net_id,
                            function,
                            args,
                        } => self.server_rpc(server, c, net_id, &function, &args),
                        Msg::Move {
                            net_id,
                            time,
                            input,
                        } => self.server_move(server, c, net_id, time, input),
                        _ => {}
                    }
                }
            }
        });
        let now = server.time_seconds();
        let calls = route_outbox(server);
        self.replicate(server, now, dt, &calls);
        for c in 0..self.clients.len() {
            self.step_client(c, now, dt);
        }
    }

    fn server_actor_of(&self, net_id: u32) -> Option<ActorId> {
        self.server_actors
            .iter()
            .find(|(_, s)| s.net_id == net_id)
            .map(|(&id, _)| id)
    }

    /// A client's move for the character it controls: its input moves the
    /// character this frame, and its time stamp is acknowledged.
    fn server_move(&mut self, server: &mut World, c: usize, net_id: u32, time: f64, input: Vector) {
        let Some(id) = self
            .server_actor_of(net_id)
            .filter(|&id| server.is_valid(id) && owning_connection(server, id) == Some(c))
        else {
            return;
        };
        let Some(entry) = server.net.actors.get_mut(&id) else {
            return;
        };
        if entry.ack.is_some_and(|a| time <= a) {
            return;
        }
        entry.ack = Some(time);
        if let Some(cmc) = server.component_mut::<CharacterMovementComponent>(id) {
            cmc.walk_input = input;
        }
    }

    fn server_rpc(
        &mut self,
        server: &mut World,
        c: usize,
        net_id: u32,
        function: &str,
        args: &[Value],
    ) {
        let Some(id) = self
            .server_actor_of(net_id)
            .filter(|&id| server.is_valid(id))
        else {
            return;
        };
        let kind = find_rpc(server, id, function).map(|d| d.kind);
        if kind != Some(RpcKind::Server) || owning_connection(server, id) != Some(c) {
            let name = server.actor_name(id);
            server.log(format!(
                "RPCDropped {name} {function} from client{}: not its owner",
                c + 1
            ));
            return;
        }
        execute_rpc(server, id, function, args);
    }

    /// The viewer for relevancy: the connection's pawn, else its controller.
    fn viewer(server: &World, pc: ActorId) -> Vector {
        server
            .actor_ids()
            .into_iter()
            .find(|&id| server.class_of_is_a(id, "Pawn") && owner(server, id) == Some(pc))
            .map_or_else(|| server.location(pc), |pawn| server.location(pawn))
    }

    fn is_relevant(server: &World, id: ActorId, pc: ActorId, viewer: Vector, depth: u32) -> bool {
        let s = settings(server, id);
        if s.always_relevant || owning_controller(server, id) == Some(pc) {
            return true;
        }
        if s.only_relevant_to_owner || depth > 16 {
            return false;
        }
        if s.use_owner_relevancy {
            if let Some(o) = owner(server, id) {
                return Self::is_relevant(server, o, pc, viewer, depth + 1);
            }
        }
        if let Some(parent) = server.actor(id).and_then(|a| a.parent) {
            return Self::is_relevant(server, parent, pc, viewer, depth + 1);
        }
        (server.location(id) - viewer).size_squared() < s.cull_distance_squared
    }

    fn replicate(&mut self, server: &mut World, now: f64, dt: f64, calls: &[RpcCall]) {
        // The replicated actors, highest NetPriority first, and their network ids.
        let mut actors: Vec<(ActorId, NetSettings)> = server
            .actor_ids()
            .into_iter()
            .map(|id| (id, settings(server, id)))
            .filter(|(_, s)| s.replicates)
            .collect();
        actors.sort_by(|a, b| b.1.priority.total_cmp(&a.1.priority));
        self.server_actors.retain(|&id, _| server.is_valid(id));
        let mut due = BTreeMap::new();
        for (id, s) in &actors {
            let state = self.server_actors.entry(*id).or_insert_with(|| {
                self.next_net_id += 1;
                ServerActor {
                    net_id: self.next_net_id - 1,
                    next_update: now,
                }
            });
            let flush = server.net.actors.get(id).is_some_and(|a| a.flush);
            let is_due = state.next_update <= now + EPS;
            if is_due && s.update_frequency > 0.0 {
                state.next_update = now + 1.0 / s.update_frequency;
            }
            due.insert(*id, (is_due, flush));
        }
        let net_ids: BTreeMap<ActorId, u32> = self
            .server_actors
            .iter()
            .map(|(&id, s)| (id, s.net_id))
            .collect();
        let movement = |id: ActorId| {
            let t = server.world_transform(id);
            let start = server.frame_start_transform(id).translation;
            let velocity = if dt > 0.0 {
                (t.translation - start) / dt
            } else {
                Vector::ZERO
            };
            Movement::quantized(t.translation, t.rotation.rotator(), velocity)
        };
        let mut logs = Vec::new();
        for c in 0..self.connections.len() {
            let latency = self.conditions.latency;
            let conn = &mut self.connections[c];
            let (acked, lost) = conn.link.resolve(now, latency);
            for msg in acked {
                if let Msg::Spawn { net_id, .. } = msg {
                    if let Some(ch) = conn.channels.values_mut().find(|ch| ch.net_id == net_id) {
                        ch.open_acked = true;
                    }
                }
            }
            for msg in lost {
                if let Msg::Update {
                    net_id,
                    props,
                    movement,
                    owner_net,
                    role,
                    ..
                } = msg
                {
                    if let Some(ch) = conn.channels.values_mut().find(|ch| ch.net_id == net_id) {
                        for (name, _) in props {
                            ch.shadow.remove(&name);
                        }
                        if movement.is_some() {
                            ch.movement_sent = None;
                        }
                        if owner_net.is_some() {
                            ch.owner_sent = None;
                        }
                        if role.is_some() {
                            ch.role_sent = None;
                        }
                    }
                }
            }
            // Destroyed (or no longer replicated) actors close.
            let closed: Vec<ActorId> = conn
                .channels
                .keys()
                .copied()
                .filter(|&id| !server.is_valid(id) || !settings(server, id).replicates)
                .collect();
            for id in closed {
                if let Some(ch) = conn.channels.remove(&id) {
                    conn.link.send(Msg::Destroy { net_id: ch.net_id }, true);
                }
            }
            let pc = conn.controller;
            let viewer = Self::viewer(server, pc);
            for (id, s) in &actors {
                let id = *id;
                let Some(&net_id) = net_ids.get(&id) else {
                    continue;
                };
                let (is_due, flush) = due[&id];
                let relevant = Self::is_relevant(server, id, pc, viewer, 0);
                let dormant = s.dormancy.dormant() && !flush;
                let is_owner = owning_connection(server, id) == Some(c);
                let role = match server_remote_role(server, id) {
                    NetRole::AutonomousProxy if is_owner => NetRole::AutonomousProxy,
                    _ => NetRole::SimulatedProxy,
                };
                let owner_net = owner(server, id).and_then(|o| net_ids.get(&o).copied());
                let props = |initial: bool| -> Vec<(String, Value)> {
                    let Some(b) = server.behavior_dyn(id) else {
                        return Vec::new();
                    };
                    let values = b.properties();
                    b.replicated_properties()
                        .into_iter()
                        .filter(|d| d.condition.passes(initial, is_owner, role))
                        .filter_map(|d| {
                            values
                                .iter()
                                .find(|(n, _)| n.eq_ignore_ascii_case(d.name))
                                .map(|(n, v)| (n.to_string(), v.clone()))
                        })
                        .collect()
                };
                if let Some(ch) = conn.channels.get_mut(&id) {
                    if relevant || s.dormancy.dormant() {
                        ch.last_relevant = now;
                    } else if now - ch.last_relevant >= RELEVANT_TIMEOUT - EPS {
                        conn.link.send(Msg::Destroy { net_id }, true);
                        conn.channels.remove(&id);
                        continue;
                    }
                    if !relevant || dormant || !(is_due || flush) || !ch.open_acked {
                        continue;
                    }
                    let changed: Vec<(String, Value)> = props(false)
                        .into_iter()
                        .filter(|(n, v)| ch.shadow.get(n) != Some(v))
                        .collect();
                    for (n, v) in &changed {
                        ch.shadow.insert(n.clone(), v.clone());
                    }
                    // A predicting owner hears of each move it made, with
                    // where the move left its character.
                    let ack = server
                        .net
                        .actors
                        .get(&id)
                        .and_then(|a| a.ack)
                        .filter(|_| is_owner && s.replicate_movement);
                    let new_ack = ack.is_some() && ch.ack_sent != ack;
                    let mv = s.replicate_movement.then(|| movement(id));
                    let mv = mv.filter(|m| new_ack || ch.movement_sent != Some(*m));
                    if mv.is_some() {
                        ch.movement_sent = mv;
                        ch.ack_sent = ack;
                    }
                    let owner_change = (ch.owner_sent != Some(owner_net)).then_some(owner_net);
                    ch.owner_sent = Some(owner_net);
                    let role_change = (ch.role_sent != Some(role)).then_some(role);
                    ch.role_sent = Some(role);
                    if !changed.is_empty()
                        || mv.is_some()
                        || owner_change.is_some()
                        || role_change.is_some()
                    {
                        conn.link.send(
                            Msg::Update {
                                net_id,
                                props: changed,
                                movement: mv,
                                owner_net: owner_change,
                                role: role_change,
                                // Only with the movement of the frame
                                // that moved by it.
                                ack: if new_ack && mv.is_some() { ack } else { None },
                            },
                            false,
                        );
                    }
                } else if relevant {
                    let initial = props(true);
                    let mv = s.replicate_movement.then(|| movement(id));
                    let mut transform = server.world_transform(id);
                    if let Some(m) = mv {
                        transform.translation = m.location;
                        transform.rotation = m.rotation.quaternion();
                    }
                    let shapes = server
                        .shapes(id)
                        .into_iter()
                        .map(|(sc, _)| ShapeSnapshot {
                            shape: sc.shape.clone(),
                            relative: sc.relative,
                            response: sc.response,
                            name: sc.name.clone(),
                            attach_parent: sc.attach_parent.clone(),
                            object_type: sc.object_type,
                            channel_responses: sc.channel_responses.clone(),
                        })
                        .collect();
                    let actor = server.actor(id);
                    let class = actor.map_or_else(String::new, |a| a.class.clone());
                    let name = actor.map_or_else(String::new, |a| a.name.clone());
                    conn.channels.insert(
                        id,
                        Channel {
                            net_id,
                            open_acked: false,
                            shadow: initial.iter().cloned().collect(),
                            owner_sent: Some(owner_net),
                            role_sent: Some(role),
                            movement_sent: mv,
                            last_relevant: now,
                            ack_sent: None,
                        },
                    );
                    conn.link.send(
                        Msg::Spawn {
                            net_id,
                            class,
                            name,
                            transform,
                            owner_net,
                            spawn: Box::new(PendingSpawn {
                                net_id,
                                role,
                                owner: None,
                                settings: s.clone(),
                                shapes,
                                props: initial,
                                movement: mv,
                                player_controller: id == pc,
                                received: 0.0,
                                character: server
                                    .component::<CharacterMovementComponent>(id)
                                    .map(|c| crate::world::Component::properties(c)),
                            }),
                        },
                        true,
                    );
                }
            }
            for call in calls {
                let to_here = match call.decl.kind {
                    RpcKind::Client => owning_connection(server, call.actor) == Some(c),
                    RpcKind::NetMulticast => true,
                    RpcKind::Server => false,
                };
                if !to_here {
                    continue;
                }
                match conn.channels.get(&call.actor) {
                    Some(ch) => conn.link.send(
                        Msg::Rpc {
                            net_id: ch.net_id,
                            function: call.function.clone(),
                            args: call.args.clone(),
                        },
                        call.decl.reliable,
                    ),
                    None if call.decl.kind == RpcKind::Client => {
                        let name = server.actor_name(call.actor);
                        logs.push(format!(
                            "RPCDropped {name} {}: not open on client{}",
                            call.function,
                            c + 1
                        ));
                    }
                    None => {}
                }
            }
            let conn = &mut self.connections[c];
            conn.link.flush(now, &self.conditions, &mut self.rng);
        }
        for line in logs {
            server.log(line);
        }
        prune(server);
        for a in server.net.actors.values_mut() {
            a.flush = false;
        }
    }

    fn step_client(&mut self, c: usize, now: f64, dt: f64) {
        let msgs = self.connections[c].link.receive(now);
        let client = &mut self.clients[c];
        let smoothing = self.conditions.smoothing;
        let predict = self.conditions.predict;
        let actors = &mut client.actors;
        let saved = &mut client.saved;
        let mut corrections = 0;
        client.world.tick_with(dt, |w| {
            for msg in msgs {
                let predicting = predict.then_some(&mut *saved);
                corrections += apply(actors, w, msg, smoothing, predicting);
            }
        });
        client.corrections += corrections;
        client.smooth(smoothing, dt);
        if predict {
            client.save_moves(dt);
        }
        let calls = route_outbox(&mut client.world);
        for call in calls {
            // A predicting client moves by its own input at once.
            if predict && call.function == "ServerInput" {
                if let (Some(Value::Vector(v)), Some(cmc)) = (
                    call.args.first(),
                    client
                        .world
                        .component_mut::<CharacterMovementComponent>(call.actor),
                ) {
                    cmc.walk_input = *v;
                }
            }
            if let Some(net_id) = client
                .world
                .net
                .actors
                .get(&call.actor)
                .and_then(|a| a.net_id)
            {
                client.up.send(
                    Msg::Rpc {
                        net_id,
                        function: call.function,
                        args: call.args,
                    },
                    call.decl.reliable,
                );
            }
        }
        prune(&mut client.world);
        client.actors.retain(|_, id| client.world.is_valid(*id));
        client.up.resolve(now, self.conditions.latency);
        client.up.flush(now, &self.conditions, &mut self.rng);
    }
}

/// Applies a message from the server to a client's world; `actors` maps
/// network ids to the client's actors. With `saved` (prediction on), an
/// update for a character the client predicts is checked against its saved
/// moves. Returns 1 if that corrected the client, else 0.
fn apply(
    actors: &mut BTreeMap<u32, ActorId>,
    world: &mut World,
    msg: Msg,
    smoothing: f64,
    saved: Option<&mut BTreeMap<ActorId, Vec<SavedMove>>>,
) -> u32 {
    match msg {
        Msg::Spawn {
            net_id,
            class,
            name,
            transform,
            mut spawn,
            owner_net,
        } => {
            if actors.contains_key(&net_id) {
                return 0;
            }
            spawn.owner = owner_net.and_then(|o| actors.get(&o).copied());
            spawn.received = world.time_seconds();
            // A predicting client moves its own character itself.
            let character = spawn
                .character
                .take()
                .filter(|_| saved.is_some() && spawn.role == NetRole::AutonomousProxy);
            world.net.pending = Some(*spawn);
            match world.spawn(&class, transform, Some(&name)) {
                Ok(id) => {
                    actors.insert(net_id, id);
                    if let Some(props) = character {
                        if world.component::<CharacterMovementComponent>(id).is_none() {
                            world.add_component(id, CharacterMovementComponent::default());
                        }
                        if let Some(c) = world.component_mut::<CharacterMovementComponent>(id) {
                            for (k, v) in &props {
                                crate::world::Component::set_property(c, k, v);
                            }
                        }
                    }
                }
                Err(e) => {
                    world.net.pending = None;
                    world.log(format!("NetSpawnFailed {name}: {e}"));
                }
            }
        }
        Msg::Update {
            net_id,
            props,
            movement,
            owner_net,
            role,
            ack,
        } => {
            let Some(id) = actors.get(&net_id).copied().filter(|&i| world.is_valid(i)) else {
                return 0;
            };
            if let Some(o) = owner_net {
                let o = o.and_then(|o| actors.get(&o).copied());
                set_owner(world, id, o);
            }
            if let Some(r) = role {
                if let Some(a) = world.net.actors.get_mut(&id) {
                    a.role = r;
                }
            }
            apply_props(world, id, &props);
            if let Some(m) = movement {
                let predicted = crate::net::role(world, id) == NetRole::AutonomousProxy
                    && world.component::<CharacterMovementComponent>(id).is_some();
                match (saved, ack) {
                    (Some(saved), Some(ack)) if predicted => {
                        let moves = saved.entry(id).or_default();
                        return u32::from(reconcile(world, id, m, ack, moves));
                    }
                    // Until the server has its moves, the client takes the
                    // server's position.
                    (Some(saved), None)
                        if predicted && saved.get(&id).is_some_and(|m| !m.is_empty()) => {}
                    _ => receive_movement(world, id, m, smoothing),
                }
            }
        }
        Msg::Move { .. } => {}
        Msg::Destroy { net_id } => {
            if let Some(id) = actors.remove(&net_id) {
                if world.is_valid(id) {
                    world.destroy(id);
                }
            }
        }
        Msg::Rpc {
            net_id,
            function,
            args,
        } => {
            if let Some(id) = actors.get(&net_id).copied().filter(|&i| world.is_valid(i)) {
                execute_rpc(world, id, &function, &args);
            }
        }
    }
    0
}

impl ClientWorld {
    /// Saves this frame's move of each character the client controls, and
    /// sends it to the server.
    fn save_moves(&mut self, dt: f64) {
        let world = &self.world;
        let time = world.time_seconds();
        let mine: Vec<(ActorId, u32)> = world
            .net
            .actors
            .iter()
            .filter(|(_, a)| a.role == NetRole::AutonomousProxy)
            .filter_map(|(&id, a)| Some((id, a.net_id?)))
            .collect();
        for (id, net_id) in mine {
            let Some(cmc) = world.component::<CharacterMovementComponent>(id) else {
                continue;
            };
            let input = cmc.last_input;
            let moves = self.saved.entry(id).or_default();
            moves.push(SavedMove {
                time,
                dt,
                input,
                location: world.location(id),
            });
            let excess = moves.len().saturating_sub(MAX_SAVED_MOVES);
            moves.drain(..excess);
            self.up.send(
                Msg::Move {
                    net_id,
                    time,
                    input,
                },
                false,
            );
        }
        self.saved.retain(|id, _| world.is_valid(*id));
    }

    /// Moves each smoothed simulated proxy to where it is now thought to be:
    /// extrapolated from when its movement arrived, with the error fading
    /// from that frame on.
    fn smooth(&mut self, smoothing: f64, dt: f64) {
        let world = &mut self.world;
        let now = world.time_seconds();
        let moves: Vec<(ActorId, Vector)> = world
            .net
            .actors
            .iter()
            .filter(|(_, a)| a.role == NetRole::SimulatedProxy)
            .filter_map(|(&id, a)| {
                let s = a.smooth?;
                let elapsed = now - s.received;
                let alpha = if smoothing > 0.0 {
                    (1.0 - (elapsed + dt) / smoothing).max(0.0_f64)
                } else {
                    0.0
                };
                // Moved on by this frame too, as the proxy simulates it.
                Some((id, s.base + s.velocity * (elapsed + dt) + s.offset * alpha))
            })
            .collect();
        for (id, location) in moves {
            if world.is_valid(id) {
                world.set_location(id, location);
            }
        }
    }
}

/// Checks a predicting client's move against where the server says it left
/// the character: within `MAX_POSITION_ERROR` the prediction stands;
/// otherwise the client takes the server's position and velocity and moves
/// again by each later saved move (`ClientAdjustPosition`, then
/// `ClientUpdatePosition`). Returns whether it corrected the client.
fn reconcile(
    world: &mut World,
    id: ActorId,
    m: Movement,
    ack: f64,
    moves: &mut Vec<SavedMove>,
) -> bool {
    const SAME: f64 = 1e-6;
    let error = moves
        .iter()
        .find(|s| (s.time - ack).abs() < SAME)
        .map(|s| (s.location - m.location).size());
    moves.retain(|s| s.time > ack + SAME);
    if error.is_some_and(|e| e <= MAX_POSITION_ERROR) {
        return false;
    }
    let name = world.actor_name(id);
    world.log(format!(
        "NetCorrection {name} error={}",
        error.map_or_else(|| "?".to_string(), |e| format!("{e:.1}"))
    ));
    let mut t = world.world_transform(id);
    t.translation = m.location;
    world.set_world_transform(id, t);
    world.with_component::<CharacterMovementComponent, _>(id, |c, w| {
        c.velocity = m.velocity;
        for s in moves.iter_mut() {
            c.replay(id, w, s.input, s.dt);
            s.location = w.location(id);
        }
    });
    true
}

/// A client takes replicated movement: an autonomous proxy is put there; a
/// simulated proxy keeps its place and smooths toward it.
fn receive_movement(world: &mut World, id: ActorId, m: Movement, smoothing: f64) {
    let current = world.world_transform(id);
    let mut t = current;
    t.rotation = m.rotation.quaternion();
    let simulated = role(world, id) == NetRole::SimulatedProxy;
    let offset = current.translation - m.location;
    let offset = if simulated && smoothing > 0.0 && offset.size() <= NO_SMOOTH_UPDATE_DISTANCE {
        offset
    } else {
        t.translation = m.location;
        Vector::ZERO
    };
    world.set_world_transform(id, t);
    let received = world.time_seconds();
    if let Some(a) = world.net.actors.get_mut(&id) {
        a.smooth = simulated.then_some(Smooth {
            base: m.location,
            velocity: m.velocity,
            offset,
            received,
        });
    }
}

/// Forgets the replication state of destroyed actors.
fn prune(world: &mut World) {
    let stale: Vec<ActorId> = world
        .net
        .actors
        .keys()
        .copied()
        .filter(|&id| !world.is_valid(id))
        .collect();
    for id in stale {
        world.net.actors.remove(&id);
    }
}

// ---- script support ------------------------------------------------------------

/// Whether `key` is a replication setting `configure` takes.
pub(crate) fn is_net_key(key: &str) -> bool {
    matches!(
        key,
        "bReplicates"
            | "bReplicateMovement"
            | "bAlwaysRelevant"
            | "bOnlyRelevantToOwner"
            | "bNetUseOwnerRelevancy"
            | "NetCullDistanceSquared"
            | "NetUpdateFrequency"
            | "NetPriority"
            | "NetDormancy"
            | "owner"
    )
}

/// Applies `key=value` replication settings (`is_net_key`) to an actor.
/// `owner=` takes an actor's name, `client<N>` (that client's player
/// controller) or `none`.
pub(crate) fn configure(
    world: &mut World,
    id: ActorId,
    pairs: &[(&str, &str)],
) -> Result<(), String> {
    for &(k, v) in pairs {
        if k == "owner" {
            let o = resolve_owner(world, v)?;
            set_owner(world, id, o);
            continue;
        }
        let flag = || crate::script::parse_flag(k, v);
        let number = || {
            v.parse::<f64>()
                .ok()
                .filter(|n| n.is_finite() && *n >= 0.0)
                .ok_or_else(|| format!("{k}: expected a number >= 0, got '{v}'"))
        };
        let dormancy = || {
            Dormancy::parse(v).ok_or_else(|| {
                format!("{k}: expected never, awake, dormantall or initial, got '{v}'")
            })
        };
        let parsed = (flag(), number(), dormancy());
        let s = settings_mut(world, id).ok_or("no such actor")?;
        match k {
            "bReplicates" => s.replicates = parsed.0?,
            "bReplicateMovement" => s.replicate_movement = parsed.0?,
            "bAlwaysRelevant" => s.always_relevant = parsed.0?,
            "bOnlyRelevantToOwner" => s.only_relevant_to_owner = parsed.0?,
            "bNetUseOwnerRelevancy" => s.use_owner_relevancy = parsed.0?,
            "NetCullDistanceSquared" => s.cull_distance_squared = parsed.1?,
            "NetUpdateFrequency" => s.update_frequency = parsed.1?,
            "NetPriority" => s.priority = parsed.1?,
            "NetDormancy" => s.dormancy = parsed.2?,
            _ => return Err(format!("unknown replication setting '{k}'")),
        }
    }
    Ok(())
}

fn resolve_owner(world: &World, name: &str) -> Result<Option<ActorId>, String> {
    if name.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    if let Some(n) = name
        .strip_prefix("client")
        .and_then(|n| n.parse::<usize>().ok())
    {
        return n
            .checked_sub(1)
            .and_then(|i| connection_controller(world, i))
            .map(Some)
            .ok_or_else(|| format!("owner: no {name} (run 'net clients=...' first)"));
    }
    world
        .find_actor(name)
        .map(Some)
        .ok_or_else(|| format!("owner: no actor named '{name}'"))
}

/// One line per replicated actor or actor with a role other than the
/// default: name, role, remote role and owner (`netstat`).
pub(crate) fn describe(world: &World) -> Vec<String> {
    let mut out = vec![format!("NetMode {}", world.net.mode.name())];
    for id in world.actor_ids() {
        let s = settings(world, id);
        let replicated = world
            .net
            .actors
            .get(&id)
            .is_some_and(|a| a.net_id.is_some());
        if !s.replicates && !replicated {
            continue;
        }
        let owner = owner(world, id).map_or_else(|| "none".to_string(), |o| world.actor_name(o));
        out.push(format!(
            "{} {} {} owner={}",
            world.actor_name(id),
            role(world, id).name(),
            remote_role(world, id).name(),
            owner
        ));
    }
    out
}
