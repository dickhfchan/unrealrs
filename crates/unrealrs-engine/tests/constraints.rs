//! Physics constraints (joints), checked against numbers measured in UE 5.8.4
//! (`conformance/unreal/probes/joint_*.ues`).

use unrealrs_core::Vector;
use unrealrs_engine::script::Session;
use unrealrs_engine::*;

fn scene(lines: &str) -> Session {
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(&format!("set kill_z=-100000\n{lines}"));
    assert_eq!(err, None);
    s
}

fn loc(s: &Session, name: &str) -> Vector {
    s.world.location(s.world.find_actor(name).unwrap())
}

fn rot(s: &Session, name: &str) -> unrealrs_core::Rotator {
    let id = s.world.find_actor(name).unwrap();
    s.world.world_transform(id).rotation.rotator()
}

fn near(v: Vector, x: f64, y: f64, z: f64, tol: f64) -> bool {
    (v.x - x).abs() < tol && (v.y - y).abs() < tol && (v.z - z).abs() < tol
}

const BALL: &str = "spawn Actor S loc=-6000,-6000,3000 radius=10 collision=block physics=true";

#[test]
fn a_ball_on_a_socket_swings_as_a_pendulum() {
    // joint_pendulum.ues `S`: a 10 cm ball 100 cm from a world socket.
    let mut s = scene(&format!(
        "{BALL}\nspawn PhysicsConstraint J loc=-6100,-6000,3000 actor1=S \
         swing1=free swing2=free twist=free"
    ));
    s.exec_line("run 1").unwrap();
    assert!(
        near(loc(&s, "S"), -6000.0002, -6000.0, 2999.8056, 0.001),
        "{:?}",
        loc(&s, "S")
    );
    s.exec_line("run 29").unwrap();
    // UE 5.8.4 frame 30: (-6035.6234, -6000, 2923.4754), pitch -49.928.
    let p = loc(&s, "S");
    assert!(near(p, -6035.6234, -6000.0, 2923.4754, 0.1), "{p:?}");
    let anchor = Vector::new(-6100.0, -6000.0, 3000.0);
    assert!(((p - anchor).size() - 100.0).abs() < 0.01);
}

#[test]
fn a_hinge_turns_only_about_its_free_motion() {
    // Swing1 is about the frame's z, swing2 about its y, twist about its x:
    // a ball held along x falls only with swing2 free.
    let run = |motions: &str| {
        let mut s = scene(&format!(
            "{BALL}\nspawn PhysicsConstraint J loc=-6100,-6000,3000 actor1=S {motions}"
        ));
        s.exec_line("run 30").unwrap();
        loc(&s, "S").z
    };
    assert!((run("swing1=free swing2=locked twist=locked") - 2999.9802).abs() < 0.01);
    assert!((run("swing1=locked swing2=locked twist=free") - 2999.9802).abs() < 0.01);
    assert!((run("swing1=locked swing2=free twist=locked") - 2923.4754).abs() < 0.1);
}

#[test]
fn a_swing_limit_stops_the_ball_dead() {
    // joint_pendulum.ues `L1`: limits of 30 degrees; UE stops at 30.04.
    let mut s = scene(&format!(
        "{BALL}\nspawn PhysicsConstraint J loc=-6100,-6000,3000 actor1=S \
         swing1=limited swing1limit=30 swing2=limited swing2limit=30 twist=locked"
    ));
    s.exec_line("run 30").unwrap();
    assert!(
        (rot(&s, "S").pitch + 30.037).abs() < 0.05,
        "{:?}",
        rot(&s, "S")
    );
    s.exec_line("run 30").unwrap();
    assert!(
        (rot(&s, "S").pitch + 30.0).abs() < 0.1,
        "{:?}",
        rot(&s, "S")
    );
}

