use unrealrs_core::{Rotator, Transform, Vector};
use unrealrs_engine::script::Session;
use unrealrs_engine::*;

const DT: f64 = 1.0 / 60.0;
const BLOCK: CollisionResponse = CollisionResponse::Block;

fn at(x: f64, y: f64, z: f64) -> Transform {
    Transform::from_location(Vector::new(x, y, z))
}

fn messages(w: &World) -> Vec<&str> {
    w.events.iter().map(|e| e.message.as_str()).collect()
}

fn solid_box(w: &mut World, name: &str, t: Transform, half: Vector) -> ActorId {
    let id = w.spawn("Actor", t, Some(name)).unwrap();
    w.add_component(id, ShapeComponent::cuboid(half).with_response(BLOCK));
    id
}

/// A floor with its top face at z = 0 and a capsule character (radius 20, half
/// height 50) dropped from 50 cm above it and left to land.
fn landed_hero(w: &mut World, floor_half: f64) -> ActorId {
    solid_box(
        w,
        "Floor",
        at(0.0, 0.0, -10.0),
        Vector::new(floor_half, floor_half, 10.0),
    );
    let hero = w.spawn("Pawn", at(0.0, 0.0, 100.0), Some("Hero")).unwrap();
    w.add_component(
        hero,
        ShapeComponent::capsule(20.0, 50.0).with_response(BLOCK),
    );
    w.add_component(hero, CharacterMovementComponent::default());
    for _ in 0..30 {
        w.tick(DT);
    }
    hero
}

fn movement(w: &World, id: ActorId) -> &CharacterMovementComponent {
    w.component::<CharacterMovementComponent>(id).unwrap()
}

fn walk(w: &mut World, id: ActorId, x: f64, y: f64, frames: usize) {
    w.component_mut::<CharacterMovementComponent>(id)
        .unwrap()
        .walk_input = Vector::new(x, y, 0.0);
    for _ in 0..frames {
        w.tick(DT);
    }
}

#[test]
fn character_falls_and_lands_on_the_floor() {
    let mut w = World::new();
    let hero = landed_hero(&mut w, 1000.0);
    assert_eq!(messages(&w), ["Hit Hero Floor", "Landed Hero"]);
    // It hovers 2.15 cm above the floor, as in UE 5.8.4 (walk.ues: z = 52.15 from the landing frame).
    let z = w.location(hero).z;
    assert!(
        (z - 52.15).abs() < 1e-9,
        "capsule rests on the floor, got {z}"
    );
    assert!(!movement(&w, hero).falling);
    assert_eq!(movement(&w, hero).velocity, Vector::ZERO);
}

fn ground_speed(w: &World, id: ActorId) -> f64 {
    let v = movement(w, id).velocity;
    Vector::new(v.x, v.y, 0.0).size()
}

#[test]
fn character_accelerates_to_max_walk_speed_and_brakes_to_a_stop() {
    // Speeds from UE 5.8.4 with default settings (conformance/unreal/probes/acceleration.ues).
    let mut w = World::new();
    let hero = landed_hero(&mut w, 4000.0);
    let x0 = w.location(hero).x;
    walk(&mut w, hero, 1.0, 0.0, 1);
    assert!((ground_speed(&w, hero) - 2048.0 * DT).abs() < 1e-9);
    assert!((w.location(hero).x - x0 - 2048.0 * DT * DT).abs() < 1e-9);
    walk(&mut w, hero, 1.0, 0.0, 17);
    assert!(
        (ground_speed(&w, hero) - 600.0).abs() < 1e-9,
        "capped at MaxWalkSpeed"
    );
    // Letting go brakes by friction (times BrakingFrictionFactor) and deceleration.
    for expected in [405.867, 263.502, 159.102, 82.541, 26.397, 0.0] {
        walk(&mut w, hero, 0.0, 0.0, 1);
        let speed = ground_speed(&w, hero);
        assert!((speed - expected).abs() < 1e-3, "{speed} != {expected}");
    }
    // Input longer than 1 is clamped, so a diagonal is no faster.
    walk(&mut w, hero, -5.0, 5.0, 120);
    let v = movement(&w, hero).velocity;
    let step = 600.0 / 2.0_f64.sqrt();
    assert!(v.equals(Vector::new(-step, step, 0.0), 1e-3), "{v:?}");
    // Half input: half the acceleration, and half the speed.
    walk(&mut w, hero, 0.0, 0.0, 30);
    walk(&mut w, hero, 0.0, -0.5, 1);
    assert!((ground_speed(&w, hero) - 1024.0 * DT).abs() < 1e-9);
    walk(&mut w, hero, 0.0, -0.5, 60);
    assert!((ground_speed(&w, hero) - 300.0).abs() < 1e-9);
    assert_eq!(
        messages(&w),
        ["Hit Hero Floor", "Landed Hero"],
        "walking raises no events"
    );
}

