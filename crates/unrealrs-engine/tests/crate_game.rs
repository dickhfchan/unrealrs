//! A second game built the way an agent builds one over MCP, from the help
//! text alone (`examples/crates.ues`): balls thrown at simulated crates. And
//! the gaps it showed: AddImpulse on a simulated body from Blueprint, scaled
//! balls landing on balls, Blueprint input events, `EnableInput`,
//! `GetControlRotation` and a `Character` parent class.

use std::path::PathBuf;

use unrealrs_engine::script::Session;
use unrealrs_engine::World;

fn examples() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples"))
}

fn session(script: &str) -> Session {
    session_log(script).0
}

/// The session after `script`, and the log it printed.
fn session_log(script: &str) -> (Session, Vec<String>) {
    let mut s = Session::new(World::new);
    s.base_dir = Some(examples());
    let (log, error) = s.run_script(script);
    assert_eq!(error, None);
    (s, log)
}

/// The game at its menu.
fn menu() -> Session {
    session(&std::fs::read_to_string(examples().join("crates.ues")).unwrap())
}

/// The game started from its menu.
fn crates() -> Session {
    let mut s = menu();
    for line in ["run 1", "click Start", "run 1"] {
        s.exec_line(line).unwrap();
    }
    assert_eq!(s.world.current_level.as_deref(), Some("Play"));
    s
}

fn widget(s: &Session, name: &str) -> String {
    s.world
        .presentation
        .widget(name)
        .map(|w| w.text.clone())
        .unwrap_or_default()
}

fn throw(s: &mut Session) -> Vec<String> {
    let mut log = Vec::new();
    for line in ["press Player F", "run 2", "release Player F", "run 40"] {
        s.exec_line(line).unwrap();
        log.extend(s.drain_events());
    }
    log
}

