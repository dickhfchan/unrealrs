//! The game framework: `AGameModeBase` and `AGameMode` with match flow,
//! `AGameStateBase` / `AGameState`, `APlayerState`, player controllers,
//! player starts, possession and restarting players.
//!
//! Rules come from Unreal's API documentation (the header comments of
//! `GameModeBase.h`, `GameMode.h`, `GameState.h`, `PlayerStart.h`), and their
//! timing from UE 5.8.4 recordings (`conformance/unreal/probes/framework_*.ues`):
//!
//! - At startup the game mode spawns its game state, then logs the player in:
//!   a player controller and its player state. `AGameModeBase` restarts the
//!   player at once (spawns the default pawn at a player start and possesses
//!   it); `AGameMode` has match states. It starts in `EnteringMap`, goes to
//!   `WaitingToStart` when play begins (actors tick from then on), and to
//!   `InProgress` when `ReadyToStartMatch` (by default: no `bDelayedStart` and a
//!   player has logged in) or when `StartMatch` is called; starting the match
//!   restarts every player without a pawn. `EndMatch` goes on to
//!   `WaitingPostMatch` (also when `ReadyToEndMatch`, false by default),
//!   `AbortMatch` to `Aborted`. Each change logs `MatchState <State>`.
//! - `FindPlayerStart` with a name returns the player start whose
//!   `PlayerStartTag` is that name; otherwise `ChoosePlayerStart` picks one.
//! - When a possessed pawn is destroyed its controller unpossesses it
//!   (`UnPossess <Controller> <Pawn>`) and keeps its player state; it gets a
//!   new pawn only when restarted (`restartplayer`).
//! - `AGameState::ElapsedTime` counts whole seconds while the match is in
//!   progress, from a one-second looping timer started when the game state
//!   spawns.
//!
//! Every hook a game mode subclass overrides in Unreal is a method of
//! [`GameModeRules`]; register a game mode with your rules with
//! [`GameModeBase::with_rules`].

use unrealrs_core::{Transform, Value};

use crate::world::{ActorId, Behavior, World};

/// `MatchState` of `AGameMode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MatchState {
    /// Actors are not ticking yet.
    #[default]
    EnteringMap,
    /// Actors are ticking, but the match has not started.
    WaitingToStart,
    /// Normal gameplay.
    InProgress,
    /// The match has ended; actors still tick.
    WaitingPostMatch,
    /// Leaving the map.
    LeavingMap,
    /// The match failed and cannot go on.
    Aborted,
}

impl MatchState {
    pub fn name(self) -> &'static str {
        match self {
            MatchState::EnteringMap => "EnteringMap",
            MatchState::WaitingToStart => "WaitingToStart",
            MatchState::InProgress => "InProgress",
            MatchState::WaitingPostMatch => "WaitingPostMatch",
            MatchState::LeavingMap => "LeavingMap",
            MatchState::Aborted => "Aborted",
        }
    }
}

