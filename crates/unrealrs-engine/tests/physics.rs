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
    // The landing tilts the box a little (its corners bounce and brake in
    // turn), which costs 0.012 cm here.
    assert!((covered - 8.0428).abs() < 0.015, "{covered}");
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

fn pitch(s: &Session, name: &str) -> f64 {
    let id = s.world.find_actor(name).unwrap();
    s.world.world_transform(id).rotation.rotator().pitch
}

#[test]
fn a_box_on_its_edge_tips_flat_through_its_inertia() {
    // rigid_box_tip.ues `P30`: a 40 cm box pitched 30 degrees, resting on
    // its edge, falls flat. UE 5.8.4 frame 16: pitch 12.4848, z 23.8423
    // (unrealrs 12.24 and 23.78: it tips 1.5% faster from its second frame,
    // with friction or without, open difference 5).
    let mut s = scene(
        "spawn Actor P loc=-6000,-5600,27.3305 rot=30,0,0 box=20,20,20 collision=block physics=true",
    );
    s.exec_line("run 16").unwrap();
    let p = pitch(&s, "P");
    assert!((p - 12.4848).abs() < 0.3, "{p}");
    assert!((loc(&s, "P").z - 23.8423).abs() < 0.1, "{:?}", loc(&s, "P"));
    // Frame 30: flat on the floor.
    s.exec_line("run 14").unwrap();
    assert!(pitch(&s, "P").abs() < 0.01 && (loc(&s, "P").z - 20.0).abs() < 0.01);
}

#[test]
fn a_box_sliding_on_its_face_does_not_tip_even_with_friction_one() {
    // rigid_box_slide.ues `R500F1`: resting on the floor at 500 cm/s with
    // friction 1, UE 5.8.4 stays within 0.14 degrees of flat and stops at
    // x -5858.07 by frame 30.
    let mut s = scene(
        "spawn Actor R loc=-6000,-5200,20.01 box=20,20,20 collision=block physics=true vel=500,0,0 friction=1",
    );
    for _ in 0..30 {
        s.exec_line("run 1").unwrap();
        assert!(pitch(&s, "R").abs() < 0.2, "{}", pitch(&s, "R"));
    }
    assert!(
        (loc(&s, "R").x + 5858.07).abs() < 0.05,
        "{:?}",
        loc(&s, "R")
    );
}

#[test]
fn a_box_sliding_on_its_face_settles_tilted_back_and_sunk() {
    // rigid_box_slide.ues `R500F0` (friction 0 on the floor's 0.7) and
    // `Slab`: from frame 3 UE 5.8.4 holds pitch +0.0107, roll +0.0029,
    // z 19.9978, and +0.0027, +0.0004, 9.9976, every frame, the same sign.
    let mut s = scene(
        "spawn Actor R loc=-6000,-4000,20.01 box=20,20,20 collision=block physics=true vel=500,0,0 friction=0\n\
         spawn Actor S loc=-6000,-1400,10.01 box=40,40,10 collision=block physics=true vel=500,0,0 friction=1",
    );
    s.exec_line("run 2").unwrap();
    for _ in 0..20 {
        s.exec_line("run 1").unwrap();
        for (name, p, r, z) in [
            ("R", 0.0107, 0.0029, 19.9978),
            ("S", 0.0027, 0.0004, 9.9976),
        ] {
            let id = s.world.find_actor(name).unwrap();
            let rot = s.world.world_transform(id).rotation.rotator();
            let at = loc(&s, name).z;
            assert!((rot.pitch - p).abs() < 0.0005, "{name} pitch {}", rot.pitch);
            assert!((rot.roll - r).abs() < 0.0005, "{name} roll {}", rot.roll);
            assert!((at - z).abs() < 0.0002, "{name} z {at}");
        }
    }
}