#[test]
fn character_over_its_max_speed_brakes_down_to_it() {
    // UE 5.8.4 (conformance/unreal/probes/overspeed.ues): at 600 cm/s, half input
    // (a 300 cm/s cap) along the motion brakes to the cap and no further; across
    // the motion, braking carries on past it.
    let mut w = World::new();
    let hero = landed_hero(&mut w, 4000.0);
    walk(&mut w, hero, 1.0, 0.0, 30);
    walk(&mut w, hero, 0.5, 0.0, 1);
    assert!((ground_speed(&w, hero) - 405.867).abs() < 1e-3);
    walk(&mut w, hero, 0.5, 0.0, 1);
    assert!((ground_speed(&w, hero) - 300.0).abs() < 1e-9);

    let mut w = World::new();
    let hero = landed_hero(&mut w, 4000.0);
    w.component_mut::<CharacterMovementComponent>(hero)
        .unwrap()
        .ground_friction = 20.0;
    walk(&mut w, hero, 1.0, 0.0, 30);
    walk(&mut w, hero, 0.0, 0.5, 1);
    let v = movement(&w, hero).velocity;
    assert!(v.equals(Vector::new(165.867, 17.067, 0.0), 1e-3), "{v:?}");
}

#[test]
fn character_stops_at_a_wall_and_slides_along_it() {
    let mut w = World::new();
    let hero = landed_hero(&mut w, 2000.0);
    // The wall's near face is at x = 300.
    solid_box(
        &mut w,
        "Wall",
        at(310.0, 0.0, 200.0),
        Vector::new(10.0, 1000.0, 200.0),
    );
    walk(&mut w, hero, 1.0, 0.0, 60);
    let x = w.location(hero).x;
    assert!(
        (279.9..280.0).contains(&x),
        "stops one capsule radius short of the wall, got {x}"
    );
    assert_eq!(w.location(hero).y, 0.0);
    // Pushing diagonally into the wall slides along it.
    walk(&mut w, hero, 1.0, 1.0, 60);
    let loc = w.location(hero);
    assert!(
        (279.9..280.0).contains(&loc.x) && (300.0..600.0 / 2.0_f64.sqrt()).contains(&loc.y),
        "{loc:?}"
    );
    // The wall is reported once, not on every frame the character leans on it.
    assert_eq!(
        messages(&w),
        ["Hit Hero Floor", "Landed Hero", "Hit Hero Wall"]
    );
}

#[test]
fn character_jumping_while_pressed_against_a_wall_still_rises() {
    // Air control pushes it into the wall at a very shallow angle; that move must
    // stop at the wall rather than end inside it, which would pin it there.
    let mut w = World::new();
    let hero = landed_hero(&mut w, 2000.0);
    solid_box(
        &mut w,
        "Wall",
        at(310.0, 0.0, 200.0),
        Vector::new(10.0, 1000.0, 200.0),
    );
    walk(&mut w, hero, 1.0, 0.0, 60);
    walk(&mut w, hero, 1.0, 1.0, 45);
    w.component_mut::<CharacterMovementComponent>(hero)
        .unwrap()
        .jump_pressed = true;
    walk(&mut w, hero, 1.0, 1.0, 20);
    let loc = w.location(hero);
    assert!(loc.z > 120.0 && loc.x <= 280.0, "{loc:?}");
}