/// The overridable parts of a game mode (the `BlueprintNativeEvent`s and
/// virtual hooks of `AGameModeBase` and `AGameMode`). Every method has
/// Unreal's default behaviour; override the ones a game changes.
///
/// `mode` is the game mode (its rules checked out while the hook runs) and
/// `me` its actor.
pub trait GameModeRules: 'static {
    /// `ReadyToStartMatch`: by default, no delayed start and at least one player.
    fn ready_to_start_match(
        &mut self,
        mode: &mut GameModeBase,
        _me: ActorId,
        _world: &mut World,
    ) -> bool {
        !mode.delayed_start && mode.num_players > 0
    }
    /// `ReadyToEndMatch`: by default never.
    fn ready_to_end_match(
        &mut self,
        _mode: &mut GameModeBase,
        _me: ActorId,
        _world: &mut World,
    ) -> bool {
        false
    }
    /// After the match state changed (`OnSetMatchState`).
    fn on_match_state_set(
        &mut self,
        _mode: &mut GameModeBase,
        _me: ActorId,
        _world: &mut World,
        _state: MatchState,
    ) {
    }
    /// `PlayerCanRestart`: by default whenever the player is not a spectator,
    /// and with match flow only while the match is in progress.
    fn player_can_restart(
        &mut self,
        mode: &mut GameModeBase,
        _me: ActorId,
        _world: &mut World,
        _controller: ActorId,
    ) -> bool {
        !mode.match_flow || mode.match_state == MatchState::InProgress
    }
    /// `GetDefaultPawnClassForController`.
    fn default_pawn_class_for_controller(
        &mut self,
        mode: &mut GameModeBase,
        _me: ActorId,
        world: &mut World,
        _controller: ActorId,
    ) -> String {
        mode.default_pawn_class
            .clone()
            .unwrap_or_else(|| world.settings.default_pawn_class.clone())
    }
    /// `ChoosePlayerStart`: see [`choose_player_start`].
    fn choose_player_start(
        &mut self,
        _mode: &mut GameModeBase,
        _me: ActorId,
        world: &mut World,
        controller: ActorId,
    ) -> Option<ActorId> {
        choose_player_start(world, controller)
    }
    /// `FindPlayerStart`: the player start tagged `incoming_name` if there is
    /// one; otherwise the controller's `StartSpot` (the start found when it
    /// logged in) while it exists, else `ChoosePlayerStart`. (UE 5.8.4,
    /// `framework_match.ues`: a player restarted after a restart at another
    /// start goes back to the start found at login.)
    fn find_player_start(
        &mut self,
        mode: &mut GameModeBase,
        me: ActorId,
        world: &mut World,
        controller: ActorId,
        incoming_name: &str,
    ) -> Option<ActorId> {
        if !incoming_name.is_empty() {
            if let Some(start) = player_start_with_tag(world, incoming_name) {
                return Some(start);
            }
        }
        let saved = world
            .behavior::<PlayerController>(controller)
            .and_then(|c| c.start_spot)
            .filter(|&s| world.is_valid(s));
        saved.or_else(|| self.choose_player_start(mode, me, world, controller))
    }
    /// At the end of a restart (`OnRestartPlayer`), with the pawn possessed.
    fn on_restart_player(
        &mut self,
        _mode: &mut GameModeBase,
        _me: ActorId,
        _world: &mut World,
        _controller: ActorId,
    ) {
    }
}

/// Unreal's default rules.
pub struct DefaultRules;
impl GameModeRules for DefaultRules {}

/// `AGameModeBase`, or `AGameMode` with match flow (`match_flow`).
pub struct GameModeBase {
    /// `AGameMode` rather than `AGameModeBase`: match states.
    pub match_flow: bool,
    pub match_state: MatchState,
    /// `bDelayedStart`, from `WorldSettings::delayed_start` when spawned.
    pub delayed_start: bool,
    /// `DefaultPawnClass`; `None` uses `WorldSettings::default_pawn_class`.
    pub default_pawn_class: Option<String>,
    pub player_controller_class: String,
    pub player_state_class: String,
    pub game_state_class: String,
    /// The game state it spawned (`GameState`).
    pub game_state: Option<ActorId>,
    /// `NumPlayers`.
    pub num_players: usize,
    /// The player controllers it logged in, in order.
    pub players: Vec<ActorId>,
    next_player_id: i32,
    rules: Option<Box<dyn GameModeRules>>,
}

impl GameModeBase {
    /// A game mode with Unreal's default rules; `match_flow` makes it an `AGameMode`.
    pub fn new(match_flow: bool) -> Self {
        Self::with_rules(match_flow, DefaultRules)
    }

    /// A game mode with its own rules, for a subclass:
    /// `world.register_class("MyMode", Some("GameMode"), || Box::new(GameModeBase::with_rules(true, MyRules)))`.
    pub fn with_rules(match_flow: bool, rules: impl GameModeRules) -> Self {
        Self {
            match_flow,
            match_state: MatchState::EnteringMap,
            delayed_start: false,
            default_pawn_class: None,
            player_controller_class: "PlayerController".to_string(),
            player_state_class: "PlayerState".to_string(),
            game_state_class: if match_flow {
                "GameState"
            } else {
                "GameStateBase"
            }
            .to_string(),
            game_state: None,
            num_players: 0,
            players: Vec::new(),
            next_player_id: FIRST_PLAYER_ID,
            rules: Some(Box::new(rules)),
        }
    }

