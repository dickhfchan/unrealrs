use unrealrs_core::{Transform, Vector};
use unrealrs_engine::framework::{self, MatchState};
use unrealrs_engine::script::Session;
use unrealrs_engine::*;

const DT: f64 = 1.0 / 60.0;

fn messages(w: &World, kinds: &[&str]) -> Vec<String> {
    w.events
        .iter()
        .filter(|e| kinds.iter().any(|k| e.message.split(' ').next() == Some(k)))
        .map(|e| format!("{} {}", e.frame, e.message))
        .collect()
}

fn session(script: &str) -> Session {
    let mut s = Session::new(World::new);
    let (_, err) = s.run_script(script);
    assert_eq!(err, None);
    s
}

#[test]
fn game_mode_starts_the_match_once_a_player_has_logged_in() {
    let s = session(
        "gamemode GameMode pawn=Pawn
spawn PlayerStart Start loc=0,0,100 rot=10,30,5
run 1",
    );
    let w = &s.world;
    // UE 5.8.4 (framework_auto.ues): all before the first frame.
    assert_eq!(
        messages(w, &["MatchState", "Possess"]),
        [
            "0 MatchState WaitingToStart",
            "0 MatchState InProgress",
            "0 Possess PlayerController_0 Pawn_0"
        ]
    );
    let pawn = w.find_actor("Pawn_0").unwrap();
    // Only the start's yaw is kept.
    let t = w.world_transform(pawn);
    assert!(t.translation.equals(Vector::new(0.0, 0.0, 100.0), 1e-9));
    let r = t.rotation.rotator();
    assert!(r.pitch.abs() < 1e-9 && (r.yaw - 30.0).abs() < 1e-9 && r.roll.abs() < 1e-9);

    let gs = framework::game_state(w).unwrap();
    assert_eq!(w.actor(gs).unwrap().class, "GameState");
    let state = w.behavior::<GameStateBase>(gs).unwrap();
    assert_eq!(state.match_state, MatchState::InProgress);
    assert_eq!(state.player_array.len(), 1);
    // The player state is reachable from the controller and from the pawn.
    let pc = w.find_actor("PlayerController_0").unwrap();
    let ps = framework::player_state_of(w, pc).unwrap();
    assert_eq!(framework::player_state_of(w, pawn), Some(ps));
    assert_eq!(framework::controller_of(w, pawn), Some(pc));
    assert_eq!(state.player_array[0], ps);
    let p = w.behavior::<PlayerState>(ps).unwrap();
    assert_eq!((p.player_id, p.score, p.pawn), (256, 0.0, Some(pawn)));
}

#[test]
fn a_delayed_start_waits_and_elapsed_time_counts_from_the_timer() {
    let mut s = session(
        "gamemode GameMode pawn=Pawn delayedstart=true
spawn PlayerStart Start loc=100,0,100
run 5",
    );
    assert!(s.world.actors_of_class("Pawn").is_empty());
    assert_eq!(s.run_script("startmatch\nrun 70\nendmatch\nrun 70").1, None);
    // UE 5.8.4 (framework_match.ues): the one-second timer runs from the game
    // state's spawn, not from the match's start; it stops counting after the end.
    assert_eq!(
        messages(&s.world, &["MatchState", "ElapsedTime"]),
        [
            "0 MatchState WaitingToStart",
            "5 MatchState InProgress",
            "60 ElapsedTime 1",
            "75 MatchState WaitingPostMatch"
        ]
    );
    let gs = framework::game_state(&s.world).unwrap();
    assert_eq!(
        s.world.behavior::<GameStateBase>(gs).unwrap().elapsed_time,
        1
    );
    assert!(s.run_script("startmatch").1.is_none());
    assert!(s.run_script("restartgame\nrun 1").1.is_none());
    let states = messages(&s.world, &["MatchState"]);
    assert_eq!(
        &states[3..],
        [
            "145 MatchState LeavingMap",
            "145 MatchState EnteringMap",
            "145 MatchState WaitingToStart"
        ]
    );
}

