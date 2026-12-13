//! The game logic of the second sample game, `examples/arena.ues`: a
//! third-person shooter in a walled arena that puts the engine's newer systems
//! together. The scene gives the geometry, the navmesh (with a costly mud
//! area, a ramp of triangles and a jump-down link), the enemies' blackboard and
//! behaviour tree, the enemies and the rules' settings; this file gives:
//!
//! - `ArenaMode` (a `GameMode`, with match flow): its player's pawn is an
//!   `ArenaHero` at the `PlayerStart`; the match ends when the score reaches
//!   `ScoreToWin`, the clock (`AGameState::ElapsedTime`) reaches `TimeLimit`,
//!   or the player has no lives left. As a player restarts it is given the
//!   default input and `IA_Fire` (left mouse button or F).
//! - `ArenaGame` (`ScoreToWin`, `TimeLimit`, `Lives`, `PlayerRespawnDelay`,
//!   `EnemyRespawnDelay`): the lives left, respawning, and the HUD text.
//! - `ArenaHero` (`Health`, `Damage`, `FireInterval`, `BoltSpeed`): a
//!   character with a capsule, a spring-arm camera turned by the mouse, and a
//!   gun: while `IA_Fire` triggers it fires `ArenaBolt`s along the control
//!   rotation, each shot a noise enemies can hear (`ReportNoiseEvent`).
//! - `ArenaBolt` (`Damage`): point damage (`ApplyPointDamage`) to the first
//!   living pawn it touches; walls stop it.
//! - `ArenaEnemy` (`Health`, `Patrol`, `AttackDamage`, `AttackRange`,
//!   `WalkSpeed`, `Tree`, `SightRadius`, `HearingRange`): an AI character with
//!   sight and hearing that runs the scene's behaviour tree (`Tree`, by
//!   default `EnemyTree`): patrol, chase what it sees, attack in range,
//!   search where it last saw or heard the player. Its perception events
//!   write its blackboard; the tree's Rust tasks and service are
//!   `ArenaRange`, `ArenaAttack`, `ArenaForget` and `ArenaNextPatrol`.
//!
//! Health is kept by each pawn's `take_damage`; a pawn that dies is tagged
//! `State.Dead` and destroyed after a moment; the player's score is its
//! `PlayerState`'s. Enemies that see or hear the player are tagged
//! `Enemy.Alerted`.

use unrealrs_core::{Rotator, Transform, Value, Vector};
use unrealrs_engine::blackboard::{BlackboardComponent, BlackboardValue};
use unrealrs_engine::bt::{BTContext, BTService, BTTask, NodeResult};
use unrealrs_engine::framework::{self, GameStateBase};
use unrealrs_engine::input::{Accumulation, InputAction, InputValueType, KeyMapping};
use unrealrs_engine::perception::{
    AIPerceptionComponent, HearingConfig, Sense, SightConfig, Stimulus,
};
use unrealrs_engine::{
    ai, bt, damage, properties, ActorId, Behavior, CameraComponent, CharacterMovementComponent,
    CollisionResponse, DamageEvent, DamageHit, DamageType, GameModeBase, GameModeRules,
    GameplayTag, MatchState, PlayerController, PlayerState, ProjectileMovementComponent,
    ShapeComponent, SpringArmComponent, TriggerEvent, World,
};

/// The gameplay tags the game uses.
pub const DEAD: &str = "State.Dead";
pub const ALERTED: &str = "Enemy.Alerted";

/// Registers the game's classes and the behaviour tree tasks and service.
pub fn register(world: &mut World) {
    world.register_class("ArenaMode", Some("GameMode"), || {
        Box::new(GameModeBase::with_rules(true, ArenaRules))
    });
    world.register_class("ArenaGame", Some("Info"), || Box::new(ArenaGame::default()));
    world.register_class("ArenaHero", Some("Pawn"), || Box::new(ArenaHero::default()));
    world.register_class("ArenaEnemy", Some("Pawn"), || {
        Box::new(ArenaEnemy::default())
    });
    world.register_class(
        "ArenaBolt",
        Some("Actor"),
        || Box::new(ArenaBolt::default()),
    );
    world.ai.register_task("ArenaAttack", || Box::new(Attack));
    world.ai.register_task("ArenaForget", || Box::new(Forget));
    world
        .ai
        .register_task("ArenaNextPatrol", || Box::new(NextPatrol));
    world.ai.register_service("ArenaRange", || Box::new(Range));
}

// ---- helpers ----------------------------------------------------------------

/// A gameplay tag, registered on first use.
fn tag(world: &mut World, name: &str) -> GameplayTag {
    match world.gameplay_tag_registry.request(name) {
        Some(t) => t,
        None => world
            .gameplay_tag_registry
            .register(name)
            .expect("a valid tag name"),
    }
}

fn has_tag(world: &mut World, id: ActorId, name: &str) -> bool {
    let t = tag(world, name);
    world.actor(id).is_some_and(|a| a.gameplay_tags.has_tag(&t))
}

fn set_tag(world: &mut World, id: ActorId, name: &str, on: bool) {
    let t = tag(world, name);
    if let Some(actor) = world.actor_mut(id) {
        if on {
            actor.gameplay_tags.add_tag(t);
        } else {
            actor.gameplay_tags.remove_tag(&t);
        }
    }
}

/// Alive: valid and not tagged `State.Dead`.
fn alive(world: &mut World, id: ActorId) -> bool {
    world.is_valid(id) && !has_tag(world, id, DEAD)
}

/// The first player controller.
fn player_controller(world: &World) -> Option<ActorId> {
    world.player_controllers().first().copied()
}