    /// Runs `f` with the rules checked out.
    fn rules<R>(&mut self, f: impl FnOnce(&mut dyn GameModeRules, &mut GameModeBase) -> R) -> R {
        let mut rules = self.rules.take().unwrap_or_else(|| Box::new(DefaultRules));
        let r = f(rules.as_mut(), self);
        self.rules = Some(rules);
        r
    }

    fn mark_transient(world: &mut World, id: ActorId) {
        if let Some(actor) = world.actor_mut(id) {
            actor.transient = true;
        }
    }

    /// `InitGameState` and the login of the local player (`Login`, `PostLogin`).
    fn init_game(&mut self, me: ActorId, world: &mut World) {
        self.delayed_start = world.settings.delayed_start;
        match world.spawn(&self.game_state_class, Transform::IDENTITY, None) {
            Ok(gs) => {
                Self::mark_transient(world, gs);
                if let Some(state) = world.behavior_mut::<GameStateBase>(gs) {
                    state.game_mode = Some(me);
                    state.match_flow = self.match_flow;
                }
                self.game_state = Some(gs);
                if self.match_flow {
                    start_default_timer(world, gs);
                }
            }
            Err(e) => world.log(format!("GameState not spawned: {e}")),
        }
        if let Some(pc) = self.login(me, world) {
            // AGameModeBase restarts a new player at once; AGameMode only while the
            // match is in progress (HandleStartingNewPlayer).
            if !self.match_flow {
                self.restart_player(me, world, pc);
            }
        }
    }

    /// Spawns a player controller and its player state.
    fn login(&mut self, me: ActorId, world: &mut World) -> Option<ActorId> {
        let pc = match world.spawn(&self.player_controller_class, Transform::IDENTITY, None) {
            Ok(pc) => pc,
            Err(e) => {
                world.log(format!("Login failed: {e}"));
                return None;
            }
        };
        Self::mark_transient(world, pc);
        let ps = world
            .spawn(&self.player_state_class, Transform::IDENTITY, None)
            .ok();
        if let Some(ps) = ps {
            Self::mark_transient(world, ps);
            let id = self.next_player_id;
            self.next_player_id += 1;
            if let Some(state) = world.behavior_mut::<PlayerState>(ps) {
                state.player_id = id;
                state.player_name = DEFAULT_PLAYER_NAME.to_string();
                state.owner = Some(pc);
            }
            if let Some(gs) = self.game_state {
                if let Some(state) = world.behavior_mut::<GameStateBase>(gs) {
                    state.player_array.push(ps);
                }
            }
        }
        if let Some(c) = world.behavior_mut::<PlayerController>(pc) {
            c.player_state = ps;
        }
        self.players.push(pc);
        self.num_players += 1;
        // InitNewPlayer: the start is found, and kept, as the player logs in.
        let start = self.find_player_start(me, world, pc, "");
        if let Some(c) = world.behavior_mut::<PlayerController>(pc) {
            c.start_spot = start;
        }
        Some(pc)
    }

    /// `StartPlay`: with match flow, waits to start (and starts if ready).
    fn start_play(&mut self, me: ActorId, world: &mut World) {
        if self.match_flow && self.match_state == MatchState::EnteringMap {
            self.set_match_state(me, world, MatchState::WaitingToStart);
            if self.rules(|r, m| r.ready_to_start_match(m, me, world)) {
                self.start_match(me, world);
            }
        }
    }