#[test]
fn character_walks_off_a_ledge_and_falls_out_of_the_world() {
    let mut w = World::new();
    w.settings.kill_z = -400.0;
    let hero = landed_hero(&mut w, 100.0);
    walk(&mut w, hero, 1.0, 0.0, 25);
    assert!(movement(&w, hero).falling);
    assert_eq!(
        movement(&w, hero).velocity.x,
        600.0,
        "keeps its walking speed in the air"
    );
    for _ in 0..90 {
        w.tick(DT);
    }
    assert!(!w.is_valid(hero));
    assert_eq!(
        messages(&w),
        [
            "Hit Hero Floor",
            "Landed Hero",
            "StartFalling Hero",
            "EndPlay Hero (FellOutOfWorld)"
        ]
    );
}

#[test]
fn jump_reaches_the_height_its_launch_speed_allows() {
    let mut w = World::new();
    let hero = landed_hero(&mut w, 1000.0);
    let ground = w.location(hero).z;
    w.component_mut::<CharacterMovementComponent>(hero)
        .unwrap()
        .jump_pressed = true;
    let mut apex = ground;
    for _ in 0..90 {
        w.tick(DT);
        apex = apex.max(w.location(hero).z);
    }
    // 420 cm/s against 980 cm/s² rises 420² / (2 * 980) = 90 cm.
    assert!((apex - ground - 90.0).abs() < 0.1, "rose {}", apex - ground);
    assert!(!movement(&w, hero).falling);
    assert_eq!(
        messages(&w),
        [
            "Hit Hero Floor",
            "Landed Hero",
            "Jump Hero",
            "Hit Hero Floor",
            "Landed Hero"
        ]
    );
    // Jumping is ignored in mid-air: the flag is consumed without a second jump.
    let c = w.component_mut::<CharacterMovementComponent>(hero).unwrap();
    c.jump_pressed = true;
    w.tick(DT);
    w.component_mut::<CharacterMovementComponent>(hero)
        .unwrap()
        .jump_pressed = true;
    w.tick(DT);
    assert_eq!(
        messages(&w).iter().filter(|m| **m == "Jump Hero").count(),
        2
    );
}

fn ramp(w: &mut World, pitch: f64) {
    // A slab tilted up toward +X whose lower end is buried in the floor near x = 120.
    let rise = pitch.to_radians().sin() * 300.0;
    let t = Transform::new(
        Rotator::new(pitch, 0.0, 0.0),
        Vector::new(400.0, 0.0, rise - 12.0),
        Vector::ONE,
    );
    solid_box(w, "Ramp", t, Vector::new(300.0, 200.0, 10.0));
}

#[test]
fn character_climbs_a_walkable_ramp() {
    let mut w = World::new();
    let hero = landed_hero(&mut w, 2000.0);
    ramp(&mut w, 20.0);
    walk(&mut w, hero, 1.0, 0.0, 60);
    let loc = w.location(hero);
    assert!(
        loc.x > 350.0 && loc.z > 120.0,
        "should be well up the ramp, at {loc:?}"
    );
    assert!(!movement(&w, hero).falling);
    // Once it has braked to a stop, standing still on the slope does not slip.
    walk(&mut w, hero, 0.0, 0.0, 10);
    let stopped = w.location(hero);
    assert!(
        stopped.x > loc.x && stopped.z > loc.z,
        "brakes on up the slope"
    );
    walk(&mut w, hero, 0.0, 0.0, 30);
    assert!(w.location(hero).equals(stopped, 0.05));
    assert!(!messages(&w).contains(&"StartFalling Hero"));
}

#[test]
fn character_cannot_climb_a_ramp_that_is_too_steep() {
    let mut w = World::new();
    let hero = landed_hero(&mut w, 2000.0);
    ramp(&mut w, 60.0);
    walk(&mut w, hero, 1.0, 0.0, 60);
    let loc = w.location(hero);
    assert!(
        (loc.z - 52.15).abs() < 1e-9,
        "stays on the floor, at {loc:?}"
    );
    assert!(loc.x < 300.0, "blocked at the foot of the ramp, at {loc:?}");
    assert!(!movement(&w, hero).falling);
}