/// The player's pawn, if it has one.
pub fn player_pawn(world: &World) -> Option<ActorId> {
    let pc = player_controller(world)?;
    world
        .behavior::<PlayerController>(pc)?
        .pawn
        .filter(|&p| world.is_valid(p))
}

/// The player's score (its `PlayerState`'s).
pub fn player_score(world: &World) -> f64 {
    player_controller(world)
        .and_then(|pc| framework::player_state_of(world, pc))
        .and_then(|ps| world.behavior::<PlayerState>(ps))
        .map_or(0.0, |s| s.score)
}

/// The match state, from the game state.
pub fn match_state(world: &World) -> MatchState {
    framework::game_state(world)
        .and_then(|gs| world.behavior::<GameStateBase>(gs))
        .map_or(MatchState::EnteringMap, |s| s.match_state)
}

fn in_progress(world: &World) -> bool {
    match_state(world) == MatchState::InProgress
}

/// The rules actor.
fn game(world: &World) -> Option<&ArenaGame> {
    let id = *world.actors_of_class("ArenaGame").first()?;
    world.behavior::<ArenaGame>(id)
}

fn game_mut(world: &mut World) -> Option<&mut ArenaGame> {
    let id = *world.actors_of_class("ArenaGame").first()?;
    world.behavior_mut::<ArenaGame>(id)
}

fn forward(r: Rotator) -> Vector {
    let (p, y) = (r.pitch.to_radians(), r.yaw.to_radians());
    Vector::new(p.cos() * y.cos(), p.cos() * y.sin(), p.sin())
}

fn flat_distance(a: Vector, b: Vector) -> f64 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
}

/// `x,y,z;x,y,z;...` as points (bad ones are left out).
fn parse_points(text: &str) -> Vec<Vector> {
    text.split(';')
        .filter_map(|p| Vector::parse(p.trim()))
        .collect()
}

fn set_bb(world: &mut World, pawn: ActorId, key: &str, value: BlackboardValue) {
    if let Some(bb) = world.component_mut::<BlackboardComponent>(pawn) {
        let _ = bb.set_value(key, value);
    }
}

fn bb(world: &World, pawn: ActorId, key: &str) -> Option<BlackboardValue> {
    world
        .component::<BlackboardComponent>(pawn)?
        .value(key)
        .cloned()
}

// ---- the game mode -------------------------------------------------------

/// `ArenaMode`'s rules.
pub struct ArenaRules;

impl GameModeRules for ArenaRules {
    fn default_pawn_class_for_controller(
        &mut self,
        _mode: &mut GameModeBase,
        _me: ActorId,
        _world: &mut World,
        _controller: ActorId,
    ) -> String {
        "ArenaHero".into()
    }

    fn ready_to_end_match(
        &mut self,
        _mode: &mut GameModeBase,
        _me: ActorId,
        world: &mut World,
    ) -> bool {
        let Some(g) = game(world) else { return false };
        let elapsed = framework::game_state(world)
            .and_then(|gs| world.behavior::<GameStateBase>(gs))
            .map_or(0, |s| s.elapsed_time);
        player_score(world) >= g.score_to_win as f64
            || f64::from(elapsed) >= g.time_limit
            || (g.lives_left <= 0 && player_pawn(world).is_none())
    }

    fn on_match_state_set(
        &mut self,
        _mode: &mut GameModeBase,
        _me: ActorId,
        world: &mut World,
        state: MatchState,
    ) {
        if state != MatchState::WaitingPostMatch {
            return;
        }
        // The match is over: enemies stand down.
        for enemy in world.actors_of_class("ArenaEnemy") {
            bt::stop_behavior_tree(world, enemy);
            ai::stop_movement(world, enemy);
        }
        let score = player_score(world);
        let outcome = match game(world) {
            Some(g) if score >= g.score_to_win as f64 => Outcome::Victory,
            Some(g) if g.lives_left <= 0 => Outcome::Defeat,
            _ => Outcome::TimeUp,
        };
        if let Some(g) = game_mut(world) {
            g.outcome = Some(outcome);
        }
        world.log(format!("ArenaOver {} score={score}", outcome.name()));
    }

    fn on_restart_player(
        &mut self,
        _mode: &mut GameModeBase,
        _me: ActorId,
        world: &mut World,
        controller: ActorId,
    ) {
        install_input(world, controller);
    }
}

/// The default input (WASD, mouse, Space, C) and `IA_Fire` on the left mouse
/// button and F, in `IMC_Arena` (priority 1).
pub fn install_input(world: &mut World, pc: ActorId) {
    let has = world
        .behavior::<PlayerController>(pc)
        .is_some_and(|c| c.input.contexts.iter().any(|(n, _)| n == "IMC_Arena"));
    if has {
        return;
    }
    unrealrs_engine::input::install_defaults(world, pc);
    world.input_assets.define_action(InputAction {
        name: "IA_Fire".into(),
        value_type: InputValueType::Bool,
        accumulation: Accumulation::TakeHighestAbsoluteValue,
    });
    if world.input_assets.context("IMC_Arena").is_none() {
        for key in ["LeftMouseButton", "F"] {
            world.input_assets.map_key(
                "IMC_Arena",
                KeyMapping {
                    key: key.into(),
                    action: "IA_Fire".into(),
                    modifiers: Vec::new(),
                    triggers: Vec::new(),
                },
            );
        }
    }
    if let Some(c) = world.behavior_mut::<PlayerController>(pc) {
        c.input.add_context("IMC_Arena", 1);
    }
}

/// How a match ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Victory,
    Defeat,
    TimeUp,
}