    /// `SetMatchState`: logs the change, tells the game state and the rules, and
    /// runs the state's handler.
    pub fn set_match_state(&mut self, me: ActorId, world: &mut World, state: MatchState) {
        if !self.match_flow || self.match_state == state {
            return;
        }
        self.match_state = state;
        world.log(format!("MatchState {}", state.name()));
        if let Some(gs) = self
            .game_state
            .and_then(|g| world.behavior_mut::<GameStateBase>(g))
        {
            gs.match_state = state;
        }
        if state == MatchState::InProgress {
            // HandleMatchHasStarted: every player without a pawn is restarted.
            for pc in self.players.clone() {
                let has_pawn = world
                    .behavior::<PlayerController>(pc)
                    .is_some_and(|c| c.pawn.is_some_and(|p| world.is_valid(p)));
                if !has_pawn && self.rules(|r, m| r.player_can_restart(m, me, world, pc)) {
                    self.restart_player(me, world, pc);
                }
            }
        }
        self.rules(|r, m| r.on_match_state_set(m, me, world, state));
    }

    /// `StartMatch`: from `WaitingToStart` (or before) to `InProgress`.
    pub fn start_match(&mut self, me: ActorId, world: &mut World) {
        if matches!(
            self.match_state,
            MatchState::EnteringMap | MatchState::WaitingToStart
        ) {
            self.set_match_state(me, world, MatchState::InProgress);
        }
    }

    /// `EndMatch`: from `InProgress` to `WaitingPostMatch`.
    pub fn end_match(&mut self, me: ActorId, world: &mut World) {
        if self.match_state == MatchState::InProgress {
            self.set_match_state(me, world, MatchState::WaitingPostMatch);
        }
    }

    /// `AbortMatch`.
    pub fn abort_match(&mut self, me: ActorId, world: &mut World) {
        self.set_match_state(me, world, MatchState::Aborted);
    }

    /// `RestartGame`. Unreal travels to the map again; with no maps to load, this
    /// leaves the map (`LeavingMap`), destroys the players' pawns, resets the
    /// elapsed time and enters it again: `EnteringMap`, `WaitingToStart`, and
    /// `InProgress` once ready.
    pub fn restart_game(&mut self, me: ActorId, world: &mut World) {
        if !self.match_flow {
            return;
        }
        self.set_match_state(me, world, MatchState::LeavingMap);
        for pc in self.players.clone() {
            if let Some(pawn) = world.behavior::<PlayerController>(pc).and_then(|c| c.pawn) {
                world.destroy(pawn);
            }
        }
        if let Some(gs) = self
            .game_state
            .and_then(|g| world.behavior_mut::<GameStateBase>(g))
        {
            gs.elapsed_time = 0;
        }
        self.set_match_state(me, world, MatchState::EnteringMap);
        self.start_play(me, world);
    }

    /// `FindPlayerStart`.
    pub fn find_player_start(
        &mut self,
        me: ActorId,
        world: &mut World,
        controller: ActorId,
        incoming_name: &str,
    ) -> Option<ActorId> {
        self.rules(|r, m| r.find_player_start(m, me, world, controller, incoming_name))
    }

    /// `RestartPlayer`: at the start `FindPlayerStart` gives (the origin if there is none).
    pub fn restart_player(&mut self, me: ActorId, world: &mut World, controller: ActorId) {
        let start = self.find_player_start(me, world, controller, "");
        self.restart_player_at(me, world, controller, start);
    }

    /// `RestartPlayerAtPlayerStart`.
    pub fn restart_player_at_player_start(
        &mut self,
        me: ActorId,
        world: &mut World,
        controller: ActorId,
        start: ActorId,
    ) {
        self.restart_player_at(me, world, controller, Some(start));
    }

    fn restart_player_at(
        &mut self,
        me: ActorId,
        world: &mut World,
        controller: ActorId,
        start: Option<ActorId>,
    ) {
        if !world.is_valid(controller) {
            return;
        }
        let transform = match start {
            Some(s) => spawn_transform_at(world.world_transform(s)),
            None => Transform::IDENTITY,
        };
        let existing = world
            .behavior::<PlayerController>(controller)
            .and_then(|c| c.pawn)
            .filter(|&p| world.is_valid(p));
        let pawn = match existing {
            Some(p) => p,
            None => {
                let class = self
                    .rules(|r, m| r.default_pawn_class_for_controller(m, me, world, controller));
                match world.spawn(&class, transform, None) {
                    Ok(p) => {
                        Self::mark_transient(world, p);
                        p
                    }
                    Err(e) => {
                        world.log(format!("RestartPlayer failed: {e}"));
                        return;
                    }
                }
            }
        };
        possess(world, controller, pawn);
        self.rules(|r, m| r.on_restart_player(m, me, world, controller));
    }

