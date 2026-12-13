//! Swimming in water volumes, against what UE 5.8.4 recorded in
//! `conformance/unreal/probes/swim_*.ues`.

use unrealrs_core::Vector;
use unrealrs_engine::script::Session;
use unrealrs_engine::*;

/// A pool 1000 cm deep, its surface at z = 0, on a floor, then `lines`.
fn pool(lines: &str) -> Session {
    let mut s = Session::new(World::new);
    let setup = format!(
        "set kill_z=-100000\n\
         spawn PhysicsVolume Pool loc=0,0,-500.5 box=2000,2000,500.5 bWaterVolume=true\n\
         spawn Actor Floor loc=0,0,-1050 box=6000,6000,50 collision=block\n\
         {lines}"
    );
    let (_, err) = s.run_script(&setup);
    assert_eq!(err, None);
    s
}

fn location(s: &Session, name: &str) -> Vector {
    s.world.location(s.world.find_actor(name).unwrap())
}

fn movement<'a>(s: &'a Session, name: &str) -> &'a CharacterMovementComponent {
    let id = s.world.find_actor(name).unwrap();
    s.world.component::<CharacterMovementComponent>(id).unwrap()
}

/// Runs `frames` frames and returns the events logged meanwhile.
fn run(s: &mut Session, frames: usize) -> Vec<String> {
    let (out, err) = s.run_script(&format!("run {frames}"));
    assert_eq!(err, None);
    out
}

#[test]
fn a_character_spawned_in_water_swims_and_overlaps_the_volume() {
    let mut s = pool("spawn Pawn Swimmer loc=0,0,-500 capsule=20,50 collision=block walk=0,0");
    let out = run(&mut s, 1);
    assert!(movement(&s, "Swimmer").swimming);
    assert!(!movement(&s, "Swimmer").falling);
    assert!(
        out.iter().any(|l| l.ends_with("BeginOverlap Pool Swimmer")),
        "{out:?}"
    );
}

#[test]
fn buoyancy_one_floats_and_zero_sinks_by_gravity() {
    let mut s = pool(
        "spawn Pawn Float loc=0,0,-500 capsule=20,50 collision=block walk=0,0\n\
         spawn Pawn Sink loc=0,400,-500 capsule=20,50 collision=block walk=0,0 Buoyancy=0",
    );
    run(&mut s, 1);
    assert!((location(&s, "Float").z + 500.0).abs() < 1e-9);
    // One frame of gravity, and the move is the new velocity, not the average.
    let dz = -980.0 / 60.0 / 60.0;
    assert!((location(&s, "Sink").z - (-500.0 + dz)).abs() < 1e-6);
}

#[test]
fn swimming_tops_out_at_max_swim_speed() {
    let mut s = pool("spawn Pawn Swimmer loc=-1500,0,-500 capsule=20,50 collision=block walk=1,0");
    run(&mut s, 120);
    let v = movement(&s, "Swimmer").velocity;
    assert!((290.0..=300.0 + 1e-6).contains(&v.x), "{v:?}");
    assert!(v.z.abs() < 1e-6, "{v:?}");
}

#[test]
fn a_buoyant_swimmer_rises_to_the_surface_and_stays_in() {
    let mut s =
        pool("spawn Pawn Cork loc=0,0,-500 capsule=20,50 collision=block walk=0,0 Buoyancy=2");
    run(&mut s, 600);
    let m = movement(&s, "Cork");
    assert!(m.swimming);
    // Floating with its location (the capsule's middle) at about the surface.
    assert!(location(&s, "Cork").z.abs() < 50.0);
}

#[test]
fn falling_into_water_starts_swimming_and_jumping_in_water_does_nothing() {
    let mut s = pool("spawn Pawn Diver loc=0,0,300 capsule=20,50 collision=block walk=0,0");
    let out = run(&mut s, 60);
    assert!(
        out.iter().any(|l| l.ends_with("StartSwimming Diver")),
        "{out:?}"
    );
    assert_eq!(s.run_script("input Diver jump=true").1, None);
    let out = run(&mut s, 10);
    assert!(!out.iter().any(|l| l.contains("Jump")), "{out:?}");
    assert!(movement(&s, "Diver").swimming);
}

#[test]
fn a_dry_volume_of_higher_priority_inside_water_is_not_water() {
    let mut s = pool(
        "spawn PhysicsVolume Dry loc=0,0,-500 box=300,300,300 Priority=1\n\
         spawn Pawn Dry1 loc=0,0,-500 capsule=20,50 collision=block walk=0,0",
    );
    run(&mut s, 2);
    assert!(movement(&s, "Dry1").falling);
    assert!(!movement(&s, "Dry1").swimming);
    // It swims once it has fallen out of the dry volume into the water.
    run(&mut s, 60);
    assert!(movement(&s, "Dry1").swimming);
}

