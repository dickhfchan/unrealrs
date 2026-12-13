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

fn events(out: &[String], kinds: &[&str]) -> Vec<String> {
    out.iter()
        .filter_map(|l| l.split("] ").nth(1))
        .filter(|e| kinds.iter().any(|k| e.starts_with(k)))
        .map(str::to_string)
        .collect()
}

/// Lines of `out` with the frame they were logged in.
fn framed(out: &[String], kind: &str) -> Vec<(u64, String)> {
    out.iter()
        .filter_map(|l| {
            let (head, msg) = l.split_once("] ")?;
            let frame = head
                .trim_start_matches("[frame")
                .split_whitespace()
                .next()?;
            if !msg.starts_with(kind) {
                return None;
            }
            Some((frame.parse().ok()?, msg.to_string()))
        })
        .collect()
}

const BOT: &str = "spawn Pawn Bot loc=0,0,90.15 capsule=34,88 collision=block walk=0,0 ai=true\n\
                   blackboard BB Alert:bool Goal:vector Target:object Count:int Speed:float Note:string\n";

#[test]
fn a_selector_runs_children_until_one_succeeds_and_the_root_starts_again() {
    let (_, out) = scene(&format!(
        "{BOT}tree T blackboard=BB\n\
         selector\n\
         \x20 sequence\n\
         \x20   log name=A\n\
         \x20   finish failed\n\
         \x20   log name=Never\n\
         \x20 sequence\n\
         \x20   log name=B\n\
         \x20   wait 0.1\n\
         end\n\
         runtree Bot T\n\
         run 20\n"
    ));
    let logs = events(&out, &["BTLog"]);
    assert_eq!(
        &logs[..4],
        ["BTLog Bot A", "BTLog Bot B", "BTLog Bot A", "BTLog Bot B"]
    );
    assert!(!logs.iter().any(|l| l.contains("Never")));
    assert!(events(&out, &["BTActive Bot Wait"]).len() >= 2, "{out:?}");
}

#[test]
fn observer_aborts_take_over_and_give_back_the_branch() {
    let (_, out) = scene(&format!(
        "{BOT}tree T blackboard=BB\n\
         selector\n\
         \x20 @blackboard Alert isset abort=both\n\
         \x20 wait 10 name=Alarm\n\
         \x20 @blackboard Count >= 3 abort=self inverse=true\n\
         \x20 wait 10 name=Calm\n\
         \x20 wait 10 name=Last\n\
         end\n\
         runtree Bot T\n\
         run 5\n\
         bbset Bot Alert true\n\
         run 5\n\
         bbset Bot Alert false\n\
         run 5\n\
         bbset Bot Count 3\n\
         run 5\n"
    ));
    assert_eq!(
        events(&out, &["BTActive"]),
        [
            "BTActive Bot Calm",
            "BTActive Bot Alarm",
            "BTActive Bot Calm",
            "BTActive Bot Last"
        ]
    );
}

#[test]
fn cooldown_loop_time_limit_and_force_success_shape_the_flow() {
    let (_, out) = scene(&format!(
        "{BOT}tree T blackboard=BB\n\
         sequence\n\
         \x20 @loop 3\n\
         \x20 log name=L\n\
         \x20 @forcesuccess\n\
         \x20 finish failed\n\
         \x20 @cooldown 1\n\
         \x20 log name=Cool\n\
         \x20 @timelimit 0.25\n\
         \x20 wait 5 name=Limited\n\
         end\n\
         runtree Bot T\n\
         run 120\n"
    ));
    let logs = framed(&out, "BTLog");
    // Loop runs L three times in one go; Cool runs, then is cooling down
    // when the sequence comes round again a quarter second later.
    assert_eq!(
        logs.iter()
            .take(4)
            .map(|(_, l)| l.as_str())
            .collect::<Vec<_>>(),
        [
            "BTLog Bot L",
            "BTLog Bot L",
            "BTLog Bot L",
            "BTLog Bot Cool"
        ]
    );
    let cools: Vec<u64> = logs
        .iter()
        .filter(|(_, l)| l.ends_with("Cool"))
        .map(|&(f, _)| f)
        .collect();
    assert!(cools.len() >= 2);
    assert!(cools[1] - cools[0] >= 60, "{cools:?}");
    let limited = framed(&out, "BTActive Bot Limited");
    assert!(limited.len() >= 2, "{out:?}");
}

#[test]
fn a_parallel_runs_its_background_while_the_main_task_moves() {
    let (s, out) = scene(&format!(
        "spawn Pawn Target loc=600,400,90.15 capsule=34,88 collision=block walk=0,0\n\
         {BOT}tree T blackboard=BB\n\
         sequence\n\
         \x20 parallel\n\
         \x20   moveto Goal acceptance=10\n\
         \x20   sequence\n\
         \x20     log name=Tick\n\
         \x20     wait 0.2\n\
         \x20 rotate Target\n\
         \x20 wait 100 name=Done\n\
         end\n\
         runtree Bot T\n\
         bbset Bot Goal 400,0,0\n\
         bbset Bot Target Target\n\
         run 150\n"
    ));
    assert!(
        events(&out, &["MoveCompleted Bot Success"]).len() == 1,
        "{out:?}"
    );
    assert!(events(&out, &["BTLog Bot Tick"]).len() >= 3, "{out:?}");
    assert!(events(&out, &["BTActive Bot Done"]).len() == 1, "{out:?}");
    // It faces the target (within 10 degrees) and the rotate focus is gone.
    let target = s.world.location(s.world.find_actor("Target").expect("t"));
    let at = s.world.location(s.world.find_actor("Bot").expect("bot"));
    let want = (target.y - at.y).atan2(target.x - at.x).to_degrees();
    assert!((yaw(&s, "Bot") - want).abs() <= 10.0, "{}", yaw(&s, "Bot"));
    let id = s.world.find_actor("Bot").expect("bot");
    let ai = s.world.component::<AIControllerComponent>(id).expect("ai");
    assert_eq!(ai.focus(FocusPriority::Gameplay), None);
}