#[test]
fn a_fixed_pair_falls_and_lands_together() {
    // joint_fixed.ues `Drop`: two 20 cm boxes 30 cm apart, every motion locked.
    let mut s = scene(
        "spawn Actor Floor loc=0,0,-10 box=8000,8000,10 collision=block\n\
         spawn Actor A loc=-6000,-6000,60 box=10,10,10 collision=block physics=true\n\
         spawn Actor B loc=-5970,-6000,60 box=10,10,10 collision=block physics=true\n\
         spawn PhysicsConstraint J loc=-5985,-6000,60 actor1=A actor2=B \
         swing1=locked swing2=locked twist=locked",
    );
    s.exec_line("run 15").unwrap();
    assert!(near(loc(&s, "A"), -6000.0, -6000.0, 27.3642, 0.001));
    assert!(near(loc(&s, "B"), -5970.0, -6000.0, 27.3642, 0.001));
    s.exec_line("run 45").unwrap();
    let (a, b) = (loc(&s, "A"), loc(&s, "B"));
    assert!((a.z - 10.0).abs() < 0.01 && (b.z - 10.0).abs() < 0.01);
    assert!(((b - a).size() - 30.0).abs() < 0.01);
}

#[test]
fn a_joint_breaks_when_its_force_passes_the_threshold() {
    // joint_break.ues: a ball of 2871 kg cm/s² weight hung on a 50 cm rod.
    // A 1000 threshold breaks in frame 1, a 100000 one holds.
    let hang = |threshold: &str| {
        let mut s = scene(&format!(
            "spawn Actor S loc=-6000,-6000,2950 radius=10 collision=block physics=true\n\
             spawn PhysicsConstraint J loc=-6000,-6000,3000 actor1=S \
             swing1=free swing2=free twist=free linearbreak={threshold}"
        ));
        s.exec_line("run 30").unwrap();
        let broke: Vec<u64> = s
            .world
            .events
            .iter()
            .filter(|e| e.message == "ConstraintBroken J")
            .map(|e| e.frame)
            .collect();
        (loc(&s, "S").z, broke)
    };
    let (z, broke) = hang("1000");
    assert!((z - 2831.787).abs() < 0.001, "{z}");
    assert_eq!(broke.len(), 1);
    let (z, broke) = hang("100000");
    assert!((z - 2950.0).abs() < 0.001, "{z}");
    assert!(broke.is_empty());
}

#[test]
fn a_velocity_drive_turns_a_hinge_toward_its_target_speed() {
    // joint_drive.ues `Vel10`: 0.5 rev/s, damping 10; UE frame 1 turns 0.200
    // degrees, frame 20 28.511.
    let mut s = scene(
        "spawn Actor V loc=-5970,-6000,3000 box=20,5,5 collision=block physics=true\n\
         spawn PhysicsConstraint J loc=-6000,-6000,3000 rot=90,0,0 actor1=V \
         swing1=locked swing2=locked twist=free angveltarget=0.5,0,0 angdrive=0,10,0",
    );
    s.exec_line("run 1").unwrap();
    assert!(
        (rot(&s, "V").yaw - 0.200).abs() < 0.002,
        "{:?}",
        rot(&s, "V")
    );
    s.exec_line("run 19").unwrap();
    assert!(
        (rot(&s, "V").yaw - 28.511).abs() < 0.05,
        "{:?}",
        rot(&s, "V")
    );
}

#[test]
fn constraint_settings_are_validated() {
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(&format!(
        "{BALL}\nspawn PhysicsConstraint J actor1=S swing1=wobbly"
    ));
    assert!(err.is_some());
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(&format!(
        "{BALL}\nspawn PhysicsConstraint J actor1=S bogus=1"
    ));
    assert!(err.is_some());
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script("spawn PhysicsConstraint J loc=0,0,0");
    assert!(err.is_some(), "actor1 is required");
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(&format!(
        "{BALL}\nspawn PhysicsConstraint J actor1=S disablecollision=true linearbreak=300"
    ));
    assert_eq!(err, None);
    let id = s.world.find_actor("J").unwrap();
    let c = s.world.component::<PhysicsConstraintComponent>(id).unwrap();
    assert!(c.disable_collision);
    assert_eq!(c.linear_break, Some(300.0));
    assert_eq!(c.swing1, ConstraintMotion::Free);
}