impl Outcome {
    fn name(self) -> &'static str {
        match self {
            Outcome::Victory => "Victory",
            Outcome::Defeat => "Defeat",
            Outcome::TimeUp => "TimeUp",
        }
    }
}

// ---- the rules actor -----------------------------------------------------

/// Settings, lives and the HUD.
pub struct ArenaGame {
    pub score_to_win: i64,
    /// s of match time.
    pub time_limit: f64,
    pub lives: i64,
    pub player_respawn_delay: f64,
    pub enemy_respawn_delay: f64,
    pub lives_left: i64,
    pub outcome: Option<Outcome>,
    started: bool,
}

impl Default for ArenaGame {
    fn default() -> Self {
        Self {
            score_to_win: 5,
            time_limit: 180.0,
            lives: 3,
            player_respawn_delay: 2.0,
            enemy_respawn_delay: 6.0,
            lives_left: 3,
            outcome: None,
            started: false,
        }
    }
}

impl ArenaGame {
    fn hud(&self, world: &World) -> String {
        let health = player_pawn(world)
            .and_then(|p| world.behavior::<ArenaHero>(p))
            .filter(|h| !h.dead)
            .map_or(0.0, |h| h.health);
        let elapsed = framework::game_state(world)
            .and_then(|gs| world.behavior::<GameStateBase>(gs))
            .map_or(0, |s| s.elapsed_time);
        let left = (self.time_limit - f64::from(elapsed)).max(0.0) as i64;
        let enemies = world
            .actors_of_class("ArenaEnemy")
            .into_iter()
            .filter(|&e| world.behavior::<ArenaEnemy>(e).is_some_and(|x| !x.dead))
            .count();
        let mut text = format!(
            "Health {health:.0}    Lives {}    Score {}/{}    Time {}:{:02}    Enemies {enemies}    [{}]",
            self.lives_left.max(0),
            player_score(world),
            self.score_to_win,
            left / 60,
            left % 60,
            match_state(world).name()
        );
        match self.outcome {
            Some(Outcome::Victory) => text.push_str("\nVictory - the arena is yours!"),
            Some(Outcome::Defeat) => text.push_str("\nDefeat - no lives left"),
            Some(Outcome::TimeUp) => text.push_str("\nTime's up!"),
            None if in_progress(world) && player_pawn(world).is_none() && self.lives_left > 0 => {
                text.push_str("\nYou died - respawning...")
            }
            None => {}
        }
        text
    }
}

impl Behavior for ArenaGame {
    fn construct(&mut self, _me: ActorId, world: &mut World) {
        tag(world, DEAD);
        tag(world, ALERTED);
    }

    fn tick(&mut self, _me: ActorId, world: &mut World, _dt: f64) {
        if !self.started {
            self.started = true;
            self.lives_left = self.lives;
        }
        world.hud = self.hud(world);
    }

    fn properties(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("ScoreToWin", Value::Int(self.score_to_win)),
            ("TimeLimit", Value::Float(self.time_limit)),
            ("Lives", Value::Int(self.lives)),
            (
                "PlayerRespawnDelay",
                Value::Float(self.player_respawn_delay),
            ),
            ("EnemyRespawnDelay", Value::Float(self.enemy_respawn_delay)),
            ("LivesLeft", Value::Int(self.lives_left)),
            (
                "Outcome",
                Value::Str(self.outcome.map_or("None", Outcome::name).into()),
            ),
        ]
    }

    fn set_property(&mut self, name: &str, value: &Value) -> bool {
        let Some(v) = value.as_f64() else {
            return false;
        };
        match name.to_ascii_lowercase().as_str() {
            "scoretowin" if v >= 1.0 => self.score_to_win = v as i64,
            "timelimit" if v > 0.0 => self.time_limit = v,
            "lives" if v >= 1.0 => {
                self.lives = v as i64;
                self.lives_left = self.lives;
            }
            "playerrespawndelay" if v >= 0.0 => self.player_respawn_delay = v,
            "enemyrespawndelay" if v >= 0.0 => self.enemy_respawn_delay = v,
            _ => return false,
        }
        true
    }
}

// ---- the player's character ------------------------------------------------

/// The player's character.
pub struct ArenaHero {
    pub health: f64,
    pub damage: f64,
    /// s between shots while firing.
    pub fire_interval: f64,
    /// cm/s.
    pub bolt_speed: f64,
    pub dead: bool,
    cooldown: f64,
    pub shots: i64,
}

impl Default for ArenaHero {
    fn default() -> Self {
        Self {
            health: 100.0,
            damage: 34.0,
            fire_interval: 0.25,
            bolt_speed: 3000.0,
            dead: false,
            cooldown: 0.0,
            shots: 0,
        }
    }
}

impl ArenaHero {
    fn fire(&mut self, me: ActorId, world: &mut World, aim: Rotator) {
        self.shots += 1;
        self.cooldown = self.fire_interval;
        let direction = forward(aim);
        let muzzle = world.location(me) + Vector::new(0.0, 0.0, 40.0) + direction * 70.0;
        let (damage, speed) = (self.damage, self.bolt_speed);
        let spawned = world.spawn_deferred(
            "ArenaBolt",
            Transform::from_location(muzzle),
            None,
            |w, bolt| {
                if let Some(b) = w.behavior_mut::<ArenaBolt>(bolt) {
                    b.damage = damage;
                    b.instigator = Some(me);
                    b.direction = direction;
                }
                w.add_component(
                    bolt,
                    ShapeComponent::sphere(10.0).with_response(CollisionResponse::Overlap),
                );
                let mut movement = ProjectileMovementComponent::new(direction * speed);
                movement.gravity_scale = 0.0;
                w.add_component(bolt, movement);
                if let Some(a) = w.actor_mut(bolt) {
                    a.life_span = 1.5;
                    a.tags.push("color:ffe080".into());
                }
            },
        );
        if spawned.is_ok() {
            // A gunshot is heard (`ReportNoiseEvent`).
            unrealrs_engine::perception::report_noise_event(
                world,
                unrealrs_engine::perception::NoiseEvent {
                    location: muzzle,
                    loudness: 1.0,
                    instigator: Some(me),
                    max_range: 0.0,
                    tag: "Shot".into(),
                },
            );
        }
    }