#[test]
fn a_box_rocking_as_it_slides_settles_without_turning() {
    // rock_slide.ues `K10`: a 50 cm box sliding at 320 cm/s, rocking at
    // 10 deg/s, settles within two frames in UE 5.8.4 and stops at x 71.73
    // turned -0.005 degrees by frame 30; its corner meets the floor at about
    // 21 cm/s, below the bounce threshold.
    let mut s = scene(
        "spawn Actor K loc=-6000,-5000,25.01 box=25,25,25 collision=block physics=true vel=320,0,0 angvel=0,10,0",
    );
    s.exec_line("run 30").unwrap();
    let id = s.world.find_actor("K").unwrap();
    let yaw = s.world.world_transform(id).rotation.rotator().yaw;
    assert!(yaw.abs() < 0.05, "{yaw}");
    assert!(
        (loc(&s, "K").x + 6000.0 - 71.73).abs() < 0.1,
        "{:?}",
        loc(&s, "K")
    );
}

#[test]
fn landing_while_sliding_with_friction_tips_a_box_forward() {
    // rigid_box_slide.ues `L500F1`: landing from 0.5 cm at 500 cm/s,
    // friction 1, the bounce's friction pitches the box: UE 5.8.4 frame 3
    // -0.917 degrees (unrealrs -0.810), frame 16 -13.576 (unrealrs -8.68:
    // the slide after the bounce brakes the turn harder than UE's, open
    // difference 5 in conformance/unreal/README.md).
    let mut s = scene(
        "spawn Actor L loc=-6000,-3200,20.5 box=20,20,20 collision=block physics=true vel=500,0,0 friction=1",
    );
    s.exec_line("run 3").unwrap();
    let p = pitch(&s, "L");
    assert!((p + 0.917).abs() < 0.15, "{p}");
    s.exec_line("run 13").unwrap();
    let p = pitch(&s, "L");
    assert!(p < -8.0 && p > -13.576 - 0.95, "{p}");
}

#[test]
fn a_box_overhanging_another_rests_on_it() {
    // rigid_box_stack.ues `Offa`/`Offb`: a box set 10 cm off the middle of
    // the one below rests there (UE 5.8.4: z 59.9965, flat within 0.02
    // degrees, from frame 4 on).
    let mut s = scene(
        "spawn Actor A loc=-6000,-4400,20.01 box=20,20,20 collision=block physics=true\n\
         spawn Actor B loc=-5990,-4400,60.02 box=20,20,20 collision=block physics=true",
    );
    s.exec_line("run 60").unwrap();
    let b = loc(&s, "B");
    assert!(
        (b.z - 59.9965).abs() < 0.02 && (b.x + 5990.0).abs() < 0.5,
        "{b:?}"
    );
    assert!(pitch(&s, "B").abs() < 0.1, "{}", pitch(&s, "B"));
}

#[test]
fn a_tall_box_resting_on_the_floor_stays_still() {
    // VR-Basic's Cube_3: a 49 × 49 × 199 cm box set 0.546 cm into a floor is
    // pushed out on the first frame and then stays at z 100.5462 within
    // 0.0003 cm for 180 frames in UE 5.8.4.
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(
        "spawn Actor F loc=0,0,-18 box=1019,1019,19 collision=block\n\
         spawn Actor C loc=-125,275,100 box=24.546141,24.546127,99.546173 collision=block physics=true damping=0.01 angdamping=0",
    );
    assert_eq!(err, None);
    for _ in 0..180 {
        s.exec_line("run 1").unwrap();
        let c = loc(&s, "C");
        assert!(
            (c.z - 100.5462).abs() < 0.001
                && (c.x + 125.0).abs() < 0.001
                && (c.y - 275.0).abs() < 0.001,
            "{c:?}"
        );
        assert!(pitch(&s, "C").abs() < 0.01, "{}", pitch(&s, "C"));
    }
}

#[test]
fn a_ball_hit_on_the_floor_spins_up_with_the_rest_of_its_friction() {
    // rigid_ball_hit.ues `F0`: a frictionless ball hits one resting on the
    // floor; the one hit leaves at the speed of the hit alone, spinning at
    // about two steps of floor friction (UE 5.8.4 frame 52: 178.74 cm/s,
    // 81.87 deg/s; one step is 40.9).
    let mut s = scene(
        "spawn Actor A loc=-6000,-4000,20.01 radius=20 collision=block physics=true vel=400,0,0 friction=0\n\
         spawn Actor B loc=-5700,-4000,20.01 radius=20 collision=block physics=true friction=0",
    );
    s.exec_line("run 52").unwrap();
    let b = body(&s, "B");
    assert!((b.velocity.x - 178.74).abs() < 0.1, "{:?}", b.velocity);
    assert!(
        (b.angular_velocity.y - 81.87).abs() < 1.0,
        "{:?}",
        b.angular_velocity
    );
}