struct Latent;

impl bt::BTTask for Latent {
    fn execute(&mut self, cx: &mut bt::BTContext) -> bt::NodeResult {
        cx.log("Latent started");
        bt::NodeResult::InProgress
    }
}

#[test]
fn rust_tasks_finish_later_and_service_deviation_is_seeded() {
    let run = |seed: u64| {
        let mut s = Session::new(World::new);
        s.world.ai.register_task("Latent", || Box::new(Latent));
        let (out, err) = s.run_script(&format!(
            "{FLOOR}{BOT}tree T blackboard=BB\n\
             sequence\n\
             \x20 +log interval=0.2 deviation=0.1\n\
             \x20 task Latent\n\
             \x20 log name=After\n\
             end\n\
             runtree Bot T seed={seed}\n\
             run 60\n"
        ));
        assert_eq!(err, None, "{out:?}");
        (s, framed(&out, "ServiceTick"))
    };
    let (mut s, ticks) = run(7);
    assert_eq!(ticks, run(7).1);
    assert_ne!(ticks, run(8).1);
    assert!(ticks.len() >= 3, "{ticks:?}");
    let id = s.world.find_actor("Bot").expect("bot");
    let active = s
        .world
        .component::<bt::BehaviorTreeComponent>(id)
        .and_then(|b| b.active_task().map(str::to_string));
    assert_eq!(active.as_deref(), Some("Latent1"));
    bt::finish_latent_task(&mut s.world, id, true);
    // The task ends on the next tick, and the search goes on the tick after.
    let (out, _) = s.run_script("run 1\n");
    assert!(events(&out, &["BTLog Bot After"]).is_empty(), "{out:?}");
    let (out, _) = s.run_script("run 1\n");
    assert_eq!(events(&out, &["BTLog Bot After"]).len(), 1, "{out:?}");
}

#[test]
fn tree_text_errors_name_the_line() {
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script("tree T\nwait 1\nend\n");
    assert!(err.is_some_and(|e| e.contains("root must be a composite")));
    let (_, err) = s.run_script("tree T\nsequence\n  @bogus\n  wait 1\nend\n");
    assert!(err.is_some_and(|e| e.contains("line 2") && e.contains("@bogus")));
    let (_, err) = s.run_script("tree T\nsequence\n  run Missing\nend\n");
    assert!(err.is_some_and(|e| e.contains("Missing")));
}

#[test]
fn sight_sees_in_its_cone_and_loses_behind_a_wall() {
    let (_, out) = scene(
        "spawn Actor Wall loc=500,0,100 box=20,100,100 collision=block\n\
         spawn Pawn Guard loc=0,0,90.15 capsule=34,88 collision=block walk=0,0 ai=true\n\
         spawn Pawn Side loc=0,600,90.15 capsule=34,88 collision=block walk=0,0\n\
         spawn Pawn Ahead loc=300,-300,90.15 capsule=34,88 collision=block walk=0,1\n\
         perception Guard sight PeripheralVisionAngleDegrees=60\n\
         run 60\n",
    );
    let seen = framed(&out, "TargetPerceptionUpdated");
    // Side is 90 degrees off; Ahead is seen at once and stays seen.
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(
        seen[0],
        (1, "TargetPerceptionUpdated Guard Ahead Sight Sensed".into())
    );

    let (_, out) = scene(
        "spawn Actor Wall loc=500,0,100 box=20,100,100 collision=block\n\
         spawn Pawn Guard loc=0,0,90.15 capsule=34,88 collision=block walk=0,0 ai=true\n\
         spawn Pawn Hider loc=1000,-400,90.15 capsule=34,88 collision=block walk=0,1 MaxWalkSpeed=300\n\
         perception Guard sight\n\
         run 240\n",
    );
    let seen: Vec<String> = framed(&out, "TargetPerceptionUpdated")
        .into_iter()
        .map(|(_, e)| e)
        .collect();
    assert_eq!(
        seen,
        [
            "TargetPerceptionUpdated Guard Hider Sight Sensed",
            "TargetPerceptionUpdated Guard Hider Sight Lost",
            "TargetPerceptionUpdated Guard Hider Sight Sensed"
        ]
    );
}

#[test]
fn hearing_hears_loud_noises_further_and_forgets_after_max_age() {
    let (_, out) = scene(
        "spawn Pawn Ear loc=0,0,90.15 capsule=34,88 collision=block walk=0,0 ai=true\n\
         spawn Pawn Loud loc=1200,0,90.15 capsule=34,88 collision=block walk=0,0\n\
         perception Ear hearing HearingRange=800 MaxAge=1\n\
         run 10\n\
         noise Loud\n\
         run 10\n\
         noise Loud loudness=2 range=1000\n\
         run 10\n\
         noise Loud loudness=2 tag=Step\n\
         run 120\n",
    );
    assert_eq!(
        framed(&out, "TargetPerceptionUpdated"),
        [
            (32, "TargetPerceptionUpdated Ear Loud Hearing Sensed".into()),
            // Aged in 0.3 s steps (at frames 36, 54, 72, 90): forgotten at 1.2 s.
            (90, "TargetPerceptionUpdated Ear Loud Hearing Lost".into()),
        ]
    );
}