#[test]
fn a_destroyed_pawn_is_unpossessed_and_restarted_on_request() {
    let mut s = session(
        "gamemode GameMode pawn=Pawn
spawn PlayerStart Start loc=100,0,100 rot=0,90,0
spawn PlayerStart RedStart loc=500,200,50 rot=10,45,5 PlayerStartTag=Red
run 2
setscore PlayerController_0 3
destroy Pawn_0
run 2",
    );
    let pc = s.world.find_actor("PlayerController_0").unwrap();
    assert_eq!(s.world.behavior::<PlayerController>(pc).unwrap().pawn, None);
    let ps = framework::player_state_of(&s.world, pc).unwrap();
    assert_eq!(s.world.behavior::<PlayerState>(ps).unwrap().score, 3.0);
    let (out, err) = s.run_script(
        "restartplayer PlayerController_0
run 1
destroy Pawn_1
restartplayer PlayerController_0 tag=Red
findplayerstart PlayerController_0
findplayerstart PlayerController_0 tag=Red",
    );
    assert_eq!(err, None);
    assert!(out.contains(&"FindPlayerStart PlayerController_0 Start".to_string()));
    assert!(out.contains(&"FindPlayerStart PlayerController_0 RedStart".to_string()));
    let w = &s.world;
    assert_eq!(
        messages(w, &["Possess", "UnPossess"])
            .iter()
            .map(|m| m.split_once(' ').unwrap().1)
            .collect::<Vec<_>>(),
        [
            "Possess PlayerController_0 Pawn_0",
            "UnPossess PlayerController_0 Pawn_0",
            "Possess PlayerController_0 Pawn_1",
            "UnPossess PlayerController_0 Pawn_1",
            "Possess PlayerController_0 Pawn_2"
        ]
    );
    assert!(w
        .location(w.find_actor("Pawn_2").unwrap())
        .equals(Vector::new(500.0, 200.0, 50.0), 1e-9));
    // The unpossess comes before the pawn's EndPlay.
    let i = |m: &str| w.events.iter().position(|e| e.message == m).unwrap();
    assert!(i("UnPossess PlayerController_0 Pawn_0") < i("EndPlay Pawn_0 (Destroyed)"));
}

struct CountdownRules {
    frames: u32,
}

impl GameModeRules for CountdownRules {
    fn ready_to_start_match(&mut self, _: &mut GameModeBase, _: ActorId, _: &mut World) -> bool {
        self.frames = self.frames.saturating_sub(1);
        self.frames == 0
    }
    fn default_pawn_class_for_controller(
        &mut self,
        _: &mut GameModeBase,
        _: ActorId,
        _: &mut World,
        _: ActorId,
    ) -> String {
        "Hero".to_string()
    }
    fn choose_player_start(
        &mut self,
        _: &mut GameModeBase,
        _: ActorId,
        world: &mut World,
        _: ActorId,
    ) -> Option<ActorId> {
        world.find_actor("Second")
    }
}

#[test]
fn game_mode_hooks_are_overridable_from_rust() {
    let mut w = World::new();
    w.register_class("Hero", Some("Pawn"), || Box::new(PlayerStart::default()));
    w.register_class("CountdownMode", Some("GameMode"), || {
        Box::new(GameModeBase::with_rules(true, CountdownRules { frames: 3 }))
    });
    w.settings.game_mode_class = Some("CountdownMode".into());
    for (name, x) in [("First", 0.0), ("Second", 300.0)] {
        w.spawn(
            "PlayerStart",
            Transform::from_location(Vector::new(x, 0.0, 0.0)),
            Some(name),
        )
        .unwrap();
    }
    for _ in 0..3 {
        w.tick(DT);
    }
    assert_eq!(
        messages(&w, &["MatchState"]),
        ["0 MatchState WaitingToStart", "2 MatchState InProgress"]
    );
    let hero = w.actors_of_class("Hero")[0];
    assert_eq!(w.location(hero), Vector::new(300.0, 0.0, 0.0));
}

#[test]
fn game_mode_base_has_no_match_states() {
    let mut s = session("gamemode GameModeBase\nspawn PlayerStart S loc=1,2,3\nrun 1");
    assert!(messages(&s.world, &["MatchState"]).is_empty());
    let gs = framework::game_state(&s.world).unwrap();
    assert_eq!(s.world.actor(gs).unwrap().class, "GameStateBase");
    assert!(s.run_script("startmatch").1.unwrap().contains("match flow"));
    assert!(s.world.to_json().contains("\"PlayerId\":256"));
}

fn tick_order(w: &World, frame: u64) -> Vec<String> {
    w.events
        .iter()
        .filter(|e| e.frame == frame && e.message.starts_with("Tick "))
        .map(|e| e.message.split(' ').nth(1).unwrap().to_string())
        .collect()
}