#[test]
fn a_box_resting_on_the_floor_stays_on_it() {
    // A box on an 8000 cm floor: the contact's depth is measured square to
    // the floor, so a normal tilted by a hair does not lift it off.
    let mut s = scene(
        "spawn Actor A loc=-6000,-5200,20.01 box=20,20,20 collision=block physics=true\n\
         spawn Actor B loc=-6000,-5200,60.02 box=20,20,20 collision=block physics=true",
    );
    s.exec_line("run 120").unwrap();
    assert!(
        (loc(&s, "A").z - 19.998).abs() < 0.003,
        "{:?}",
        loc(&s, "A")
    );
}

#[test]
fn a_settled_stack_falls_asleep() {
    // rigid_box_stack.ues `Offa`/`Offb`: UE 5.8.4 freezes both from frame 5.
    let mut s = scene(
        "spawn Actor A loc=-6000,-4400,20.01 box=20,20,20 collision=block physics=true\n\
         spawn Actor B loc=-5990,-4400,60.02 box=20,20,20 collision=block physics=true",
    );
    s.exec_line("run 30").unwrap();
    let before = loc(&s, "B");
    s.exec_line("run 90").unwrap();
    assert_eq!(loc(&s, "B"), before);
    assert_eq!(body(&s, "B").velocity, Vector::ZERO);
}

#[test]
fn a_sleeping_ball_wakes_when_hit() {
    // rigid_ball_hit.ues `V400D`: the resting ball falls asleep long before
    // the other reaches it, and is knocked on all the same (UE 5.8.4 frame
    // 60: x -5686.07).
    let mut s = scene(
        "spawn Actor A loc=-6000,-5200,20.01 radius=20 collision=block physics=true vel=400,0,0\n\
         spawn Actor B loc=-5700,-5200,20.01 radius=20 collision=block physics=true",
    );
    s.exec_line("run 60").unwrap();
    assert!(
        (loc(&s, "B").x + 5686.07).abs() < 0.05,
        "{:?}",
        loc(&s, "B")
    );
}

#[test]
fn a_box_landing_on_its_edge_tips_as_its_corners_bounce_in_turn() {
    // rigid_land_air4.ues `K0`: a 40 cm box pitched 45 degrees lands on its
    // edge on a heavy slab at 300 cm/s, frictionless, restitution 0.3. UE
    // 5.8.4 leaves it 88.68 cm/s off the slab, turning 3.71 deg/s about the
    // edge's own axis: the two corners solved one after the other, twice.
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(
        "set kill_z=-100000\n\
         spawn Actor SK loc=-6000,-6000,3000 box=200,200,10 collision=block physics=true mass=100000 friction=0 restitution=0.3\n\
         spawn Actor K loc=-6000,-6000,3041.2843 rot=45,0,0 box=20,20,20 collision=block physics=true vel=0,0,-300 friction=0 restitution=0.3",
    );
    assert_eq!(err, None);
    s.exec_line("run 1").unwrap();
    let (k, slab) = (body(&s, "K"), body(&s, "SK"));
    let vz = k.velocity.z - slab.velocity.z;
    let wx = (k.angular_velocity.x - slab.angular_velocity.x).abs();
    assert!((vz - 88.68).abs() < 0.05, "{vz}");
    assert!((wx - 3.71).abs() < 0.05, "{wx}");
}