    fn die(&mut self, me: ActorId, world: &mut World) {
        self.dead = true;
        set_tag(world, me, DEAD, true);
        world.log(format!("ArenaDeath {}", world.actor_name(me)));
        let delay = game(world).map_or(2.0, |g| g.player_respawn_delay);
        let lives_left = match game_mut(world) {
            Some(g) => {
                g.lives_left -= 1;
                g.lives_left
            }
            None => 0,
        };
        if let Some(m) = world.component_mut::<CharacterMovementComponent>(me) {
            m.walk_input = Vector::ZERO;
        }
        // The player watches its body until it respawns.
        if let Some(pc) = world.player_controller_of(me) {
            if let Some(c) = world.behavior_mut::<PlayerController>(pc) {
                c.set_view_target(me, 0.0);
            }
            framework::unpossess(world, pc);
            if lives_left > 0 {
                world.set_timer(None, delay, false, move |w| {
                    if in_progress(w) {
                        framework::with_game_mode(w, |mode, gm, w| mode.restart_player(gm, w, pc));
                    }
                });
            }
        }
        if let Some(a) = world.actor_mut(me) {
            a.life_span = delay.max(0.1);
        }
    }
}

impl Behavior for ArenaHero {
    fn construct(&mut self, me: ActorId, world: &mut World) {
        world.add_component(
            me,
            ShapeComponent::capsule(34.0, 88.0).with_response(CollisionResponse::Block),
        );
        world.add_component(me, CharacterMovementComponent::default());
        let mut arm = SpringArmComponent::default();
        arm.relative.translation = Vector::new(0.0, 0.0, 60.0);
        arm.target_arm_length = 380.0;
        arm.socket_offset = Vector::new(0.0, 50.0, 30.0);
        arm.use_pawn_control_rotation = true;
        if world.has_begun_play() {
            arm.update(world, me, 0.0);
        }
        world.add_component(me, arm);
        world.add_component(me, CameraComponent::default());
    }

    fn tick(&mut self, me: ActorId, world: &mut World, dt: f64) {
        self.cooldown = (self.cooldown - dt).max(0.0);
        if self.dead || !in_progress(world) {
            return;
        }
        let Some(pc) = world.player_controller_of(me) else {
            return;
        };
        let Some(controller) = world.behavior::<PlayerController>(pc) else {
            return;
        };
        let firing = controller.input.fired("IA_Fire", TriggerEvent::Triggered);
        let aim = controller.control_rotation;
        if firing && self.cooldown <= 1e-9 {
            self.fire(me, world, aim);
        }
    }

    fn take_damage(
        &mut self,
        me: ActorId,
        damage: f64,
        _event: &DamageEvent,
        _instigator: Option<ActorId>,
        _causer: Option<ActorId>,
        world: &mut World,
    ) {
        if self.dead {
            return;
        }
        self.health = (self.health - damage).max(0.0);
        if self.health <= 0.0 {
            self.die(me, world);
        }
    }

    properties! {
        "Health" => health, "Damage" => damage, "FireInterval" => fire_interval,
        "BoltSpeed" => bolt_speed, "Shots" => shots
    }
}

// ---- the bolt ----------------------------------------------------------------

/// A shot: damages the first living pawn it touches, other than its shooter.
#[derive(Default)]
pub struct ArenaBolt {
    pub damage: f64,
    pub instigator: Option<ActorId>,
    pub direction: Vector,
}

impl Behavior for ArenaBolt {
    fn begin_overlap(&mut self, me: ActorId, other: ActorId, world: &mut World) {
        if world.actor(me).is_none() || Some(other) == self.instigator {
            return;
        }
        if world
            .component::<CharacterMovementComponent>(other)
            .is_some()
        {
            if !alive(world, other) {
                return;
            }
            let at = world.location(me);
            let hit = DamageHit {
                actor: other,
                location: at,
                impact_point: at,
                normal: -self.direction,
            };
            damage::apply_point_damage(
                world,
                other,
                self.damage,
                self.direction,
                hit,
                self.instigator.filter(|&i| world.is_valid(i)),
                Some(me),
                &DamageType::default(),
            );
            world.destroy(me);
        } else if world
            .component::<ShapeComponent>(other)
            .is_some_and(|s| s.response == CollisionResponse::Block)
        {
            world.destroy(me);
        }
    }

    properties! { "Damage" => damage }
}

// ---- the enemies -------------------------------------------------------------

/// An enemy: an AI character with sight and hearing, running a behaviour tree.
pub struct ArenaEnemy {
    pub health: f64,
    pub max_health: f64,
    /// Patrol points, `x,y,z;x,y,z;...`; empty: stand guard where it spawned.
    pub patrol: String,
    pub attack_damage: f64,
    /// cm, centre to centre in the ground plane.
    pub attack_range: f64,
    pub walk_speed: f64,
    pub tree: String,
    pub sight_radius: f64,
    pub hearing_range: f64,
    pub dead: bool,
    next_point: usize,
    home: Option<Transform>,
}

