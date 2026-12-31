//! The replication model (`unrealrs_engine::net`): one deterministic test per
//! documented rule, on a dedicated server and in-memory clients.

use unrealrs_core::Value;
use unrealrs_engine::net::{self, RepCondition, RepProperty, RpcDecl, RpcKind};
use unrealrs_engine::script::Session;
use unrealrs_engine::*;

/// A class with a counter (RepNotify, logging whether BeginPlay has run yet)
/// and RPCs that log their arguments.
#[derive(Default)]
struct Gun {
    count: i64,
    always: i64,
    begun: bool,
}

impl Behavior for Gun {
    fn begin_play(&mut self, _: ActorId, _: &mut World) {
        self.begun = true;
    }
    fn replicated_properties(&self) -> Vec<RepProperty> {
        vec![
            RepProperty::new("Count").notify(),
            RepProperty::new("Always").notify_always(),
        ]
    }
    fn on_rep(&mut self, me: ActorId, property: &str, old: &Value, w: &mut World) {
        let name = w.actor_name(me);
        w.log(format!(
            "GunRep {name} {property} old={old:?} begun={}",
            self.begun
        ));
    }
    fn rpcs(&self) -> Vec<RpcDecl> {
        vec![
            RpcDecl::new("ServerFire", RpcKind::Server, true),
            RpcDecl::new("ServerAim", RpcKind::Server, false),
            RpcDecl::new("ClientHit", RpcKind::Client, true),
        ]
    }
    fn rpc(&mut self, me: ActorId, function: &str, args: &[Value], w: &mut World) {
        let authority = net::has_authority(w, me);
        w.log(format!("GunRpc {function} {args:?} authority={authority}"));
    }
    unrealrs_engine::properties! { "Count" => count, "Always" => always }
}

fn make_world() -> World {
    let mut w = World::new();
    w.register_class("Gun", Some("Actor"), || Box::new(Gun::default()));
    w
}

fn session(script: &str) -> Session {
    let mut s = Session::new(make_world);
    s.allow_fs = false;
    let (_, err) = s.run_script(script);
    assert_eq!(err, None, "script failed");
    s
}

fn exec(s: &mut Session, script: &str) {
    let (_, err) = s.run_script(script);
    assert_eq!(err, None, "script failed");
}

fn client(s: &Session, n: usize) -> &World {
    s.net.as_ref().unwrap().client(n).unwrap()
}

/// Event messages starting with `prefix`, with the frame they were logged in.
fn events(w: &World, prefix: &str) -> Vec<(u64, String)> {
    w.events
        .iter()
        .filter(|e| e.message.starts_with(prefix))
        .map(|e| (e.frame, e.message.clone()))
        .collect()
}

fn messages(w: &World, prefix: &str) -> Vec<String> {
    events(w, prefix).into_iter().map(|(_, m)| m).collect()
}

fn prop(w: &World, actor: &str, name: &str) -> Option<Value> {
    let id = w.find_actor(actor)?;
    w.actor_props(id)
        .into_iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
}

trait Props {
    fn actor_props(&self, id: ActorId) -> Vec<(String, Value)>;
}

