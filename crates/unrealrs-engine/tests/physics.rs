//! Simulated rigid bodies, checked against numbers measured in UE 5.8.4
//! (`conformance/unreal/probes/rigid_*.ues`).

use unrealrs_core::{Transform, Vector};
use unrealrs_engine::script::Session;
use unrealrs_engine::*;

const DT: f64 = 1.0 / 60.0;

fn scene(lines: &str) -> Session {
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(&format!(
        "spawn Actor Floor loc=0,0,-10 box=8000,8000,10 collision=block\n{lines}"
    ));
    assert_eq!(err, None);
    s
}

fn loc(s: &Session, name: &str) -> Vector {
    s.world.location(s.world.find_actor(name).unwrap())
}

fn body<'a>(s: &'a Session, name: &str) -> &'a RigidBodyComponent {
    s.world
        .component::<RigidBodyComponent>(s.world.find_actor(name).unwrap())
        .unwrap()
}

#[test]
fn free_fall_adds_gravity_then_damps_then_moves() {
    // rigid_drop.ues `Free` and `Damped`, frames 1-2.
    let mut s = scene(
        "spawn Actor B loc=0,0,3000 radius=20 collision=block physics=true vel=300,0,0 damping=1",
    );
    s.exec_line("run 2").unwrap();
    let k = 1.0 - DT;
    let v1 = Vector::new(300.0 * k, 0.0, -980.0 * DT * k);
    let v2 = Vector::new(v1.x * k, 0.0, (v1.z - 980.0 * DT) * k);
    let expected = Vector::new(0.0, 0.0, 3000.0) + (v1 + v2) * DT;
    assert!(loc(&s, "B").equals(expected, 1e-9), "{:?}", loc(&s, "B"));
    // UE 5.8.4: x speed falls by a factor 0.9833335 a frame with damping 1.
    assert!((body(&s, "B").velocity.x / v1.x - k).abs() < 1e-12);
}

#[test]
fn spinning_turns_by_twice_the_arctangent_of_half_a_step() {
    // rigid_drop.ues `Spin`: 90 deg/s turns 1.499914 degrees a frame.
    let mut s =
        scene("spawn Actor B loc=0,0,3000 box=20,20,20 collision=block physics=true angvel=0,0,90");
    s.exec_line("run 1").unwrap();
    let id = s.world.find_actor("B").unwrap();
    let yaw = s.world.world_transform(id).rotation.rotator().yaw;
    assert!((yaw - 1.499914).abs() < 1e-5, "{yaw}");
}

#[test]
fn sphere_bounces_at_the_averaged_restitution_and_comes_to_rest() {
    // rigid_drop.ues `DropBall` (0.3 against the default 0.3) and `Bouncy` (0.8, so 0.55).
    for (restitution, peak) in [(0.3, 27.791148), (0.8, 47.834664)] {
        let mut s = scene(&format!(
            "spawn Actor B loc=0,0,120 radius=20 collision=block physics=true restitution={restitution}"
        ));
        let mut highest: f64 = 0.0;
        for frame in 1..=180 {
            s.exec_line("run 1").unwrap();
            if (28..=45).contains(&frame) {
                highest = highest.max(loc(&s, "B").z);
            }
        }
        assert!((highest - peak).abs() < 1e-3, "{restitution}: {highest}");
        assert!((loc(&s, "B").z - 20.0).abs() < 1e-9);
    }
}

#[test]
fn sliding_sphere_rolls_on_at_five_sevenths_of_its_speed() {
    // rigid_spheres.ues `Roll`: 500 cm/s settles to about 356 cm/s rolling.
    let mut s =
        scene("spawn Actor B loc=0,0,20.01 radius=20 collision=block physics=true vel=500,0,0");
    s.exec_line("run 20").unwrap();
    let v = body(&s, "B").velocity.x;
    assert!((355.0..357.5).contains(&v), "{v}");
    // Rolling: the contact point does not slip.
    let spin = body(&s, "B").angular_velocity.y.to_radians() * 20.0;
    assert!((spin - v).abs() < 1e-6, "{spin} {v}");
}

#[test]
fn deep_overlaps_are_pushed_out_at_most_1000_cm_per_second() {
    // rigid_drop.ues `Thrown`: 21.58 cm into the floor is pushed out 16.67 cm.
    let mut w = World::new();
    let floor = w
        .spawn(
            "Actor",
            Transform::from_location(Vector::new(0.0, 0.0, -10.0)),
            Some("Floor"),
        )
        .unwrap();
    w.add_component(
        floor,
        ShapeComponent::cuboid(Vector::new(1000.0, 1000.0, 10.0))
            .with_response(CollisionResponse::Block),
    );
    let ball = w
        .spawn(
            "Actor",
            Transform::from_location(Vector::new(0.0, 0.0, 30.0)),
            Some("B"),
        )
        .unwrap();
    w.add_component(
        ball,
        ShapeComponent::sphere(20.0).with_response(CollisionResponse::Block),
    );
    let mut rigid = RigidBodyComponent::new(10.0);
    rigid.enable_gravity = false;
    rigid.linear_damping = 0.0;
    rigid.velocity = Vector::new(0.0, 0.0, -60.0 * 30.0);
    w.add_component(ball, rigid);
    w.tick(DT);
    // Predicted centre 0, so 20 cm deep: pushed up 16.67 cm.
    assert!((w.location(ball).z - 1000.0 * DT).abs() < 1e-9);
}

