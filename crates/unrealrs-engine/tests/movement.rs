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
fn separate_braking_friction_and_braking_sub_steps() {
    // UE 5.8.4 (conformance/unreal/probes/braking_friction.ues), from 600 cm/s:
    // (bUseSeparateBrakingFriction, BrakingFriction, BrakingSubStepTime).
    let cases = [
        // BrakingFriction 0 in place of GroundFriction: deceleration only.
        ((true, 0.0, 1.0 / 33.0), [565.867, 531.733, 497.600]),
        // BrakingFriction 4 (times BrakingFrictionFactor 2).
        ((true, 4.0, 1.0 / 33.0), [485.867, 386.951, 301.224]),
        // A BrakingSubStepTime under the frame brakes in two half steps.
        ((false, 0.0, 0.01), [418.809, 282.714, 180.492]),
    ];
    for ((separate, friction, sub_step), speeds) in cases {
        let mut w = World::new();
        let hero = landed_hero(&mut w, 4000.0);
        walk(&mut w, hero, 1.0, 0.0, 40);
        let m = w.component_mut::<CharacterMovementComponent>(hero).unwrap();
        m.use_separate_braking_friction = separate;
        m.braking_friction = friction;
        m.braking_sub_step_time = sub_step;
        for expected in speeds {
            walk(&mut w, hero, 0.0, 0.0, 1);
            let speed = ground_speed(&w, hero);
            assert!((speed - expected).abs() < 1e-3, "{speed} != {expected}");
        }
    }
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
fn braking_that_ends_just_above_the_cap_is_held_to_it() {
    // UE 5.8.4 (conformance/unreal/probes/overspeed_cap.ues): from 600 cm/s, one
    // frame of braking leaves 405.867 cm/s. With the new cap 2 cm/s below that
    // (inside 1.01 in squared speed) the character is held to the cap; 3 cm/s
    // below it, it keeps the braked speed.
    for (margin, expected) in [(2.0, 403.867), (3.0, 405.867)] {
        let mut w = World::new();
        let hero = landed_hero(&mut w, 4000.0);
        walk(&mut w, hero, 1.0, 0.0, 30);
        let m = (405.866_667 - margin) / 600.0;
        let a = 80f64.to_radians();
        walk(&mut w, hero, m * a.cos(), m * a.sin(), 1);
        let speed = ground_speed(&w, hero);
        assert!((speed - expected).abs() < 1e-3, "{margin}: {speed}");
    }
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
    // UE 5.8.4 creeps up to about 0.1 cm short of a wall: each blocked move stops
    // a tenth of its length (at least 0.1 cm) short (`conformance/unreal/probes/blocked_walk.ues`).
    assert!(
        (279.89..279.9).contains(&x),
        "stops about 0.1 cm short of the wall, got {x}"
    );
    assert_eq!(w.location(hero).y, 0.0);
    // Pushing diagonally into the wall slides along it.
    walk(&mut w, hero, 1.0, 1.0, 60);
    let loc = w.location(hero);
    assert!(
        (279.89..280.0).contains(&loc.x) && (300.0..600.0 / 2.0_f64.sqrt()).contains(&loc.y),
        "{loc:?}"
    );
    // The wall is hit on every frame the character leans on it (UE 5.8.4,
    // `events.ues`, `walk.ues`).
    let walls = messages(&w)
        .iter()
        .filter(|m| **m == "Hit Hero Wall")
        .count();
    assert!(walls >= 80, "{walls}");
    assert_eq!(
        messages(&w)[..3],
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
    // Contact is 275 cm along; a blocked 1000 cm move stops 1 + 1000 / 1000 = 2 cm
    // short of it, and the hit reports where the crate stopped.
    assert_eq!(out, ["Hit Wall time=0.2730 distance=273.000 location=273.000,0.000,0.000 normal=-1.000,0.000,0.000"]);
    let crate_id = s.world.find_actor("Crate").unwrap();
    let x = s.world.location(crate_id).x;
    assert!(
        (x - 273.0).abs() < 1e-9,
        "stops 2 cm short of the wall, at {x}"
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
fn moves_that_start_inside_a_wall() {
    // UE 5.8.4 (conformance/unreal/probes/penetration.ues): the wall's face is at x = 0.
    let mut s = Session::new(World::new);
    let setup = "spawn Actor Floor loc=0,0,-10 box=3000,3000,10 collision=block\n\
                 spawn Actor Wall loc=100,0,200 box=100,2500,200 collision=block\n\
                 spawn Actor Out loc=-5,-200,300 box=10,10,10 collision=block\n\
                 spawn Actor Along loc=-5,200,300 box=10,10,10 collision=block\n\
                 spawn Pawn Away loc=-15,-1000,52.15 capsule=20,50 collision=block walk=-1,0\n\
                 spawn Pawn Still loc=-15,1000,52.15 capsule=20,50 collision=block walk=0,0\n\
                 spawn Pawn Deep loc=10,1500,52.15 capsule=20,50 collision=block walk=0,0";
    assert_eq!(s.run_script(setup).1, None);
    let at = |s: &Session, name: &str| s.world.location(s.world.find_actor(name).unwrap());
    // A swept move out of the wall is made in full; one along it not at all.
    assert_eq!(s.exec_line("move Out -20,0,0 sweep=true"), Ok(vec![]));
    assert!((at(&s, "Out").x + 25.0).abs() < 1e-9);
    assert_eq!(
        s.exec_line("move Along 0,20,0 sweep=true").unwrap().len(),
        1
    );
    assert_eq!(at(&s, "Along"), Vector::new(-5.0, 200.0, 300.0));
    s.exec_line("run 1").unwrap();
    // Walking away, it is pushed out to 0.125 cm clear, then makes its move.
    let away = at(&s, "Away");
    assert!(
        (away.x - (-20.125 - 2048.0 / 3600.0)).abs() < 1e-6,
        "{away:?}"
    );
    // Standing still, it stays inside; its axis inside, it falls, pushed out.
    assert_eq!(at(&s, "Still"), Vector::new(-15.0, 1000.0, 52.15));
    let deep = at(&s, "Deep");
    assert!((deep.x + 20.125).abs() < 1e-6 && deep.z < 52.15, "{deep:?}");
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
    // Flat on the floor, short of it by the pull-back of its last move (0.1..=1 cm
    // plus a thousandth of the move).
    assert!((10.1..11.1).contains(&z), "{z}");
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
            "walk: expected x,y or x,y,z, got '1'",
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

/// Runs `frames` single frames of a script session, returning `name`'s location after each.
fn trail(s: &mut Session, name: &str, frames: usize) -> Vec<Vector> {
    (0..frames)
        .map(|_| {
            s.exec_line("run 1").unwrap();
            s.world.location(s.world.find_actor(name).unwrap())
        })
        .collect()
}

#[test]
fn a_blocked_move_stops_short_by_a_tenth_of_its_length() {
    // UE 5.8.4, conformance/unreal/probes/blocked_pullback.ues.
    for (length, pullback) in [
        (0.3, 0.1003),
        (0.8, 0.1008),
        (1.5, 0.1515),
        (7.0, 0.707),
        (10.0, 1.01),
        (15.0, 1.015),
        (200.0, 1.2),
        (1000.0, 2.0),
    ] {
        let got = World::blocked_move_pullback(length);
        assert!((got - pullback).abs() < 1e-9, "{length}: {got}");
    }
}

#[test]
fn projectiles_stop_short_of_a_wall_along_their_path() {
    // UE 5.8.4, conformance/unreal/probes/blocked_projectile.ues and blocked_pullback.ues:
    // balls moving 10 cm a frame, the wall's face at x = 0.
    let mut s = Session::new(World::new);
    let script = "spawn Actor Wall loc=10,0,0 box=10,2000,500 collision=block\n\
        spawn Actor Head loc=-30,0,100 radius=25 collision=block vel=600,0,0 gravity=0\n\
        spawn Actor Near loc=-26,200,100 radius=25 collision=block vel=600,0,0 gravity=0\n\
        spawn Actor Edge4 loc=-26.01035,400,100 radius=25 collision=block vel=600,0,0 gravity=0\n\
        spawn Actor Edge5 loc=-26.0105,600,100 radius=25 collision=block vel=600,0,0 gravity=0\n\
        spawn Actor Slant loc=-27.5,800,100 radius=25 collision=block \
        vel=300,519.6152,0 gravity=0";
    assert_eq!(s.run_script(script).1, None);
    s.exec_line("run 1").unwrap();
    let gap =
        |s: &Session, name: &str| -(s.world.location(s.world.find_actor(name).unwrap()).x + 25.0);
    // Contact 5 cm into a 10 cm move: 1.01 cm short.
    assert!((gap(&s, "Head") - 1.01).abs() < 1e-6, "{}", gap(&s, "Head"));
    // Contact 1 cm away, nearer than the pull-back: the ball does not move.
    assert!((gap(&s, "Near") - 1.0).abs() < 1e-6, "{}", gap(&s, "Near"));
    // 0.00035 cm of advance is not made, 0.0005 is.
    assert!(
        (gap(&s, "Edge4") - 1.01035).abs() < 1e-6,
        "{}",
        gap(&s, "Edge4")
    );
    assert!(
        (gap(&s, "Edge5") - 1.01).abs() < 1e-6,
        "{}",
        gap(&s, "Edge5")
    );
    // At 60 degrees from the wall's normal the pull-back is still along the path:
    // 1.01 * cos 60 from the wall.
    assert!(
        (gap(&s, "Slant") - 0.505).abs() < 1e-4,
        "{}",
        gap(&s, "Slant")
    );
}

#[test]
fn a_character_walking_into_a_wall_creeps_up_to_it() {
    // UE 5.8.4, conformance/unreal/probes/blocked_walk.ues lane Wf5: walking 10 cm a
    // frame, 5 cm from the wall at the start of the frame. The blocked move stops
    // 1.01 cm short, the rest of it (6.01 cm) is made again and stops 0.607 cm short;
    // the velocity becomes the ground covered, so the next frames close in to 0.1007.
    let mut s = Session::new(World::new);
    let script = "spawn Actor Floor loc=0,0,-10 box=1000,1000,10 collision=block\n\
        spawn Actor Wall loc=10,0,200 box=10,1000,200 collision=block\n\
        spawn Pawn Hero loc=-75,0,52.15 capsule=20,50 collision=block walk=1,0 \
        MaxWalkSpeed=600 Velocity=600,0,0";
    assert_eq!(s.run_script(script).1, None);
    let gaps: Vec<f64> = trail(&mut s, "Hero", 8)
        .iter()
        .map(|p| -(p.x + 20.0))
        .collect();
    for (got, want) in gaps[4..].iter().zip([5.0, 0.607011, 0.490458, 0.100686]) {
        assert!((got - want).abs() < 2e-5, "{gaps:?}");
    }
}

#[test]
fn a_ball_pushed_along_the_floor_it_rests_on_slides_at_once() {
    // UE 5.8.4, conformance/unreal/probes/projectile_settle.ues lane S100: a ball
    // 0.01 cm above the floor cannot move toward it, loses 20% of its speed to the
    // contact, and slides the whole first frame at 80 cm/s, braking only afterwards.
    let mut s = Session::new(World::new);
    let script = "spawn Actor Floor loc=0,0,-10 box=4000,4000,10 collision=block\n\
        spawn Actor Ball loc=0,0,25.01 radius=25 collision=block vel=100,0,0 bounce=0.5";
    assert_eq!(s.run_script(script).1, None);
    let xs: Vec<f64> = trail(&mut s, "Ball", 3).iter().map(|p| p.x).collect();
    for (got, want) in xs.iter().zip([1.333333, 2.612222, 3.836667]) {
        assert!((got - want).abs() < 1e-5, "{xs:?}");
    }
}

fn yaw(w: &World, id: ActorId) -> f64 {
    w.world_transform(id).rotation.rotator().yaw
}

#[test]
fn character_turns_toward_its_input_at_its_rotation_rate() {
    // UE 5.8.4 (conformance/unreal/probes/orient_rotation.ues).
    let mut w = World::new();
    let hero = landed_hero(&mut w, 4000.0);
    let cmc = w.component_mut::<CharacterMovementComponent>(hero).unwrap();
    cmc.orient_rotation_to_movement = true;
    // The default rate is 360 deg/s: 6 degrees a frame, stopping on the target.
    walk(&mut w, hero, 0.0, 1.0, 1);
    assert!((yaw(&w, hero) - 6.0).abs() < 1e-9);
    walk(&mut w, hero, 0.0, 1.0, 20);
    assert!((yaw(&w, hero) - 90.0).abs() < 1e-9);
    // Without input it holds its yaw, though still moving.
    walk(&mut w, hero, 0.0, 0.0, 5);
    assert!(ground_speed(&w, hero) > 0.0);
    assert!((yaw(&w, hero) - 90.0).abs() < 1e-9);
    // Exactly half a turn away goes the negative way.
    walk(&mut w, hero, 0.0, -1.0, 1);
    assert!((yaw(&w, hero) - 84.0).abs() < 1e-9);
    // A negative rate turns at once.
    let cmc = w.component_mut::<CharacterMovementComponent>(hero).unwrap();
    cmc.rotation_rate = Vector::new(0.0, -1.0, 0.0);
    walk(&mut w, hero, 1.0, 1.0, 1);
    assert!((yaw(&w, hero) - 45.0).abs() < 1e-9);
}

#[test]
fn character_without_orient_rotation_keeps_its_yaw() {
    let mut w = World::new();
    let hero = landed_hero(&mut w, 4000.0);
    walk(&mut w, hero, 0.0, 1.0, 30);
    assert_eq!(yaw(&w, hero), 0.0);
}

#[test]
fn a_step_too_high_is_met_by_the_lifted_capsule_where_its_edge_meets_it() {
    // UE 5.8.4, conformance/unreal/probes/step_fail.ues: walking 10 cm a frame into
    // steps too high to climb, from 0.5 or 2 cm away. The step-up lifts the capsule's
    // bottom to 45 cm: a 60 cm step's edge meets its rounded bottom 19.36 cm out from
    // its axis, so the rest of the move ends 0.375 cm from the face; a 55 cm step's
    // edge would be stood on, too high, so the rest of the move is undone (1.01 cm);
    // a 65 cm step is a wall (0.91 cm, the rest of the move made again).
    let mut s = Session::new(World::new);
    let script = "spawn Actor Floor loc=0,0,-10 box=1000,1000,10 collision=block\n\
        spawn Actor S60 loc=200,-300,30 box=200,40,30 collision=block\n\
        spawn Pawn H60 loc=-60.5,-300,52.15 capsule=20,50 collision=block walk=1,0 \
        MaxWalkSpeed=600 Velocity=600,0,0\n\
        spawn Actor S55 loc=200,0,27.5 box=200,40,27.5 collision=block\n\
        spawn Pawn H55 loc=-62,0,52.15 capsule=20,50 collision=block walk=1,0 \
        MaxWalkSpeed=600 Velocity=600,0,0\n\
        spawn Actor S65 loc=200,300,32.5 box=200,40,32.5 collision=block\n\
        spawn Pawn H65 loc=-62,300,52.15 capsule=20,50 collision=block walk=1,0 \
        MaxWalkSpeed=600 Velocity=600,0,0";
    assert_eq!(s.run_script(script).1, None);
    s.exec_line("run 5").unwrap();
    let gap =
        |s: &Session, name: &str| -(s.world.location(s.world.find_actor(name).unwrap()).x + 20.0);
    for (name, want) in [("H60", 0.3749), ("H55", 1.01), ("H65", 0.91)] {
        let got = gap(&s, name);
        assert!((got - want).abs() < 1e-3, "{name}: {got}");
    }
}

#[test]
fn a_step_whose_edge_only_grazes_the_capsule_is_not_climbed_that_frame() {
    // UE 5.8.4, conformance/unreal/probes/step_touch.ues lane H44e0 (and step_up.ues
    // Slow44): walking 0.5 cm a frame until it touches a 44 cm step's face exactly,
    // the character stops 0.1005 cm short and climbs on the next frame from there.
    let mut s = Session::new(World::new);
    let script = "spawn Actor Floor loc=0,0,-10 box=1000,1000,10 collision=block\n\
        spawn Actor Step loc=200,0,22 box=200,40,22 collision=block\n\
        spawn Pawn Hero loc=-25,0,52.15 capsule=20,50 collision=block walk=1,0 \
        MaxWalkSpeed=30";
    assert_eq!(s.run_script(script).1, None);
    let path = trail(&mut s, "Hero", 11);
    for (got, want) in
        path[8..]
            .iter()
            .zip([(-20.5, 52.15), (-20.1005, 52.15), (-19.6005, 80.1275)])
    {
        assert!(
            (got.x - want.0).abs() < 1e-4 && (got.z - want.1).abs() < 1e-3,
            "{path:?}"
        );
    }
}

#[test]
fn a_tilted_character_stands_upright_but_moves_tilted() {
    // UE 5.8.4, conformance/unreal/probes/tilted.ues: pitched 60 degrees, a 20/50
    // capsule stands at its upright height, 52.15 cm, and walking into a wall stops
    // 30 sin 60 + 20 + 0.10 cm from it.
    let mut s = Session::new(World::new);
    let script = "spawn Actor Floor loc=0,0,-10 box=1000,1000,10 collision=block\n\
        spawn Actor Wall loc=10,0,200 box=10,1000,200 collision=block\n\
        spawn Pawn Stand loc=-300,-300,52.15 rot=60,0,0 capsule=20,50 collision=block walk=0,0\n\
        spawn Pawn Walk loc=-60,300,52.15 rot=60,0,0 capsule=20,50 collision=block walk=1,0 \
        MaxWalkSpeed=300\n\
        run 30";
    assert_eq!(s.run_script(script).1, None);
    let at = |name: &str| s.world.location(s.world.find_actor(name).unwrap());
    assert!((at("Stand").z - 52.15).abs() < 1e-6, "{:?}", at("Stand"));
    assert!((at("Walk").x + 46.0813).abs() < 1e-3, "{:?}", at("Walk"));
    assert!((at("Walk").z - 52.15).abs() < 1e-6, "{:?}", at("Walk"));
}

#[test]
fn a_tilted_character_lands_only_on_a_contact_inside_its_radius() {
    // UE 5.8.4, conformance/unreal/probes/tilted_land.ues: 20/50 capsules falling
    // onto a floor. Pitched 40 degrees the contact is 19.28 cm out from the axis: it
    // lands and stands up to 52.15 cm. Pitched 45 (21.21 cm) it stays falling and
    // comes to rest lying on the floor, 0.1 cm above it.
    let mut s = Session::new(World::new);
    let script = "spawn Actor Floor loc=0,0,-100 box=1000,1000,100 collision=block\n\
        spawn Pawn P40 loc=0,-300,142.98 rot=40,0,0 capsule=20,50 collision=block walk=0,0\n\
        spawn Pawn P45 loc=0,300,141.21 rot=45,0,0 capsule=20,50 collision=block walk=0,0\n\
        run 40";
    assert_eq!(s.run_script(script).1, None);
    let z = |name: &str| s.world.location(s.world.find_actor(name).unwrap()).z;
    assert!((z("P40") - 52.15).abs() < 1e-4, "{}", z("P40"));
    assert!((z("P45") - 41.3133).abs() < 1e-3, "{}", z("P45"));
}

#[test]
fn a_tilted_character_whose_upright_capsule_is_buried_rises_by_its_radius_a_check() {
    // UE 5.8.4, conformance/unreal/probes/tilted_buried.ues lane L10_50z10_5: a 10/50
    // capsule lying on the floor rises 12.15 cm a floor check, two checks on the first
    // frame, until its upright capsule stands 2.15 cm above the floor.
    let mut s = Session::new(World::new);
    let script = "spawn Actor Floor loc=0,0,-10 box=1000,1000,10 collision=block\n\
        spawn Pawn Hero loc=0,0,10.5 rot=90,0,0 capsule=10,50 collision=block walk=0,0";
    assert_eq!(s.run_script(script).1, None);
    let zs: Vec<f64> = trail(&mut s, "Hero", 4).iter().map(|p| p.z).collect();
    for (got, want) in zs.iter().zip([34.8, 46.95, 52.15, 52.15]) {
        assert!((got - want).abs() < 1e-4, "{zs:?}");
    }
}

#[test]
fn a_tilted_character_reaching_a_wall_sits_on_its_tilted_capsule_for_a_frame() {
    // UE 5.8.4, conformance/unreal/probes/tilted.ues: walking at 5 cm a frame into a
    // wall, the step-up that makes the rest of the blocked move looks down for the
    // floor with the tilted capsule, 6.95 cm below where it started. Pitched 20
    // degrees (its lowest point 3.96 cm above the floor) it finds the floor and
    // sits 2.15 cm above it for that frame, 50.34 cm; the next floor check stands it
    // back up. Pitched 90 (32.15 cm up) it finds none, its velocity does not become
    // the ground covered, and it does not move the next frame. Rolled 30 (6.17 cm
    // up) it is sat down at 48.13, its upright capsule 1.87 cm into the floor, and
    // keeps its velocity a second frame, so it stays put two frames.
    let mut s = Session::new(World::new);
    let script = "spawn Actor Floor loc=0,0,-10 box=1000,1000,10 collision=block\n\
        spawn Actor Wall loc=10,0,200 box=10,1000,200 collision=block\n\
        spawn Pawn P20 loc=-60,-300,52.15 rot=20,0,0 capsule=20,50 collision=block walk=1,0 \
        MaxWalkSpeed=300\n\
        spawn Pawn P90 loc=-60,300,52.15 rot=90,0,0 capsule=20,50 collision=block walk=1,0 \
        MaxWalkSpeed=300\n\
        spawn Pawn R30 loc=-60,600,52.15 rot=0,0,30 capsule=20,50 collision=block walk=1,0 \
        MaxWalkSpeed=300";
    assert_eq!(s.run_script(script).1, None);
    let p20 = s.world.find_actor("P20").unwrap();
    let p90 = s.world.find_actor("P90").unwrap();
    let r30 = s.world.find_actor("R30").unwrap();
    let mut trails = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..15 {
        s.world.tick(DT);
        trails.0.push(s.world.location(p20));
        trails.1.push(s.world.location(p90));
        trails.2.push(s.world.location(r30));
    }
    let (p20, p90, r30) = trails;
    assert!((p20[9].x + 30.3864).abs() < 1e-3, "{p20:?}");
    assert!((p20[9].z - 50.3408).abs() < 1e-3, "{p20:?}");
    assert!((p20[10].z - 52.15).abs() < 1e-6, "{p20:?}");
    assert!((p20[11].x + 30.3612).abs() < 1e-3, "{p20:?}");
    assert!((p90[5].x + 50.2314).abs() < 1e-3, "{p90:?}");
    assert_eq!(p90[6], p90[5]);
    assert!((p90[7].x + 50.1006).abs() < 1e-3, "{p90:?}");
    assert!(p90.iter().all(|p| (p.z - 52.15).abs() < 1e-6), "{p90:?}");
    assert!((r30[11].z - 48.1308).abs() < 1e-3, "{r30:?}");
    assert_eq!((r30[12].x, r30[13].x), (r30[11].x, r30[11].x), "{r30:?}");
    assert!((r30[14].x + 20.10057).abs() < 1e-4, "{r30:?}");
}

fn session(script: &str) -> Session {
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(script);
    assert_eq!(err, None);
    s
}

fn location_of(s: &Session, name: &str) -> Vector {
    s.world.location(s.world.find_actor(name).unwrap())
}

#[test]
fn crouching_keeps_the_capsule_bottom_and_caps_walking_speed() {
    // crouch.ues `Still`, `Small` and `Walk`.
    let mut s = session(
        "spawn Actor Floor loc=0,0,-10 box=1000,1000,10 collision=block\n\
         spawn Pawn Still loc=0,0,92.15 capsule=30,90 collision=block walk=0,0\n\
         spawn Pawn Small loc=0,300,92.15 capsule=30,90 collision=block walk=0,0 CrouchedHalfHeight=60\n\
         spawn Pawn Walk loc=-600,600,92.15 capsule=30,90 collision=block walk=1,0\n\
         run 10\n\
         input Still crouch=true\n\
         input Small crouch=true\n\
         input Walk walk=1,0 crouch=true\n\
         run 1",
    );
    assert!((location_of(&s, "Still").z - 42.15).abs() < 1e-9);
    assert!((location_of(&s, "Small").z - 62.15).abs() < 1e-9);
    let before = location_of(&s, "Walk").x;
    s.exec_line("run 1").unwrap();
    assert!(
        (location_of(&s, "Walk").x - before - 5.0).abs() < 1e-9,
        "300 cm/s"
    );
}

#[test]
fn standing_up_needs_room_and_ends_just_above_the_floor() {
    // crouch.ues: stood up in the open at 90.151 cm, and kept crouched under a ceiling.
    let s = session(
        "spawn Actor Floor loc=0,0,-10 box=1000,1000,10 collision=block\n\
         spawn Actor Ceiling loc=0,300,140 box=100,100,10 collision=block\n\
         spawn Pawn Open loc=0,0,92.15 capsule=30,90 collision=block walk=0,0\n\
         spawn Pawn Under loc=0,300,42.15 capsule=30,40 collision=block walk=0,0 CrouchedHalfHeight=40\n\
         input Open crouch=true\n\
         run 5\n\
         input Open crouch=false\n\
         run 20",
    );
    assert!((location_of(&s, "Open").z - 90.151).abs() < 1e-9);
    // A 40 cm capsule cannot crouch lower; it was never crouched, so it stays.
    assert!((location_of(&s, "Under").z - 42.15).abs() < 1e-9);
    let id = s.world.find_actor("Open").unwrap();
    assert!(!movement(&s.world, id).is_crouched());

    let s = session(
        "spawn Actor Floor loc=0,0,-10 box=1000,1000,10 collision=block\n\
         spawn Actor Ceiling loc=0,0,140 box=100,100,10 collision=block\n\
         spawn Pawn Under loc=-200,0,92.15 capsule=30,90 collision=block walk=0,0\n\
         input Under crouch=true\n\
         run 1\n\
         input Under walk=1,0\n\
         run 60\n\
         input Under walk=0,0 crouch=false\n\
         run 30",
    );
    let id = s.world.find_actor("Under").unwrap();
    assert!(movement(&s.world, id).is_crouched());
    assert!((location_of(&s, "Under").z - 42.15).abs() < 1e-9);
}

#[test]
fn a_crouched_character_does_not_walk_off_a_ledge() {
    // crouch.ues `Ledge`: it rides down the edge, then stops there.
    let s = session(
        "set kill_z=-1000\n\
         spawn Actor Floor loc=0,0,-10 box=1000,1000,10 collision=block\n\
         spawn Pawn Ledge loc=900,0,92.15 capsule=30,90 collision=block walk=1,0\n\
         run 10\n\
         input Ledge walk=1,0 crouch=true\n\
         run 110",
    );
    let at = location_of(&s, "Ledge");
    assert!(
        (at.x - 1029.7022).abs() < 1e-3 && (at.z - 16.3661).abs() < 1e-3,
        "{at:?}"
    );
}

#[test]
fn a_character_pressing_into_a_wall_hits_it_every_frame() {
    // events.ues `Bumper`: the frame it reaches the wall it also hits the floor
    // stepping back down, then the wall alone each frame.
    let mut s = session(
        "spawn Actor Floor loc=0,0,-10 box=1000,1000,10 collision=block\n\
         spawn Actor Wall loc=400,0,200 box=10,1000,200 collision=block\n\
         spawn Pawn Bumper loc=300,0,52.15 capsule=20,50 collision=block walk=1,0 MaxWalkSpeed=300",
    );
    s.exec_line("run 30").unwrap();
    let hits = |what: &str| {
        s.world
            .events
            .iter()
            .filter(|e| e.message == what)
            .map(|e| e.frame)
            .collect::<Vec<_>>()
    };
    assert_eq!(hits("Hit Bumper Floor"), vec![18]);
    assert_eq!(hits("Hit Bumper Wall"), (18..=30).collect::<Vec<_>>());
}

/// Runs `script` in a fresh session and returns the session.
fn scripted(script: &str) -> Session {
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(script);
    assert_eq!(err, None);
    s
}

fn place(s: &Session, name: &str) -> (Vector, f64) {
    let id = s.world.find_actor(name).unwrap();
    let t = s.world.world_transform(id);
    (t.translation, t.rotation.rotator().yaw)
}

fn close(a: Vector, b: Vector, tolerance: f64) -> bool {
    (a - b).size() <= tolerance
}

#[test]
fn a_character_rides_a_moving_platform_from_the_first_frame() {
    // UE 5.8.4, conformance/unreal/probes/moving_base.ues `StillX`, `Up`, `Down`:
    // carried with the platform the frame it moves, keeping its 2.15 cm gap.
    let mut s = scripted(
        "spawn Actor PX loc=0,0,190 box=150,150,10 collision=block vel=100,0,0 gravity=0\n\
         spawn Pawn StillX loc=0,0,252.15 capsule=20,50 collision=block walk=0,0\n\
         spawn Actor PUp loc=0,800,190 box=150,150,10 collision=block vel=0,0,50 gravity=0\n\
         spawn Pawn Up loc=0,800,252.15 capsule=20,50 collision=block walk=0,0\n\
         run 1",
    );
    assert!(close(
        place(&s, "StillX").0,
        Vector::new(1.6667, 0.0, 252.15),
        1e-4
    ));
    assert!(close(
        place(&s, "Up").0,
        Vector::new(0.0, 800.0, 252.9833),
        1e-4
    ));
    assert_eq!(s.run_script("run 101").1, None);
    assert!(close(
        place(&s, "StillX").0,
        Vector::new(170.0, 0.0, 252.15),
        1e-4
    ));
    assert!(close(
        place(&s, "Up").0,
        Vector::new(0.0, 800.0, 337.15),
        1e-4
    ));
}

#[test]
fn a_character_turns_with_a_turning_platform_unless_told_not_to() {
    // UE 5.8.4, moving_spin.ues `Off`, `Ignore`: 100 cm out on a platform turning
    // 45 deg/s, after 120 frames it is a quarter turn round, facing 90 (or still 0).
    let s = scripted(
        "spawn Actor S loc=0,0,190 box=200,200,10 collision=block spin=0,45,0\n\
         spawn Pawn Off loc=100,0,252.15 capsule=20,50 collision=block walk=0,0\n\
         spawn Actor T loc=0,1000,190 box=200,200,10 collision=block spin=0,45,0\n\
         spawn Pawn Ignore loc=100,1000,252.15 capsule=20,50 collision=block walk=0,0 \
         bIgnoreBaseRotation=true\n\
         run 120",
    );
    let (off, yaw) = place(&s, "Off");
    assert!(close(off, Vector::new(0.0, 100.0, 252.15), 1e-4), "{off:?}");
    assert!((yaw - 90.0).abs() < 1e-4, "{yaw}");
    let (ignore, yaw) = place(&s, "Ignore");
    assert!(
        close(ignore, Vector::new(0.0, 1100.0, 252.15), 1e-4),
        "{ignore:?}"
    );
    assert!(yaw.abs() < 1e-4, "{yaw}");
}

#[test]
fn walking_off_a_moving_platform_keeps_its_velocity() {
    // UE 5.8.4, moving_base.ues `WalkAgainst`: walking at 600 cm/s against a
    // platform moving at 200, the character falls on at 400 cm/s: 6.6809 cm its
    // first falling frame, a little more with air control pulling it on.
    let mut s = scripted(
        "spawn Actor P loc=0,0,190 box=300,150,10 collision=block vel=200,0,0 gravity=0\n\
         spawn Pawn W loc=250,0,252.15 capsule=20,50 collision=block walk=-1,0\n\
         run 66",
    );
    let before = place(&s, "W").0;
    assert_eq!(s.run_script("run 1").1, None);
    let step = place(&s, "W").0 - before;
    assert!((step.x + 6.6809).abs() < 1e-4, "{step:?}");
    assert!((step.z + 0.1361).abs() < 1e-4, "{step:?}");
}

#[test]
fn a_character_that_may_not_walk_off_a_ledge_stops_on_its_edge() {
    // UE 5.8.4, ledge_settings.ues `NL200`: bCanWalkOffLedges=false at full speed
    // ends perched 19.3156 cm past the edge, 37.3374 cm up.
    let s = scripted(
        "spawn Actor Top loc=-300,0,-10 box=300,80,10 collision=block\n\
         spawn Pawn NL loc=-100,0,52.15 capsule=20,50 collision=block walk=1,0 \
         bCanWalkOffLedges=false\n\
         run 120",
    );
    let at = place(&s, "NL").0;
    assert!(
        close(at, Vector::new(19.3156, 0.0, 37.3374), 1e-3),
        "{at:?}"
    );
}

#[test]
fn a_character_kept_from_a_ledge_slides_along_it() {
    // UE 5.8.4, ledge_angle.ues `A45`: walking at 45 degrees into the edge, the
    // character slides along it, perched 19.184 cm past it, at 0 in x.
    let s = scripted(
        "spawn Actor Top loc=-300,0,-10 box=300,400,10 collision=block\n\
         spawn Pawn A loc=-100,-200,52.15 capsule=20,50 collision=block walk=0,0 \
         bCanWalkOffLedges=false\n\
         run 5\n\
         input A walk=0.707107,0.707107\n\
         run 45",
    );
    let at = place(&s, "A").0;
    assert!(
        close(at, Vector::new(19.184, 78.8084, 37.8045), 1e-3),
        "{at:?}"
    );
}

#[test]
fn a_perch_radius_threshold_keeps_characters_off_edges_near_their_rim() {
    // UE 5.8.4, perch_fine.ues and perch_height.ues: PerchRadiusThreshold=5 holds a
    // 20/50 capsule on an edge 5.01 cm inside its rim, not 4.99; with 10, an edge
    // 5 cm inside holds it over a floor 87.39 cm below the edge (45 + 40 + 2.4),
    // not 87.41.
    let s = scripted(
        "set kill_z=-1000\n\
         spawn Actor T1 loc=-300,0,-10 box=300,80,10 collision=block\n\
         spawn Pawn In loc=14.99,0,45.3901 capsule=20,50 collision=block walk=0,0 \
         PerchRadiusThreshold=5\n\
         spawn Actor T2 loc=-300,200,-10 box=300,80,10 collision=block\n\
         spawn Pawn Out loc=15.01,200,45.3674 capsule=20,50 collision=block walk=0,0 \
         PerchRadiusThreshold=5\n\
         spawn Actor T3 loc=-300,400,-10 box=300,80,10 collision=block\n\
         spawn Actor L3 loc=300,400,-97.39 box=300,80,10 collision=block\n\
         spawn Pawn Near loc=15,400,45.3788 capsule=20,50 collision=block walk=0,0 \
         PerchRadiusThreshold=10\n\
         spawn Actor T4 loc=-300,600,-10 box=300,80,10 collision=block\n\
         spawn Actor L4 loc=300,600,-97.41 box=300,80,10 collision=block\n\
         spawn Pawn Far loc=15,600,45.3788 capsule=20,50 collision=block walk=0,0 \
         PerchRadiusThreshold=10\n\
         run 20",
    );
    assert!((place(&s, "In").0.z - 45.3901).abs() < 1e-4);
    assert!(place(&s, "Out").0.z < 40.0);
    assert!((place(&s, "Near").0.z - 45.3788).abs() < 1e-4);
    assert!(place(&s, "Far").0.z < 20.0);
}

#[test]
fn a_tilted_character_hits_the_floor_only_where_its_tilted_step_down_finds_it() {
    // UE 5.8.4, tilted.ues and tilted_step_reach.ues: the frame a tilted
    // character reaches a wall, its step-up looks down for the floor with the
    // tilted capsule, 6.95 cm below where it started. Where that finds the floor
    // (pitched 20, its lowest point 3.96 cm up; rolled 32.8, 6.95 cm up) it hits
    // it; where it does not (pitched 90; rolled 33.1, 7.04 cm up) the character
    // still ends the frame on the floor but reports no hit with it.
    let mut s = session(
        "spawn Actor Floor loc=0,0,-10 box=1000,1000,10 collision=block\n\
         spawn Actor Wall loc=10,0,200 box=10,1000,200 collision=block\n\
         spawn Pawn P20 loc=-60,-300,52.15 rot=20,0,0 capsule=20,50 collision=block walk=1,0 \
         MaxWalkSpeed=300\n\
         spawn Pawn P90 loc=-60,0,52.15 rot=90,0,0 capsule=20,50 collision=block walk=1,0 \
         MaxWalkSpeed=300\n\
         spawn Pawn R32_8 loc=-60,300,52.15 rot=0,0,32.8 capsule=20,50 collision=block walk=1,0 \
         MaxWalkSpeed=300\n\
         spawn Pawn R33_1 loc=-60,600,52.15 rot=0,0,33.1 capsule=20,50 collision=block walk=1,0 \
         MaxWalkSpeed=300",
    );
    s.exec_line("run 20").unwrap();
    let hits = |what: &str| {
        s.world
            .events
            .iter()
            .filter(|e| e.message == what)
            .map(|e| e.frame)
            .collect::<Vec<_>>()
    };
    assert_eq!(hits("Hit P20 Floor"), vec![10]);
    assert_eq!(hits("Hit P20 Wall"), (10..=20).collect::<Vec<_>>());
    assert_eq!(hits("Hit P90 Floor"), Vec::<u64>::new());
    assert_eq!(hits("Hit P90 Wall")[0], 6);
    assert_eq!(hits("Hit R32_8 Floor"), vec![12]);
    assert_eq!(hits("Hit R33_1 Floor"), Vec::<u64>::new());
    assert_eq!(hits("Hit R33_1 Wall")[0], 12);
}

#[test]
fn a_character_pressing_into_an_edge_steps_up_and_hits_the_floor_every_frame() {
    // UE 5.8.4, press_floor_hits.ues: starting at rest 0.005 or 0.05 cm from an
    // obstacle too high to climb and walking straight at it, the step-up's lifted
    // move makes no headway. Against a flat face (`W*`, `H*`) the step-up is undone
    // and only the obstacle is hit, every frame; against a vertical edge (`Y*`, a
    // box turned 45 degrees) it is kept, and the step back down hits the floor
    // every frame. So also a 60 cm step's top edge met by the lifted capsule's
    // rounded bottom (blocked_walk.ues `Hf0_05`, frame 6) and a round convex pillar
    // (an edge of the hull).
    let mut s = session(
        "spawn Actor Floor loc=0,0,-10 box=1000,1000,10 collision=block\n\
         spawn Actor Wall loc=10,-300,200 box=10,100,200 collision=block\n\
         spawn Actor Turned loc=56.568542,300,200 rot=0,45,0 box=40,40,200 collision=block\n\
         spawn Pawn Face loc=-20.05,-300,52.15 capsule=20,50 collision=block walk=1,0\n\
         spawn Pawn Edge loc=-20.05,300,52.15 capsule=20,50 collision=block walk=1,0",
    );
    s.exec_line("run 10").unwrap();
    let hits = |what: &str| {
        s.world
            .events
            .iter()
            .filter(|e| e.message == what)
            .map(|e| e.frame)
            .collect::<Vec<_>>()
    };
    assert_eq!(hits("Hit Face Wall"), (1..=10).collect::<Vec<_>>());
    assert_eq!(hits("Hit Face Floor"), Vec::<u64>::new());
    assert_eq!(hits("Hit Edge Turned"), (1..=10).collect::<Vec<_>>());
    assert_eq!(hits("Hit Edge Floor"), (1..=10).collect::<Vec<_>>());
    for name in ["Face", "Edge"] {
        let at = location_of(&s, name);
        assert!(
            (at.x + 20.05).abs() < 1e-4 && (at.z - 52.15).abs() < 1e-4,
            "{name} {at:?}"
        );
    }
}

#[test]
fn a_character_walking_onto_a_ramp_hits_it_once() {
    // UE 5.8.4, an exported level (`meshes.check.ues`, `Hero`): walking from the
    // floor onto a box turned into a 15 degree ramp hits the ramp in the frame it
    // reaches it (frame 98), and not while it walks on up the slope it stands on.
    let mut s = session(
        "spawn Actor Floor loc=0,0,-50 scale=40,40,1 box=50,50,50 collision=block\n\
         spawn Actor Ramp loc=600,0,0 rot=15,0,0 scale=4,4,0.5 box=50,50,50 collision=block\n\
         spawn Pawn Hero loc=-200,0,150 capsule=34,88 collision=block walk=0,0 MaxWalkSpeed=600\n\
         input Hero walk=1,0",
    );
    s.exec_line("run 120").unwrap();
    // By then it is well up the ramp, 2.68 cm higher every frame.
    let at = location_of(&s, "Hero");
    assert!(at.z > 150.0, "{at:?}");
    s.exec_line("run 30").unwrap();
    let hits: Vec<u64> = s
        .world
        .events
        .iter()
        .filter(|e| e.message == "Hit Hero Ramp")
        .map(|e| e.frame)
        .collect();
    assert_eq!(hits, vec![98]);
}

#[test]
fn a_character_is_not_stepped_up_onto() {
    // UE 5.8.4, character_block.ues `P124`/`C124`: walking into a standing
    // character, the blocked move stops one pull-back short (22.99); a static
    // capsule of the same size is pressed up to again by the step-up (23.5909).
    let lane = |obstacle: &str, walk: &str| {
        let s = scripted(&format!(
            "spawn Actor Floor loc=0,0,-10 box=1000,1000,10 collision=block\n\
             spawn Pawn W loc=-100,0,52.15 capsule=20,50 collision=block walk=0,0\n\
             spawn {obstacle} B loc=64,0,52.15 capsule=20,50 collision=block{walk}\n\
             run 5\n\
             input W walk=1,0\n\
             run 21"
        ));
        place(&s, "W").0.x
    };
    let pawn = lane("Pawn", " walk=0,0");
    let actor = lane("Actor", "");
    assert!((pawn - 22.99).abs() < 1e-3, "{pawn}");
    assert!((actor - 23.5909).abs() < 1e-3, "{actor}");
}

#[test]
fn a_blocked_move_along_a_ledge_is_undone() {
    // UE 5.8.4, character_block.ues `KP60`: bCanWalkOffLedges=false walking at 45
    // degrees along its ledge into a standing character; each move along the
    // ledge that the character blocks is undone, and it starts from rest again.
    let s = scripted(
        "set kill_z=-1000\n\
         spawn Actor Top loc=-300,100,-10 box=300,200,10 collision=block\n\
         spawn Pawn K loc=-40,0,52.15 capsule=20,50 collision=block walk=0,0 \
         bCanWalkOffLedges=false\n\
         spawn Pawn B loc=-5,100,52.15 capsule=20,50 collision=block walk=0,0\n\
         run 5\n\
         input K walk=0.7071,0.7071\n\
         run 25",
    );
    let at = place(&s, "K").0;
    assert!(
        close(at, Vector::new(19.6377, 68.4393, 35.9397), 1e-3),
        "{at:?}"
    );
}

#[test]
fn an_edge_must_be_0_15_cm_inside_the_rim_to_hold_a_character() {
    // UE 5.8.4, character_block.ues `E0_149` falls, `E0_15` stands.
    let s = scripted(
        "set kill_z=-1000\n\
         spawn Actor Top loc=-300,0,-10 box=300,300,10 collision=block\n\
         spawn Pawn Out loc=19.8510,-100,34.5868 capsule=20,50 collision=block walk=0,0\n\
         spawn Pawn In loc=19.8500,100,34.5949 capsule=20,50 collision=block walk=0,0\n\
         run 10",
    );
    assert!(place(&s, "Out").0.z < 30.0);
    assert!((place(&s, "In").0.z - 34.5949).abs() < 1e-3);
}

#[test]
fn walking_off_the_high_end_of_a_ramp_rises_with_it_for_a_frame() {
    // UE 5.8.4, export/meshes.ues `Hero`: walking off the top of a 15 degree
    // ramp at 10 cm a frame, the character perched on its top edge rises
    // 10 tan 15 = 2.68 cm the frame it finds no floor, then falls from there.
    let mut s = scripted(
        "set kill_z=-1000\n\
         spawn Actor Floor loc=0,0,-50 scale=40,40,1 box=50,50,50 collision=block\n\
         spawn Actor Ramp loc=600,0,0 rot=15,0,0 scale=4,4,0.5 box=50,50,50 collision=block\n\
         spawn Pawn Hero loc=-200,0,150 capsule=34,88 collision=block walk=0,0\n\
         input Hero walk=1,0\n\
         run 129",
    );
    let before = place(&s, "Hero").0;
    assert!((before.z - 143.0081).abs() < 1e-3, "{before:?}");
    assert_eq!(s.run_script("run 1").1, None);
    let after = place(&s, "Hero").0;
    assert!((after.z - 145.6876).abs() < 1e-3, "{after:?}");
}

#[test]
fn a_flying_character_accelerates_in_3d_without_gravity_and_brakes() {
    // fly_basics.ues, UE 5.8.4: 34.133, 68.181 cm/s up from rest, 600 at
    // the top; coasting from 600, 595.508; with BrakingDecelerationFlying
    // 2000, 562.257. A flier with no input hovers.
    let mut s = unrealrs_engine::script::Session::new(World::new);
    let (_, err) = s.run_script(
        "spawn Pawn U loc=0,0,300 capsule=34,88 collision=block walk=0,0,1 DefaultLandMovementMode=MOVE_Flying
spawn Pawn B loc=0,500,300 capsule=34,88 collision=block walk=1,0 DefaultLandMovementMode=MOVE_Flying BrakingDecelerationFlying=2000
spawn Pawn H loc=0,1000,300 capsule=34,88 collision=block walk=0,0 DefaultLandMovementMode=MOVE_Flying",
    );
    assert_eq!(err, None);
    let speed = |s: &unrealrs_engine::script::Session, name: &str| {
        let id = s.world.find_actor(name).unwrap();
        s.world
            .component::<CharacterMovementComponent>(id)
            .unwrap()
            .velocity
    };
    s.exec_line("run 1").unwrap();
    assert!((speed(&s, "U").z - 34.133).abs() < 1e-3);
    s.exec_line("run 1").unwrap();
    assert!((speed(&s, "U").z - 68.181).abs() < 1e-3);
    s.exec_line("run 48").unwrap();
    assert!((speed(&s, "U").z - 600.0).abs() < 1e-6);
    s.exec_line("input U walk=0,0").unwrap();
    s.exec_line("input B walk=0,0").unwrap();
    s.exec_line("run 1").unwrap();
    assert!(
        (speed(&s, "U").z - 595.508).abs() < 1e-3,
        "{:?}",
        speed(&s, "U")
    );
    assert!(
        (speed(&s, "B").x - 562.257).abs() < 1e-3,
        "{:?}",
        speed(&s, "B")
    );
    let h = s.world.location(s.world.find_actor("H").unwrap());
    assert!((h.z - 300.0).abs() < 1e-9, "{h:?}");
}