#[test]
fn terminal_velocity_limits_falling_in_its_volume() {
    let mut s = pool(
        "spawn PhysicsVolume Air loc=8000,0,1000 box=500,500,1000 TerminalVelocity=200\n\
         spawn Pawn Faller loc=8000,0,1800 capsule=20,50 collision=block walk=0,0",
    );
    run(&mut s, 60);
    let v = movement(&s, "Faller").velocity;
    assert!((v.z + 200.0).abs() < 1e-9, "{v:?}");
}

#[test]
fn walking_out_of_the_water_falls_then_walks_up_a_ramp() {
    let mut s = pool(
        "spawn Actor Ramp loc=600,0,25.76 rot=20,0,0 box=400,150,10 collision=block\n\
         spawn Pawn Out loc=0,0,-33.3333 capsule=20,50 collision=block walk=1,0,0 Buoyancy=1.2",
    );
    let out = run(&mut s, 100);
    let falls = out.iter().position(|l| l.ends_with("StartFalling Out"));
    let lands = out.iter().position(|l| l.ends_with("Landed Out"));
    assert!(falls.is_some() && lands > falls, "{out:?}");
    let m = movement(&s, "Out");
    assert!(!m.swimming && !m.falling);
}

#[test]
fn a_controlled_swimmer_does_not_jump_out_at_a_ledge() {
    // `swim_jump.ues` `P45`, `Aup20`: a player looking 45° up, or an AI
    // controller with `JumpOutOfWaterPitch=-90`, swimming at a ledge 20 cm
    // above the surface stays in the water, as one with no controller does.
    let mut s = pool(
        "spawn Actor Ledge loc=600,0,-490 box=300,150,510 collision=block\n\
         spawn Actor Ledge2 loc=600,400,-490 box=300,150,510 collision=block\n\
         spawn Pawn P45 loc=0,0,-33.3333 capsule=20,50 collision=block walk=1,0,0 Buoyancy=1.2 player=true\n\
         spawn Pawn A loc=0,400,-33.3333 capsule=20,50 collision=block walk=1,0,0 Buoyancy=1.2 ai=true JumpOutOfWaterPitch=-90\n\
         input P45 control=45,0,0",
    );
    run(&mut s, 150);
    for name in ["P45", "A"] {
        assert!(movement(&s, name).swimming, "{name}");
        assert!((location(&s, name).x - 279.9).abs() < 0.1, "{name}");
        assert!(location(&s, name).z < 0.0, "{name}");
    }
}

/// A wall 600 cm deep whose top is 20 cm above the surface, 280 cm ahead of a
/// swimmer (radius 20) at the origin, in lane `y`.
fn wall(y: i32) -> String {
    format!("spawn Actor Wall{y} loc=600,{y},-490 box=300,150,510 collision=block\n")
}

#[test]
fn stepping_at_a_wall_from_deep_water_keeps_no_rise_and_creeps_by_buoyancy() {
    // `swim_jump.ues` `Dn`: swimming along into a wall from deep water, it
    // ends each frame at rest and rises by one frame of net buoyancy.
    let mut s = pool(&format!(
        "{}spawn Pawn Dn loc=0,0,-300 capsule=20,50 collision=block walk=1,0,0 Buoyancy=1.2",
        wall(0)
    ));
    run(&mut s, 80);
    let z0 = location(&s, "Dn").z;
    run(&mut s, 1);
    let rise = location(&s, "Dn").z - z0;
    let buoyancy = 980.0 * 0.2 / 60.0 / 60.0;
    assert!((rise - buoyancy).abs() < 1e-4, "rose {rise}");
    assert!(movement(&s, "Dn").velocity.z.abs() < 1e-9);
}

#[test]
fn swimming_up_into_a_wall_slides_up_it_and_keeps_rising() {
    // `swim_wallrise.ues`: with input up, rising, it does not step up.
    let mut s = pool(&format!(
        "{}spawn Pawn K30 loc=0,0,-700 capsule=20,50 collision=block walk=1,0,0.3 Buoyancy=1",
        wall(0)
    ));
    run(&mut s, 70);
    let at = location(&s, "K30");
    assert!(at.x > 279.0, "{at:?}");
    assert!(movement(&s, "K30").velocity.z > 100.0);
}