impl Props for World {
    fn actor_props(&self, id: ActorId) -> Vec<(String, Value)> {
        // Through the JSON dump, the public view of reflected properties.
        let json = unrealrs_core::Json::parse(&self.to_json()).unwrap();
        let name = self.actor_name(id);
        let actors = json.get("actors").unwrap().as_array().unwrap();
        let actor = actors
            .iter()
            .find(|a| a.get("name").and_then(|n| n.as_str()) == Some(name.as_str()))
            .unwrap();
        actor
            .get("properties")
            .and_then(|p| p.as_object())
            .map(|o| {
                o.iter()
                    .filter_map(|(k, v)| Some((k.clone(), Value::from_json(v)?)))
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[test]
fn roles_follow_ownership_and_who_spawned_the_actor() {
    let mut s = session(
        "net clients=2\n\
         spawn Pawn Hero loc=0,0,0 radius=30 owner=client1\n\
         spawn ReplicatedActor Crate loc=100,0,0\n\
         spawn Actor Rock loc=200,0,0\n\
         run 2",
    );
    let server = &s.world;
    let hero = server.find_actor("Hero").unwrap();
    assert_eq!(net::net_mode(server), NetMode::DedicatedServer);
    assert_eq!(net::role(server, hero), NetRole::Authority);
    assert_eq!(net::remote_role(server, hero), NetRole::AutonomousProxy);
    let rock = server.find_actor("Rock").unwrap();
    assert_eq!(net::remote_role(server, rock), NetRole::None);

    let c1 = client(&s, 0);
    assert_eq!(net::net_mode(c1), NetMode::Client);
    let h1 = c1.find_actor("Hero").unwrap();
    assert_eq!(net::role(c1, h1), NetRole::AutonomousProxy);
    assert_eq!(net::remote_role(c1, h1), NetRole::Authority);
    assert!(!net::has_authority(c1, h1));
    assert!(net::is_owned_locally(c1, h1));
    let crate1 = c1.find_actor("Crate").unwrap();
    assert_eq!(net::role(c1, crate1), NetRole::SimulatedProxy);
    // Rock does not replicate: the client loads its own copy with the map,
    // over which it has authority.
    let rock1 = c1.find_actor("Rock").unwrap();
    assert_eq!(net::role(c1, rock1), NetRole::Authority);
    assert_eq!(net::remote_role(c1, rock1), NetRole::None);
    // The player controller replicates only to its own client.
    assert!(c1.find_actor("PC_client1").is_some());
    assert!(c1.find_actor("PC_client2").is_none());

    let c2 = client(&s, 1);
    let h2 = c2.find_actor("Hero").unwrap();
    assert_eq!(net::role(c2, h2), NetRole::SimulatedProxy);
    assert!(!net::is_owned_locally(c2, h2));

    // An actor a client spawns itself is its own authority.
    exec(&mut s, "on client2 spawn Actor Local loc=0,0,0");
    let c2 = client(&s, 1);
    let local = c2.find_actor("Local").unwrap();
    assert!(net::has_authority(c2, local));
    assert_eq!(net::remote_role(c2, local), NetRole::None);
}

#[test]
fn properties_replicate_by_condition() {
    let mut s = session(
        "net clients=2\n\
         spawn ReplicatedActor Box Health=100 Ammo=5 Team=red Score=3 Note=x owner=client1\n\
         run 2",
    );
    let (c1, c2) = (client(&s, 0), client(&s, 1));
    assert_eq!(prop(c1, "Box", "Health"), Some(Value::Int(100)));
    assert_eq!(prop(c2, "Box", "Health"), Some(Value::Int(100)));
    // COND_OwnerOnly: only the owner.
    assert_eq!(prop(c1, "Box", "Ammo"), Some(Value::Int(5)));
    assert_eq!(prop(c2, "Box", "Ammo"), Some(Value::Int(0)));
    // COND_SkipOwner: everyone but the owner.
    assert_eq!(prop(c1, "Box", "Score"), Some(Value::Int(0)));
    assert_eq!(prop(c2, "Box", "Score"), Some(Value::Int(3)));
    // Not replicated.
    assert_eq!(prop(c2, "Box", "Note"), Some(Value::Str(String::new())));
    // COND_InitialOnly: the first value only.
    exec(&mut s, "prop Box Team=blue Health=50\nrun 2");
    let (c1, c2) = (client(&s, 0), client(&s, 1));
    assert_eq!(prop(c1, "Box", "Team"), Some(Value::Str("red".into())));
    assert_eq!(prop(c2, "Box", "Health"), Some(Value::Int(50)));
}

#[test]
fn rep_notifies_run_on_change_before_begin_play() {
    let mut s = session("net clients=1\nspawn Gun G bReplicates=true Count=3\nrun 2");
    let c = client(&s, 0);
    assert_eq!(
        messages(c, "GunRep"),
        [
            "GunRep G Count old=Int(0) begun=false",
            "GunRep G Always old=Int(0) begun=false"
        ]
    );
    // A change notifies once; setting the same value again sends nothing.
    // `Always` (REPNOTIFY_Always) is not sent while it is unchanged either.
    exec(&mut s, "prop G Count=4\nrun 1\nprop G Count=4\nrun 1");
    let c = client(&s, 0);
    assert_eq!(
        messages(c, "GunRep").last().unwrap(),
        "GunRep G Count old=Int(3) begun=true"
    );
    assert_eq!(messages(c, "GunRep").len(), 3);
    // Changed on the client itself, then replicated with the same value as
    // the server's: OnChanged compares with the client's value.
    exec(&mut s, "on client1 prop G Always=7\nprop G Always=7\nrun 2");
    let c = client(&s, 0);
    assert_eq!(
        messages(c, "GunRep").last().unwrap(),
        "GunRep G Always old=Int(7) begun=true"
    );
}

#[test]
fn net_update_frequency_limits_updates() {
    let mut s = session(
        "net clients=1\n\
         spawn ReplicatedActor Slow NetUpdateFrequency=10\n\
         spawn ReplicatedActor Fast\n\
         run 1",
    );
    for i in 1..=60 {
        exec(
            &mut s,
            &format!("prop Slow Health={i}\nprop Fast Health={i}\nrun 1"),
        );
    }
    exec(&mut s, "run 1");
    let c = client(&s, 0);
    let slow = messages(c, "OnRep Slow Health").len();
    let fast = messages(c, "OnRep Fast Health").len();
    assert_eq!(fast, 60, "NetUpdateFrequency 100 sends every 60 Hz frame");
    assert!((10..=11).contains(&slow), "10 Hz over a second: {slow}");
}

#[test]
fn movement_replicates_to_simulated_proxies_with_smoothing() {
    // A projectile at 600 cm/s, seen by a client 50 ms behind.
    let s = session(
        "net clients=1 latency=50ms smoothing=0\n\
         spawn ReplicatedActor Ball loc=0,0,0 radius=10 vel=600,0,0 gravity=0\n\
         run 60",
    );
    let server_x = s.world.location(s.world.find_actor("Ball").unwrap()).x;
    let c = client(&s, 0);
    let x = c.location(c.find_actor("Ball").unwrap()).x;
    // Extrapolated with the replicated velocity, a frame on from when it
    // arrived, it is one latency less a frame behind (to within the
    // whole-centimetre quantization).
    assert!(
        (server_x - x - 20.0).abs() < 1.0,
        "client {x} server {server_x}"
    );

    // A sudden teleport of 100 cm is smoothed over 0.1 s, not snapped.
    let mut s = session(
        "net clients=1\n\
         spawn ReplicatedActor Box loc=0,0,0\n\
         run 2\n\
         move Box 100,0,0\n\
         run 2",
    );
    let c = client(&s, 0);
    let x1 = c.location(c.find_actor("Box").unwrap()).x;
    assert!(x1 > 0.0 && x1 < 100.0, "part way after a frame: {x1}");
    exec(&mut s, "run 6");
    let c = client(&s, 0);
    let x2 = c.location(c.find_actor("Box").unwrap()).x;
    assert!((x2 - 100.0).abs() < 1e-6, "there after 0.1 s: {x2}");

    // Beyond NetworkNoSmoothUpdateDistance it snaps.
    exec(&mut s, "move Box 1000,0,0\nrun 2");
    let c = client(&s, 0);
    let x3 = c.location(c.find_actor("Box").unwrap()).x;
    assert!((x3 - 1100.0).abs() < 1e-6, "snapped: {x3}");
}

#[test]
fn movement_is_quantized_as_frep_movement() {
    let s = session(
        "net clients=1 smoothing=0\n\
         spawn ReplicatedActor Box loc=10.4,20.6,0 rot=0,10,0\n\
         run 2",
    );
    let c = client(&s, 0);
    let t = c.world_transform(c.find_actor("Box").unwrap());
    assert_eq!((t.translation.x, t.translation.y), (10.0, 21.0));
    let yaw = t.rotation.rotator().yaw;
    // Byte components: 360/256 degree steps (10 deg -> 7 steps = 9.84375).
    assert!((yaw - 9.84375).abs() < 1e-6, "{yaw}");
}

#[test]
fn server_rpcs_need_an_owning_connection() {
    let mut s = session(
        "net clients=2 latency=50ms\n\
         spawn Gun G bReplicates=true owner=client1\n\
         run 5\n\
         on client1 rpc G ServerFire 1\n\
         on client2 rpc G ServerFire 2\n\
         run 10",
    );
    // From the owner: runs on the server one latency later.
    let fired = events(&s.world, "GunRpc ServerFire");
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].1, "GunRpc ServerFire [Int(1)] authority=true");
    assert!(
        fired[0].0 >= 9,
        "sent at frame 6, 3 frames of lag: {}",
        fired[0].0
    );
    // From another client: dropped there, with Unreal's warning.
    assert_eq!(
        messages(client(&s, 1), "RPCDropped"),
        ["RPCDropped No owning connection for actor G. Function ServerFire will not be processed."]
    );
    // Called on the server, a Server RPC just runs there.
    exec(&mut s, "rpc G ServerFire 3\nrun 1");
    assert_eq!(events(&s.world, "GunRpc ServerFire").len(), 2);
    // An unknown RPC is an error.
    let (_, err) = s.run_script("rpc G Nope");
    assert!(err.unwrap().contains("no RPC named"));
}

#[test]
fn client_and_multicast_rpcs_reach_their_clients() {
    let mut s = session(
        "net clients=2\n\
         spawn Gun G bReplicates=true owner=client2\n\
         spawn Gun Unowned bReplicates=true loc=500,0,0\n\
         run 2\n\
         rpc G ClientHit 5\n\
         rpc Unowned ClientHit 6\n\
         rpc G MulticastLog hello\n\
         run 2",
    );
    // A Client RPC runs on the owning client only...
    assert!(messages(client(&s, 0), "GunRpc ClientHit").is_empty());
    assert_eq!(
        messages(client(&s, 1), "GunRpc ClientHit"),
        ["GunRpc ClientHit [Int(5)] authority=false"]
    );
    // ...and on the server when no client owns the actor.
    assert_eq!(
        messages(&s.world, "GunRpc ClientHit"),
        ["GunRpc ClientHit [Int(6)] authority=true"]
    );
    // A multicast runs on the server and on every client.
    for w in [&s.world, client(&s, 0), client(&s, 1)] {
        assert_eq!(
            messages(w, "RPC G MulticastLog"),
            ["RPC G MulticastLog hello"]
        );
    }
    // Called on a client, a multicast runs there only.
    exec(&mut s, "on client1 rpc G MulticastLog local\nrun 2");
    assert_eq!(messages(client(&s, 0), "RPC G MulticastLog").len(), 2);
    assert_eq!(messages(client(&s, 1), "RPC G MulticastLog").len(), 1);
    assert_eq!(messages(&s.world, "RPC G MulticastLog").len(), 1);
}

#[test]
fn reliable_rpcs_survive_loss_in_order_and_unreliable_ones_do_not() {
    let mut s = session(
        "net clients=1 latency=20ms loss=0.5 seed=7\n\
         spawn Gun G bReplicates=true owner=client1\n\
         run 60",
    );
    for i in 0..40 {
        exec(
            &mut s,
            &format!("on client1 rpc G ServerFire {i}\non client1 rpc G ServerAim {i}\nrun 1"),
        );
    }
    exec(&mut s, "run 120");
    let fired: Vec<String> = messages(&s.world, "GunRpc ServerFire");
    let expected: Vec<String> = (0..40)
        .map(|i| format!("GunRpc ServerFire [Int({i})] authority=true"))
        .collect();
    assert_eq!(fired, expected, "every reliable RPC, once, in order");
    let aimed = messages(&s.world, "GunRpc ServerAim").len();
    assert!(
        aimed > 5 && aimed < 35,
        "about half the unreliable ones: {aimed}"
    );
}

#[test]
fn lost_property_updates_are_sent_again() {
    let mut s = session(
        "net clients=1 latency=30ms loss=0.6 seed=3\n\
         spawn ReplicatedActor Box Health=1\n\
         run 120",
    );
    exec(
        &mut s,
        "prop Box Health=2\nrun 1\nprop Box Health=3\nrun 240",
    );
    assert_eq!(prop(client(&s, 0), "Box", "Health"), Some(Value::Int(3)));
}

#[test]
fn distance_culling_destroys_after_the_relevant_timeout_and_respawns() {
    let mut s = session(
        "net clients=1\n\
         spawn Pawn Viewer loc=0,0,0 owner=client1\n\
         spawn ReplicatedActor Near loc=1000,0,0\n\
         spawn ReplicatedActor Far loc=20000,0,0\n\
         spawn ReplicatedActor Shout loc=20000,0,0 bAlwaysRelevant=true\n\
         spawn ReplicatedActor Mine loc=1000,0,0 bOnlyRelevantToOwner=true\n\
         spawn ReplicatedActor Close loc=600,0,0 NetCullDistanceSquared=250000\n\
         run 2",
    );
    let c = client(&s, 0);
    for (name, present) in [
        ("Near", true),
        ("Far", false),
        ("Shout", true),
        ("Mine", false),
        ("Close", false),
    ] {
        assert_eq!(c.find_actor(name).is_some(), present, "{name}");
    }
    // Owned, an owner-only actor is relevant.
    exec(&mut s, "netactor Mine owner=Viewer\nrun 2");
    assert!(client(&s, 0).find_actor("Mine").is_some());

    // Out of range: kept for RelevantTimeout (5 s), then destroyed.
    exec(&mut s, "move Near 30000,0,0\nrun 299");
    assert!(client(&s, 0).find_actor("Near").is_some());
    exec(&mut s, "run 2");
    assert!(client(&s, 0).find_actor("Near").is_none());
    assert_eq!(
        messages(client(&s, 0), "EndPlay Near"),
        ["EndPlay Near (Destroyed)"]
    );
    // Back in range: spawned again.
    exec(&mut s, "move Near -30000,0,0\nrun 2");
    let c = client(&s, 0);
    assert!(c.find_actor("Near").is_some());
    assert_eq!(messages(c, "NetSpawn Near").len(), 2);
    // Following the viewer: the viewer is its client's pawn.
    exec(&mut s, "move Viewer 20000,0,0\nrun 2");
    assert!(client(&s, 0).find_actor("Far").is_some());
}

#[test]
fn dormant_actors_wait_for_a_flush() {
    let mut s = session(
        "net clients=1\n\
         spawn ReplicatedActor Sleepy Health=1 NetDormancy=dormantall\n\
         run 2\n\
         prop Sleepy Health=2\n\
         run 5",
    );
    assert_eq!(prop(client(&s, 0), "Sleepy", "Health"), Some(Value::Int(1)));
    exec(&mut s, "flushdormancy Sleepy\nrun 2");
    assert_eq!(prop(client(&s, 0), "Sleepy", "Health"), Some(Value::Int(2)));
    exec(&mut s, "prop Sleepy Health=3\nrun 5");
    assert_eq!(prop(client(&s, 0), "Sleepy", "Health"), Some(Value::Int(2)));
    exec(&mut s, "netactor Sleepy NetDormancy=awake\nrun 2");
    assert_eq!(prop(client(&s, 0), "Sleepy", "Health"), Some(Value::Int(3)));
}

#[test]
fn a_client_steers_its_pawn_through_a_server_rpc() {
    let s = session(
        "net clients=2 latency=40ms\n\
         spawn Actor Floor box=5000,5000,10 collision=block\n\
         spawn Pawn Hero loc=0,0,100 capsule=34,88 collision=block walk=0,0 owner=client1\n\
         run 30\n\
         on client1 rpc Hero ServerInput 1,0,0\n\
         on client2 rpc Hero ServerInput -1,0,0\n\
         run 60",
    );
    let server = &s.world;
    let x = server.location(server.find_actor("Hero").unwrap()).x;
    assert!(x > 100.0, "walked forward on the server: {x}");
    // Both clients see it moved; client2's input was dropped.
    for c in 0..2 {
        let w = client(&s, c);
        let cx = w.location(w.find_actor("Hero").unwrap()).x;
        assert!(
            (cx - x).abs() < 40.0,
            "client{} sees {cx}, server {x}",
            c + 1
        );
    }
    assert_eq!(messages(client(&s, 1), "RPCDropped").len(), 1);
}

fn frame_log(script: &str) -> Vec<String> {
    let mut s = Session::new(make_world);
    s.frame_log = Some(Vec::new());
    let (_, err) = s.run_script(script);
    assert_eq!(err, None);
    s.frame_log.unwrap()
}

#[test]
fn runs_are_deterministic_per_seed() {
    let script = |seed: u32| {
        format!(
            "net clients=2 latency=30ms loss=0.3 seed={seed}\n\
             spawn ReplicatedActor Ball loc=0,0,0 radius=10 vel=300,100,0 gravity=0\n\
             spawn Gun G bReplicates=true owner=client1\n\
             run 10\n\
             on client1 rpc G ServerAim 1\n\
             rpc G MulticastLogUnreliable x\n\
             run 60"
        )
    };
    let a = frame_log(&script(1));
    assert_eq!(a, frame_log(&script(1)));
    assert_ne!(a, frame_log(&script(2)));
    // Each frame lists the clients' worlds.
    let line = unrealrs_core::Json::parse(a.last().unwrap()).unwrap();
    let worlds = line.get("worlds").unwrap();
    assert!(worlds
        .get("client2")
        .and_then(|w| w.get("actors"))
        .and_then(|a| a.get("Ball"))
        .is_some());
}

#[test]
fn standalone_worlds_run_rpcs_locally() {
    let s = session("spawn Gun G bReplicates=true\nrpc G ClientHit 1\nrpc G ServerFire 2");
    assert_eq!(net::net_mode(&s.world), NetMode::Standalone);
    assert_eq!(
        messages(&s.world, "GunRpc"),
        [
            "GunRpc ClientHit [Int(1)] authority=true",
            "GunRpc ServerFire [Int(2)] authority=true"
        ]
    );
}

#[test]
fn rep_condition_and_property_builders() {
    let p = RepProperty::new("X")
        .condition(RepCondition::OwnerOnly)
        .notify();
    assert!(p.notify && !p.notify_always);
    assert_eq!(p.condition, RepCondition::OwnerOnly);
}

#[test]
fn blueprint_classes_replicate_variables_and_call_rpcs() {
    let s = session(
        "net clients=2 latency=20ms\n\
         class Door : Actor\n\
         \x20 defaults box=50,10,100 collision=block bReplicates=true\n\
         \x20 var Open = false replicated repnotify\n\
         \x20 var Code = 7 replicated=owner\n\
         \x20 var Local = 1\n\
         \x20 event BeginPlay\n\
         \x20   if GetNetMode() == \"NM_Client\"\n\
         \x20     PrintString(\"door role \" + GetLocalRole(self) + \" authority \" + HasAuthority(self))\n\
         \x20     ServerOpen(\"please\")\n\
         \x20   end\n\
         \x20 end\n\
         \x20 function OnRep_Open\n\
         \x20   PrintString(\"door open \" + Open + \" on \" + GetNetMode())\n\
         \x20 end\n\
         \x20 event ServerOpen(Word) server reliable\n\
         \x20   PrintString(\"asked \" + Word + \" server \" + IsServer())\n\
         \x20   Open = true\n\
         \x20   Code = 42\n\
         \x20   Local = 5\n\
         \x20   Boom(GetActorLocation(self), self)\n\
         \x20 end\n\
         \x20 event Boom(Where, Who) multicast reliable\n\
         \x20   PrintString(\"boom \" + Where.X + \" by \" + GetObjectName(Who) + \" on \" + GetNetMode())\n\
         \x20 end\n\
         end\n\
         spawn Door D loc=300,0,100 owner=client1\n\
         run 30",
    );
    // Both clients spawned it with the class; only the owner's Server RPC ran.
    assert_eq!(
        messages(client(&s, 0), "door role"),
        ["door role ROLE_SimulatedProxy authority false"]
    );
    assert_eq!(messages(&s.world, "asked"), ["asked please server true"]);
    assert_eq!(
        messages(client(&s, 1), "RPCDropped"),
        ["RPCDropped No owning connection for actor D. Function ServerOpen will not be processed."]
    );
    // Set on the server, OnRep_Open runs there (as Set w/ Notify does) and on
    // each client when the value arrives.
    assert_eq!(
        messages(&s.world, "door open"),
        ["door open true on NM_DedicatedServer"]
    );
    for c in 0..2 {
        assert_eq!(
            messages(client(&s, c), "door open"),
            ["door open true on NM_Client"]
        );
        assert_eq!(prop(client(&s, c), "D", "Open"), Some(Value::Bool(true)));
        // Not replicated.
        assert_eq!(prop(client(&s, c), "D", "Local"), Some(Value::Int(1)));
        assert_eq!(
            messages(client(&s, c), "boom"),
            ["boom 300.0 by D on NM_Client"]
        );
    }
    // Owner only.
    assert_eq!(prop(client(&s, 0), "D", "Code"), Some(Value::Int(42)));
    assert_eq!(prop(client(&s, 1), "D", "Code"), Some(Value::Int(7)));
    assert_eq!(
        messages(&s.world, "boom"),
        ["boom 300.0 by D on NM_DedicatedServer"]
    );
}

#[test]
fn blueprint_rpcs_run_at_once_in_a_standalone_game_and_bad_declarations_fail() {
    let mut s = session(
        "class Bell : Actor\n\
         \x20 var Rung = 0 replicated repnotify=always\n\
         \x20 event BeginPlay\n\
         \x20   Ring(3)\n\
         \x20   PrintString(\"after ring \" + Rung + \" \" + IsStandalone() + \" \" + IsLocallyControlled(self))\n\
         \x20 end\n\
         \x20 event Ring(Times) client\n\
         \x20   Rung = Times\n\
         \x20 end\n\
         \x20 event OnRep_Rung\n\
         \x20   PrintString(\"rung \" + Rung)\n\
         \x20 end\n\
         end\n\
         spawn Bell B\n\
         run 1",
    );
    assert_eq!(messages(&s.world, "rung"), ["rung 3"]);
    assert_eq!(
        messages(&s.world, "after ring"),
        ["after ring 3 true false"]
    );
    for bad in [
        "class X : Actor\n var A = 1 repnotify\nend",
        "class X : Actor\n var A = 1 replicated=sometimes\nend",
        "class X : Actor\n function F() server\n end\nend",
        "class X : Actor\n event E() reliable\n end\nend",
        "class X : Actor\n event E() sideways\n end\nend",
    ] {
        let (_, err) = s.run_script(bad);
        assert!(err.is_some(), "{bad}");
    }
}

#[test]
fn a_predicting_client_moves_at_once_and_is_corrected_when_it_strays() {
    let scene = |predict: bool| {
        format!(
            "net clients=1 latency=100ms predict={predict}\n\
             spawn Actor Ground loc=0,0,-50 box=5000,5000,50 collision=block\n\
             spawn Pawn Hero loc=0,0,90.15 capsule=34,88 collision=block walk=0,0 owner=client1\n\
             run 30\n\
             on client1 rpc Hero ServerInput 1,0,0\n\
             run 2"
        )
    };
    let x = |w: &World| w.location(w.find_actor("Hero").unwrap()).x;
    // Without prediction the client's character waits for the server's
    // movement, a round trip; with it, it moves this frame.
    let s = session(&scene(false));
    assert_eq!(x(client(&s, 0)), 0.0);
    let mut s = session(&scene(true));
    assert!(x(client(&s, 0)) > 0.5, "{}", x(client(&s, 0)));
    assert_eq!(x(&s.world), 0.0, "the moves are still on their way");
    // The server moves by the same moves 100 ms later, so with a steady
    // latency the prediction holds and nothing is corrected.
    exec(
        &mut s,
        "run 60\non client1 rpc Hero ServerInput 0,0,0\nrun 90",
    );
    let c = &s.net.as_ref().unwrap().clients[0];
    assert_eq!(
        c.corrections,
        0,
        "{:?}",
        messages(client(&s, 0), "NetCorrection")
    );
    assert!(x(&s.world) > 300.0);
    assert!(
        (x(client(&s, 0)) - x(&s.world)).abs() < 1.0,
        "{} {}",
        x(client(&s, 0)),
        x(&s.world)
    );
    // Moved on the server alone, the character strays from the prediction:
    // the client takes the server's position.
    exec(&mut s, "move Hero 0,200,0\nrun 30");
    assert!(s.net.as_ref().unwrap().clients[0].corrections >= 1);
    assert!(!messages(client(&s, 0), "NetCorrection Hero").is_empty());
    let y = |w: &World| w.location(w.find_actor("Hero").unwrap()).y;
    assert!(
        (y(client(&s, 0)) - 200.0).abs() < 1.0,
        "{}",
        y(client(&s, 0))
    );
    // Losing packets, the server misses moves (keeping the last input), and
    // corrections bring the client back to it.
    let mut s = session(&scene(true).replace("latency=100ms", "latency=100ms loss=0.3 seed=4"));
    exec(&mut s, "run 60\non client1 rpc Hero ServerInput 0,1,0\nrun 40\non client1 rpc Hero ServerInput 0,0,0\nrun 120");
    let (c, sv) = (client(&s, 0), &s.world);
    let gap = (c.location(c.find_actor("Hero").unwrap())
        - sv.location(sv.find_actor("Hero").unwrap()))
    .size();
    assert!(gap < 2.0, "client and server {gap} cm apart");
    let corrections = s.net.as_ref().unwrap().clients[0].corrections;
    assert!(
        corrections <= 3,
        "{:?}",
        events(client(&s, 0), "NetCorrection")
    );
}
