//! Headless animation: montages, their events and notifies, root motion and
//! root motion sources, against what UE 5.8.4 recorded in
//! `conformance/unreal/probes/anim_montage.ues`, `anim_rootmotion.ues` and
//! `rootmotion_sources.ues`.

use unrealrs_engine::script::Session;
use unrealrs_engine::*;

const FLOOR: &str = "\
    set kill_z=-100000\n\
    spawn Actor Floor loc=0,0,-10 box=3000,3000,10 collision=block\n";

fn scene(lines: &str) -> (Session, Vec<String>) {
    let mut s = Session::new(World::new);
    let (out, err) = s.run_script(&format!("{FLOOR}{lines}"));
    assert_eq!(err, None, "{out:?}");
    (s, out)
}

/// The frame an event was logged in, if it was.
fn frame_of(out: &[String], event: &str) -> Option<u32> {
    out.iter().find_map(|line| {
        let (head, message) = line.split_once("] ")?;
        (message == event).then(|| {
            head.trim_start_matches("[frame")
                .split_whitespace()
                .next()
                .and_then(|n| n.parse().ok())
        })?
    })
}

fn frames_of(out: &[String], event: &str) -> Vec<u32> {
    out.iter()
        .filter_map(|line| {
            let (head, message) = line.split_once("] ")?;
            (message == event).then_some(())?;
            head.trim_start_matches("[frame")
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })
        .collect()
}

fn x(s: &Session, name: &str) -> f64 {
    let id = s.world.find_actor(name).expect("actor");
    s.world.location(id).x
}

const PAWN: &str = "capsule=34,88 collision=block walk=0,0 anim=true";

#[test]
fn a_montage_blends_in_fires_its_notifies_and_blends_out_before_its_end() {
    // UE 5.8.4 (`anim_montage.ues` `A`): played after frame 2 (the event is
    // logged then), blended in by the 15th update (frame 17), Hit at 0.51 s
    // in the 31st, blending out once 0.25 s are left, still firing its
    // notifies, and ended when the weight reaches zero.
    let (_, out) = scene(&format!(
        "animseq Idle length=2\n\
         animnotify Idle Hit 0.51\n\
         animnotify Idle Window 0.3 duration=0.4\n\
         animnotify Idle Late 1.9\n\
         montage M Idle\n\
         spawn Pawn A loc=0,0,90.15 {PAWN}\n\
         run 2\n\
         playmontage A M\n\
         run 150\n"
    ));
    assert_eq!(frame_of(&out, "MontageStarted A M"), Some(2));
    assert_eq!(frame_of(&out, "MontageBlendedIn A M"), Some(17));
    assert_eq!(frame_of(&out, "AnimNotify A Hit"), Some(33));
    assert_eq!(frame_of(&out, "AnimNotifyBegin A Window"), Some(20));
    assert_eq!(frame_of(&out, "AnimNotifyEnd A Window"), Some(45));
    assert_eq!(
        frame_of(&out, "MontageBlendingOut A M Completed"),
        Some(108)
    );
    assert_eq!(frame_of(&out, "AnimNotify A Late"), Some(117));
    assert_eq!(frame_of(&out, "MontageEnded A M Completed"), Some(122));
}

#[test]
fn stopping_a_montage_interrupts_it_and_ends_its_notify_states() {
    let (_, out) = scene(&format!(
        "animseq Idle length=2\n\
         animnotify Idle Window 0.3 duration=0.4\n\
         animnotify Idle Late 1.9\n\
         montage M Idle\n\
         spawn Pawn D loc=0,0,90.15 {PAWN}\n\
         run 2\n\
         playmontage D M\n\
         run 25\n\
         stopmontage D\n\
         run 120\n"
    ));
    assert_eq!(
        frame_of(&out, "MontageBlendingOut D M Interrupted"),
        Some(27)
    );
    assert_eq!(frame_of(&out, "AnimNotifyEnd D Window"), Some(27));
    assert_eq!(frame_of(&out, "MontageEnded D M Interrupted"), Some(42));
    assert_eq!(frame_of(&out, "AnimNotify D Late"), None);
}