#[test]
fn shapes_other_than_spheres_can_be_swept() {
    let mut w = World::new();
    let wall = solid_box(
        &mut w,
        "Wall",
        at(310.0, 0.0, 0.0),
        Vector::new(10.0, 500.0, 500.0),
    );
    let end = Vector::new(1000.0, 0.0, 0.0);
    // A cube of half extent 25 touches the wall face (x = 300) with its centre at 275.
    let cube = Shape::Box {
        half_extent: Vector::new(25.0, 25.0, 25.0),
    };
    let hit = w
        .sweep_shape(&cube, &Transform::IDENTITY, end, &[])
        .unwrap();
    assert_eq!(hit.actor, wall);
    assert!((hit.distance - 275.0).abs() < 1e-4, "{}", hit.distance);
    assert!(hit.normal.equals(Vector::new(-1.0, 0.0, 0.0), 1e-6));
    // Yawed 45 degrees its corner leads by 25 * sqrt(2).
    let turned = Transform::new(Rotator::new(0.0, 45.0, 0.0), Vector::ZERO, Vector::ONE);
    let hit = w.sweep_shape(&cube, &turned, end, &[]).unwrap();
    assert!(
        (hit.distance - (300.0 - 25.0 * 2.0_f64.sqrt())).abs() < 1e-4,
        "{}",
        hit.distance
    );
    // An upright capsule leads with its radius; lying along X it leads with its half height.
    let capsule = Shape::Capsule {
        radius: 20.0,
        half_height: 50.0,
    };
    let hit = w
        .sweep_shape(&capsule, &Transform::IDENTITY, end, &[])
        .unwrap();
    assert!((hit.distance - 280.0).abs() < 1e-4, "{}", hit.distance);
    let lying = Transform::new(Rotator::new(90.0, 0.0, 0.0), Vector::ZERO, Vector::ONE);
    let hit = w.sweep_shape(&capsule, &lying, end, &[]).unwrap();
    assert!((hit.distance - 250.0).abs() < 1e-4, "{}", hit.distance);
    assert!(w.sweep_shape(&capsule, &lying, end, &[wall]).is_none());
    assert!(w
        .sweep_shape(
            &cube,
            &Transform::IDENTITY,
            Vector::new(-1000.0, 0.0, 0.0),
            &[]
        )
        .is_none());
}

#[test]
fn move_actor_sweeps_or_teleports() {
    let mut s = Session::new(World::new);
    let setup = "spawn Actor Wall loc=310,0,0 box=10,500,500 collision=block\n\
                 spawn Actor Crate loc=0,0,0 box=25,25,25 collision=block";
    assert_eq!(s.run_script(setup).1, None);
    let out = s.exec_line("move Crate 1000,0,0 sweep=true").unwrap();
    assert_eq!(out, ["Hit Wall time=0.2750 distance=275.000 location=275.000,0.000,0.000 normal=-1.000,0.000,0.000"]);
    let crate_id = s.world.find_actor("Crate").unwrap();
    let x = s.world.location(crate_id).x;
    assert!(
        (274.98..275.0).contains(&x),
        "stops just short of the wall, at {x}"
    );
    // Pushing again from rest against the wall goes nowhere.
    assert_eq!(
        s.exec_line("move Crate 1000,0,0 sweep=true").unwrap().len(),
        1
    );
    assert!((s.world.location(crate_id).x - x).abs() < 0.02);
    // Without sweep the same move passes straight through.
    assert_eq!(s.exec_line("move Crate 1000,0,0"), Ok(vec![]));
    assert!(s.world.location(crate_id).x > 1200.0);
    assert!(s.exec_line("move Nobody 1,0,0").is_err());
    assert!(s.exec_line("move Crate 1,0").is_err());
}

#[test]
fn a_box_projectile_comes_to_rest_flat_on_the_floor() {
    let mut s = Session::new(World::new);
    let script = "spawn Actor Floor loc=0,0,-10 box=500,500,10 collision=block\n\
                  spawn Actor Crate loc=0,0,100 box=10,10,10 collision=block vel=0,0,0\n\
                  run 60";
    let (out, err) = s.run_script(script);
    assert_eq!(err, None);
    assert_eq!(out.len(), 2, "{out:?}");
    assert!(out[0].ends_with("Hit Crate Floor") && out[1].ends_with("ProjectileStop Crate"));
    let z = s.world.location(s.world.find_actor("Crate").unwrap()).z;
    assert!((10.0..10.02).contains(&z), "{z}");
}