impl Default for ArenaEnemy {
    fn default() -> Self {
        Self {
            health: 100.0,
            max_health: 100.0,
            patrol: String::new(),
            attack_damage: 20.0,
            attack_range: 150.0,
            walk_speed: 380.0,
            tree: "EnemyTree".into(),
            sight_radius: 1500.0,
            hearing_range: 1200.0,
            dead: false,
            next_point: 0,
            home: None,
        }
    }
}

impl ArenaEnemy {
    /// The settings a respawned enemy starts with.
    fn respawn_copy(&self) -> ArenaEnemy {
        ArenaEnemy {
            health: self.max_health,
            max_health: self.max_health,
            patrol: self.patrol.clone(),
            attack_damage: self.attack_damage,
            attack_range: self.attack_range,
            walk_speed: self.walk_speed,
            tree: self.tree.clone(),
            sight_radius: self.sight_radius,
            hearing_range: self.hearing_range,
            ..ArenaEnemy::default()
        }
    }

    fn die(&mut self, me: ActorId, world: &mut World, instigator: Option<ActorId>) {
        self.dead = true;
        set_tag(world, me, DEAD, true);
        set_tag(world, me, ALERTED, false);
        bt::stop_behavior_tree(world, me);
        ai::stop_movement(world, me);
        if let Some(ps) = instigator.and_then(|i| framework::player_state_of(world, i)) {
            if let Some(s) = world.behavior_mut::<PlayerState>(ps) {
                s.score += 1.0;
            }
        }
        world.log(format!(
            "ArenaKill {} by {}",
            world.actor_name(me),
            instigator.map_or("None".into(), |i| world.actor_name(i))
        ));
        if let Some(a) = world.actor_mut(me) {
            a.life_span = 1.0;
        }
        // Another takes its place after a while, if the match goes on.
        let delay = game(world).map_or(6.0, |g| g.enemy_respawn_delay);
        let name = world.actor_name(me);
        let home = self.home.unwrap_or_else(|| world.world_transform(me));
        let copy = self.respawn_copy();
        let mut copy = Some(copy);
        world.set_timer(None, delay, false, move |w| {
            let Some(copy) = copy.take() else { return };
            if !in_progress(w) {
                return;
            }
            let spawned = w.spawn_deferred("ArenaEnemy", home, Some(&name), move |w, id| {
                if let Some(e) = w.behavior_mut::<ArenaEnemy>(id) {
                    *e = copy;
                }
            });
            if let Ok(id) = spawned {
                w.log(format!("ArenaRespawn {}", w.actor_name(id)));
            }
        });
    }
}

impl Behavior for ArenaEnemy {
    fn construct(&mut self, me: ActorId, world: &mut World) {
        world.add_component(
            me,
            ShapeComponent::capsule(34.0, 88.0).with_response(CollisionResponse::Block),
        );
        world.add_component(me, CharacterMovementComponent::default());
        let _ = ai::possess(world, me);
        if let Some(a) = world.actor_mut(me) {
            a.tags.push("color:c04040".into());
        }
    }

    fn begin_play(&mut self, me: ActorId, world: &mut World) {
        self.home = Some(world.world_transform(me));
        if let Some(m) = world.component_mut::<CharacterMovementComponent>(me) {
            m.max_walk_speed = self.walk_speed;
        }
        let mut perception = AIPerceptionComponent::default();
        perception.sight = Some(SightConfig {
            sight_radius: self.sight_radius,
            lose_sight_radius: self.sight_radius + 300.0,
            peripheral_vision_angle: 60.0,
            ..SightConfig::default()
        });
        perception.hearing = Some(HearingConfig {
            hearing_range: self.hearing_range,
            max_age: 0.0,
            ..HearingConfig::default()
        });
        world.add_component(me, perception);
        match world.ai.tree(&self.tree) {
            Some(tree) => {
                // Each enemy its own seed (from its name), so runs repeat.
                let seed = world
                    .actor_name(me)
                    .bytes()
                    .fold(1u64, |h, b| h.wrapping_mul(31).wrapping_add(u64::from(b)));
                if let Err(e) = bt::run_behavior_tree(world, me, tree, seed) {
                    world.log(format!("ArenaEnemy {}: {e}", world.actor_name(me)));
                }
            }
            None => world.log(format!(
                "ArenaEnemy {}: no tree '{}'",
                world.actor_name(me),
                self.tree
            )),
        }
    }

    fn take_damage(
        &mut self,
        me: ActorId,
        damage: f64,
        _event: &DamageEvent,
        instigator: Option<ActorId>,
        _causer: Option<ActorId>,
        world: &mut World,
    ) {
        if self.dead {
            return;
        }
        self.health = (self.health - damage).max(0.0);
        if self.health <= 0.0 {
            self.die(me, world, instigator);
            return;
        }
        // Shot: it knows where from.
        if let Some(i) = instigator.filter(|&i| world.is_valid(i)) {
            let unseen = !bb(world, me, "Target").is_some_and(|v| v.is_set());
            if unseen {
                let at = world.location(i);
                set_bb(world, me, "LastKnown", BlackboardValue::Vector(Some(at)));
                set_tag(world, me, ALERTED, true);
            }
        }
    }

