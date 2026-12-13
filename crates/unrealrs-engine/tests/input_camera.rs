//! Player input, the player controller, cameras and the real-time clock.

use unrealrs_core::Vector;
use unrealrs_engine::script::Session;
use unrealrs_engine::{FixedStepClock, PlayerController, World};

const SCENE: &str = "\
set kill_z=-100000
spawn Actor Floor loc=0,0,-50 box=5000,5000,50 collision=block
spawn Pawn Hero loc=0,0,92.15 capsule=34,88 collision=block walk=0,0 player=true
inputdefaults Hero
";

fn session(extra: &str) -> Session {
    let mut s = Session::new(World::new);
    let (_, error) = s.run_script(&format!("{SCENE}{extra}"));
    assert_eq!(error, None);
    s
}

fn loc(s: &Session, name: &str) -> Vector {
    s.world.location(s.world.find_actor(name).unwrap())
}

fn yaw(s: &Session, name: &str) -> f64 {
    let id = s.world.find_actor(name).unwrap();
    s.world.world_transform(id).rotation.rotator().yaw
}

#[test]
fn keys_move_the_pawn_along_the_control_yaw() {
    let s = session("press Hero W\nrun 60\n");
    let p = loc(&s, "Hero");
    assert!(p.x > 300.0 && p.y.abs() < 1e-6, "{p:?}");

    // Turned 90 degrees, W walks along +Y and the pawn faces the control yaw
    // (bUseControllerRotationYaw is on by default).
    let s = session("input Hero control=0,90,0\npress Hero W\nrun 60\n");
    let p = loc(&s, "Hero");
    assert!(p.y > 300.0 && p.x.abs() < 1e-6, "{p:?}");
    assert!((yaw(&s, "Hero") - 90.0).abs() < 1e-6);

    // W and S cancel (IA_Move accumulates), W and D go diagonally.
    let s = session("press Hero W\npress Hero S\nrun 30\n");
    assert!(loc(&s, "Hero").x.abs() < 1e-6);
    let s = session("press Hero W\npress Hero D\nrun 30\n");
    let p = loc(&s, "Hero");
    assert!((p.x - p.y).abs() < 1e-6 && p.x > 50.0, "{p:?}");
}

#[test]
fn moving_by_controller_matches_the_scripted_walk() {
    let a = session("press Hero W\nrun 90\n");
    let b = {
        let mut s = Session::new(World::new);
        let (_, e) = s.run_script(
            "set kill_z=-100000\n\
             spawn Actor Floor loc=0,0,-50 box=5000,5000,50 collision=block\n\
             spawn Pawn Hero loc=0,0,92.15 capsule=34,88 collision=block walk=1,0\n\
             run 90\n",
        );
        assert_eq!(e, None);
        s
    };
    let (pa, pb) = (loc(&a, "Hero"), loc(&b, "Hero"));
    assert!(Vector::dist(pa, pb) < 1e-9, "{pa:?} {pb:?}");
}

#[test]
fn look_keys_and_the_mouse_turn_the_control_rotation_within_the_pitch_limits() {
    let mut s = session("press Hero Right\nrun 30\nrelease Hero Right\n");
    // The arrow keys turn 2 degrees a frame.
    assert!((yaw(&s, "Hero") - 60.0).abs() < 1e-6);
    s.exec_line("press Hero Mouse2D value=50,0").unwrap();
    s.exec_line("run 2").unwrap();
    // 0.2 degrees per unit of mouse movement, read for one frame only.
    assert!((yaw(&s, "Hero") - 70.0).abs() < 1e-6);
    s.exec_line("press Hero Up").unwrap();
    s.exec_line("run 200").unwrap();
    let pc = s.world.player_controllers()[0];
    let control = s
        .world
        .behavior::<PlayerController>(pc)
        .unwrap()
        .control_rotation;
    assert!((control.pitch - 89.9).abs() < 1e-9, "{control:?}");
}