#[test]
fn physics_keys_are_validated() {
    let mut s = Session::new(World::new);
    for (line, expected) in [
        (
            "spawn Actor A radius=10 physics=true",
            "physics: needs a shape with collision=block",
        ),
        (
            "spawn Actor A radius=10 collision=block physics=true gravity=0",
            "physics: cannot be combined with gravity, bounce or walk",
        ),
        (
            "spawn Actor A radius=10 collision=block mass=3",
            "mass: needs physics=true",
        ),
        (
            "spawn Actor A radius=10 collision=block physics=true mass=0",
            "mass: must be positive",
        ),
        (
            "spawn Actor A radius=10 collision=block physics=maybe",
            "physics: expected true or false, got 'maybe'",
        ),
    ] {
        assert_eq!(s.exec_line(line), Err(expected.to_string()), "{line}");
    }
}

/// Both bodies' x velocity over the next frame.
fn x_speeds(s: &mut Session, a: &str, b: &str) -> (f64, f64) {
    let (a0, b0) = (loc(s, a).x, loc(s, b).x);
    s.exec_line("run 1").unwrap();
    ((loc(s, a).x - a0) / DT, (loc(s, b).x - b0) / DT)
}

#[test]
fn bodies_that_hit_share_the_push_by_mass_then_bounce_keeping_momentum() {
    // rigid_pairs.ues `SM14R1`: 10 kg at 299.4 cm/s into 40 kg at rest,
    // restitution 1. The hit frame moves them 4/5 and 1/5 of the overlap
    // apart; the next frame they part as an elastic collision gives.
    let mut s = scene(
        "spawn Actor A loc=-6000,0,3000 radius=20 collision=block physics=true vel=300,0,0 mass=10 restitution=1\n\
         spawn Actor B loc=-5900,0,3000 radius=20 collision=block physics=true mass=40 restitution=1",
    );
    s.exec_line("run 12").unwrap();
    let (va, vb) = x_speeds(&mut s, "A", "B");
    assert!(
        (va - 62.99).abs() < 0.01 && (vb - 59.09).abs() < 0.01,
        "{va} {vb}"
    );
    let (va, vb) = x_speeds(&mut s, "A", "B");
    assert!(
        (va + 179.58).abs() < 0.01 && (vb - 119.72).abs() < 0.01,
        "{va} {vb}"
    );
}

#[test]
fn default_mass_is_the_volume_mass_to_the_power_three_quarters() {
    // rigid_pairs.ues `BS`: a 40 cm box and a 20 cm sphere share momentum 1.6235 : 1.
    let s = scene(
        "spawn Actor A loc=0,0,3000 box=20,20,20 collision=block physics=true\n\
         spawn Actor B loc=0,500,3000 radius=20 collision=block physics=true",
    );
    let ratio = body(&s, "A").mass / body(&s, "B").mass;
    assert!((ratio - 1.6235).abs() < 2e-3, "{ratio}");
}

#[test]
fn a_bounce_brakes_a_sliding_body_by_friction_times_the_bounce() {
    // rigid_drop.ues `SlideIce`: landing at 32.66 cm/s while sliding, the
    // box covers 8.0428 cm the frame after (friction 0.35 against the floor).
    let mut s = scene(
        "spawn Actor S loc=0,0,20.5 box=20,20,20 collision=block physics=true vel=500,0,0 friction=0",
    );
    s.exec_line("run 2").unwrap();
    let before = loc(&s, "S").x;
    s.exec_line("run 1").unwrap();
    let covered = loc(&s, "S").x - before;
    assert!((covered - 8.0428).abs() < 0.002, "{covered}");
}

#[test]
fn friction_between_spheres_turns_both_in_the_frame_they_hit() {
    // rigid_pairs.ues `Spin`: a ball spinning at 900 deg/s hits one at rest;
    // that frame the resting ball turns about 5.2 degrees, the same way.
    let mut s = scene(
        "spawn Actor A loc=-6000,0,3000 radius=20 collision=block physics=true vel=300,0,0 angvel=0,900,0\n\
         spawn Actor B loc=-5900,0,3000 radius=20 collision=block physics=true",
    );
    s.exec_line("run 13").unwrap();
    let id = s.world.find_actor("B").unwrap();
    let pitch = s.world.world_transform(id).rotation.rotator().pitch;
    assert!((pitch - 5.1822).abs() < 0.3, "{pitch}");
}