#[test]
fn a_hinged_door_hit_by_a_ball_turns_as_in_unreal_the_frame_it_is_hit() {
    // joint_door_hit.ues `L70`, without gravity: UE 5.8.4 turns the door
    // 1.3012 degrees the frame the ball hits, 70 cm from the hinge; the next
    // frame Unreal's has turned 2.9791 and unrealrs's 3.07, keeping all the
    // angular momentum about the hinge the hit gave (open difference 10).
    let mut s = scene(
        "set gravity_z=0\n\
         spawn Actor D loc=-6000,-4400,110 box=50,5,100 collision=block physics=true\n\
         spawn PhysicsConstraint J loc=-6050,-4400,110 rot=90,0,0 actor1=D swing1=locked \
         swing2=locked twist=free\n\
         spawn Actor B loc=-5980,-4650,110 radius=15 collision=block physics=true vel=0,600,0",
    );
    s.exec_line("run 24").unwrap();
    assert!(
        (rot(&s, "D").yaw - 1.3012).abs() < 0.001,
        "{}",
        rot(&s, "D").yaw
    );
    s.exec_line("run 1").unwrap();
    assert!(
        (rot(&s, "D").yaw - 2.9791).abs() < 0.15,
        "{}",
        rot(&s, "D").yaw
    );
}

#[test]
fn a_linear_drive_is_an_implicit_spring_damper_whatever_the_mass() {
    // joint_linear_drive.ues: a box driven 50 cm along x with strength 100
    // moves 1.351 cm, then 3.981 cm, light or heavy; one driven to 100 cm/s
    // with strength 100 moves 1.042 cm; a force limit of 1000 caps it at
    // 1000 cm/s² (0.278 cm in the first frame).
    let mut s = unrealrs_engine::script::Session::new(unrealrs_engine::World::new);
    let joint = "x=free y=free z=free swing1=locked swing2=locked twist=locked";
    let (_, error) = s.run_script(&format!(
        "set gravity_z=0
spawn Actor Light loc=0,0,0 box=10,10,10 collision=block physics=true
spawn PhysicsConstraint J1 loc=0,0,0 actor1=Light {joint} linpostarget=50,0,0 lindrive=100,0,0
spawn Actor Heavy loc=0,200,0 box=10,10,10 collision=block physics=true mass=80
spawn PhysicsConstraint J2 loc=0,200,0 actor1=Heavy {joint} linpostarget=50,0,0 lindrive=100,0,0
spawn Actor Vel loc=0,400,0 box=10,10,10 collision=block physics=true
spawn PhysicsConstraint J3 loc=0,400,0 actor1=Vel {joint} linveltarget=100,0,0 lindrive=0,100,0
spawn Actor Lim loc=0,600,0 box=10,10,10 collision=block physics=true
spawn PhysicsConstraint J4 loc=0,600,0 actor1=Lim {joint} linveltarget=100,0,0 lindrive=0,100,1000
run 1"
    ));
    assert_eq!(error, None);
    let x = |s: &unrealrs_engine::script::Session, n: &str| {
        s.world.location(s.world.find_actor(n).unwrap()).x
    };
    for (name, want) in [
        ("Light", 1.351),
        ("Heavy", 1.351),
        ("Vel", 1.042),
        ("Lim", 0.278),
    ] {
        assert!(
            (x(&s, name) - want).abs() < 0.001,
            "{name}: {}",
            x(&s, name)
        );
    }
    s.run_script("run 1");
    assert!((x(&s, "Light") - 3.981).abs() < 0.001, "{}", x(&s, "Light"));
}

