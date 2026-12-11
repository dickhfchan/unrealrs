use std::cell::RefCell;
use std::rc::Rc;

use unrealrs_core::{Rotator, Transform, Value, Vector};
use unrealrs_engine::*;

thread_local! {
    static TRACE: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn trace(s: impl Into<String>) {
    TRACE.with(|t| t.borrow_mut().push(s.into()));
}
fn take_trace() -> Vec<String> {
    TRACE.with(|t| std::mem::take(&mut *t.borrow_mut()))
}

#[derive(Default)]
struct Probe {
    label: String,
}

impl Behavior for Probe {
    fn construct(&mut self, me: ActorId, w: &mut World) {
        self.label = w.actor_name(me);
        trace(format!("construct {}", self.label));
    }
    fn begin_play(&mut self, _: ActorId, _: &mut World) {
        trace(format!("begin {}", self.label));
    }
    fn tick(&mut self, _: ActorId, _: &mut World, _: f64) {
        trace(format!("tick {}", self.label));
    }
    fn end_play(&mut self, _: ActorId, _: &mut World, reason: EndPlayReason) {
        trace(format!("end {} {:?}", self.label, reason));
    }
    fn begin_overlap(&mut self, _: ActorId, other: ActorId, w: &mut World) {
        trace(format!("overlap {} {}", self.label, w.actor_name(other)));
    }
    fn set_property(&mut self, name: &str, value: &Value) -> bool {
        match (name, value) {
            ("Label", Value::Str(s)) => {
                self.label = s.clone();
                true
            }
            _ => false,
        }
    }
}

fn world_with_probe() -> World {
    let mut w = World::new();
    w.register_class("Probe", Some("Actor"), || Box::new(Probe::default()));
    w
}

const DT: f64 = 1.0 / 60.0;

#[test]
fn lifecycle_order() {
    take_trace();
    let mut w = world_with_probe();
    let a = w.spawn("Probe", Transform::IDENTITY, Some("A")).unwrap();
    assert_eq!(take_trace(), ["construct A"]);
    w.tick(DT);
    assert_eq!(take_trace(), ["begin A", "tick A"]);
    // Spawned while playing: BeginPlay immediately, first tick on the following frame.
    w.spawn("Probe", Transform::IDENTITY, Some("B")).unwrap();
    assert_eq!(take_trace(), ["construct B", "begin B"]);
    assert!(w.destroy(a));
    assert!(!w.is_valid(a));
    assert!(!w.destroy(a));
    w.tick(DT);
    assert_eq!(take_trace(), ["end A Destroyed", "tick B"]);
    w.end_play();
    assert_eq!(take_trace(), ["end B Quit"]);
    assert!(w.actor_ids().is_empty());
}

#[test]
fn stale_handles_do_not_alias_reused_slots() {
    let mut w = world_with_probe();
    let a = w.spawn("Actor", Transform::IDENTITY, None).unwrap();
    w.tick(DT);
    w.destroy(a);
    w.tick(DT);
    let b = w.spawn("Actor", Transform::IDENTITY, None).unwrap();
    assert!(w.is_valid(b));
    assert!(!w.is_valid(a));
    assert_ne!(a, b);
}

#[test]
fn tick_groups_run_in_order() {
    take_trace();
    let mut w = world_with_probe();
    let late = w.spawn("Probe", Transform::IDENTITY, Some("Late")).unwrap();
    w.spawn("Probe", Transform::IDENTITY, Some("Early"))
        .unwrap();
    w.actor_mut(late).unwrap().tick_group = TickGroup::PostPhysics;
    w.begin_play();
    take_trace();
    w.tick(DT);
    assert_eq!(take_trace(), ["tick Early", "tick Late"]);
}

#[test]
fn class_hierarchy_and_names() {
    let mut w = world_with_probe();
    assert!(w.class_is_a("PlayerController", "Actor"));
    assert!(w.class_is_a("gamemodebase", "Info"));
    assert!(!w.class_is_a("Pawn", "Controller"));
    assert!(w.spawn("Nope", Transform::IDENTITY, None).is_err());
    let a = w.spawn("Pawn", Transform::IDENTITY, None).unwrap();
    let b = w.spawn("Pawn", Transform::IDENTITY, None).unwrap();
    assert_eq!(w.actor_name(a), "Pawn_0");
    assert_eq!(w.actor_name(b), "Pawn_1");
    let c = w.spawn("Pawn", Transform::IDENTITY, Some("Hero")).unwrap();
    let d = w.spawn("Pawn", Transform::IDENTITY, Some("Hero")).unwrap();
    assert_eq!(w.actor_name(c), "Hero");
    assert_eq!(w.actor_name(d), "Hero_0");
    assert_eq!(w.actors_of_class("Pawn").len(), 4);
    assert_eq!(w.find_actor("hero"), Some(c));
    let p = w.spawn("Probe", Transform::IDENTITY, None).unwrap();
    assert!(w.set_property(p, "Label", &Value::Str("x".into())));
    assert!(!w.set_property(p, "Missing", &Value::Int(1)));
}

#[test]
fn projectile_free_fall_matches_kinematics() {
    let mut w = World::new();
    let ball = w
        .spawn(
            "Actor",
            Transform::from_location(Vector::new(0.0, 0.0, 1000.0)),
            None,
        )
        .unwrap();
    w.add_component(
        ball,
        ProjectileMovementComponent::new(Vector::new(300.0, 0.0, 0.0)),
    );
    for _ in 0..60 {
        w.tick(DT);
    }
    // z = z0 + 0.5 * g * t^2 = 1000 - 490 after one second; x = 300.
    let loc = w.location(ball);
    assert!(loc.equals(Vector::new(300.0, 0.0, 510.0), 1e-6), "{loc:?}");
    let v = w
        .component::<ProjectileMovementComponent>(ball)
        .unwrap()
        .velocity;
    assert!(v.equals(Vector::new(300.0, 0.0, -980.0), 1e-6), "{v:?}");
}

#[test]
fn kill_z_and_life_span() {
    let mut w = World::new();
    w.settings.kill_z = -100.0;
    let faller = w
        .spawn("Actor", Transform::IDENTITY, Some("Faller"))
        .unwrap();
    w.add_component(faller, ProjectileMovementComponent::new(Vector::ZERO));
    let brief = w
        .spawn("Actor", Transform::IDENTITY, Some("Brief"))
        .unwrap();
    w.actor_mut(brief).unwrap().life_span = 0.1;
    for _ in 0..5 {
        w.tick(DT);
    }
    assert!(w.is_valid(brief));
    w.tick(DT); // 6 frames = 0.1 s
    assert!(!w.is_valid(brief));
    for _ in 0..60 {
        w.tick(DT);
    }
    assert!(!w.is_valid(faller));
    let log: Vec<&str> = w.events.iter().map(|e| e.message.as_str()).collect();
    assert_eq!(
        log,
        [
            "EndPlay Brief (LifeSpanExpired)",
            "EndPlay Faller (FellOutOfWorld)"
        ]
    );
}

#[test]
fn overlap_begin_and_end_events() {
    take_trace();
    let mut w = world_with_probe();
    let zone = w
        .spawn(
            "Probe",
            Transform::from_location(Vector::new(500.0, 0.0, 0.0)),
            Some("Zone"),
        )
        .unwrap();
    w.add_component(zone, ShapeComponent::sphere(100.0));
    let mover = w
        .spawn("Probe", Transform::IDENTITY, Some("Mover"))
        .unwrap();
    w.add_component(mover, ShapeComponent::sphere(50.0));
    let mut movement = ProjectileMovementComponent::new(Vector::new(600.0, 0.0, 0.0));
    movement.gravity_scale = 0.0;
    w.add_component(mover, movement);
    for _ in 0..120 {
        w.tick(DT);
    }
    let overlaps: Vec<String> = take_trace()
        .into_iter()
        .filter(|t| t.starts_with("overlap"))
        .collect();
    assert_eq!(overlaps, ["overlap Zone Mover", "overlap Mover Zone"]);
    let log: Vec<(u64, &str)> = w
        .events
        .iter()
        .map(|e| (e.frame, e.message.as_str()))
        .collect();
    // Gap closes to 150 cm at x = 350 (frame 35) and reopens past x = 650 (frame 66).
    assert_eq!(
        log,
        [
            (35, "BeginOverlap Zone Mover"),
            (66, "EndOverlap Zone Mover")
        ]
    );
    assert!(!w.are_overlapping(zone, mover));
}

#[test]
fn timers_fire_loop_and_clear_with_owner() {
    let mut w = World::new();
    let owner = w.spawn("Actor", Transform::IDENTITY, None).unwrap();
    let count = Rc::new(RefCell::new((0, 0, 0)));
    let c = count.clone();
    w.set_timer(None, 0.5, false, move |_| c.borrow_mut().0 += 1);
    let c = count.clone();
    let looping = w.set_timer(None, 0.25, true, move |_| c.borrow_mut().1 += 1);
    let c = count.clone();
    w.set_timer(Some(owner), 0.25, true, move |_| c.borrow_mut().2 += 1);
    for _ in 0..30 {
        w.tick(DT); // 0.5 s
    }
    assert_eq!(*count.borrow(), (1, 2, 2));
    w.destroy(owner);
    for _ in 0..30 {
        w.tick(DT); // 1.0 s
    }
    assert_eq!(*count.borrow(), (1, 4, 2));
    w.clear_timer(looping);
    assert!(!w.is_timer_active(looping));
    // A long frame fires a looping timer once per elapsed period.
    let c = count.clone();
    w.set_timer(None, 0.1, true, move |_| c.borrow_mut().0 += 10);
    w.tick(0.35);
    assert_eq!(count.borrow().0, 31);
}

#[test]
fn timer_callback_can_spawn_and_clear_itself() {
    let mut w = World::new();
    let handle = Rc::new(RefCell::new(None));
    let h = handle.clone();
    let t = w.set_timer(None, 0.1, true, move |w| {
        w.spawn("Actor", Transform::IDENTITY, None).unwrap();
        if w.actor_ids().len() == 3 {
            w.clear_timer(h.borrow().unwrap());
        }
    });
    *handle.borrow_mut() = Some(t);
    for _ in 0..120 {
        w.tick(DT);
    }
    assert_eq!(w.actor_ids().len(), 3);
}

#[test]
fn attachment_keeps_world_transform_and_follows_parent() {
    let mut w = World::new();
    let parent = w
        .spawn(
            "Actor",
            Transform::new(Rotator::ZERO, Vector::new(100.0, 0.0, 0.0), Vector::ONE),
            None,
        )
        .unwrap();
    let child = w
        .spawn(
            "Actor",
            Transform::from_location(Vector::new(200.0, 0.0, 0.0)),
            None,
        )
        .unwrap();
    assert!(w.attach(child, parent));
    assert!(!w.attach(parent, child), "cycles are refused");
    assert!(w.location(child).equals(Vector::new(200.0, 0.0, 0.0), 1e-9));
    // Yaw the parent 90 degrees: the child swings from +X of the parent to +Y.
    w.set_world_transform(
        parent,
        Transform::new(
            Rotator::new(0.0, 90.0, 0.0),
            Vector::new(100.0, 0.0, 0.0),
            Vector::ONE,
        ),
    );
    assert!(w
        .location(child)
        .equals(Vector::new(100.0, 100.0, 0.0), 1e-9));
    w.set_location(child, Vector::new(0.0, 0.0, 50.0));
    assert!(w.location(child).equals(Vector::new(0.0, 0.0, 50.0), 1e-9));
    // Destroying the parent detaches the child where it stands.
    w.destroy(parent);
    assert!(w.location(child).equals(Vector::new(0.0, 0.0, 50.0), 1e-9));
    assert!(w.actor(child).unwrap().parent.is_none());
}

#[test]
fn game_mode_spawns_and_possesses_default_pawn() {
    let mut w = World::new();
    w.settings.game_mode_class = Some("GameModeBase".into());
    w.spawn(
        "PlayerStart",
        Transform::from_location(Vector::new(10.0, 20.0, 30.0)),
        None,
    )
    .unwrap();
    w.begin_play();
    let pawns = w.actors_of_class("Pawn");
    assert_eq!(pawns.len(), 1);
    assert_eq!(w.location(pawns[0]), Vector::new(10.0, 20.0, 30.0));
    assert!(w.actor(pawns[0]).unwrap().has_begun_play());
    let pc = w.actors_of_class("PlayerController")[0];
    assert_eq!(
        w.behavior::<PlayerController>(pc).unwrap().pawn,
        Some(pawns[0])
    );
    assert_eq!(w.events[0].message, "Possess PlayerController_0 -> Pawn_0");
    assert!(w.to_json().contains("\"Pawn\":\"Pawn_0\""));
}

#[test]
fn kill_z_is_checked_by_movement_at_the_start_of_its_next_tick() {
    // UE 5.8.4 (examples/walk.ues): the Hero is destroyed the frame after the one
    // that carried it below KillZ; probes/floor_band.ues: a box that never moves
    // stays below KillZ.
    let mut w = World::new();
    w.settings.kill_z = -1.0;
    let faller = w
        .spawn("Actor", Transform::IDENTITY, Some("Faller"))
        .unwrap();
    w.add_component(faller, ProjectileMovementComponent::new(Vector::ZERO));
    let buried = w
        .spawn(
            "Actor",
            Transform::from_location(Vector::new(0.0, 0.0, -500.0)),
            Some("Buried"),
        )
        .unwrap();
    let mut frames = 0;
    while w.location(faller).z >= -1.0 {
        w.tick(DT);
        frames += 1;
        assert!(frames < 60, "never fell below KillZ");
    }
    assert!(
        w.is_valid(faller),
        "survives the frame that carried it below KillZ"
    );
    w.tick(DT);
    assert!(
        !w.is_valid(faller),
        "destroyed at the start of its next tick"
    );
    assert!(w.is_valid(buried));
}