#[test]
fn script_sets_character_movement_properties_by_their_unreal_names() {
    let mut s = Session::new(World::new);
    let script = "spawn Actor Floor loc=0,0,-10 box=2000,2000,10 collision=block\n\
                  spawn Pawn Hero loc=0,0,52.15 capsule=20,50 collision=block walk=1,0 \
                  MaxAcceleration=600 GroundFriction=0 MaxWalkSpeed=300\n\
                  run 1";
    let (_, err) = s.run_script(script);
    assert_eq!(err, None);
    let hero = s.world.find_actor("Hero").unwrap();
    let m = s
        .world
        .component::<CharacterMovementComponent>(hero)
        .unwrap();
    assert_eq!(
        (m.max_acceleration, m.ground_friction, m.max_walk_speed),
        (600.0, 0.0, 300.0)
    );
    assert!((m.velocity.x - 600.0 * DT).abs() < 1e-9);
    let (_, err) = s.run_script("spawn Pawn B capsule=20,50 collision=block walk=0,0 Nonsense=1");
    assert!(err.is_some_and(|e| e.contains("no property 'Nonsense'")));
}

#[test]
fn script_drives_a_character() {
    let mut s = Session::new(World::new);
    let script = "spawn Actor Floor loc=0,0,-10 box=2000,2000,10 collision=block\n\
                  spawn Pawn Hero loc=0,0,60 capsule=20,50 collision=block walk=0,0\n\
                  run 30\n\
                  input Hero walk=0,1\n\
                  run 60\n\
                  input Hero walk=0,0 jump=true\n\
                  run 5";
    let (out, err) = s.run_script(script);
    assert_eq!(err, None);
    let events: Vec<&str> = out.iter().map(|l| l.rsplit("] ").next().unwrap()).collect();
    // Spawned 10 cm above the floor, within reach of it, the character starts out walking.
    assert_eq!(events, ["Jump Hero"]);
    let loc = s.world.location(s.world.find_actor("Hero").unwrap());
    // 60 frames speeding up at 2048 cm/s² to 600 cm/s, then 5 airborne frames at 600.
    let ramp_up: f64 = (1..=60)
        .map(|n| (2048.0 * DT * n as f64).min(600.0) * DT)
        .sum();
    assert!(
        (loc.y - (ramp_up + 50.0)).abs() < 1e-6 && loc.z > 70.0,
        "{loc:?}"
    );
    for (line, expected) in [
        (
            "spawn Pawn A capsule=20,50 walk=1,0",
            "walk: needs a shape with collision=block",
        ),
        (
            "spawn Pawn A capsule=20,50 collision=block walk=1,0 vel=1,0,0",
            "walk: cannot be combined with vel, gravity or bounce",
        ),
        (
            "spawn Pawn A capsule=20,50 collision=block walk=1",
            "walk: expected x,y, got '1'",
        ),
        (
            "input Floor walk=1,0",
            "'Floor' has no character movement (spawn it with walk=)",
        ),
        (
            "input Hero jump=maybe",
            "jump: expected true or false, got 'maybe'",
        ),
    ] {
        assert_eq!(s.exec_line(line), Err(expected.to_string()), "{line}");
    }
    assert!(s.world.find_actor("A").is_none());
}

#[test]
fn broad_phase_reports_the_same_overlaps_as_checking_every_pair() {
    let mut seed = 99_u64;
    let mut next = |reach: f64| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (((seed >> 11) as f64) / ((1u64 << 53) as f64) * 2.0 - 1.0) * reach
    };
    let mut w = World::new();
    let mut balls = Vec::new();
    for _ in 0..150 {
        let (centre, radius) = (
            Vector::new(next(200.0), next(200.0), next(200.0)),
            30.0 + next(20.0),
        );
        let id = w
            .spawn("Actor", Transform::from_location(centre), None)
            .unwrap();
        w.add_component(id, ShapeComponent::sphere(radius));
        balls.push((id, centre, radius));
    }
    w.tick(DT);
    let mut expected = 0;
    for (i, &(a, ca, ra)) in balls.iter().enumerate() {
        for &(b, cb, rb) in &balls[i + 1..] {
            let touching = Vector::dist(ca, cb) <= ra + rb;
            assert_eq!(w.are_overlapping(a, b), touching);
            expected += usize::from(touching);
        }
    }
    assert!(
        expected > 50,
        "the scene should contain a good number of overlaps, got {expected}"
    );
    assert_eq!(w.events.len(), expected);
}