#[test]
fn thrown_balls_knock_crates_off_the_table_and_score_them() {
    let mut s = crates();
    s.exec_line("run 30").unwrap();
    assert_eq!(widget(&s, "Score"), "Crates 0 / 6");
    let mut log = Vec::new();
    for _ in 0..4 {
        log.extend(throw(&mut s));
    }
    s.exec_line("run 120").unwrap();
    log.extend(s.drain_events());
    assert!(!log.iter().any(|l| l.contains("ScriptError")), "{log:?}");
    let score = widget(&s, "Score");
    let down: usize = score
        .strip_prefix("Crates ")
        .and_then(|t| t.split(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("score '{score}'"));
    assert!(down >= 2, "{down} crates down: {log:?}");
    let left = (1..=6)
        .filter(|i| s.world.find_actor(&format!("C{i}")).is_some())
        .count();
    assert_eq!(left, 6 - down);
}

#[test]
fn add_impulse_from_blueprint_pushes_a_simulated_body() {
    let mut s = session(
        "set gravity_z=0
class Kicker : Info
  event BeginPlay
    AddImpulse(GetActorOfClass(\"Actor\"), Vector(300, 0, 0), true)
  end
end
spawn Actor Ball loc=0,0,0 radius=10 physics=true mass=5 collision=block
spawn Kicker K
run 60",
    );
    let at = s.world.location(s.world.find_actor("Ball").unwrap());
    assert!((at.x - 300.0).abs() < 5.0, "{at:?}");
    s.exec_line("run 1").unwrap();
    assert!(!s.drain_events().iter().any(|l| l.contains("ScriptError")));
}

#[test]
fn a_scaled_ball_dropped_on_a_ball_comes_to_rest_on_it() {
    // A 50 cm sphere scaled by 0.3, as /Engine/BasicShapes/Sphere at 0.3 is,
    // is a 15 cm ball: it used to be taken as 50 cm against another ball,
    // and was thrown up at 3500 cm/s.
    let s = session(
        "spawn Actor Ground loc=0,0,-50 box=1000,1000,50 collision=block
spawn Actor Low loc=0,0,15 model=/Engine/BasicShapes/Sphere scale=0.3 physics=true mass=40 collision=block
run 40
spawn Actor High loc=0,0,130 model=/Engine/BasicShapes/Sphere scale=0.3 physics=true mass=40 collision=block
run 60",
    );
    let at = s.world.location(s.world.find_actor("High").unwrap());
    assert!((at.z - 45.0).abs() < 0.5, "{at:?}");
}

#[test]
fn input_events_reach_the_pawn_and_an_actor_that_enables_input() {
    let (_, log) = session_log(
        "class Hero : Character
  event InputAction(Action, State, Value)
    PrintString(\"hero \" + Action + \" \" + State)
  end
end
class Listener : Info
  event BeginPlay
    EnableInput(self, GetPlayerController(0))
  end
  event InputKey(Key, State)
    PrintString(\"listener \" + Key + \" \" + State)
  end
end
class Deaf : Info
  event InputKey(Key, State)
    PrintString(\"deaf \" + Key)
  end
end
spawn Actor Ground loc=0,0,-50 box=1000,1000,50 collision=block
spawn Hero Player loc=0,0,90.15 capsule=34,88 collision=block walk=0,0 player=true
inputdefaults Player
spawn Listener L
spawn Deaf D
run 2
press Player SpaceBar
run 2
release Player SpaceBar
run 2",
    );
    let has = |text: &str| log.iter().any(|l| l.ends_with(text));
    assert!(has("hero IA_Jump Started"), "{log:?}");
    assert!(has("hero IA_Jump Triggered"));
    assert!(has("hero IA_Jump Completed"));
    assert!(has("listener SpaceBar Pressed"));
    assert!(has("listener SpaceBar Released"));
    assert!(!log.iter().any(|l| l.contains("deaf")), "{log:?}");
}

#[test]
fn get_control_rotation_is_where_the_player_aims() {
    let (_, log) = session_log(
        "class Aim : Info
  event Tick(dt)
    let r = GetControlRotation(GetPlayerPawn(0))
    PrintString(\"aim \" + ToString(Round(r.Yaw)) + \" \" + ToString(Round(r.Pitch)))
  end
end
spawn Actor Ground loc=0,0,-50 box=1000,1000,50 collision=block
spawn Pawn Player loc=0,0,90.15 capsule=34,88 collision=block walk=0,0 player=true
input Player control=-20,90,0
spawn Aim A
run 2",
    );
    assert!(log.iter().any(|l| l.ends_with("aim 90 -20")), "{log:?}");
}

#[test]
fn the_menu_starts_the_game_and_a_cleared_table_bursts_and_saves_the_best_time() {
    let mut s = menu();
    s.exec_line("run 1").unwrap();
    // The menu: a title, a hint while there is no best time, and Start.
    assert_eq!(s.world.current_level.as_deref(), Some("Menu"));
    assert_eq!(widget(&s, "Best"), "Knock all six crates off the table");
    assert!(s.world.presentation.show_cursor);
    assert!(s.world.find_actor("C1").is_none());
    s.exec_line("click Start").unwrap();
    s.exec_line("run 1").unwrap();
    assert_eq!(s.world.current_level.as_deref(), Some("Play"));
    assert!(
        !s.world.presentation.show_cursor,
        "the game takes the mouse back"
    );
    assert!(s.world.presentation.widget("Start").is_none());
    // Every crate falls: each bursts, and the table is cleared in 2 s.
    s.exec_line("run 119").unwrap();
    for i in 1..=6 {
        s.exec_line(&format!("destroy C{i}")).unwrap();
        // Each falling crate bursts (and the last, clearing the table, sparks too).
        assert_eq!(s.world.particles.emitters.len(), if i < 6 { i } else { 7 });
    }
    s.exec_line("run 1").unwrap();
    assert!(s.world.particles.particles.len() >= 6 * 60);
    assert!(
        s.world.hud.starts_with("Cleared in 2.0 s: a new best!"),
        "{}",
        s.world.hud
    );
    assert_eq!(s.world.save_slots["Crates"]["BestTime"], "f:2");
    // M goes back to the menu, which shows the best time.
    s.exec_line("press Player M").unwrap();
    s.exec_line("run 2").unwrap();
    assert_eq!(s.world.current_level.as_deref(), Some("Menu"));
    assert_eq!(widget(&s, "Best"), "Best time 2.0 s");
    // A slower round keeps the best.
    s.exec_line("click Start").unwrap();
    s.exec_line("run 300").unwrap();
    for i in 1..=6 {
        s.exec_line(&format!("destroy C{i}")).unwrap();
    }
    s.exec_line("run 1").unwrap();
    assert!(s.world.hud.contains("(best 2.0 s)"), "{}", s.world.hud);
    assert_eq!(s.world.save_slots["Crates"]["BestTime"], "f:2");
}