    /// The state machine's per-frame checks (`AGameMode::Tick`).
    fn tick_match(&mut self, me: ActorId, world: &mut World) {
        if !self.match_flow {
            return;
        }
        if self.match_state == MatchState::WaitingToStart
            && self.rules(|r, m| r.ready_to_start_match(m, me, world))
        {
            self.start_match(me, world);
        }
        if self.match_state == MatchState::InProgress
            && self.rules(|r, m| r.ready_to_end_match(m, me, world))
        {
            self.end_match(me, world);
        }
    }
}

impl Behavior for GameModeBase {
    fn construct(&mut self, me: ActorId, world: &mut World) {
        self.init_game(me, world);
    }
    fn begin_play(&mut self, me: ActorId, world: &mut World) {
        self.start_play(me, world);
    }
    fn tick(&mut self, me: ActorId, world: &mut World, _dt: f64) {
        self.tick_match(me, world);
    }
    fn properties(&self) -> Vec<(&'static str, Value)> {
        let mut v = vec![("NumPlayers", Value::Int(self.num_players as i64))];
        if self.match_flow {
            v.push((
                "MatchState",
                Value::Str(self.match_state.name().to_string()),
            ));
            v.push(("bDelayedStart", Value::Bool(self.delayed_start)));
        }
        v
    }
}

/// The first `PlayerId` given out.
const FIRST_PLAYER_ID: i32 = 256;
/// A player's name when none is given.
const DEFAULT_PLAYER_NAME: &str = "Player";

/// The transform a pawn is spawned with at a player start: its location and yaw.
fn spawn_transform_at(start: Transform) -> Transform {
    let r = start.rotation.rotator();
    Transform::new(
        unrealrs_core::Rotator::new(0.0, r.yaw, 0.0),
        start.translation,
        unrealrs_core::Vector::ONE,
    )
}

/// `AGameStateBase`, or `AGameState` (`match_flow`).
#[derive(Default)]
pub struct GameStateBase {
    pub match_flow: bool,
    pub game_mode: Option<ActorId>,
    /// `PlayerArray`: the player states, in the order players joined.
    pub player_array: Vec<ActorId>,
    /// `AGameState::MatchState`, mirrored from the game mode.
    pub match_state: MatchState,
    /// `AGameState::ElapsedTime`: whole seconds the match has been in progress.
    pub elapsed_time: i32,
    names: (String, f64),
}

impl Behavior for GameStateBase {
    fn tick(&mut self, _me: ActorId, world: &mut World, _dt: f64) {
        let names: Vec<String> = self
            .player_array
            .iter()
            .map(|&p| world.actor_name(p))
            .collect();
        self.names = (names.join(","), world.time_seconds());
    }
    fn properties(&self) -> Vec<(&'static str, Value)> {
        let mut v = vec![
            ("PlayerArray", Value::Str(self.names.0.clone())),
            ("ServerWorldTimeSeconds", Value::Float(self.names.1)),
        ];
        if self.match_flow {
            v.push((
                "MatchState",
                Value::Str(self.match_state.name().to_string()),
            ));
            v.push(("ElapsedTime", Value::Int(self.elapsed_time as i64)));
        }
        v
    }
}

/// `AGameState::DefaultTimer`: once a second, counts a second of the match.
fn start_default_timer(world: &mut World, gs: ActorId) {
    world.set_timer(Some(gs), 1.0, true, move |w| {
        let in_progress = w
            .behavior::<GameStateBase>(gs)
            .is_some_and(|s| s.match_state == MatchState::InProgress);
        if !in_progress {
            return;
        }
        if let Some(s) = w.behavior_mut::<GameStateBase>(gs) {
            s.elapsed_time += 1;
            let t = s.elapsed_time;
            w.log(format!("ElapsedTime {t}"));
        }
    });
}