/// A capsule character (radius 20, half height 50) standing `gap` cm above a floor
/// whose top is at z = 0, after one tick.
fn hero_after_one_tick(gap: f64) -> (World, ActorId) {
    let mut w = World::new();
    solid_box(
        &mut w,
        "Floor",
        at(0.0, 0.0, -10.0),
        Vector::new(1000.0, 1000.0, 10.0),
    );
    let hero = w
        .spawn("Pawn", at(0.0, 0.0, 50.0 + gap), Some("Hero"))
        .unwrap();
    w.add_component(
        hero,
        ShapeComponent::capsule(20.0, 50.0).with_response(BLOCK),
    );
    w.add_component(hero, CharacterMovementComponent::default());
    w.tick(DT);
    (w, hero)
}

#[test]
fn walking_character_keeps_its_floor_gap_within_unreals_band() {
    // Measured in UE 5.8.4 (conformance/unreal/probes/floor_band.ues, floor_reach.ues).
    for (gap, settled) in [
        (0.5, 2.15),
        (1.88, 2.15),
        (1.9, 1.9),
        (2.0, 2.0),
        (2.4, 2.4),
        (2.45, 2.15),
        (10.0, 2.15),
        (47.4, 2.15),
    ] {
        let (w, hero) = hero_after_one_tick(gap);
        let z = w.location(hero).z - 50.0;
        assert!((z - settled).abs() < 1e-9, "gap {gap}: settled at {z}");
        assert!(!movement(&w, hero).falling, "gap {gap}");
    }
}

#[test]
fn character_beyond_floor_reach_starts_out_falling() {
    // UE 5.8.4: 47.5 cm above the floor falls, with gravity from the first frame.
    let (w, hero) = hero_after_one_tick(47.5);
    assert!(movement(&w, hero).falling);
    let fell = 50.0 + 47.5 - w.location(hero).z;
    assert!((fell - 0.5 * 980.0 * DT * DT).abs() < 1e-9, "fell {fell}");
}

fn falling_hero(w: &mut World, set: impl FnOnce(&mut CharacterMovementComponent)) -> ActorId {
    let hero = w.spawn("Pawn", at(0.0, 0.0, 0.0), Some("Hero")).unwrap();
    w.add_component(
        hero,
        ShapeComponent::capsule(20.0, 50.0).with_response(BLOCK),
    );
    let mut movement = CharacterMovementComponent::default();
    set(&mut movement);
    w.add_component(hero, movement);
    hero
}

#[test]
fn falling_character_is_steered_under_air_control() {
    // UE 5.8.4 (conformance/unreal/probes/air_control.ues), falling with no floor below.
    // Default air control is 0.05 of MaxAcceleration, doubled below 25 cm/s.
    let mut w = World::new();
    let hero = falling_hero(&mut w, |m| m.walk_input = Vector::new(1.0, 0.0, 0.0));
    let mut speeds = Vec::new();
    for _ in 0..9 {
        w.tick(DT);
        speeds.push(ground_speed(&w, hero));
    }
    let step = 2048.0 * 0.05 * DT;
    assert!(
        (speeds[7] - 16.0 * step).abs() < 1e-9,
        "boosted to 23.9 + 3.4: {speeds:?}"
    );
    assert!(
        (speeds[8] - 17.0 * step).abs() < 1e-9,
        "unboosted above 25: {speeds:?}"
    );
    // The move is by the average of the old and new velocity: the first frame
    // covers half a step's worth.
    let mut w = World::new();
    let hero = falling_hero(&mut w, |m| {
        m.walk_input = Vector::new(1.0, 0.0, 0.0);
        m.air_control = 1.0;
    });
    w.tick(DT);
    assert!((w.location(hero).x - 0.5 * 2048.0 * DT * DT).abs() < 1e-9);
    // Over the speed cap it coasts: air braking and friction default to zero.
    let mut w = World::new();
    let hero = falling_hero(&mut w, |m| {
        m.walk_input = Vector::new(1.0, 0.0, 0.0);
        m.air_control = 1.0;
        m.velocity = Vector::new(1000.0, 0.0, 0.0);
    });
    for _ in 0..30 {
        w.tick(DT);
    }
    assert!((ground_speed(&w, hero) - 1000.0).abs() < 1e-9);
    // With FallingLateralFriction it brakes like walking: 600 → 560 → 522.67.
    let mut w = World::new();
    let hero = falling_hero(&mut w, |m| {
        m.velocity = Vector::new(600.0, 0.0, 0.0);
        m.falling_lateral_friction = 2.0;
    });
    w.tick(DT);
    w.tick(DT);
    assert!((ground_speed(&w, hero) - 560.0 * (1.0 - 4.0 * DT)).abs() < 1e-9);
}