    fn target_perception_updated(&mut self, me: ActorId, stimulus: &Stimulus, world: &mut World) {
        let target = stimulus.target;
        if self.dead || world.player_controller_of(target).is_none() || !alive(world, target) {
            return;
        }
        match (stimulus.sense, stimulus.sensed) {
            (Sense::Sight, true) => {
                set_bb(world, me, "Target", BlackboardValue::Object(Some(target)));
                set_bb(
                    world,
                    me,
                    "LastKnown",
                    BlackboardValue::Vector(Some(stimulus.location)),
                );
                set_tag(world, me, ALERTED, true);
            }
            (Sense::Sight, false) => {
                set_bb(world, me, "Target", BlackboardValue::Object(None));
                set_bb(
                    world,
                    me,
                    "LastKnown",
                    BlackboardValue::Vector(Some(stimulus.location)),
                );
            }
            (Sense::Hearing, true) => {
                let seen = bb(world, me, "Target").is_some_and(|v| v.is_set());
                if !seen {
                    set_bb(
                        world,
                        me,
                        "LastKnown",
                        BlackboardValue::Vector(Some(stimulus.location)),
                    );
                    set_tag(world, me, ALERTED, true);
                }
            }
            // The arena's enemies have no damage or touch senses.
            (Sense::Hearing, false) | (Sense::Damage, _) | (Sense::Touch, _) => {}
        }
    }

    properties! {
        "Health" => health, "MaxHealth" => max_health, "Patrol" => patrol,
        "AttackDamage" => attack_damage, "AttackRange" => attack_range,
        "WalkSpeed" => walk_speed, "Tree" => tree, "SightRadius" => sight_radius,
        "HearingRange" => hearing_range
    }
}

// ---- behaviour tree tasks and service ------------------------------------------

/// Service: drops a dead or vanished `Target` (and where it was), and keeps
/// `InRange` (the target within `AttackRange`).
struct Range;

impl BTService for Range {
    fn tick(&mut self, cx: &mut BTContext, _elapsed: f64) {
        let pawn = cx.pawn;
        let target = match cx.value("Target") {
            Some(BlackboardValue::Object(Some(t))) => Some(t),
            _ => None,
        };
        let live = target.filter(|&t| alive(cx.world, t));
        if target.is_some() && live.is_none() {
            set_bb(cx.world, pawn, "Target", BlackboardValue::Object(None));
            set_bb(cx.world, pawn, "LastKnown", BlackboardValue::Vector(None));
            set_tag(cx.world, pawn, ALERTED, false);
        }
        let range = cx
            .world
            .behavior::<ArenaEnemy>(pawn)
            .map_or(150.0, |e| e.attack_range);
        let in_range = live
            .is_some_and(|t| flat_distance(cx.world.location(pawn), cx.world.location(t)) <= range);
        set_bb(cx.world, pawn, "InRange", BlackboardValue::Bool(in_range));
    }
}

/// Task: hits the target if it is in reach.
struct Attack;

impl BTTask for Attack {
    fn execute(&mut self, cx: &mut BTContext) -> NodeResult {
        let pawn = cx.pawn;
        let Some(BlackboardValue::Object(Some(target))) = cx.value("Target") else {
            return NodeResult::Failed;
        };
        let (range, amount) = cx
            .world
            .behavior::<ArenaEnemy>(pawn)
            .map_or((150.0, 20.0), |e| (e.attack_range, e.attack_damage));
        if !alive(cx.world, target)
            || flat_distance(cx.world.location(pawn), cx.world.location(target)) > range * 1.25
        {
            return NodeResult::Failed;
        }
        cx.log(format!(
            "ArenaAttack {} {}",
            cx.world.actor_name(pawn),
            cx.world.actor_name(target)
        ));
        damage::apply_damage(
            cx.world,
            target,
            amount,
            Some(pawn),
            Some(pawn),
            &DamageType::default(),
        );
        NodeResult::Succeeded
    }
}

/// Task: gives up the search.
struct Forget;

impl BTTask for Forget {
    fn execute(&mut self, cx: &mut BTContext) -> NodeResult {
        let pawn = cx.pawn;
        set_bb(cx.world, pawn, "LastKnown", BlackboardValue::Vector(None));
        set_tag(cx.world, pawn, ALERTED, false);
        NodeResult::Succeeded
    }
}

/// Task: sets `PatrolPoint` to the next patrol point (or home).
struct NextPatrol;

