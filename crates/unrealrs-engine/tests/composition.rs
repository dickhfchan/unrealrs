//! Systems used together from game code, as the sample game
//! `examples/arena.ues` uses them: regressions for what did not compose
//! before (behaviour trees only reachable from the script, damage and
//! perception events that never reached the actors' behaviours, AI pawns
//! only creatable by a scene line, properties that could not be set before
//! a run-time spawn began play, and destroyed targets perceived for ever).

use std::cell::RefCell;
use std::rc::Rc;

use unrealrs_core::{Transform, Vector};
use unrealrs_engine::perception::{AIPerceptionComponent, Sense, SightConfig, Stimulus};
use unrealrs_engine::script::Session;
use unrealrs_engine::*;

const FLOOR: &str = "\
    set kill_z=-100000\n\
    spawn Actor Floor loc=0,0,-10 box=3000,3000,10 collision=block\n\
    navmesh min=-3000,-3000,-100 max=3000,3000,600\n";

thread_local! {
    /// What the `Listener` behaviours heard of, in order.
    static HEARD: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn heard() -> Vec<String> {
    HEARD.with(|h| h.borrow().clone())
}

/// Records its damage and perception events.
#[derive(Default)]
struct Listener {
    health: f64,
}

impl Behavior for Listener {
    fn take_damage(
        &mut self,
        me: ActorId,
        damage: f64,
        event: &DamageEvent,
        instigator: Option<ActorId>,
        _causer: Option<ActorId>,
        world: &mut World,
    ) {
        self.health -= damage;
        let kind = match event {
            DamageEvent::Generic => "generic",
            DamageEvent::Point { .. } => "point",
            DamageEvent::Radial { .. } => "radial",
        };
        let line = format!(
            "damage {} {damage} {kind} by {}",
            world.actor_name(me),
            instigator.map_or("None".into(), |i| world.actor_name(i))
        );
        HEARD.with(|h| h.borrow_mut().push(line));
    }

    fn target_perception_updated(&mut self, me: ActorId, s: &Stimulus, world: &mut World) {
        let line = format!(
            "perceive {} {} {:?} {}",
            world.actor_name(me),
            world.actor_name(s.target),
            s.sense,
            s.sensed
        );
        HEARD.with(|h| h.borrow_mut().push(line));
    }
}

fn make_world() -> World {
    let mut w = World::new();
    w.register_class("Listener", Some("Pawn"), || {
        Box::new(Listener { health: 100.0 })
    });
    w
}

fn session(lines: &str) -> Session {
    HEARD.with(|h| h.borrow_mut().clear());
    let mut s = Session::new(make_world);
    let (out, err) = s.run_script(&format!("{FLOOR}{lines}"));
    assert_eq!(err, None, "{out:?}");
    s
}

#[test]
fn damage_reaches_the_damaged_actors_behaviour() {
    let mut s = session(
        "spawn Listener Target loc=0,0,90 capsule=34,88 collision=block walk=0,0\n\
         spawn Pawn Shooter loc=-500,0,90 capsule=34,88 collision=block walk=0,0 ai=true\n\
         run 1\n\
         damage Target 30 instigator=Shooter\n\
         pointdamage Target 12.5 from=-500,0,90 instigator=Shooter\n",
    );
    assert_eq!(
        heard(),
        [
            "damage Target 30 generic by Shooter",
            "damage Target 12.5 point by Shooter"
        ]
    );
    let id = s.world.find_actor("Target").unwrap();
    assert_eq!(s.world.behavior::<Listener>(id).unwrap().health, 57.5);
    // Damage it cannot take never reaches it.
    s.world.actor_mut(id).unwrap().can_be_damaged = false;
    s.exec_line("damage Target 30").unwrap();
    assert_eq!(heard().len(), 2);
}

#[test]
fn perception_updates_reach_the_listeners_behaviour_and_forget_the_destroyed() {
    let mut s = session(
        "spawn Listener Guard loc=0,0,90 capsule=34,88 collision=block walk=0,0 ai=true\n\
         perception Guard sight SightRadius=1000\n\
         perception Guard hearing HearingRange=1000\n\
         spawn Pawn Thief loc=500,0,90 capsule=34,88 collision=block walk=0,0\n\
         run 2\n\
         noise Thief\n\
         run 3\n",
    );
    assert_eq!(
        heard(),
        [
            "perceive Guard Thief Sight true",
            "perceive Guard Thief Hearing true"
        ]
    );
    let guard = s.world.find_actor("Guard").unwrap();
    let perceived = |s: &Session| {
        s.world
            .component::<AIPerceptionComponent>(guard)
            .unwrap()
            .perceived(Sense::Sight)
    };
    assert_eq!(perceived(&s).len(), 1);
    // A destroyed target is forgotten (it used to stay "seen" for ever).
    s.exec_line("destroy Thief").unwrap();
    s.exec_line("run 2").unwrap();
    assert!(perceived(&s).is_empty());
    assert!(s
        .world
        .component::<AIPerceptionComponent>(guard)
        .unwrap()
        .stimuli()
        .is_empty());
}

/// Counts how often it runs, on the world's AI library.
struct Count;

impl bt::BTTask for Count {
    fn execute(&mut self, cx: &mut bt::BTContext) -> bt::NodeResult {
        cx.log(format!("Counted {}", cx.world.actor_name(cx.pawn)));
        bt::NodeResult::Succeeded
    }
}

fn counting_world() -> World {
    let mut w = World::new();
    w.ai.register_task("Count", || Box::new(Count));
    w
}

#[test]
fn game_code_runs_a_scenes_tree_on_an_ai_pawn_it_spawns_during_play() {
    // The Rust task is registered by the world factory, so every session made
    // from it (`run`, `mcp`, `play`) and every `reset` has it.
    let mut s = Session::new(counting_world);
    let script = format!(
        "{FLOOR}blackboard BB Goal:vector\n\
         tree T blackboard=BB\n\
         sequence\n\
         \x20 task Count\n\
         \x20 wait 1\n\
         end\n\
         run 1\n"
    );
    let (out, err) = s.run_script(&script);
    assert_eq!(err, None, "{out:?}");
    // Spawned during play, its properties set before it begins play.
    let begun = Rc::new(RefCell::new(None));
    let seen = Rc::clone(&begun);
    let id = s
        .world
        .spawn_deferred(
            "Pawn",
            Transform::from_location(Vector::new(0.0, 0.0, 90.15)),
            Some("Late"),
            move |w, id| {
                *seen.borrow_mut() = Some(w.has_begun_play() && w.actor(id).is_some());
                w.add_component(
                    id,
                    ShapeComponent::capsule(34.0, 88.0).with_response(CollisionResponse::Block),
                );
                if let Some(a) = w.actor_mut(id) {
                    a.life_span = 30.0;
                }
            },
        )
        .unwrap();
    assert_eq!(*begun.borrow(), Some(true));
    assert_eq!(s.world.actor(id).unwrap().life_span, 30.0);
    // No AI controller yet: an AI controller possesses it from Rust.
    let tree = s.world.ai.tree("T").unwrap();
    assert!(bt::run_behavior_tree(&mut s.world, id, Rc::clone(&tree), 1).is_err());
    assert!(
        ai::possess(&mut s.world, id).is_err(),
        "not a character yet"
    );
    s.world
        .add_component(id, CharacterMovementComponent::default());
    ai::possess(&mut s.world, id).unwrap();
    assert!(s
        .world
        .component::<CharacterMovementComponent>(id)
        .unwrap()
        .has_controller());
    bt::run_behavior_tree(&mut s.world, id, tree, 1).unwrap();
    let (out, _) = s.run_script("run 3\n");
    assert!(out.iter().any(|l| l.ends_with("Counted Late")), "{out:?}");
    // It walks where it is sent, over the navmesh.
    let (out, err) = s.run_script("moveto Late 400,0,90\nrun 120\n");
    assert_eq!(err, None, "{out:?}");
    assert!(s.world.location(id).x > 350.0);
    // A reset world keeps the factory's registrations; trees come again
    // from the script.
    let (_, err) = s.run_script("reset\n");
    assert_eq!(err, None);
    assert!(s.world.ai.tree("T").is_none());
    assert!(s.world.ai.tasks.contains_key("count"));
}

#[test]
fn a_spawned_sight_listener_sees_without_a_scene_line() {
    // Perception added from Rust to a pawn an AI controller possesses.
    let mut s = session(
        "spawn Pawn Thief loc=600,0,90 capsule=34,88 collision=block walk=0,0\n\
         run 1\n",
    );
    let id = s
        .world
        .spawn_deferred(
            "Listener",
            Transform::from_location(Vector::new(0.0, 0.0, 90.15)),
            Some("Watcher"),
            |w, id| {
                w.add_component(
                    id,
                    ShapeComponent::capsule(34.0, 88.0).with_response(CollisionResponse::Block),
                );
                w.add_component(id, CharacterMovementComponent::default());
                ai::possess(w, id).unwrap();
                let mut p = AIPerceptionComponent::default();
                p.sight = Some(SightConfig::default());
                w.add_component(id, p);
            },
        )
        .unwrap();
    s.exec_line("run 2").unwrap();
    assert_eq!(heard(), ["perceive Watcher Thief Sight true"]);
    assert!(s.world.is_valid(id));
}
