//! AI: focus, blackboards, behaviour trees and perception, against what UE
//! 5.8.4 recorded in `conformance/unreal/probes/ai_*.ues` and what Unreal's
//! documentation describes.

use unrealrs_core::Vector;
use unrealrs_engine::script::Session;
use unrealrs_engine::*;

const FLOOR: &str = "\
    set kill_z=-100000\n\
    spawn Actor Floor loc=0,0,-10 box=3000,3000,10 collision=block\n\
    navmesh min=-3000,-3000,-100 max=3000,3000,600 AgentRadius=34 AgentHeight=176\n";

fn scene(lines: &str) -> (Session, Vec<String>) {
    let mut s = Session::new(World::new);
    let (out, err) = s.run_script(&format!("{FLOOR}{lines}"));
    assert_eq!(err, None, "{out:?}");
    (s, out)
}

fn yaw(s: &Session, name: &str) -> f64 {
    let id = s.world.find_actor(name).expect("actor");
    s.world.world_transform(id).rotation.rotator().yaw
}

fn control(s: &Session, name: &str) -> unrealrs_core::Rotator {
    let id = s.world.find_actor(name).expect("actor");
    s.world
        .component::<CharacterMovementComponent>(id)
        .expect("character")
        .control_rotation
}

#[test]
fn a_focus_actor_turns_the_pawn_and_pitches_the_control_rotation_from_the_eyes() {
    // UE 5.8.4 (`ai_focus.ues`, frame 1): the runner has already moved when
    // the watcher's controller looks at it; pitch from 64 cm up.
    let (s, _) = scene(
        "spawn Pawn Runner loc=-1200,2000,90.15 capsule=34,88 collision=block walk=1,0 MaxWalkSpeed=300\n\
         spawn Pawn Watch loc=0,-2200,90.15 capsule=34,88 collision=block walk=0,0 ai=true\n\
         spawn Pawn Still loc=0,-1000,90.15 capsule=34,88 collision=block walk=0,0 ai=true bUseControllerRotationYaw=false\n\
         focus Watch Runner\n\
         focus Still Runner\n\
         run 1\n",
    );
    assert!(
        (yaw(&s, "Watch") - 105.938221).abs() < 1e-3,
        "{}",
        yaw(&s, "Watch")
    );
    let c = control(&s, "Watch");
    assert!((c.pitch + 0.839456).abs() < 1e-3, "{c:?}");
    // Without bUseControllerRotationYaw only the control rotation turns.
    assert_eq!(yaw(&s, "Still"), 0.0);
    assert!(control(&s, "Still").yaw > 90.0);
}

#[test]
fn gameplay_focus_outranks_the_move_and_a_cleared_focus_leaves_the_pawn_as_it_is() {
    let (mut s, _) = scene(
        "spawn Pawn Mover loc=-1500,0,90.15 capsule=34,88 collision=block walk=0,0 ai=true\n\
         spawn Pawn Low loc=-1500,600,90.15 capsule=34,88 collision=block walk=0,0 ai=true\n\
         spawn Pawn Point loc=1500,-2200,90.15 capsule=34,88 collision=block walk=0,0 ai=true\n\
         focus Mover 0,2000,0\n\
         focus Low 0,2000,0 priority=default\n\
         focus Point 1800,-1900,400\n\
         moveto Mover 1500,0,0\n\
         moveto Low 1500,600,0\n\
         run 10\n",
    );
    assert!(yaw(&s, "Mover") > 45.0, "{}", yaw(&s, "Mover"));
    assert!(yaw(&s, "Low").abs() < 1e-9);
    // A focal point has no pitch (`ai_focus.ues`, `Point`).
    assert_eq!(control(&s, "Point").pitch, 0.0);
    assert!((control(&s, "Point").yaw - 45.0).abs() < 1e-9);
    let (out, err) = s.run_script("clearfocus Mover\nclearfocus Point\nrun 1\n");
    assert_eq!(err, None, "{out:?}");
    assert!(yaw(&s, "Mover").abs() < 1e-6, "{}", yaw(&s, "Mover"));
    assert!((yaw(&s, "Point") - 45.0).abs() < 1e-9);
    let (_, err) = s.run_script("focus Floor Mover\n");
    assert!(err.is_some_and(|e| e.contains("ai=true")));
    let (_, err) = s.run_script("focus Mover Mover priority=top\n");
    assert!(err.is_some_and(|e| e.contains("priority")));
    let id = s.world.find_actor("Mover").expect("mover");
    let ai = s.world.component::<AIControllerComponent>(id).expect("ai");
    assert_eq!(
        ai.current_focus().map(|(p, _)| p),
        Some(FocusPriority::Move)
    );
    assert!(matches!(
        ai.focus(FocusPriority::Move),
        Some(FocusTarget::Point(p)) if p.equals(Vector::new(2000.0, 0.0, 10.0), 1.0)
    ));
}