#[test]
fn a_box_bouncing_flat_with_friction_drifts_and_turns() {
    // rigid_fric_flat.ues `F1`: a box thrown flat down at 300 cm/s onto a
    // slab falling with it, friction 1. Each corner's slip along world x and
    // y is braked with its bounce, so the box leaves drifting and turning:
    // UE 5.8.4, relative to the slab, (-14.455, 1.463, 92.733) cm/s turning
    // (16.650, -13.583, -3.182) deg/s (unrealrs -3.172 about z).
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(
        "set kill_z=-100000\n\
         spawn Actor S loc=-6000,-6000,3000 box=200,200,10 collision=block physics=true mass=100000 friction=1 restitution=0.3\n\
         spawn Actor F loc=-6000,-6000,3033 box=20,20,20 collision=block physics=true vel=0,0,-300 friction=1 restitution=0.3\n\
         run 2",
    );
    assert_eq!(err, None);
    let v = body(&s, "F").velocity - body(&s, "S").velocity;
    let w = body(&s, "F").angular_velocity;
    let near = |a: Vector, b: Vector| (a - b).size() < 0.015;
    assert!(near(v, Vector::new(-14.455, 1.463, 92.733)), "{v:?}");
    assert!(near(w, Vector::new(16.650, -13.583, -3.182)), "{w:?}");
}

#[test]
fn a_body_off_its_origin_turns_about_its_centre_of_mass() {
    // compound_offset.ues `Free`: the cube 30 cm out from the actor's origin
    // spins in place while the origin circles round it.
    let mut s = scene(
        "set gravity_z=0\n\
         spawn Actor B loc=0,0,3000 physics=true angvel=0,0,90\n\
         add B S box=20,20,20 loc=30,0,0 collision=block",
    );
    s.exec_line("run 60").unwrap();
    let id = s.world.find_actor("B").unwrap();
    let t = s.world.world_transform(id);
    let centre = t.translation + t.rotation.rotate_vector(Vector::new(30.0, 0.0, 0.0));
    assert!(
        centre.equals(Vector::new(30.0, 0.0, 3000.0), 1e-6),
        "{centre:?}"
    );
    let yaw = t.rotation.rotator().yaw;
    assert!((yaw - 90.0).abs() < 0.1, "{yaw}");
}

#[test]
fn an_l_of_two_boxes_lands_and_rests_on_the_floor() {
    let mut s = scene(
        "spawn Actor L loc=0,0,100 rot=30,0,20 physics=true\n\
         add L A box=40,10,10 collision=block\n\
         add L B box=10,10,30 loc=30,0,40 collision=block",
    );
    s.exec_line("run 300").unwrap();
    let rb = body(&s, "L");
    assert!(rb.velocity.size() < 1.0, "{:?}", rb.velocity);
    // It rests flat on a face of its bar, 10 cm thick whichever way it lies:
    // on its side, bar and post both on the floor, or on the bar's bottom
    // with the post standing up.
    let id = s.world.find_actor("L").unwrap();
    let t = s.world.world_transform(id);
    let up = t.rotation.rotate_vector(Vector::new(0.0, 0.0, 1.0));
    let side = t.rotation.rotate_vector(Vector::new(0.0, 1.0, 0.0));
    let on_side = up.z.abs() < 0.01 && side.z.abs() > 0.99;
    let upright = up.z > 0.99;
    assert!(on_side || upright, "{up:?} {side:?}");
    assert!((t.translation.z - 10.0).abs() < 0.5, "{:?}", t.translation);
}

#[test]
fn a_body_needs_no_shape_of_its_own() {
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script("spawn Actor B physics=true\nadd B S radius=10 collision=block");
    assert_eq!(err, None);
}

