//! Convex hull collision (`convex=`): a hull of a box's corners must behave
//! exactly as that box does, and hull slopes must be walked like any other.

use unrealrs_core::Vector;
use unrealrs_engine::script::Session;
use unrealrs_engine::World;

fn scene(lines: &str) -> Session {
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(lines);
    assert_eq!(err, None);
    s
}

fn loc(s: &Session, name: &str) -> Vector {
    s.world.location(s.world.find_actor(name).unwrap())
}

/// The corners of a box with these half extents, as `convex=` text.
fn cube(h: Vector) -> String {
    let mut corners = Vec::new();
    for sx in [-1.0, 1.0] {
        for sy in [-1.0, 1.0] {
            for sz in [-1.0, 1.0] {
                corners.push(format!("{},{},{}", sx * h.x, sy * h.y, sz * h.z));
            }
        }
    }
    corners.join(";")
}

const MOVERS: &str = "\
spawn Pawn Walker loc=0,0,200 capsule=34,88 collision=block walk=1,0.3
spawn Actor Ball loc=300,40,300 radius=30 collision=block physics=true vel=-200,0,0 angvel=0,0,0
spawn Actor Crate loc=-300,0,260 rot=10,20,30 box=25,25,25 collision=block physics=true
run 150";

#[test]
fn a_hull_of_a_boxes_corners_behaves_as_the_box() {
    let floor = |shape: &str| {
        scene(&format!(
            "spawn Actor Floor loc=0,0,-25 rot=0,15,4 {shape} collision=block\n{MOVERS}"
        ))
    };
    let half = Vector::new(1000.0, 800.0, 25.0);
    let boxed = floor(&format!("box={},{},{}", half.x, half.y, half.z));
    let hull = floor(&format!("convex={}", cube(half)));
    for name in ["Walker", "Ball", "Crate"] {
        let (a, b) = (loc(&boxed, name), loc(&hull, name));
        assert!((a - b).size() < 1e-3, "{name}: box {a:?} hull {b:?}");
    }
}

#[test]
fn a_character_walks_up_a_hull_ramp() {
    // A wedge rising 100 cm over 400 cm (14 degrees), on a box floor.
    let wedge = "0,-200,0;400,-200,0;400,-200,100;0,200,0;400,200,0;400,200,100";
    let mut s = scene(&format!(
        "spawn Actor Floor loc=0,0,-25 box=2000,2000,25 collision=block\n\
         spawn Actor Ramp loc=0,0,0 convex={wedge} collision=block\n\
         spawn Pawn Walker loc=-100,0,90 capsule=34,88 collision=block walk=1,0"
    ));
    s.exec_line("run 40").unwrap();
    let at = loc(&s, "Walker");
    assert!(at.x > 100.0 && at.x < 400.0, "on the ramp: {at:?}");
    // The capsule's round bottom rests on the slope: its centre is the
    // standing height above the slope plus r(sec - 1).
    let slope: f64 = 0.25;
    let sec = (1.0 + slope * slope).sqrt();
    let expected = slope * at.x + 90.15 + 34.0 * (sec - 1.0);
    assert!(
        (at.z - expected).abs() < 0.01,
        "{at:?}, expected z {expected}"
    );
}

#[test]
fn convex_points_are_checked() {
    let mut s = Session::new(World::new);
    for bad in [
        "spawn Actor A convex=0,0,0;1,0,0;0,1,0",
        "spawn Actor A convex=0,0,0;1,0,0;0,1,0;1,1,0",
        "spawn Actor A convex=0,0,0;1,0;0,1,0;0,0,1",
    ] {
        assert!(s.exec_line(bad).is_err(), "{bad}");
    }
    s.exec_line("spawn Actor A convex=0,0,0;1,0,0;0,1,0;0,0,1;0.1,0.1,0.1")
        .unwrap();
}