#[test]
fn character_stands_on_an_edge_until_it_is_at_the_rim_of_its_capsule() {
    // UE 5.8.4 (conformance/unreal/probes/edge_limit*.ues): perched on the corner of a
    // platform over a 200 cm drop, a character stays put while the edge is at least
    // 0.15 cm inside its capsule's rim, however steep the contact; at 0.14 it falls.
    for (radius, half_height) in [(10.0, 50.0), (20.0, 50.0), (40.0, 60.0)] {
        for (inside, stays) in [(5.0, true), (0.15, true), (0.14, false)] {
            let mut w = World::new();
            solid_box(
                &mut w,
                "Top",
                at(-300.0, 0.0, -10.0),
                Vector::new(300.0, 300.0, 10.0),
            );
            solid_box(
                &mut w,
                "Low",
                at(300.0, 0.0, -210.0),
                Vector::new(600.0, 300.0, 10.0),
            );
            let d: f64 = radius - inside;
            let z = half_height - radius + (radius * radius - d * d).sqrt() + 2.15;
            let hero = w.spawn("Pawn", at(d, 0.0, z), Some("Hero")).unwrap();
            w.add_component(
                hero,
                ShapeComponent::capsule(radius, half_height).with_response(BLOCK),
            );
            w.add_component(hero, CharacterMovementComponent::default());
            for _ in 0..20 {
                w.tick(DT);
            }
            let moved = (w.location(hero).z - z).abs();
            assert_eq!(
                moved < 1e-6,
                stays,
                "radius {radius}, {inside} cm inside: moved {moved}"
            );
        }
    }
}

/// A character walking at full speed from x = -200 into a step whose face is at
/// x = 0 and whose top is `height` above the floor; returns it after `frames`.
fn walk_into_step(height: f64, max_step: f64, frames: usize) -> (World, ActorId) {
    let mut w = World::new();
    solid_box(
        &mut w,
        "Floor",
        at(0.0, 0.0, -10.0),
        Vector::new(1000.0, 300.0, 10.0),
    );
    solid_box(
        &mut w,
        "Step",
        at(200.0, 0.0, height / 2.0),
        Vector::new(200.0, 100.0, height / 2.0),
    );
    let hero = w
        .spawn("Pawn", at(-200.0, 0.0, 52.15), Some("Hero"))
        .unwrap();
    w.add_component(
        hero,
        ShapeComponent::capsule(20.0, 50.0).with_response(BLOCK),
    );
    let mut movement = CharacterMovementComponent::default();
    movement.max_step_height = max_step;
    w.add_component(hero, movement);
    walk(&mut w, hero, 1.0, 0.0, frames);
    (w, hero)
}

#[test]
fn walking_character_steps_up_onto_steps_up_to_max_step_height() {
    // UE 5.8.4 (conformance/unreal/probes/step_up.ues, step_limit.ues): a step 45.0 cm
    // above the floor is climbed, 45.2 is not; with MaxStepHeight 20, 20.0 and 20.2.
    for (height, max_step, climbs) in [
        (5.0, 45.0, true),
        (30.0, 45.0, true),
        (45.0, 45.0, true),
        (45.2, 45.0, false),
        (20.0, 20.0, true),
        (20.2, 20.0, false),
    ] {
        let (w, hero) = walk_into_step(height, max_step, 60);
        let loc = w.location(hero);
        if climbs {
            assert!(
                loc.x > 300.0 && (loc.z - (height + 52.15)).abs() < 0.3,
                "{height}: {loc:?}"
            );
        } else {
            assert!(
                loc.x < -19.9 && (loc.z - 52.15).abs() < 1e-9,
                "{height}: {loc:?}"
            );
        }
    }
    // It climbs in one frame, keeping the whole move, and ends the frame perched
    // on the edge: 12.96 cm past it, 2.15 cm above the corner (UE: z = 91.383).
    let (w, hero) = walk_into_step(44.0, 45.0, 27);
    let loc = w.location(hero);
    assert!((loc.x - -12.96).abs() < 1e-6, "{loc:?}");
    let perched = 44.0 + 30.0 + (400.0 - 12.96_f64.powi(2)).sqrt() + 2.15;
    assert!((loc.z - perched).abs() < 1e-6, "{loc:?}");
}