/// `APlayerState`.
#[derive(Default)]
pub struct PlayerState {
    /// `GetPlayerName`.
    pub player_name: String,
    /// `GetScore`.
    pub score: f64,
    /// `GetPlayerId`.
    pub player_id: i32,
    /// The controller it belongs to.
    pub owner: Option<ActorId>,
    /// The pawn its controller possesses (`GetPawn`).
    pub pawn: Option<ActorId>,
}

impl Behavior for PlayerState {
    fn properties(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("PlayerName", Value::Str(self.player_name.clone())),
            ("Score", Value::Float(self.score)),
            ("PlayerId", Value::Int(self.player_id as i64)),
        ]
    }
    fn set_property(&mut self, name: &str, value: &Value) -> bool {
        match (name.to_ascii_lowercase().as_str(), value) {
            ("playername", Value::Str(s)) => self.player_name = s.clone(),
            ("score", Value::Float(f)) => self.score = *f,
            ("score", Value::Int(i)) => self.score = *i as f64,
            _ => return false,
        }
        true
    }
}

/// `APlayerController`: the pawn it possesses, its player state, its control
/// rotation, its player's Enhanced Input state (see `crate::input`) and its
/// view target (see `crate::camera`).
#[derive(Default)]
pub struct PlayerController {
    pub pawn: Option<ActorId>,
    /// `PlayerState`.
    pub player_state: Option<ActorId>,
    /// `StartSpot`: the start found for it when it logged in.
    pub start_spot: Option<ActorId>,
    pawn_name: String,
    /// `GetControlRotation`.
    pub control_rotation: unrealrs_core::Rotator,
    /// Mapping contexts, held keys, action states and bindings.
    pub input: crate::input::PlayerInput,
    /// Actors that called `EnableInput` with this controller: they hear its
    /// key and action events in Blueprint, as its pawn and itself do.
    pub input_enabled: Vec<ActorId>,
    /// Script input held each frame (`input <Pawn> move=`): the value of a
    /// `Move` binding, X right and Y forward.
    pub held_move: unrealrs_core::Vector,
    /// Script input held each frame (`input <Pawn> look=`): yaw and pitch
    /// input, degrees per frame.
    pub held_look: unrealrs_core::Vector,
    /// A `Jump` binding fired and no `StopJumping` since.
    pub(crate) jump_held: bool,
    /// A crouch or uncrouch asked for by a binding this frame.
    pub(crate) crouch: Option<bool>,
    /// `SetViewTarget`'s target; the pawn when unset.
    pub view_target: Option<ActorId>,
    pub(crate) blend_from: Option<ActorId>,
    pub(crate) blend_time: f64,
    pub(crate) blend_elapsed: f64,
}

impl PlayerController {
    /// `Possess` (see [`possess`]).
    pub fn possess(world: &mut World, controller: ActorId, pawn: ActorId) {
        possess(world, controller, pawn);
    }
}

impl Behavior for PlayerController {
    fn properties(&self) -> Vec<(&'static str, Value)> {
        vec![("Pawn", Value::Str(self.pawn_name.clone()))]
    }
}

/// `APlayerStart`: where players are restarted; `PlayerStartTag` names it for
/// `FindPlayerStart`.
#[derive(Default)]
pub struct PlayerStart {
    pub player_start_tag: String,
}

impl Behavior for PlayerStart {
    crate::properties! { "PlayerStartTag" => player_start_tag }
}

/// The half height and radius of a player start's capsule (`APlayerStart`'s defaults).
const PLAYER_START_HALF_HEIGHT: f64 = 92.0;
const PLAYER_START_RADIUS: f64 = 40.0;

