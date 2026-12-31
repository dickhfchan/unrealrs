use std::cell::RefCell;

use unrealrs_core::{Rotator, Transform, Vector};
use unrealrs_engine::script::Session;
use unrealrs_engine::*;

const DT: f64 = 1.0 / 60.0;

fn at(x: f64, y: f64, z: f64) -> Transform {
    Transform::from_location(Vector::new(x, y, z))
}

fn messages(w: &World) -> Vec<&str> {
    w.events.iter().map(|e| e.message.as_str()).collect()
}

/// A floor whose top face is at z = 0, and a radius-10 ball resting-height 10 above it.
fn floor_and_ball(w: &mut World, ball_z: f64, movement: ProjectileMovementComponent) -> ActorId {
    let floor = w
        .spawn("Actor", at(0.0, 0.0, -10.0), Some("Floor"))
        .unwrap();
    let slab = ShapeComponent::cuboid(Vector::new(500.0, 500.0, 10.0));
    w.add_component(floor, slab.with_response(CollisionResponse::Block));
    let ball = w
        .spawn("Actor", at(0.0, 0.0, ball_z), Some("Ball"))
        .unwrap();
    w.add_component(
        ball,
        ShapeComponent::sphere(10.0).with_response(CollisionResponse::Block),
    );
    w.add_component(ball, movement);
    ball
}

#[test]
fn projectile_stops_on_blocking_floor() {
    let mut w = World::new();
    let ball = floor_and_ball(
        &mut w,
        110.0,
        ProjectileMovementComponent::new(Vector::ZERO),
    );
    for _ in 0..120 {
        w.tick(DT);
    }
    assert_eq!(messages(&w), ["Hit Ball Floor", "ProjectileStop Ball"]);
    // A blocked move stops short of the contact by a tenth of the move (0.1..=1 cm)
    // plus a thousandth of it, as in UE 5.8.4: the last move of a 100 cm fall is
    // several cm long, so the ball rests most of a cm above the floor.
    let z = w.location(ball).z;
    assert!(
        (10.1..11.1).contains(&z),
        "rests short of the floor, got {z}"
    );
    let movement = w.component::<ProjectileMovementComponent>(ball).unwrap();
    assert!(movement.stopped);
    assert_eq!(movement.velocity, Vector::ZERO);
}

#[test]
fn bounce_keeps_the_configured_fraction_of_normal_speed() {
    let mut w = World::new();
    let mut movement = ProjectileMovementComponent::new(Vector::new(120.0, 0.0, 0.0));
    movement.should_bounce = true;
    movement.bounciness = 0.5;
    movement.friction = 0.0;
    let ball = floor_and_ball(&mut w, 110.0, movement);
    let mut apex_after_bounce: f64 = 0.0;
    for _ in 0..60 {
        w.tick(DT);
        if !w.events.is_empty() && w.events.len() < 2 {
            apex_after_bounce = apex_after_bounce.max(w.location(ball).z);
        }
    }
    // A 100 cm fall lands at sqrt(2*980*100) = 442.7 cm/s; half of that carries the
    // ball back up 25 cm, so its centre peaks 35 cm above the floor.
    // It bounces from where it stopped short of the floor, under 1 cm up.
    assert!(
        (35.0..36.0).contains(&apex_after_bounce),
        "apex {apex_after_bounce}"
    );
    // With no friction, speed along the floor is untouched by the bounce.
    let v = w
        .component::<ProjectileMovementComponent>(ball)
        .unwrap()
        .velocity;
    assert!((v.x - 120.0).abs() < 1e-9);
    // Stopping short at the bounce costs a little distance along the path.
    assert!((w.location(ball).x - 120.0).abs() < 0.01);
}

#[test]
fn bouncing_ball_eventually_comes_to_rest() {
    let mut w = World::new();
    let mut movement = ProjectileMovementComponent::new(Vector::ZERO);
    movement.should_bounce = true;
    movement.bounciness = 0.5;
    let ball = floor_and_ball(&mut w, 60.0, movement);
    for _ in 0..600 {
        w.tick(DT);
    }
    assert_eq!(messages(&w).last(), Some(&"ProjectileStop Ball"));
    assert!(
        w.component::<ProjectileMovementComponent>(ball)
            .unwrap()
            .stopped
    );
    let z = w.location(ball).z;
    assert!((10.0..10.2).contains(&z), "rests at {z}");
}

