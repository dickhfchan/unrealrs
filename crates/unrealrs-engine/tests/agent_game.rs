//! A game built the way an agent builds one over MCP (`examples/lanterns.ues`,
//! written by `savescene` from such a session), played through; and the tools
//! that session needed: `savescene`, compact dumps of model meshes, and
//! `tag=solid` pickups.

use std::path::PathBuf;

use unrealrs_engine::render::draw_list;
use unrealrs_engine::script::Session;
use unrealrs_engine::World;

fn examples() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples"))
}

fn lanterns() -> Session {
    let mut s = Session::new(World::new);
    s.base_dir = Some(examples());
    let text = std::fs::read_to_string(examples().join("lanterns.ues")).unwrap();
    let (_, error) = s.run_script(&text);
    assert_eq!(error, None);
    s
}

fn banner(s: &Session) -> String {
    s.world
        .presentation
        .widget("Banner")
        .map(|w| w.text.clone())
        .unwrap_or_default()
}

/// Steps the game, steering the player each frame to the nearest lantern
/// left (the camera looks along +y, so `move=` is right -x, forward +y).
fn play_to_the_lanterns(s: &mut Session, frames: u32) -> Vec<String> {
    let mut log = Vec::new();
    for _ in 0..frames {
        let player = s.world.find_actor("Player").unwrap();
        let at = s.world.location(player);
        let next = (1..=5)
            .filter_map(|i| s.world.find_actor(&format!("L{i}")))
            .map(|id| s.world.location(id))
            .min_by(|a, b| {
                let d = |p: unrealrs_core::Vector| (p.x - at.x).hypot(p.y - at.y);
                d(*a).total_cmp(&d(*b))
            });
        let line = match next {
            Some(p) => {
                let (dx, dy) = (p.x - at.x, p.y - at.y);
                let len = dx.hypot(dy).max(1e-9);
                format!("input Player move={},{}", -dx / len, dy / len)
            }
            None => "input Player move=0,0".to_string(),
        };
        s.exec_line(&line).unwrap();
        s.exec_line("run 1").unwrap();
        log.extend(s.drain_events());
        if !banner(s).is_empty() {
            break;
        }
    }
    log
}

#[test]
fn the_lantern_game_can_be_won() {
    let mut s = lanterns();
    let log = play_to_the_lanterns(&mut s, 90 * 60);
    assert!(
        banner(&s).starts_with("The village is lit!"),
        "{}",
        banner(&s)
    );
    let count = &s.world.presentation.widget("Count").unwrap().text;
    assert_eq!(count, "Lanterns 5 / 5");
    assert!(!log.iter().any(|l| l.contains("ScriptError")), "{log:?}");
}

#[test]
fn the_night_falls_on_a_player_who_stands_still() {
    let mut s = lanterns();
    let (out, error) = s.run_script("run 5500");
    assert_eq!(error, None);
    assert!(banner(&s).starts_with("The night fell."), "{}", banner(&s));
    assert!(!out.iter().any(|l| l.contains("ScriptError")), "{out:?}");
}

#[test]
fn a_wisp_that_catches_the_player_sends_it_back_and_costs_time() {
    let mut s = lanterns();
    // Walk at W1 until it catches the player: the player is back at the start.
    let mut caught_at = None;
    for frame in 1..=900 {
        let player = s.world.find_actor("Player").unwrap();
        let wisp = s.world.find_actor("W1").unwrap();
        let (at, w) = (s.world.location(player), s.world.location(wisp));
        if frame > 10 && (at.x, at.y) == (0.0, -1500.0) {
            caught_at = Some(frame);
            break;
        }
        let (dx, dy) = (w.x - at.x, w.y - at.y);
        let len = dx.hypot(dy).max(1e-9);
        s.exec_line(&format!("input Player move={},{}", -dx / len, dy / len))
            .unwrap();
        s.exec_line("run 1").unwrap();
    }
    let frame = caught_at.expect("the wisp caught the player");
    // The clock shows it from the game's next tick.
    s.exec_line("run 1").unwrap();
    let clock = &s.world.presentation.widget("Clock").unwrap().text;
    let left: f64 = clock.parse().unwrap();
    // 90 s less the time walked, less the 10 s the catch cost (rounded up).
    let want = (90.0 - f64::from(frame) / 60.0 - 10.0).ceil();
    assert!(
        (left - want).abs() <= 1.0,
        "clock {left}, want about {want}"
    );
}

#[test]
fn savescene_writes_what_built_the_game_not_what_played_it() {
    let mut s = Session::new(World::new);
    let (_, error) = s.run_script(
        "spawn Actor Floor box=500,500,10 collision=block
spawn Pawn P loc=0,0,100 capsule=34,88 collision=block walk=0,0 player=true
input P control=-10,0,0
class Coin : Actor
  defaults radius=20 tag=solid
end
dump
run 10
input P move=0,1
spawn Coin C loc=200,0,50
trace 0,0,50 400,0,50
impulse P 0,0,100
run 5
model nothing.obj",
    );
    // The last line fails (no such file) and is left out like the others.
    assert!(error.is_some());
    let script = s.scene_script();
    let lines: Vec<&str> = script.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(
        lines,
        [
            "spawn Actor Floor box=500,500,10 collision=block",
            "spawn Pawn P loc=0,0,100 capsule=34,88 collision=block walk=0,0 player=true",
            "input P control=-10,0,0",
            "class Coin : Actor",
            "  defaults radius=20 tag=solid",
            "end",
            "spawn Coin C loc=200,0,50",
        ]
    );
    // The script rebuilds the game's start.
    let mut again = Session::new(World::new);
    assert_eq!(again.run_script(&script).1, None);
    assert!(again.world.find_actor("C").is_some());
    // A reset starts the record again.
    s.exec_line("reset").unwrap();
    assert!(s.scene_script().lines().all(|l| l.starts_with('#')));
}

#[test]
fn a_dump_counts_a_model_mesh_instead_of_listing_it() {
    let s = lanterns();
    let dump = s.world.to_json();
    assert!(
        dump.contains("\"MeshTriangles\":\"44 triangles\""),
        "a tree"
    );
    assert!(dump.len() < 20_000, "{} bytes", dump.len());
    // `save` names the model's file, to read it again.
    assert!(s.world.save_json().contains("models/tree.obj"));
}

#[test]
fn solid_pickups_are_drawn_opaque() {
    let s = lanterns();
    let shapes = draw_list(&s.world);
    let lantern = shapes.iter().find(|d| d.actor == "L1").unwrap();
    assert!(!lantern.overlap, "tagged solid");
    let mut s = Session::new(World::new);
    s.run_script("spawn Actor Trigger box=50,50,50");
    assert!(
        draw_list(&s.world)[0].overlap,
        "an overlap shape is still translucent"
    );
}