/// `ChoosePlayerStart`: as documented, a random unoccupied player start, or a
/// random occupied one when every start is occupied. The choice is drawn from
/// the world's random stream ([`World::random`]), so a run repeats for a given
/// `set seed=`; with one start (or one free start) there is no draw. A start is
/// occupied while a pawn stands in its capsule (its 40 cm radius and 92 cm
/// half height, `APlayerStart`'s defaults, against the pawn's location).
pub fn choose_player_start(world: &mut World, _controller: ActorId) -> Option<ActorId> {
    let starts = world.actors_of_class("PlayerStart");
    let pawns = world.actors_of_class("Pawn");
    let occupied = |s: ActorId| {
        let at = world.location(s);
        pawns.iter().any(|&p| {
            let d = world.location(p) - at;
            (d.x * d.x + d.y * d.y).sqrt() < PLAYER_START_RADIUS * 2.0
                && d.z.abs() < PLAYER_START_HALF_HEIGHT * 2.0
        })
    };
    let free: Vec<ActorId> = starts.iter().copied().filter(|&s| !occupied(s)).collect();
    let pool = if free.is_empty() { starts } else { free };
    pick(world, &pool)
}

/// A uniformly random element of `from`, drawing from the world's stream only
/// when there is a choice to make.
fn pick(world: &mut World, from: &[ActorId]) -> Option<ActorId> {
    match from.len() {
        0 => None,
        1 => Some(from[0]),
        n => {
            let i = world.random.below(u32::try_from(n).unwrap_or(u32::MAX));
            from.get(i as usize).copied()
        }
    }
}

/// The player start whose `PlayerStartTag` is `tag` (case-insensitive).
pub fn player_start_with_tag(world: &World, tag: &str) -> Option<ActorId> {
    world.actors_of_class("PlayerStart").into_iter().find(|&s| {
        world
            .behavior::<PlayerStart>(s)
            .is_some_and(|p| p.player_start_tag.eq_ignore_ascii_case(tag))
    })
}

/// `AController::Possess`: unpossesses the controller's pawn first.
pub fn possess(world: &mut World, controller: ActorId, pawn: ActorId) {
    if possess_quietly(world, controller, pawn) {
        world.log(format!(
            "Possess {} {}",
            world.actor_name(controller),
            world.actor_name(pawn)
        ));
    }
}

/// [`possess`] without its log line: a scene's `player=true` pawn, whose
/// possession the recorder does not log either. False if it already had it.
pub(crate) fn possess_quietly(world: &mut World, controller: ActorId, pawn: ActorId) -> bool {
    if world
        .behavior::<PlayerController>(controller)
        .is_some_and(|c| c.pawn == Some(pawn))
    {
        return false;
    }
    unpossess(world, controller);
    let pawn_name = world.actor_name(pawn);
    let rotation = world.world_transform(pawn).rotation.rotator();
    let ps = world
        .behavior_mut::<PlayerController>(controller)
        .and_then(|c| {
            c.pawn = Some(pawn);
            c.pawn_name = pawn_name.clone();
            // Possessing takes the pawn's rotation as the control rotation,
            // and views the pawn.
            c.control_rotation = unrealrs_core::Rotator::new(rotation.pitch, rotation.yaw, 0.0);
            c.view_target = None;
            c.player_state
        });
    if let Some(s) = ps.and_then(|ps| world.behavior_mut::<PlayerState>(ps)) {
        s.pawn = Some(pawn);
    }
    if let Some(m) = world.component_mut::<crate::CharacterMovementComponent>(pawn) {
        m.controlled = true;
    }
    true
}

/// `AController::UnPossess`.
pub fn unpossess(world: &mut World, controller: ActorId) {
    let Some(pawn) = world
        .behavior::<PlayerController>(controller)
        .and_then(|c| c.pawn)
    else {
        return;
    };
    let ps = world
        .behavior_mut::<PlayerController>(controller)
        .and_then(|c| {
            c.pawn = None;
            c.pawn_name.clear();
            c.player_state
        });
    if let Some(s) = ps.and_then(|ps| world.behavior_mut::<PlayerState>(ps)) {
        s.pawn = None;
    }
    if let Some(m) = world.component_mut::<crate::CharacterMovementComponent>(pawn) {
        m.controlled = false;
    }
    world.log(format!(
        "UnPossess {} {}",
        world.actor_name(controller),
        world.actor_name(pawn)
    ));
}