#[test]
fn tick_prerequisites_order_and_delay_ticks() {
    let s = session(
        "spawn TickProbe A tickgroup=PrePhysics prereqon=1 prereqname=C
spawn TickProbe B prereqon=1 prereqname=P
spawn TickProbe C
spawn TickProbe E
spawn TickProbe P tickgroup=PostPhysics
run 2",
    );
    assert_eq!(tick_order(&s.world, 1), ["A", "B", "C", "E", "P"]);
    // A waits for C, after the rest of its group; B for P, in P's later group.
    assert_eq!(tick_order(&s.world, 2), ["C", "E", "A", "P", "B"]);
    let saved = s.world.save_json();
    assert!(saved.contains("\"tick_prerequisites\":[\"C\"]"));
    let mut loaded = World::new();
    loaded.load_json(&saved).unwrap();
    let a = loaded.find_actor("A").unwrap();
    assert_eq!(
        loaded.tick_prerequisites(a),
        [loaded.find_actor("C").unwrap()]
    );
    // A cycle is refused.
    let c = loaded.find_actor("C").unwrap();
    assert!(!loaded.add_tick_prerequisite_actor(c, a));
}

#[test]
fn actors_spawned_mid_frame_tick_that_frame() {
    let s = session(
        "spawn TickProbe S spawnon=1 spawnname=S1 spawngroup=PrePhysics
spawn TickProbe T spawnon=1 spawnname=T1 spawngroup=PostPhysics
spawn TickProbe D tickgroup=DuringPhysics
spawn TickProbe U tickgroup=PostPhysics spawnon=1 spawnname=U1 spawngroup=PrePhysics
spawn TickProbe W tickgroup=PostUpdateWork
run 1",
    );
    // UE 5.8.4 (tick_spawn.ues).
    assert_eq!(
        tick_order(&s.world, 1),
        ["S", "T", "D", "S1", "U", "T1", "W", "U1"]
    );
}

#[test]
fn actors_spawned_during_prephysics_lead_only_prephysics_and_postphysics_after() {
    let s = session(
        "spawn TickProbe A
spawn TickProbe S spawnon=1 spawnname=S1 spawngroup=PrePhysics
spawn TickProbe R spawnon=1 spawnname=R1 spawngroup=PrePhysics
spawn TickProbe T spawnon=1 spawnname=T1 spawngroup=PostPhysics
spawn TickProbe E spawnon=1 spawnname=E1 spawngroup=DuringPhysics
spawn TickProbe F spawnon=1 spawnname=F1 spawngroup=PostUpdateWork
spawn TickProbe D tickgroup=DuringPhysics
spawn TickProbe P tickgroup=PostPhysics
spawn TickProbe W tickgroup=PostUpdateWork
run 2",
    );
    // UE 5.8.4 (tick_spawn.ues, tick_spawn_more.ues), the frame after: S1 and
    // R1 first in spawn order, T1 first in PostPhysics, E1 and F1 last.
    assert_eq!(
        tick_order(&s.world, 2),
        ["S1", "R1", "A", "S", "R", "T", "E", "F", "D", "E1", "T1", "P", "W", "F1"]
    );
}

/// The start the player's pawn was spawned at when it logged in.
fn login_start(seed: u64, starts: usize, blocker: bool) -> String {
    let mut script = format!("set seed={seed}\ngamemode GameMode pawn=Pawn\n");
    for i in 0..starts {
        script.push_str(&format!("spawn PlayerStart S{i} loc={},0,100\n", i * 500));
    }
    if blocker {
        // A pawn standing on S0 occupies it.
        script.push_str("spawn Pawn Blocker loc=0,0,100\n");
    }
    script.push_str("run 1");
    let s = session(&script);
    let pawn = s.world.find_actor("Pawn_0").unwrap();
    let x = s.world.location(pawn).x;
    format!("S{}", (x / 500.0).round())
}

#[test]
fn choose_player_start_is_random_but_repeats_for_a_seed() {
    let picks: Vec<String> = (0..40).map(|seed| login_start(seed, 4, false)).collect();
    for i in 0..4 {
        assert!(
            picks.contains(&format!("S{i}")),
            "S{i} never chosen: {picks:?}"
        );
    }
    for seed in [0, 5, 17] {
        assert_eq!(login_start(seed, 4, false), picks[seed as usize]);
    }
    // One start: no choice, whatever the seed.
    assert!((0..10).all(|seed| login_start(seed, 1, false) == "S0"));
}

#[test]
fn choose_player_start_avoids_occupied_starts() {
    for seed in 0..30 {
        assert_eq!(login_start(seed, 2, true), "S1");
    }
    // Every start occupied: one of them anyway.
    assert_eq!(login_start(3, 1, true), "S0");
}

#[test]
fn the_seed_is_saved_with_the_scene() {
    let mut s = session("set seed=12\nspawn Actor A");
    let json = s.world.to_json();
    assert!(json.contains("\"seed\":12"), "{json}");
    let mut w = World::new();
    w.load_json(&json).unwrap();
    assert_eq!(w.settings.seed, 12);
    assert_eq!(w.random, RandomStream::new(12));
    assert!(s.run_script("set seed=-1").1.is_some());
}