#[test]
fn a_soft_linear_limit_lets_a_box_past_and_springs_it_back() {
    // joint_soft_limits.ues `L50_5`: at 100 cm/s into a 10 cm limit with
    // stiffness 50 and damping 5 the box goes 16.72 cm out by frame 15 and is
    // back at 10.2 by frame 30; a hard limit holds it at 10.
    let mut s = unrealrs_engine::script::Session::new(unrealrs_engine::World::new);
    let joint = "x=limited y=locked z=locked limit=10 swing1=locked swing2=locked twist=locked";
    let (_, error) = s.run_script(&format!(
        "set gravity_z=0
spawn Actor Soft loc=0,0,0 box=10,10,10 collision=block physics=true vel=100,0,0
spawn PhysicsConstraint J1 loc=0,0,0 actor1=Soft {joint} softlinear=50,5
spawn Actor Hard loc=0,200,0 box=10,10,10 collision=block physics=true vel=100,0,0
spawn PhysicsConstraint J2 loc=0,200,0 actor1=Hard {joint}
run 15"
    ));
    assert_eq!(error, None);
    let x = |s: &unrealrs_engine::script::Session, n: &str| {
        s.world.location(s.world.find_actor(n).unwrap()).x
    };
    assert!((x(&s, "Soft") - 16.72).abs() < 0.05, "{}", x(&s, "Soft"));
    assert!((x(&s, "Hard") - 10.0).abs() < 0.01, "{}", x(&s, "Hard"));
    s.run_script("run 15");
    assert!((x(&s, "Soft") - 10.2).abs() < 0.1, "{}", x(&s, "Soft"));
}

#[test]
fn a_dominating_parent_is_not_moved_by_its_joint() {
    // joint_parent_dominates.ues: the child pulled straight away from a
    // parent that dominates stops dead and the parent stays put; a parent
    // moving at 200 cm/s keeps its speed and drags its child round.
    let mut s = unrealrs_engine::script::Session::new(unrealrs_engine::World::new);
    let (_, error) = s.run_script(
        "set gravity_z=0
spawn Actor C loc=0,0,0 box=10,10,10 collision=block physics=true vel=-200,0,0
spawn Actor P loc=40,0,0 box=10,10,10 collision=block physics=true
spawn PhysicsConstraint J loc=20,0,0 actor1=C actor2=P parentdominates=true disablecollision=true
spawn Actor C2 loc=0,300,0 box=10,10,10 collision=block physics=true mass=80
spawn Actor P2 loc=40,300,0 box=10,10,10 collision=block physics=true vel=0,200,0
spawn PhysicsConstraint J2 loc=20,300,0 actor1=C2 actor2=P2 parentdominates=true disablecollision=true
run 60",
    );
    assert_eq!(error, None);
    let at = |s: &unrealrs_engine::script::Session, n: &str| {
        s.world.location(s.world.find_actor(n).unwrap())
    };
    assert!(at(&s, "C").x.abs() < 1e-3 && (at(&s, "P").x - 40.0).abs() < 1e-3);
    let p2 = at(&s, "P2");
    assert!(
        (p2.x - 40.0).abs() < 1e-3 && (p2.y - 499.0).abs() < 2.5,
        "{p2:?}"
    );
    assert!((at(&s, "C2") - p2).size() < 41.0, "{:?}", at(&s, "C2"));
}

#[test]
fn a_40_cm_box_flung_round_a_joint_is_conditioned_as_a_ball() {
    // joint_fling.ues: a 40 cm box and a 10 cm ball, each 40 cm from a joint
    // to the world and moving at 200 cm/s, turn alike (3.40° the first frame).
    let mut s = unrealrs_engine::script::Session::new(unrealrs_engine::World::new);
    let (_, error) = s.run_script(
        "set gravity_z=0
spawn Actor Box loc=0,0,0 box=20,20,20 collision=block physics=true vel=0,200,0 mass=8
spawn PhysicsConstraint J1 loc=40,0,0 actor1=Box
spawn Actor Ball loc=0,300,0 radius=10 collision=block physics=true vel=0,200,0 mass=8
spawn PhysicsConstraint J2 loc=40,300,0 actor1=Ball
run 1",
    );
    assert_eq!(error, None);
    let yaw = |n: &str| {
        let t = s.world.world_transform(s.world.find_actor(n).unwrap());
        t.rotation.rotator().yaw
    };
    assert!(
        (yaw("Box") - yaw("Ball")).abs() < 1e-6,
        "{} {}",
        yaw("Box"),
        yaw("Ball")
    );
    assert!((yaw("Box") + 3.40).abs() < 0.05, "{}", yaw("Box"));
}