#[test]
fn friction_brings_a_skimming_ball_to_rest() {
    let mut w = World::new();
    let mut movement = ProjectileMovementComponent::new(Vector::new(300.0, 0.0, 0.0));
    movement.should_bounce = true;
    movement.bounciness = 0.5;
    let ball = floor_and_ball(&mut w, 60.0, movement);
    for _ in 0..600 {
        w.tick(DT);
    }
    assert!(
        w.component::<ProjectileMovementComponent>(ball)
            .unwrap()
            .stopped
    );
    let hits = messages(&w).iter().filter(|m| m.starts_with("Hit")).count();
    assert!(
        hits < 60,
        "the ball must not rattle on the floor for ever, got {hits} hits"
    );
    let rest = w.location(ball);
    assert!(
        rest.x > 50.0 && rest.x < 400.0 && (10.0..10.1).contains(&rest.z),
        "{rest:?}"
    );
}

thread_local! {
    static HITS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

struct HitRecorder;
impl Behavior for HitRecorder {
    fn hit(&mut self, me: ActorId, hit: &Hit, w: &mut World) {
        let line = format!(
            "{} hit by {} normal_z={}",
            w.actor_name(me),
            w.actor_name(hit.actor),
            hit.normal.z
        );
        HITS.with(|h| h.borrow_mut().push(line));
    }
}

#[test]
fn hit_event_reaches_both_actors_with_opposite_normals() {
    let mut w = World::new();
    w.register_class("Recorder", Some("Actor"), || Box::new(HitRecorder));
    let floor = w
        .spawn("Recorder", at(0.0, 0.0, -10.0), Some("Floor"))
        .unwrap();
    let slab = ShapeComponent::cuboid(Vector::new(500.0, 500.0, 10.0));
    w.add_component(floor, slab.with_response(CollisionResponse::Block));
    let ball = w
        .spawn("Recorder", at(0.0, 0.0, 50.0), Some("Ball"))
        .unwrap();
    w.add_component(
        ball,
        ShapeComponent::sphere(10.0).with_response(CollisionResponse::Block),
    );
    w.add_component(ball, ProjectileMovementComponent::new(Vector::ZERO));
    for _ in 0..60 {
        w.tick(DT);
    }
    let hits = HITS.with(|h| std::mem::take(&mut *h.borrow_mut()));
    assert_eq!(
        hits,
        [
            "Ball hit by Floor normal_z=1",
            "Floor hit by Ball normal_z=-1"
        ]
    );
}

#[test]
fn blocking_ball_passes_through_overlap_trigger_and_raises_overlap_events() {
    let mut w = World::new();
    let zone = w.spawn("Actor", at(300.0, 0.0, 0.0), Some("Zone")).unwrap();
    w.add_component(zone, ShapeComponent::cuboid(Vector::new(50.0, 50.0, 50.0)));
    let ball = w.spawn("Actor", Transform::IDENTITY, Some("Ball")).unwrap();
    w.add_component(
        ball,
        ShapeComponent::sphere(10.0).with_response(CollisionResponse::Block),
    );
    let mut movement = ProjectileMovementComponent::new(Vector::new(600.0, 0.0, 0.0));
    movement.gravity_scale = 0.0;
    w.add_component(ball, movement);
    for _ in 0..60 {
        w.tick(DT);
    }
    assert_eq!(
        messages(&w),
        ["BeginOverlap Zone Ball", "EndOverlap Zone Ball"]
    );
    assert!((w.location(ball).x - 600.0).abs() < 1e-6);
}

#[test]
fn ignoring_shapes_neither_overlap_nor_block() {
    let mut w = World::new();
    let ghost = w
        .spawn("Actor", at(300.0, 0.0, 0.0), Some("Ghost"))
        .unwrap();
    let cube = ShapeComponent::cuboid(Vector::new(50.0, 50.0, 50.0));
    w.add_component(ghost, cube.with_response(CollisionResponse::Ignore));
    let ball = w.spawn("Actor", Transform::IDENTITY, Some("Ball")).unwrap();
    w.add_component(
        ball,
        ShapeComponent::sphere(10.0).with_response(CollisionResponse::Block),
    );
    let mut movement = ProjectileMovementComponent::new(Vector::new(600.0, 0.0, 0.0));
    movement.gravity_scale = 0.0;
    w.add_component(ball, movement);
    for _ in 0..60 {
        w.tick(DT);
    }
    assert!(w.events.is_empty());
    assert!(w
        .line_trace(Vector::ZERO, Vector::new(600.0, 0.0, 0.0), &[ball])
        .is_none());
}

#[test]
fn component_offsets_follow_the_owning_actor() {
    let mut w = World::new();
    // The box sits 100 cm in front of its actor.
    let a = w.spawn("Actor", Transform::IDENTITY, Some("A")).unwrap();
    let offset = at(100.0, 0.0, 0.0);
    let cube = ShapeComponent::cuboid(Vector::new(10.0, 10.0, 10.0));
    w.add_component(a, cube.with_relative(offset));
    // An upright capsule spanning z 5..105 above that spot.
    let b = w.spawn("Actor", at(100.0, 0.0, 55.0), Some("B")).unwrap();
    w.add_component(b, ShapeComponent::capsule(10.0, 50.0));
    w.tick(DT);
    assert!(w.are_overlapping(a, b));
    // Yawing A swings its box round to +Y, away from the capsule.
    w.set_world_transform(
        a,
        Transform::new(Rotator::new(0.0, 90.0, 0.0), Vector::ZERO, Vector::ONE),
    );
    w.tick(DT);
    assert!(!w.are_overlapping(a, b));
    w.set_location(b, Vector::new(0.0, 100.0, 55.0));
    w.tick(DT);
    assert!(w.are_overlapping(a, b));
    // Lifting the capsule 6 cm clears the box top at z = 10.
    w.set_location(b, Vector::new(0.0, 100.0, 61.0));
    w.tick(DT);
    assert!(!w.are_overlapping(a, b));
    assert_eq!(
        messages(&w),
        [
            "BeginOverlap A B",
            "EndOverlap A B",
            "BeginOverlap A B",
            "EndOverlap A B"
        ]
    );
}

#[test]
fn line_trace_returns_nearest_blocking_hit_and_honours_ignore() {
    let mut w = World::new();
    let block = CollisionResponse::Block;
    let near = w.spawn("Actor", at(100.0, 0.0, 0.0), Some("Near")).unwrap();
    w.add_component(near, ShapeComponent::sphere(10.0).with_response(block));
    let far = w.spawn("Actor", at(300.0, 0.0, 0.0), Some("Far")).unwrap();
    w.add_component(
        far,
        ShapeComponent::cuboid(Vector::new(10.0, 10.0, 10.0)).with_response(block),
    );
    let (start, end) = (Vector::ZERO, Vector::new(400.0, 0.0, 0.0));
    let hit = w.line_trace(start, end, &[]).unwrap();
    assert_eq!(hit.actor, near);
    assert!((hit.distance - 90.0).abs() < 1e-9);
    assert!(hit.location.equals(Vector::new(90.0, 0.0, 0.0), 1e-9));
    assert!(hit.normal.equals(Vector::new(-1.0, 0.0, 0.0), 1e-9));
    assert!(!hit.start_penetrating);
    let hit = w.line_trace(start, end, &[near]).unwrap();
    assert_eq!(hit.actor, far);
    assert!((hit.distance - 290.0).abs() < 1e-9);
    assert!(w.line_trace(start, end, &[near, far]).is_none());
    // A swept sphere reaches the near sphere 5 cm sooner than the line does.
    let swept = w.sweep_sphere(start, end, 5.0, &[]).unwrap();
    assert!((swept.distance - 85.0).abs() < 1e-9);
    // Scaling the actor scales its shape.
    w.set_world_transform(
        near,
        Transform::new(
            Rotator::ZERO,
            Vector::new(100.0, 0.0, 0.0),
            Vector::ONE * 3.0,
        ),
    );
    assert!((w.line_trace(start, end, &[]).unwrap().distance - 70.0).abs() < 1e-9);
}

struct Turret {
    range: f64,
    label: String,
    armed: bool,
}

impl Behavior for Turret {
    properties! { "Range" => range, "Label" => label, "Armed" => armed }
}

fn turret_world() -> World {
    let mut w = World::new();
    w.register_class("Turret", Some("Actor"), || {
        Box::new(Turret {
            range: 100.0,
            label: String::new(),
            armed: false,
        })
    });
    w
}

#[test]
fn properties_macro_reflects_fields_through_the_script() {
    let mut s = Session::new(turret_world);
    let (_, err) = s.run_script("spawn Turret T Range=500 label=Alpha Armed=true");
    assert_eq!(err, None);
    let id = s.world.find_actor("T").unwrap();
    let turret = s.world.behavior::<Turret>(id).unwrap();
    assert_eq!(
        (turret.range, turret.label.as_str(), turret.armed),
        (500.0, "Alpha", true)
    );
    assert!(s
        .world
        .to_json()
        .contains(r#""properties":{"Range":500,"Label":"Alpha","Armed":true}"#));
    // A value of the wrong type is refused and leaves no actor behind.
    let (_, err) = s.run_script("spawn Turret Bad Range=far");
    assert!(err
        .unwrap()
        .starts_with("line 1: class 'Turret' has no property 'Range'"));
    assert!(s.world.find_actor("Bad").is_none());
}

const SCENE: &str = "\
set kill_z=-900 gravity_z=-490
gamemode GameModeBase
spawn PlayerStart Start loc=0,0,100 rot=0,90,0
spawn Actor Floor loc=0,0,-10 box=500,500,10 collision=block
spawn Turret Gun loc=50,60,70 rot=10,20,30 scale=2 capsule=20,60 Range=750 Label=North Armed=true tag=enemy
spawn Actor Ball loc=0,0,200 radius=10 collision=block vel=30,0,0 bounce=0.4 lifespan=30
spawn Actor Muzzle loc=150,60,70
attach Muzzle Gun
";

fn scene_body(json: &str) -> &str {
    &json[json.find("\"settings\"").expect("settings")..]
}

#[test]
fn scene_round_trips_through_save_and_load() {
    let mut s = Session::new(turret_world);
    assert_eq!(s.run_script(SCENE).1, None);
    assert_eq!(s.run_script("run 45").1, None);
    let saved = s.world.save_json();
    // Framework actors spawned at startup are transient and are not saved.
    assert_eq!(s.world.actors_of_class("PlayerController").len(), 1);
    assert!(!saved.contains("PlayerController") && !saved.contains("\"class\":\"Pawn\""));

    let mut loaded = turret_world();
    assert_eq!(loaded.load_json(&saved), Ok(5));
    assert_eq!(scene_body(&loaded.save_json()), scene_body(&saved));

    // The copy keeps simulating exactly like the original (to the saved precision).
    for _ in 0..90 {
        s.world.tick(DT);
        loaded.tick(DT);
    }
    let ball = |w: &World| w.location(w.find_actor("Ball").unwrap());
    assert!(
        ball(&s.world).equals(ball(&loaded), 0.05),
        "{:?} vs {:?}",
        ball(&s.world),
        ball(&loaded)
    );
    let muzzle = loaded.find_actor("Muzzle").unwrap();
    assert_eq!(
        loaded.actor(muzzle).unwrap().parent,
        loaded.find_actor("Gun")
    );
    assert_eq!(
        loaded.actors_of_class("Pawn").len(),
        1,
        "the game mode ran again on load"
    );
}

#[test]
fn failed_load_adds_nothing() {
    let mut w = World::new();
    let bad_class = r#"{"actors":[{"class":"Actor","name":"Ok"},{"class":"Nope"}]}"#;
    assert_eq!(
        w.load_json(bad_class),
        Err("unknown class 'Nope'".to_string())
    );
    let bad_component = r#"{"actors":[{"class":"Actor","name":"Ok","components":[{"type":"SphereComponent","properties":{"SphereRadius":-1}}]}]}"#;
    assert!(w
        .load_json(bad_component)
        .unwrap_err()
        .contains("SphereRadius"));
    let bad_parent = r#"{"actors":[{"class":"Actor","name":"Ok","parent":"Ghost"}]}"#;
    assert!(w.load_json(bad_parent).unwrap_err().contains("Ghost"));
    assert!(w.load_json("{").is_err());
    assert!(w.load_json("{}").is_err());
    assert!(w.actor_ids().is_empty());
    assert_eq!(w.settings.gravity_z, -980.0);
    // A good scene still loads afterwards, and keeps its requested name.
    assert_eq!(
        w.load_json(r#"{"actors":[{"class":"Actor","name":"Ok"}]}"#),
        Ok(1)
    );
    assert!(w.find_actor("Ok").is_some());
    w.tick(DT);
    assert!(
        w.load_json(r#"{"actors":[]}"#).is_err(),
        "no loading once play has begun"
    );
}

#[test]
fn script_reports_errors_with_line_numbers_and_validates_arguments() {
    let mut s = Session::new(World::new);
    let (out, err) =
        s.run_script("spawn Actor A radius=10\n\n# comment\nspawn Actor B radius=10 box=1,1,1");
    assert!(out.is_empty());
    assert_eq!(
        err.unwrap(),
        "line 4: give only one of radius, box and capsule"
    );
    assert!(s.world.find_actor("A").is_some() && s.world.find_actor("B").is_none());
    for (line, expected) in [
        ("spawn Actor X radius=0", "radius: must be positive"),
        (
            "spawn Actor X capsule=20,10",
            "capsule: half height must be at least the radius",
        ),
        (
            "spawn Actor X collision=block",
            "collision: needs a shape (radius, box or capsule)",
        ),
        ("spawn Actor X bounce=2", "bounce: must be between 0 and 1"),
        (
            "spawn Actor X loc=1,2,nan",
            "loc: expected x,y,z, got '1,2,nan'",
        ),
        ("run 2000000", "run: at most 1000000 frames per command"),
        ("run 1 dt=0", "dt: must be positive"),
        ("trace 0,0,0 1,1", "trace: expected x,y,z, got '1,1'"),
        ("frobnicate", "bad command: 'frobnicate'"),
    ] {
        assert_eq!(s.exec_line(line), Err(expected.to_string()), "{line}");
    }
    assert!(s.world.find_actor("X").is_none());
    assert_eq!(
        s.exec_line("trace 0,0,-50 0,0,50"),
        Ok(vec!["NoHit".to_string()])
    );
    s.allow_fs = false;
    assert!(s.exec_line("load scene.json").is_err());
    assert_eq!(s.exec_line("reset"), Ok(vec![]));
    assert!(s.world.actor_ids().is_empty());
}

/// `name`'s world location in the last recorded frame of `w`.
fn recorded(w: &World, name: &str) -> Vector {
    let frame = w.frame_json();
    let key = format!("\"{name}\":{{\"loc\":[");
    let start = frame
        .find(&key)
        .unwrap_or_else(|| panic!("{name} not in {frame}"))
        + key.len();
    let end = start + frame[start..].find(']').unwrap();
    let v: Vec<f64> = frame[start..end]
        .split(',')
        .map(|n| n.parse().unwrap())
        .collect();
    Vector::new(v[0], v[1], v[2])
}

fn near(a: Vector, b: Vector) -> bool {
    Vector::dist(a, b) < 1e-3
}

#[test]
fn shapes_attached_to_shapes_compose_their_transforms() {
    // From conformance/unreal/probes/attach_components.ues (UE 5.8.4, frame 1).
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(
        "spawn Actor Base loc=0,0,500 rot=0,90,0 box=10,10,10\n\
         add Base C1 box=5,5,5 loc=50,0,0 rot=0,45,0\n\
         add Base C2 radius=5 parent=C1 loc=0,30,0 rot=30,0,0 scale=0.5\n\
         add Base C3 capsule=5,10 parent=C2 loc=10,10,10 rot=0,0,20\n\
         run 1",
    );
    assert_eq!(err, None);
    let c1 = recorded(&s.world, "Base.C1");
    assert!(near(c1, Vector::new(0.0, 50.0, 500.0)), "{c1:?}");
    let c2 = recorded(&s.world, "Base.C2");
    assert!(
        near(c2, Vector::new(-21.213203, 28.786797, 500.0)),
        "{c2:?}"
    );
    // A shape moves with the actor it is on.
    s.world.set_location(
        s.world.find_actor("Base").unwrap(),
        Vector::new(0.0, 0.0, 600.0),
    );
    let moved = recorded(&s.world, "Base.C2");
    assert!(near(moved, c2 + Vector::new(0.0, 0.0, 100.0)), "{moved:?}");
}

#[test]
fn only_the_actors_own_shape_is_swept_when_it_moves() {
    // UE 5.8.4 (attach_components.ues): a blocking box carried 60 cm ahead of a
    // ball passes into the wall; the ball stops at it as if the box were not
    // there, and an actor whose own shape does not block goes straight through.
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(
        "spawn Actor Wall loc=310,0,500 box=10,1000,200 collision=block\n\
         spawn Actor Lead loc=0,0,500 radius=10 collision=block vel=300,0,0 gravity=0\n\
         add Lead Nose box=10,10,10 loc=60,0,0 collision=block\n\
         spawn Actor Soft loc=0,300,500 radius=10 vel=300,0,0 gravity=0\n\
         add Soft Nose box=10,10,10 loc=60,0,0 collision=block\n\
         run 90",
    );
    assert_eq!(err, None);
    let lead = recorded(&s.world, "Lead");
    assert!((lead.x - 289.495).abs() < 1e-3, "{lead:?}");
    assert!((recorded(&s.world, "Soft").x - 450.0).abs() < 1e-3);
}

#[test]
fn add_validates_its_arguments() {
    let mut s = Session::new(World::new);
    s.exec_line("spawn Actor A radius=10").unwrap();
    s.exec_line("add A Arm box=1,1,1").unwrap();
    for (line, expected) in [
        ("add B Arm radius=1", "no actor named 'B'"),
        ("add A Arm radius=1", "'A' already has a component 'Arm'"),
        (
            "add A Leg radius=1 parent=Hip",
            "'A' has no component 'Hip'",
        ),
        ("add A Leg loc=1,2,3", "add: needs radius, box or capsule"),
        (
            "add A Leg radius=1 box=1,1,1",
            "give only one of radius, box and capsule",
        ),
        ("add A Leg radius=1 vel=1,0,0", "unknown add option 'vel'"),
    ] {
        assert_eq!(s.exec_line(line), Err(expected.to_string()), "{line}");
    }
}

#[test]
fn a_sliding_projectile_hits_its_floor_every_frame_until_it_stops() {
    // UE 5.8.4, `projectile_settle.ues` lane S100: a ball resting 0.01 cm above
    // the floor, pushed along it at 100 cm/s, reports hitting the floor on
    // frames 1 to 23 and stops on frame 23.
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(
        "spawn Actor Floor loc=0,0,-10 box=4000,4000,10 collision=block\n\
         spawn Actor S100 loc=0,0,25.01 radius=25 collision=block vel=100,0,0 bounce=0.5",
    );
    assert_eq!(err, None);
    let mut hit_frames = Vec::new();
    for frame in 1..=40 {
        let before = s.world.events.len();
        s.world.tick(DT);
        if s.world.events[before..]
            .iter()
            .any(|e| e.message.starts_with("Hit S100 Floor"))
        {
            hit_frames.push(frame);
        }
    }
    assert_eq!(hit_frames, (1..=23).collect::<Vec<_>>());
}

/// The speed along the slope of a ball sliding down a 30° box slope, frame by
/// frame, from its location in each frame.
fn slope_speeds(script: &str, name: &str, frames: usize) -> Vec<f64> {
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(script);
    assert_eq!(err, None);
    let id = s.world.find_actor(name).unwrap();
    let down = Vector::new(30f64.to_radians().cos(), 0.0, -(30f64.to_radians().sin()));
    let mut last = s.world.location(id);
    let mut speeds = Vec::new();
    for _ in 0..frames {
        s.world.tick(DT);
        let now = s.world.location(id);
        speeds.push((now - last).dot(down) / DT);
        last = now;
    }
    speeds
}

#[test]
fn a_ball_whose_bounces_die_out_on_a_slope_slides_down_it() {
    // UE 5.8.4, `projectile_slope.ues` lane A30_D: once sliding, a ball on a 30°
    // slope gains g sin 30° - Friction g cos 30° = 320.26 cm/s² down it.
    let speeds = slope_speeds(
        "spawn Actor S30 loc=0,0,0 box=1500,450,10 rot=-30,0,0 collision=block\n\
         spawn Actor B loc=-1095.833,0,701.9615 radius=10 collision=block vel=0,0,0 bounce=0.3",
        "B",
        80,
    );
    let gain = 980.0 * (0.5 - 0.2 * 0.75f64.sqrt()) * DT;
    for pair in speeds[60..].windows(2) {
        assert!((pair[1] - pair[0] - gain).abs() < 0.01, "{pair:?}");
    }
}

#[test]
fn a_ball_sliding_off_the_end_of_a_slope_falls_freely() {
    // UE 5.8.4, `mesh_bounce.ues` lane B1: past the slope's end it flies on,
    // with no more friction, from the first frame its free move misses the slope.
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(
        "spawn Actor S30 loc=0,0,0 box=100,100,10 rot=-30,0,0 collision=block\n\
         spawn Actor B loc=-60,0,60 radius=10 collision=block vel=0,0,0 bounce=0.3",
    );
    assert_eq!(err, None);
    let id = s.world.find_actor("B").unwrap();
    for _ in 0..120 {
        s.world.tick(DT);
    }
    let movement = s
        .world
        .component::<ProjectileMovementComponent>(id)
        .unwrap();
    assert!(!movement.stopped);
    assert!(s.world.location(id).z < -200.0);
}

#[test]
fn collision_channels_let_pawns_through_and_traces_see_through_glass() {
    let mut s = unrealrs_engine::script::Session::new(World::new);
    let (log, err) = s.run_script(
        "class Eye : Actor
  event BeginPlay
    let at = GetActorLocation(self)
    PrintString(\"visibility \" + ToString(LineTraceByChannel(at, at + Vector(2000, 0, 0)).HitActor))
    PrintString(\"camera \" + ToString(LineTraceByChannel(at, at + Vector(2000, 0, 0), \"Camera\").HitActor))
    SetCollisionResponseToChannel(GetActorOfClass(\"Glass\"), \"Camera\", \"Ignore\")
    PrintString(\"now \" + ToString(LineTraceByChannel(at, at + Vector(2000, 0, 0), \"Camera\").HitActor))
    PrintString(\"glass to camera \" + GetCollisionResponseToChannel(GetActorOfClass(\"Glass\"), \"Camera\"))
  end
end
class Glass : Actor
end
class PlayerOnly : Actor
  event ActorBeginOverlap(Other)
    PrintString(\"trigger \" + ToString(Other))
  end
end
spawn Actor Ground loc=0,0,-50 box=4000,4000,50 collision=block
spawn Actor Ghost loc=500,0,100 box=20,300,100 collision=block respond=pawn:ignore
spawn Glass G loc=0,1500,100 box=20,300,100 collision=block respond=visibility:ignore
spawn Actor Wall loc=600,1500,100 box=20,300,100 collision=block
spawn PlayerOnly T loc=300,-600,100 box=50,50,100 collision=ignore respond=pawn:overlap
spawn Pawn P loc=0,0,90.15 capsule=34,88 collision=block walk=1,0
spawn Pawn Q loc=0,-600,90.15 capsule=34,88 collision=block walk=1,0
spawn Actor Bolt loc=0,200,100 radius=10 collision=block vel=800,0,0 gravity=0
spawn Actor Dart loc=0,-500,100 radius=10 collision=block vel=800,0,0 gravity=0
spawn Eye E loc=-300,1500,100
run 60",
    );
    assert_eq!(err, None);
    let has = |t: &str| log.iter().any(|l| l.ends_with(t));
    // Glass ignores Visibility: a trace sees the wall behind it; along the
    // Camera channel it blocks, until set to ignore that too.
    assert!(has("visibility Wall"), "{log:?}");
    assert!(has("camera G"), "{log:?}");
    assert!(has("now Wall"), "{log:?}");
    assert!(has("glass to camera Ignore"), "{log:?}");
    // The ghost wall ignores pawns: a character walks through it, a
    // projectile (WorldDynamic) stops at it.
    let x = |n: &str| s.world.location(s.world.find_actor(n).unwrap()).x;
    assert!(x("P") > 500.0, "{}", x("P"));
    assert!(log.iter().any(|l| l.ends_with("Hit Bolt Ghost")), "{log:?}");
    assert!(x("Bolt") < 480.0);
    // The trigger overlaps pawns only: Q sets it off, the dart does not.
    assert!(has("trigger Q"), "{log:?}");
    assert!(!log.iter().any(|l| l.contains("trigger Dart")), "{log:?}");
}