#[test]
fn space_jumps_and_c_crouches() {
    let mut s = session("run 5\npress Hero SpaceBar\nrun 10\n");
    assert!(loc(&s, "Hero").z > 120.0);
    s.exec_line("release Hero SpaceBar").unwrap();
    s.exec_line("run 120").unwrap();
    s.exec_line("press Hero C").unwrap();
    s.exec_line("run 2").unwrap();
    let id = s.world.find_actor("Hero").unwrap();
    let crouched = s
        .world
        .component::<unrealrs_engine::CharacterMovementComponent>(id)
        .unwrap()
        .is_crouched();
    assert!(crouched);
}

#[test]
fn triggers_fire_their_bound_commands_on_the_right_events() {
    let s = session(
        "inputaction Hop type=bool\n\
         inputmap Extra J Hop trigger=released\n\
         inputcontext Hero Extra priority=1\n\
         inputbind Hero Hop jump\n\
         run 5\npress Hero J\nrun 10\n",
    );
    // Held: the released trigger is only ongoing, so no jump yet.
    assert!(loc(&s, "Hero").z < 93.0);
    let mut s = s;
    s.exec_line("release Hero J").unwrap();
    s.exec_line("run 10").unwrap();
    assert!(loc(&s, "Hero").z > 120.0);
}

#[test]
fn the_view_follows_a_spring_arm_pulled_in_by_a_wall() {
    // The arm points back along -X from the pawn; a wall 150 cm behind it.
    let mut s = session(
        "spawn Actor Wall loc=-150,0,100 box=10,500,300 collision=block\n\
         camera Hero arm=300 loc=0,0,50 pawncontrol=true\n\
         run 1\n",
    );
    let id = s.world.find_actor("Hero").unwrap();
    let cam = s
        .world
        .component::<unrealrs_engine::CameraComponent>(id)
        .unwrap()
        .world_transform(&s.world, id)
        .translation;
    // The probe (radius 12) stops against the wall's face at x = -140.
    assert!((cam.x - (-128.0)).abs() < 0.5, "{cam:?}");
    let view = s.world.player_view().unwrap();
    assert!(Vector::dist(view.location, cam) < 1e-9);
    assert_eq!(view.fov, 90.0);

    // Without the wall it sits the full arm length back.
    s.exec_line("destroy Wall").unwrap();
    s.exec_line("run 1").unwrap();
    let view = s.world.player_view().unwrap();
    assert!((view.location.x - (-300.0)).abs() < 1e-6, "{view:?}");
    let frame = s.world.frame_json();
    assert!(frame.contains("\"view\":{\"loc\":[-300,"), "{frame}");
    assert!(frame.contains("\"Hero.Camera\""));
}

#[test]
fn view_target_blends_linearly() {
    let mut s = session(
        "spawn Actor Eye loc=1000,0,500\n\
         run 1\n\
         viewtarget Hero Eye blend=1\n\
         run 30\n",
    );
    let v = s.world.player_view().unwrap();
    // Halfway from the pawn's eyes (z 156.15) to the eye actor.
    assert!((v.location.x - 500.0).abs() < 1.0, "{v:?}");
    s.exec_line("run 40").unwrap();
    let v = s.world.player_view().unwrap();
    assert_eq!(v.location, Vector::new(1000.0, 0.0, 500.0));
}

#[test]
fn hud_text_is_listed_in_frames() {
    let s = session("hud Score: 3 # comment\nrun 1\n");
    assert!(s.world.frame_json().contains("\"hud\":\"Score: 3\""));
}

#[test]
fn the_clock_runs_whole_fixed_steps() {
    let mut s = session("press Hero W\n");
    let mut clock = FixedStepClock::new(1.0 / 60.0, 4);
    let mut steps = 0;
    for _ in 0..10 {
        steps += clock.advance(&mut s.world, 0.025);
    }
    assert_eq!(steps, 15);
    assert_eq!(s.world.frame(), 15);
    assert!((s.world.time_seconds() - 0.25).abs() < 1e-9);
    // A long stall runs only max_steps.
    assert_eq!(clock.advance(&mut s.world, 10.0), 4);
}