#[test]
fn walking_character_steps_down_ledges_within_reach() {
    // UE 5.8.4 (conformance/unreal/probes/ledges.ues), walking at 600 cm/s: the
    // character stands on the edge until its centre is 17 cm past it, 9.5 cm lower,
    // then steps down onto floors within reach: a 50 cm drop is walked down in one
    // frame, a 60 cm drop is fallen.
    for (drop, steps_down) in [(10.0, true), (46.0, true), (50.0, true), (60.0, false)] {
        let mut w = World::new();
        solid_box(
            &mut w,
            "Top",
            at(-150.0, 0.0, -10.0),
            Vector::new(150.0, 100.0, 10.0),
        );
        solid_box(
            &mut w,
            "Low",
            at(500.0, 0.0, -drop - 10.0),
            Vector::new(500.0, 100.0, 10.0),
        );
        let hero = w
            .spawn("Pawn", at(-200.0, 0.0, 52.15), Some("Hero"))
            .unwrap();
        w.add_component(
            hero,
            ShapeComponent::capsule(20.0, 50.0).with_response(BLOCK),
        );
        w.add_component(hero, CharacterMovementComponent::default());
        walk(&mut w, hero, 1.0, 0.0, 35); // to x = 50, past the edge at x = 0
        let z = w.location(hero).z;
        if steps_down {
            assert!((z - (52.15 - drop)).abs() < 1e-9, "drop {drop}: z {z}");
            assert!(!messages(&w).contains(&"StartFalling Hero"), "drop {drop}");
        } else {
            assert!(movement(&w, hero).falling, "drop {drop}: z {z}");
        }
    }
}

#[test]
fn bouncing_ball_on_a_floor_slides_to_a_stop_under_friction() {
    // Measured in UE 5.8.4 (conformance/unreal/probes/projectile_settle.ues, S300):
    // a ball resting on a floor with 300 cm/s along it slows by friction (0.2) times
    // gravity, 3.267 cm/s every frame, and stops after about 148.8 cm.
    let mut w = World::new();
    solid_box(
        &mut w,
        "Floor",
        at(0.0, 0.0, -10.0),
        Vector::new(4000.0, 4000.0, 10.0),
    );
    let ball = w.spawn("Actor", at(0.0, 0.0, 25.01), Some("Ball")).unwrap();
    w.add_component(ball, ShapeComponent::sphere(25.0).with_response(BLOCK));
    let mut movement = ProjectileMovementComponent::new(Vector::new(300.0, 0.0, 0.0));
    movement.should_bounce = true;
    movement.bounciness = 0.5;
    w.add_component(ball, movement);
    let mut xs = vec![w.location(ball).x];
    for _ in 0..120 {
        w.tick(DT);
        xs.push(w.location(ball).x);
        assert!(w.location(ball).z < 25.02, "stays on the floor");
    }
    // Speed (cm/s) over each frame, while sliding.
    let speeds: Vec<f64> = xs.windows(2).map(|p| (p[1] - p[0]) / DT).collect();
    for pair in speeds[2..20].windows(2) {
        let drop = pair[0] - pair[1];
        assert!(
            (drop - 0.2 * 980.0 * DT).abs() < 1e-6,
            "slows by {drop} a frame"
        );
    }
    let travelled = xs.last().unwrap() - xs[0];
    assert!((travelled - 148.8).abs() < 4.0, "slid {travelled} cm");
    let p = w.component::<ProjectileMovementComponent>(ball).unwrap();
    assert!(p.stopped, "comes to rest");
}
