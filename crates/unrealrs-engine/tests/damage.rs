//! Gameplay damage and impulses, against what UE 5.8.4 recorded in
//! `conformance/unreal/probes/damage_*.ues`.

use unrealrs_core::Vector;
use unrealrs_engine::script::Session;
use unrealrs_engine::*;

fn scene(lines: &str) -> (Session, Vec<String>) {
    let mut s = Session::new(World::new);
    let setup = format!(
        "set kill_z=-100000\n\
         spawn Actor Floor box=5000,5000,10 loc=0,0,-10 collision=block\n\
         {lines}"
    );
    let (out, err) = s.run_script(&setup);
    assert_eq!(err, None);
    (s, out)
}

fn events(out: &[String], kind: &str) -> Vec<String> {
    out.iter()
        .filter_map(|l| l.split("] ").nth(1))
        .filter(|e| e.starts_with(kind))
        .map(str::to_string)
        .collect()
}

#[test]
fn generic_damage_raises_any_damage_with_causer_and_instigator() {
    let (_, out) = scene(
        "spawn Actor Bomb radius=5 loc=-300,0,50 collision=ignore\n\
         spawn Pawn A capsule=20,50 loc=0,0,52.15 collision=block walk=0,0\n\
         spawn Pawn I capsule=20,50 loc=0,200,52.15 collision=block walk=0,0 ai=true\n\
         spawn Pawn N capsule=20,50 loc=0,400,52.15 collision=block walk=0,0 bCanBeDamaged=false\n\
         damage A 25 causer=Bomb instigator=I\n\
         damage A 0\n\
         damage N 10",
    );
    assert_eq!(
        events(&out, "Take"),
        vec!["TakeAnyDamage A 25 Bomb I".to_string()]
    );
}

#[test]
fn point_damage_pushes_a_body_at_the_hit_but_never_a_character() {
    let (s, out) = scene(
        "spawn Pawn C capsule=20,50 loc=0,400,52.15 collision=block walk=0,0\n\
         spawn Actor Ball radius=20 loc=1000,200,300 collision=block physics=true\n\
         pointdamage C 30 from=-300,400,52.15 DamageImpulse=50000\n\
         pointdamage Ball 10 from=700,200,300 DamageImpulse=5000",
    );
    assert!(events(&out, "TakePointDamage C 30 None None -20.0,400.0,52.2").len() == 1);
    let ball = s.world.find_actor("Ball").unwrap();
    let rb = s.world.component::<RigidBodyComponent>(ball).unwrap();
    // 5000 kg cm/s on a 13.93 kg ball, along the shot.
    assert!((rb.velocity.x - 5000.0 / rb.mass).abs() < 1e-9);
    let c = s.world.find_actor("C").unwrap();
    let m = s.world.component::<CharacterMovementComponent>(c).unwrap();
    assert_eq!(m.velocity, Vector::ZERO);
}

#[test]
fn radial_damage_falls_off_from_the_point_its_trace_meets() {
    // `damage_radial.ues` B: inner 100, outer 400, minimum 10.
    let (_, out) = scene(
        "spawn Actor B50 box=20,20,20 loc=3050,0,20 collision=block object=worlddynamic\n\
         spawn Actor B350 box=20,20,20 loc=2650,0,20 collision=block object=worlddynamic\n\
         spawn Actor Static box=20,20,20 loc=3000,150,20 collision=block\n\
         radialdamage origin=3000,0,20 base=100 min=10 inner=100 outer=400 falloff=1",
    );
    let mut got = events(&out, "TakeRadialDamage");
    got.sort();
    assert_eq!(
        got,
        vec![
            "TakeRadialDamage B350 31 None None 2670.0,0.0,20.0".to_string(),
            "TakeRadialDamage B50 100 None None 3030.0,0.0,20.0".to_string(),
        ]
    );
}

