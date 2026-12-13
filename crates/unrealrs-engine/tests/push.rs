//! Characters and simulated bodies acting on each other, checked against
//! numbers measured in UE 5.8.4 (`conformance/unreal/probes/push_*.ues`).

use unrealrs_core::Vector;
use unrealrs_engine::script::Session;
use unrealrs_engine::*;

fn scene(lines: &str) -> Session {
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(&format!(
        "set kill_z=-1000\nspawn Actor Floor loc=0,0,-10 box=8000,8000,10 collision=block\n{lines}"
    ));
    assert_eq!(err, None);
    s
}

fn loc(s: &Session, name: &str) -> Vector {
    s.world.location(s.world.find_actor(name).unwrap())
}

fn walk_into(body: &str, character: &str, frames: u32) -> Session {
    let mut s = scene(&format!(
        "spawn Actor B loc=0,0,25.01 {body} collision=block physics=true\n\
         spawn Pawn C loc=-200,0,52.15 capsule=20,50 collision=block walk=0,0 {character}"
    ));
    s.exec_line("run 5").unwrap();
    s.exec_line("input C walk=1,0").unwrap();
    s.exec_line(&format!("run {frames}")).unwrap();
    s
}

#[test]
fn walking_into_a_ball_pushes_it() {
    // push_walk.ues `Ball`: the first hit (frame 29) nudges the ball at rest
    // with 250 kg cm/s, the next gives it 12500 kg cm/s; UE 5.8.4 frame 40:
    // the ball at x = 88.477, the character, blocked twice, at -10.507.
    let s = walk_into("radius=25", "", 35);
    let b = loc(&s, "B");
    assert!((b.x - 88.477).abs() < 0.05, "{b:?}");
    let c = loc(&s, "C");
    assert!((c.x + 10.507).abs() < 0.05, "{c:?}");
}

#[test]
fn walking_into_a_box_pushes_it_after_nudging_it() {
    // push_walk.ues `BoxD`: a 37.4 kg box nudged at frame 29, pushed at 30;
    // UE 5.8.4 frame 31: x = 10.680 (334 cm/s less friction).
    let s = walk_into("box=25,25,25", "", 26);
    let b = loc(&s, "B");
    assert!((b.x - 10.68).abs() < 0.3, "{b:?}");
}

#[test]
fn without_physics_interaction_a_box_is_a_wall() {
    // push_props.ues `NoPhys`: the character stops 1.01 cm short of the box
    // and pushes on it every frame; the box never moves.
    let s = walk_into("box=25,25,25", "bEnablePhysicsInteraction=false", 60);
    let b = loc(&s, "B");
    assert!(b.x.abs() < 0.01, "{b:?}");
    assert!(loc(&s, "C").x < -45.0);
}

#[test]
fn standing_on_a_hinged_plank_tips_it() {
    // push_stand.ues `Saw`: 100 kg pressing 70 cm off the hinge turns the
    // plank 3.66 degrees in two frames, carrying the character's feet.
    let lines = |scale: &str| {
        format!(
            "spawn Actor P loc=0,0,100 box=100,20,5 collision=block physics=true\n\
             spawn PhysicsConstraint J loc=0,0,100 rot=0,90,0 actor1=P swing1=locked \
             swing2=locked twist=free\n\
             spawn Pawn C loc=70,0,200 capsule=20,50 collision=block walk=0,0 {scale}"
        )
    };
    let mut s = scene(&lines(""));
    s.exec_line("run 2").unwrap();
    let c = loc(&s, "C");
    assert!(
        (c.x - 70.314).abs() < 0.01 && (c.z - 152.668).abs() < 0.02,
        "{c:?}"
    );
    // StandingDownwardForceScale=0 leaves it level, and the character on it.
    let mut s = scene(&lines("StandingDownwardForceScale=0"));
    s.exec_line("run 30").unwrap();
    let c = loc(&s, "C");
    assert!(
        (c.x - 70.0).abs() < 1e-6 && (c.z - 157.15).abs() < 1e-6,
        "{c:?}"
    );
}

#[test]
fn a_character_rides_a_sliding_box_and_brakes_it() {
    // push_stand.ues `Ride`: the character's weight presses the box into the
    // floor, so friction stops it in 20.3 cm; the character keeps its place
    // on it in the same frame.
    let mut s = scene(
        "spawn Actor B loc=0,0,10.01 box=50,50,10 collision=block physics=true vel=300,0,0\n\
         spawn Pawn C loc=0,0,72.16 capsule=20,50 collision=block walk=0,0",
    );
    s.exec_line("run 5").unwrap();
    let (b, c) = (loc(&s, "B"), loc(&s, "C"));
    assert!((b.x - 16.767).abs() < 0.01, "{b:?}");
    assert!((c.x - b.x).abs() < 0.01, "{c:?} {b:?}");
}

#[test]
fn a_box_dropped_on_a_character_rests_on_its_head() {
    // push_drop.ues `DropBox`: the box bounces off the capsule as off a
    // static one and settles on top of it; the character does not move.
    let mut s = scene(
        "spawn Pawn C loc=0,0,52.15 capsule=20,50 collision=block walk=0,0\n\
         spawn Actor B loc=0,0,227.15 box=25,25,25 collision=block physics=true",
    );
    s.exec_line("run 90").unwrap();
    let (b, c) = (loc(&s, "B"), loc(&s, "C"));
    assert!((c - Vector::new(0.0, 0.0, 52.15)).size() < 1e-6, "{c:?}");
    assert!(b.x.abs() < 0.01 && (b.z - 127.15).abs() < 0.05, "{b:?}");
}