#[test]
fn a_cone_of_hulls_with_a_faceted_base_does_not_sink_into_the_floor() {
    // conformance/unreal/export/cones.ues: the engine's cone, whose base is
    // split in facets a few 1e-5 cm out of plane, tipping on its rim.
    let mut points = vec!["0,0,50".to_string()];
    for i in 0..16 {
        let a = i as f64 * std::f64::consts::PI / 8.0;
        let z = if i % 2 == 0 { -50.0 } else { -49.99995 };
        points.push(format!("{},{},{z}", 50.0 * a.cos(), 50.0 * a.sin()));
    }
    let mut s = scene(&format!(
        "spawn Actor C loc=0,0,120 rot=30,0,20 physics=true\n\
         add C A convex={} collision=block\n\
         add C B box=5,5,5 loc=0,0,40 collision=block",
        points.join(";")
    ));
    let id = s.world.find_actor("C").unwrap();
    for _ in 0..180 {
        s.exec_line("run 1").unwrap();
        let t = s.world.world_transform(id);
        let lowest = (0..16)
            .map(|i| {
                let a = i as f64 * std::f64::consts::PI / 8.0;
                let p = Vector::new(50.0 * a.cos(), 50.0 * a.sin(), -50.0);
                t.transform_position(p).z
            })
            .fold(f64::MAX, f64::min);
        assert!(lowest > -3.0, "{lowest}");
    }
}

#[test]
fn an_impulse_at_a_point_turns_a_box_as_it_pushes_it() {
    // rigid_push_point.ues `Z22` and `Z50`: 12500 kg cm/s along +x on a
    // resting 50 cm box's back face. UE 5.8.4, the next frame: at the
    // capsule's height (z 22.15) 320.6 cm/s, pitched +0.287 degrees; at the
    // top edge (z 49.99) tipped -9.72 degrees over its front edge. (unrealrs
    // turns the first 0.16 degrees.)
    let mut s = scene(
        "spawn Actor A loc=0,-6000,25.01 box=25,25,25 collision=block physics=true\n\
         spawn Actor B loc=0,-3000,25.01 box=25,25,25 collision=block physics=true",
    );
    s.exec_line("run 10").unwrap();
    s.exec_line("impulse A 12500,0,0 at=-25,-6000,22.15")
        .unwrap();
    s.exec_line("impulse B 12500,0,0 at=-25,-3000,49.99")
        .unwrap();
    let before = loc(&s, "A").x;
    s.exec_line("run 1").unwrap();
    let v = (loc(&s, "A").x - before) * 60.0;
    assert!((v - 320.6).abs() < 2.0, "{v}");
    assert!((pitch(&s, "A") - 0.287).abs() < 0.15, "{}", pitch(&s, "A"));
    assert!((pitch(&s, "B") + 9.72).abs() < 0.5, "{}", pitch(&s, "B"));
    assert!(s
        .exec_line("impulse A 1,0,0 at=0,0,0 velchange=true")
        .is_err());
}

#[test]
fn a_small_free_ball_rolls_as_if_its_inertia_were_conditioned() {
    // inertia_roll.ues: balls thrown along a floor at 200 cm/s roll on in
    // UE 5.8.4, its 40th frame, at 129.85 cm/s (15 cm), 110.66 (10 cm, as
    // at 249 kg) and 142.15 (30 cm, and a 10 cm ball of 250 kg: 10000 kg
    // cm²).
    let mut s = scene(
        "spawn Actor Floor loc=0,0,-10 box=20000,20000,10 collision=block\n\
         spawn Actor R15 loc=0,-3000,15.01 radius=15 collision=block physics=true vel=200,0,0\n\
         spawn Actor R10 loc=0,-2000,10.01 radius=10 collision=block physics=true vel=200,0,0 mass=249\n\
         spawn Actor R30 loc=0,-1000,30.01 radius=30 collision=block physics=true vel=200,0,0\n\
         spawn Actor H10 loc=0,0,10.01 radius=10 collision=block physics=true vel=200,0,0 mass=250",
    );
    s.exec_line("run 39").unwrap();
    let before: Vec<f64> = ["R15", "R10", "R30", "H10"]
        .iter()
        .map(|n| loc(&s, n).x)
        .collect();
    s.exec_line("run 1").unwrap();
    for ((n, want), x0) in [
        ("R15", 129.85),
        ("R10", 110.66),
        ("R30", 142.15),
        ("H10", 142.15),
    ]
    .iter()
    .zip(before)
    {
        let v = (loc(&s, n).x - x0) * 60.0;
        assert!((v - want).abs() < 0.2, "{n}: {v}");
    }
}