#[test]
fn a_looping_section_repeats_its_notifies_until_its_next_section_changes() {
    let (_, out) = scene(&format!(
        "animseq Idle length=2\n\
         animnotify Idle Hit 0.51\n\
         montage M Idle blendin=0.1 blendout=0.2\n\
         section M Start 0 next=Loop\n\
         section M Loop 0.5 next=Loop\n\
         section M End 1.5\n\
         spawn Pawn N loc=0,0,90.15 {PAWN}\n\
         run 2\n\
         playmontage N M\n\
         run 150\n\
         nextsection N Loop End\n\
         run 120\n"
    ));
    // The loop wraps with its overshoot, firing Hit (0.51) in the frame it
    // wraps (UE 5.8.4, `anim_montage.ues` `N`); told to go on to End before
    // its second wrap, it plays End and blends out 0.2 s before the end.
    assert_eq!(frames_of(&out, "AnimNotify N Hit"), [33, 93]);
    assert_eq!(
        frame_of(&out, "MontageBlendingOut N M Completed"),
        Some(171)
    );
    assert_eq!(frame_of(&out, "MontageEnded N M Completed"), Some(182));
}

#[test]
fn root_motion_replaces_the_velocity_and_turns_the_character() {
    // UE 5.8.4 (`anim_rootmotion.ues` `R1`, `R4`, `R12`).
    let (s, out) = scene(&format!(
        "animseq Fwd length=1\n\
         animkey Fwd 0 loc=0,0,0\n\
         animkey Fwd 1 loc=300,0,0\n\
         animseq Turn length=1\n\
         animkey Turn 0\n\
         animkey Turn 1 loc=200,0,0 rot=0,90,0\n\
         montage M_Fwd Fwd blendin=0 blendout=0\n\
         montage M_Turn Turn blendin=0 blendout=0\n\
         spawn Pawn R1 loc=0,0,90.15 {PAWN}\n\
         spawn Pawn R4 loc=0,500,90.15 {PAWN}\n\
         spawn Pawn R12 loc=0,1000,90.15 {PAWN} RootMotionMode=IgnoreRootMotion\n\
         run 2\n\
         playmontage R1 M_Fwd\n\
         playmontage R4 M_Turn\n\
         playmontage R12 M_Fwd\n\
         run 1\n"
    ));
    assert!((x(&s, "R1") - 5.0).abs() < 1e-3, "{}", x(&s, "R1"));
    assert_eq!(x(&s, "R12"), 0.0);
    assert!(!out.iter().any(|l| l.contains("Hit")));
    // After 60 updates the track's whole move and turn are made: R4 moves
    // along its starting x axis while it turns.
    let mut s = s;
    let (out, err) = s.run_script("run 59\n");
    assert_eq!(err, None);
    assert!(frame_of(&out, "MontageBlendingOut R1 M_Fwd Completed").is_some());
    assert!((x(&s, "R1") - 300.0).abs() < 1e-3, "{}", x(&s, "R1"));
    let id = s.world.find_actor("R4").unwrap();
    let t = s.world.world_transform(id);
    assert!((t.rotation.rotator().yaw - 90.0).abs() < 1e-3);
    assert!(
        (t.translation.x - 200.0).abs() < 0.01,
        "{:?}",
        t.translation
    );
}

#[test]
fn a_constant_force_runs_for_its_duration_then_leaves_its_velocity() {
    // UE 5.8.4 (`rootmotion_sources.ues` `S1`, `S7`): a source of 1 s runs
    // 61 frames of 1/60 s (its time is single precision).
    let (s, _) = scene(
        "spawn Pawn S1 loc=0,0,90.15 capsule=34,88 collision=block walk=0,0\n\
         spawn Pawn S7 loc=0,500,90.15 capsule=34,88 collision=block walk=0,0\n\
         run 2\n\
         rootmotion S1 constantforce force=300,0,0 duration=1\n\
         rootmotion S7 constantforce force=300,0,0 duration=0.5 finish=set finishvel=0,0,0\n\
         run 61\n",
    );
    assert!((x(&s, "S1") - 305.0).abs() < 1e-3, "{}", x(&s, "S1"));
    assert!((x(&s, "S7") - 150.0).abs() < 1e-3, "{}", x(&s, "S7"));
    let id = s.world.find_actor("S1").unwrap();
    let v = s
        .world
        .component::<CharacterMovementComponent>(id)
        .unwrap()
        .velocity;
    assert!((v.x - 300.0).abs() < 1e-6);
}

#[test]
fn bad_animation_commands_are_errors() {
    for line in [
        "animseq S length=0",
        "montage M Nope",
        "spawn Actor A anim=true",
        "spawn Pawn P capsule=34,88 collision=block walk=0,0 RootMotionMode=IgnoreRootMotion",
        "rootmotion Floor constantforce force=1,0,0 duration=1",
        "animseq S length=1\nanimkey S 0 bad=1",
    ] {
        let mut s = Session::new(World::new);
        let (_, err) = s.run_script(&format!("{FLOOR}{line}\n"));
        assert!(err.is_some(), "{line}");
    }
}