/// Called as an actor is destroyed: a possessed pawn leaves its controller.
pub(crate) fn on_destroyed(world: &mut World, id: ActorId) {
    for pc in world.actors_of_class("Controller") {
        if world
            .behavior::<PlayerController>(pc)
            .is_some_and(|c| c.pawn == Some(id))
        {
            unpossess(world, pc);
        }
    }
}

/// The world's game mode (`GetAuthGameMode`).
pub fn game_mode(world: &World) -> Option<ActorId> {
    world.actors_of_class("GameModeBase").first().copied()
}

/// The game state (`GetGameState`).
pub fn game_state(world: &World) -> Option<ActorId> {
    world.actors_of_class("GameStateBase").first().copied()
}

/// The controller possessing `pawn` (`APawn::GetController`).
pub fn controller_of(world: &World, pawn: ActorId) -> Option<ActorId> {
    world.actors_of_class("Controller").into_iter().find(|&c| {
        world
            .behavior::<PlayerController>(c)
            .is_some_and(|p| p.pawn == Some(pawn))
    })
}

/// The player state of a controller or of the pawn it possesses (`GetPlayerState`).
pub fn player_state_of(world: &World, actor: ActorId) -> Option<ActorId> {
    let controller = if world.behavior::<PlayerController>(actor).is_some() {
        actor
    } else {
        controller_of(world, actor)?
    };
    world.behavior::<PlayerController>(controller)?.player_state
}

/// Runs `f` on the game mode, if there is one and it is not busy.
pub fn with_game_mode<R>(
    world: &mut World,
    f: impl FnOnce(&mut GameModeBase, ActorId, &mut World) -> R,
) -> Option<R> {
    let gm = game_mode(world)?;
    world.with_behavior_as::<GameModeBase, R>(gm, |mode, w| f(mode, gm, w))
}

/// A conformance probe: logs `BeginPlay <Name>` and, each time it ticks,
/// `Tick <Name> <Group> <n>`, n counting the probes that ticked before it in
/// the frame. On its `SpawnOn`-th tick it spawns a probe named `SpawnName`
/// ticking in `SpawnGroup`, and on its `PrereqOn`-th tick it makes itself
/// tick after the actor named `PrereqName` (the recorder's `AConformanceTickProbe`).
#[derive(Default)]
pub struct TickProbe {
    pub spawn_on: i64,
    pub spawn_name: String,
    pub spawn_group: String,
    pub prereq_on: i64,
    pub prereq_name: String,
    ticks: i64,
}

impl Behavior for TickProbe {
    fn begin_play(&mut self, me: ActorId, world: &mut World) {
        world.log(format!("BeginPlay {}", world.actor_name(me)));
    }
    fn tick(&mut self, me: ActorId, world: &mut World, _dt: f64) {
        let frame = world.frame();
        let n = world
            .events
            .iter()
            .rev()
            .take_while(|e| e.frame == frame)
            .filter(|e| e.message.starts_with("Tick "))
            .count();
        let group = world
            .actor(me)
            .map_or(crate::TickGroup::PrePhysics, |a| a.tick_group);
        world.log(format!(
            "Tick {} {} {n}",
            world.actor_name(me),
            group.name()
        ));
        self.ticks += 1;
        if self.spawn_on > 0 && self.ticks == self.spawn_on {
            let group =
                crate::TickGroup::parse(&self.spawn_group).unwrap_or(crate::TickGroup::PrePhysics);
            let at = world.world_transform(me);
            if let Ok(child) = world.spawn("TickProbe", at, Some(&self.spawn_name)) {
                if let Some(a) = world.actor_mut(child) {
                    a.tick_group = group;
                }
            }
        }
        if self.prereq_on > 0 && self.ticks == self.prereq_on {
            if let Some(other) = world.find_actor(&self.prereq_name) {
                world.add_tick_prerequisite_actor(me, other);
            }
        }
    }
    crate::properties! {
        "SpawnOn" => spawn_on, "SpawnName" => spawn_name, "SpawnGroup" => spawn_group,
        "PrereqOn" => prereq_on, "PrereqName" => prereq_name
    }
}