impl BTTask for NextPatrol {
    fn execute(&mut self, cx: &mut BTContext) -> NodeResult {
        let pawn = cx.pawn;
        let here = cx.world.location(pawn);
        let Some(enemy) = cx.world.behavior_mut::<ArenaEnemy>(pawn) else {
            return NodeResult::Failed;
        };
        let points = parse_points(&enemy.patrol);
        let point = if points.is_empty() {
            enemy.home.map_or(here, |h| h.translation)
        } else {
            let p = points[enemy.next_point % points.len()];
            enemy.next_point = (enemy.next_point + 1) % points.len();
            p
        };
        set_bb(
            cx.world,
            pawn,
            "PatrolPoint",
            BlackboardValue::Vector(Some(point)),
        );
        NodeResult::Succeeded
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unrealrs_engine::script::Session;

    fn scene() -> Session {
        let mut s = Session::new(crate::make_world);
        let source = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/arena.ues"
        ))
        .unwrap();
        let (_, error) = s.run_script(&source);
        assert_eq!(error, None);
        run(&mut s, "run 1");
        s
    }

    fn run(s: &mut Session, lines: &str) {
        for line in lines.lines() {
            s.exec_line(line).unwrap();
        }
    }

    fn hero(s: &Session) -> ActorId {
        player_pawn(&s.world).expect("the player has a pawn")
    }

    fn rules(s: &Session) -> &ArenaGame {
        game(&s.world).unwrap()
    }

    fn set_rule(s: &mut Session, name: &str, v: f64) {
        let id = s.world.find_actor("Rules").unwrap();
        assert!(s.world.set_property(id, name, &Value::Float(v)));
    }

    /// Whether an event with this text was logged.
    fn logged(s: &Session, text: &str) -> bool {
        s.world.events.iter().any(|e| e.message.contains(text))
    }

    /// Puts the hero at `at`, looking along `yaw`.
    fn place_hero(s: &mut Session, at: Vector, yaw: f64) {
        let h = hero(s);
        s.world.set_world_transform(
            h,
            Transform::new(Rotator::new(0.0, yaw, 0.0), at, Vector::ONE),
        );
        aim(s, Rotator::new(0.0, yaw, 0.0));
    }

    fn aim(s: &mut Session, r: Rotator) {
        let pc = s.world.player_controllers()[0];
        s.world
            .behavior_mut::<PlayerController>(pc)
            .unwrap()
            .control_rotation = r;
    }

    /// Steps `frames` frames, aiming the player's control rotation at `target`
    /// before each (as a player tracking it with the mouse would).
    fn track(s: &mut Session, target: &str, frames: u32) {
        for _ in 0..frames {
            if let (Some(t), Some(h)) = (s.world.find_actor(target), player_pawn(&s.world)) {
                let d = s.world.location(t) - (s.world.location(h) + Vector::new(0.0, 0.0, 40.0));
                let yaw = d.y.atan2(d.x).to_degrees();
                let pitch = d.z.atan2((d.x * d.x + d.y * d.y).sqrt()).to_degrees();
                aim(s, Rotator::new(pitch, yaw, 0.0));
            }
            run(s, "run 1");
        }
    }

    fn near(s: &Session, name: &str, offset: Vector) -> Vector {
        let id = s.world.find_actor(name).unwrap();
        let at = s.world.location(id);
        Vector::new(at.x + offset.x, at.y + offset.y, 92.15)
    }

    #[test]
    fn the_match_starts_with_the_player_at_the_start_and_the_enemies_patrolling() {
        let mut s = scene();
        assert_eq!(match_state(&s.world), MatchState::InProgress);
        let at = s.world.location(hero(&s));
        assert!(
            Vector::dist(at, Vector::new(-1600.0, 0.0, 92.0)) < 5.0,
            "{at:?}"
        );
        let grunt = s.world.find_actor("Grunt1").unwrap();
        let before = s.world.location(grunt);
        run(&mut s, "run 120");
        assert!(Vector::dist(before, s.world.location(grunt)) > 100.0);
        assert!(logged(&s, "BTActive Grunt1 Walk"));
        assert!(s.world.hud.starts_with("Health 100"), "{}", s.world.hud);
        assert!(s.world.hud.contains("[InProgress]"), "{}", s.world.hud);
    }

    #[test]
    fn walking_and_firing_take_the_players_input() {
        let mut s = scene();
        let h = hero(&s);
        let start = s.world.location(h);
        run(&mut s, "press ArenaHero_0 W\nrun 30\nrelease ArenaHero_0 W");
        assert!(s.world.location(h).x > start.x + 100.0);
        run(
            &mut s,
            "press ArenaHero_0 LeftMouseButton\nrun 31\nrelease ArenaHero_0 LeftMouseButton\nrun 1",
        );
        let shots = s.world.behavior::<ArenaHero>(h).unwrap().shots;
        assert_eq!(shots, 3, "a shot every 0.25 s over 31 frames");
        assert!(!s.world.actors_of_class("ArenaBolt").is_empty());
    }

    #[test]
    fn an_enemy_that_sees_the_player_chases_and_attacks() {
        let mut s = scene();
        // In front of Grunt1, which looks west as it waits at its first
        // patrol point.
        let at = near(&s, "Grunt1", Vector::new(-900.0, 0.0, 0.0));
        place_hero(&mut s, at, 0.0);
        let grunt = s.world.find_actor("Grunt1").unwrap();
        run(&mut s, "run 30");
        assert!(logged(
            &s,
            "TargetPerceptionUpdated Grunt1 ArenaHero_0 Sight Sensed"
        ));
        assert!(has_tag(&mut s.world, grunt, ALERTED));
        run(&mut s, "run 30");
        assert!(logged(&s, "BTActive Grunt1 Chase"));
        let h = hero(&s);
        let gap = flat_distance(s.world.location(grunt), s.world.location(h));
        assert!(gap < 700.0, "{gap}");
        run(&mut s, "run 120");
        assert!(logged(&s, "ArenaAttack Grunt1 ArenaHero_0"));
        assert!(s.world.behavior::<ArenaHero>(h).unwrap().health < 100.0);
        assert!(logged(&s, "TakeAnyDamage ArenaHero_0 20 Grunt1 Grunt1"));
    }

    #[test]
    fn the_player_kills_an_enemy_the_score_rises_and_it_respawns() {
        let mut s = scene();
        let at = near(&s, "Grunt1", Vector::new(-600.0, 0.0, 0.0));
        place_hero(&mut s, at, 0.0);
        run(&mut s, "press ArenaHero_0 F");
        track(&mut s, "Grunt1", 90);
        assert!(logged(&s, "TakePointDamage Grunt1 34"));
        assert!(logged(&s, "ArenaKill Grunt1 by ArenaHero_0"));
        assert_eq!(player_score(&s.world), 1.0);
        assert!(s.world.hud.contains("Score 1/5"), "{}", s.world.hud);
        run(&mut s, "release ArenaHero_0 F\nrun 90");
        assert!(s.world.find_actor("Grunt1").is_none(), "the body is gone");
        run(&mut s, "run 330");
        assert!(logged(&s, "ArenaRespawn Grunt1"));
        let grunt = s.world.find_actor("Grunt1").unwrap();
        let e = s.world.behavior::<ArenaEnemy>(grunt).unwrap();
        assert_eq!((e.health, e.dead), (100.0, false));
        assert!(!has_tag(&mut s.world, grunt, DEAD));
    }

    #[test]
    fn the_player_dies_and_respawns_at_the_player_start() {
        let mut s = scene();
        let at = near(&s, "Grunt1", Vector::new(0.0, 400.0, 0.0));
        place_hero(&mut s, at, -90.0);
        let first = hero(&s);
        run(&mut s, "run 600");
        assert!(logged(&s, "ArenaDeath ArenaHero_0"));
        assert_eq!(rules(&s).lives_left, 2);
        assert!(logged(&s, "UnPossess PlayerController_0 ArenaHero_0"));
        run(&mut s, "run 180");
        let second = hero(&s);
        assert_ne!(first, second);
        assert!(!s.world.is_valid(first));
        let at = s.world.location(second);
        assert!(
            flat_distance(at, Vector::new(-1600.0, 0.0, 0.0)) < 5.0,
            "{at:?}"
        );
        assert_eq!(s.world.behavior::<ArenaHero>(second).unwrap().health, 100.0);
        // The enemy gave up its dead target.
        let grunt = s.world.find_actor("Grunt1").unwrap();
        let target = bb(&s.world, grunt, "Target");
        assert_ne!(target, Some(BlackboardValue::Object(Some(first))));
        // The new pawn takes input too.
        let name = s.world.actor_name(second);
        run(&mut s, &format!("press {name} W\nrun 20"));
        assert!(s.world.location(second).x > -1550.0);
    }

    #[test]
    fn a_shot_is_heard_and_the_enemy_searches_where_it_came_from() {
        let mut s = scene();
        // Out of Grunt3's sight (behind it), in its hearing.
        let at = near(&s, "Grunt3", Vector::new(-500.0, -600.0, 0.0));
        place_hero(&mut s, at, -90.0);
        run(
            &mut s,
            "press ArenaHero_0 F\nrun 2\nrelease ArenaHero_0 F\nrun 10",
        );
        assert!(logged(
            &s,
            "TargetPerceptionUpdated Grunt3 ArenaHero_0 Hearing Sensed"
        ));
        let grunt = s.world.find_actor("Grunt3").unwrap();
        assert!(has_tag(&mut s.world, grunt, ALERTED));
        run(&mut s, "run 10");
        assert!(logged(&s, "BTActive Grunt3 GoLook"));
    }

    #[test]
    fn reaching_the_score_ends_the_match_in_victory() {
        let mut s = scene();
        set_rule(&mut s, "ScoreToWin", 1.0);
        let at = near(&s, "Grunt1", Vector::new(-600.0, 0.0, 0.0));
        place_hero(&mut s, at, 0.0);
        run(&mut s, "press ArenaHero_0 F");
        track(&mut s, "Grunt1", 90);
        assert_eq!(match_state(&s.world), MatchState::WaitingPostMatch);
        assert_eq!(rules(&s).outcome, Some(Outcome::Victory));
        assert!(logged(&s, "ArenaOver Victory score=1"));
        assert!(s.world.hud.contains("Victory"), "{}", s.world.hud);
        // No enemy comes back once it is over.
        run(&mut s, "run 600");
        assert!(!logged(&s, "ArenaRespawn"));
    }

    #[test]
    fn losing_every_life_or_running_out_of_time_ends_the_match() {
        let mut s = scene();
        set_rule(&mut s, "Lives", 1.0);
        let at = near(&s, "Grunt1", Vector::new(0.0, 400.0, 0.0));
        place_hero(&mut s, at, -90.0);
        run(&mut s, "run 900");
        assert_eq!(rules(&s).outcome, Some(Outcome::Defeat));
        assert!(player_pawn(&s.world).is_none(), "no respawn");
        assert!(s.world.hud.contains("Defeat"), "{}", s.world.hud);

        let mut s = scene();
        set_rule(&mut s, "TimeLimit", 3.0);
        run(&mut s, "run 200");
        assert_eq!(rules(&s).outcome, Some(Outcome::TimeUp));
        assert!(logged(&s, "MatchState WaitingPostMatch"));
    }

    #[test]
    fn a_game_runs_the_same_every_time() {
        let play = || {
            let mut s = scene();
            let at = near(&s, "Grunt1", Vector::new(-700.0, 200.0, 0.0));
            place_hero(&mut s, at, 0.0);
            run(&mut s, "press ArenaHero_0 F\npress ArenaHero_0 D");
            track(&mut s, "Grunt1", 240);
            run(&mut s, "run 300");
            let events: Vec<String> = s.world.events.iter().map(|e| e.message.clone()).collect();
            (s.world.frame_json(), events, s.world.hud.clone())
        };
        assert_eq!(play(), play());
    }

    #[test]
    fn the_play_server_runs_the_arena() {
        let source = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/arena.ues"
        ))
        .unwrap();
        let mut game = crate::play::Game::new(&source, crate::make_world, None).unwrap();
        game.input("press F").unwrap();
        for _ in 0..30 {
            game.step(1.0 / 60.0);
        }
        let world = &game.session.world;
        let h = player_pawn(world).unwrap();
        assert!(world.behavior::<ArenaHero>(h).unwrap().shots >= 2);
        assert!(world.hud.starts_with("Health"), "{}", world.hud);
        assert!(world.player_view().is_some());
    }
}