#[test]
fn a_box_pushed_low_digs_its_back_edge_in_and_turns_less() {
    // rigid_push_point.ues `Z5`: 12500 kg cm/s 20 cm below a resting 50 cm
    // box's centre. UE 5.8.4 that frame: 242 cm/s on, 115 up, pitched 3.50
    // degrees (unrealrs 6.8 before each end of the edge rubbed as it was
    // pushed out).
    let mut s = scene(
        "spawn Actor Floor loc=0,0,-10 box=8000,8000,10 collision=block\n\
         spawn Actor A loc=0,-2000,25.01 box=25,25,25 collision=block physics=true",
    );
    s.exec_line("run 10").unwrap();
    s.exec_line("impulse A 12500,0,0 at=-25,-2000,5").unwrap();
    let before = loc(&s, "A");
    s.exec_line("run 1").unwrap();
    let v = (loc(&s, "A") - before) * 60.0;
    assert!((v.x - 242.2).abs() < 10.0, "{v:?}");
    assert!((v.z - 115.3).abs() < 15.0, "{v:?}");
    assert!((pitch(&s, "A") - 3.50).abs() < 1.1, "{}", pitch(&s, "A"));
}

#[test]
fn a_turned_cube_landing_flat_on_a_box_tilts_as_its_corners_are_pushed_out_in_turn() {
    // box_land_yaw.ues `B30`: a 40 cm cube turned 30 degrees dropped flat from
    // 40 cm. UE 5.8.4 the frame after it lands: 21.219 cm up, pitched 0.17
    // and rolled -0.575 degrees (on a triangle it tilts less, open
    // difference 12).
    let mut s =
        scene("spawn Actor B30 loc=200,0,60 rot=0,30,0 box=20,20,20 collision=block physics=true");
    s.exec_line("run 18").unwrap();
    let id = s.world.find_actor("B30").unwrap();
    let r = s.world.world_transform(id).rotation.rotator();
    assert!(
        (loc(&s, "B30").z - 21.219).abs() < 0.01,
        "{:?}",
        loc(&s, "B30")
    );
    assert!((r.pitch - 0.17).abs() < 0.01, "{r:?}");
    assert!((r.roll + 0.575).abs() < 0.01, "{r:?}");
}

#[test]
fn a_body_below_kill_z_goes_the_frame_it_falls_there_a_projectile_the_next() {
    // killz_movers.ues: both cross kill_z in frame 61.
    let mut s = Session::new(World::new);
    s.run_script(
        "set kill_z=-500
spawn Actor B loc=0,0,0 radius=20 collision=block physics=true
spawn Actor P loc=0,300,0 radius=10 collision=block vel=0,0,0",
    );
    s.run_script("run 60");
    assert!(loc(&s, "B").z > -500.0 && loc(&s, "P").z > -500.0);
    s.run_script("run 1");
    assert!(
        s.world.find_actor("B").is_none(),
        "gone in the frame it fell below"
    );
    assert!(loc(&s, "P").z < -500.0, "still there, below");
    s.run_script("run 1");
    assert!(s.world.find_actor("P").is_none());
}

#[test]
fn a_character_standing_at_a_light_planks_end_does_not_tip_it_through_the_floor() {
    // push_stand.ues `WalkOn`: a 100 kg character on one end of a 5 kg plank
    // lying on the floor leaves it flat.
    let mut s = unrealrs_engine::script::Session::new(unrealrs_engine::World::new);
    let (_, error) = s.run_script(
        "spawn Actor Floor loc=0,0,-10 box=8000,8000,10 collision=block
spawn Actor Plank loc=0,0,5.01 box=100,50,5 mass=5 collision=block physics=true
spawn Pawn P loc=-60,0,62.16 capsule=20,50 collision=block walk=0,0
run 20",
    );
    assert_eq!(error, None);
    let id = s.world.find_actor("Plank").unwrap();
    let t = s.world.world_transform(id);
    assert!((t.translation.z - 5.0).abs() < 0.05, "{:?}", t.translation);
    assert!(
        t.rotation.rotator().pitch.abs() < 0.05,
        "{:?}",
        t.rotation.rotator()
    );
}