#[test]
fn radial_damage_is_stopped_by_what_blocks_its_channel() {
    // `damage_radial.ues` F and G: a character lets visibility through, not
    // the pawn channel; a wall stops both.
    let lines = "spawn Actor T1 box=20,20,20 loc=0,300,20 collision=block object=worlddynamic\n\
         spawn Pawn P capsule=20,50 loc=0,150,52.15 collision=block walk=0,0\n\
         spawn Actor T2 box=20,20,20 loc=300,0,20 collision=block object=worlddynamic\n\
         spawn Actor Wall box=5,50,50 loc=150,0,40 collision=block\n";
    let (_, out) = scene(&format!(
        "{lines}radialdamage origin=0,0,20 base=100 radius=400"
    ));
    let mut hurt: Vec<String> = events(&out, "TakeAnyDamage")
        .iter()
        .map(|e| e.split(' ').nth(1).unwrap().to_string())
        .collect();
    hurt.sort();
    assert_eq!(hurt, vec!["P", "T1"]);
    let (_, out) = scene(&format!(
        "{lines}radialdamage origin=0,0,20 base=100 radius=400 prevent=pawn"
    ));
    let hurt: Vec<String> = events(&out, "TakeRadialDamage")
        .iter()
        .map(|e| e.split(' ').take(3).collect::<Vec<_>>().join(" "))
        .collect();
    // The trace meets the capsule 130 cm out: 100 × (1 − 132.95 / 400).
    assert_eq!(hurt, vec!["TakeRadialDamage P 66.76"]);
}

#[test]
fn radial_falloff_parameters() {
    let p = RadialDamageParams {
        base_damage: 100.0,
        minimum_damage: 10.0,
        inner_radius: 100.0,
        outer_radius: 400.0,
        damage_falloff: 2.0,
    };
    assert_eq!(p.damage_at(50.0), 100.0);
    assert!((p.damage_at(130.0) - 82.9).abs() < 1e-9);
    assert_eq!(p.damage_at(401.0), 10.0);
}

#[test]
fn character_impulses_add_to_the_next_tick_and_launch_it() {
    let (mut s, _) = scene(
        "spawn Pawn M1 capsule=20,50 loc=0,0,52.15 collision=block walk=0,0\n\
         spawn Pawn M3 capsule=20,50 loc=0,400,52.15 collision=block walk=0,0\n\
         run 3\n\
         impulse M1 50000,0,0\n\
         impulse M3 0,0,10000",
    );
    let (_, err) = s.run_script("run 1");
    assert_eq!(err, None);
    let m = |n: &str| {
        let id = s.world.find_actor(n).unwrap();
        s.world.component::<CharacterMovementComponent>(id).unwrap()
    };
    // 500 cm/s, braked for a frame: 500 − (8 × 2 × 500 + 2048) / 60.
    assert!((m("M1").velocity.x - 332.5333).abs() < 1e-3);
    assert!(!m("M1").falling);
    // 100 cm/s up: falling, less a frame of gravity.
    assert!(m("M3").falling);
    assert!((m("M3").velocity.z - 83.6667).abs() < 1e-3);
}

#[test]
fn a_walking_character_launches_once_rising_past_a_frame_of_gravity() {
    // `damage_impulse.ues` `G1`-`G5`: 980 cm/s² at 60 Hz is 16.33 cm/s.
    let (mut s, _) = scene(
        "spawn Pawn G1 capsule=20,50 loc=0,0,52.15 collision=block walk=0,0\n\
         spawn Pawn G2 capsule=20,50 loc=0,300,52.15 collision=block walk=0,0\n\
         spawn Pawn G5 capsule=20,50 loc=0,600,52.15 collision=block walk=0,0 GravityScale=0\n\
         run 3\n\
         impulse G1 0,0,16.3 velchange=true\n\
         impulse G2 0,0,16.4 velchange=true\n\
         impulse G5 0,0,0.1 velchange=true",
    );
    let (_, err) = s.run_script("run 1");
    assert_eq!(err, None);
    let falling = |n: &str| {
        let id = s.world.find_actor(n).unwrap();
        s.world
            .component::<CharacterMovementComponent>(id)
            .unwrap()
            .falling
    };
    assert!(!falling("G1"));
    assert!(falling("G2"));
    assert!(falling("G5"));
}