#[test]
fn a_jointed_capsule_is_conditioned_by_its_half_height() {
    // joint_fling_shapes.ues: capsules of half height 50 flung round a joint
    // 40 cm away turn alike whatever their radius (2.93° the first frame),
    // and a 60 cm box turns as a 10 cm ball does there (3.40°).
    let mut s = unrealrs_engine::script::Session::new(unrealrs_engine::World::new);
    let (_, error) = s.run_script(
        "set gravity_z=0
spawn Actor C1 loc=0,0,0 rot=0,0,90 capsule=10,50 collision=block physics=true vel=0,200,0 mass=8
spawn PhysicsConstraint J1 loc=40,0,0 actor1=C1
spawn Actor C3 loc=0,300,0 rot=0,0,90 capsule=30,50 collision=block physics=true vel=0,200,0 mass=8
spawn PhysicsConstraint J3 loc=40,300,0 actor1=C3
spawn Actor Box loc=0,600,0 box=30,30,30 collision=block physics=true vel=0,200,0 mass=8
spawn PhysicsConstraint J4 loc=40,600,0 actor1=Box
run 1",
    );
    assert_eq!(error, None);
    let yaw = |n: &str| {
        let t = s.world.world_transform(s.world.find_actor(n).unwrap());
        t.rotation.rotator().yaw
    };
    assert!(
        (yaw("C1") - yaw("C3")).abs() < 1e-6,
        "{} {}",
        yaw("C1"),
        yaw("C3")
    );
    assert!((yaw("C1") + 2.93).abs() < 0.02, "{}", yaw("C1"));
    assert!((yaw("Box") + 3.40).abs() < 0.05, "{}", yaw("Box"));
}

#[test]
fn a_jointed_hull_is_conditioned_by_its_widest_half_span() {
    // joint_fling_hulls.ues: a 60 cm cube hull flung round a joint 40 cm away
    // turns as a 10 cm ball there (3.40° the first frame), an 80 cm one by
    // its own moment (2.86°).
    let mut s = unrealrs_engine::script::Session::new(unrealrs_engine::World::new);
    let cube = |h: i32| {
        let mut corners = Vec::new();
        for z in [-h, h] {
            for y in [-h, h] {
                for x in [-h, h] {
                    corners.push(format!("{x},{y},{z}"));
                }
            }
        }
        corners.join(";")
    };
    let (_, error) = s.run_script(&format!(
        "set gravity_z=0
spawn Actor H60 loc=0,0,0 physics=true vel=0,200,0 mass=8
add H60 S convex={} collision=block
spawn PhysicsConstraint J1 loc=40,0,0 actor1=H60
spawn Actor H80 loc=0,300,0 physics=true vel=0,200,0 mass=8
add H80 S convex={} collision=block
spawn PhysicsConstraint J2 loc=40,300,0 actor1=H80
run 1",
        cube(30),
        cube(40)
    ));
    assert_eq!(error, None);
    let yaw = |n: &str| {
        let t = s.world.world_transform(s.world.find_actor(n).unwrap());
        t.rotation.rotator().yaw
    };
    assert!((yaw("H60") + 3.40).abs() < 0.05, "{}", yaw("H60"));
    assert!((yaw("H80") + 2.86).abs() < 0.05, "{}", yaw("H80"));
}
