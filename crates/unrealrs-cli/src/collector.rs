//! The game logic of the sample game `examples/collector.ues`: pickups to
//! collect, moving platforms, a turret firing bolts at the player, and a game
//! rules actor that keeps the score and the clock and writes the HUD.
//!
//! The classes are registered in every world the CLI makes (`run`, `mcp`,
//! `play`), so any scene can use them:
//!
//! - `Pickup` (`Points`, `SpinRate`): taken by the player's pawn on overlap.
//! - `MovingPlatform` (`Offset`, `Period`): eases to `Offset` and back.
//! - `HazardLauncher` (`Interval`, `Speed`, `Range`): fires a `Hazard` bolt at
//!   the player's pawn when it is in range; a bolt that touches the pawn
//!   knocks it back and costs a point.
//! - `CollectorGame` (`TimeLimit`, `RespawnZ`): the score, the time left, the
//!   HUD text, respawning a player who falls, and the end of the game.

use unrealrs_core::{Rotator, Transform, Value, Vector};
use unrealrs_engine::{
    properties, ActorId, Behavior, CharacterMovementComponent, CollisionResponse,
    ProjectileMovementComponent, ShapeComponent, World,
};

/// Registers the sample game's classes.
pub fn register(world: &mut World) {
    world.register_class("Pickup", Some("Actor"), || Box::new(Pickup::default()));
    world.register_class("MovingPlatform", Some("Actor"), || {
        Box::new(MovingPlatform::default())
    });
    world.register_class("HazardLauncher", Some("Actor"), || {
        Box::new(HazardLauncher::default())
    });
    world.register_class("Hazard", Some("Actor"), || Box::new(Hazard));
    world.register_class("CollectorGame", Some("Info"), || {
        Box::new(CollectorGame::default())
    });
}

/// The pawn a player controls, if `id` is one.
fn is_player(world: &World, id: ActorId) -> bool {
    world.player_controller_of(id).is_some()
}

/// The first player's pawn.
fn player_pawn(world: &World) -> Option<ActorId> {
    world.player_controllers().into_iter().find_map(|pc| {
        world
            .behavior::<unrealrs_engine::PlayerController>(pc)?
            .pawn
            .filter(|&p| world.is_valid(p))
    })
}

fn game(world: &mut World) -> Option<&mut CollectorGame> {
    let id = *world.actors_of_class("CollectorGame").first()?;
    world.behavior_mut::<CollectorGame>(id)
}

/// A collectible: spins, and is taken by the player's pawn.
pub struct Pickup {
    pub points: i64,
    /// Degrees of yaw per second.
    pub spin_rate: f64,
}

impl Default for Pickup {
    fn default() -> Self {
        Self {
            points: 1,
            spin_rate: 90.0,
        }
    }
}

impl Behavior for Pickup {
    fn tick(&mut self, me: ActorId, world: &mut World, dt: f64) {
        let t = world.world_transform(me);
        let r = t.rotation.rotator();
        let turned = Rotator::new(r.pitch, r.yaw + self.spin_rate * dt, r.roll);
        world.set_world_transform(me, Transform::new(turned, t.translation, t.scale));
    }

    fn begin_overlap(&mut self, me: ActorId, other: ActorId, world: &mut World) {
        if !is_player(world, other) || world.actor(me).is_none() {
            return;
        }
        let playing = game(world).is_none_or(|g| !g.over);
        if !playing {
            return;
        }
        if let Some(g) = game(world) {
            g.score += self.points;
            g.collected += 1;
        }
        world.log(format!(
            "Collected {} (+{})",
            world.actor_name(me),
            self.points
        ));
        world.destroy(me);
    }

    properties! { "Points" => points, "SpinRate" => spin_rate }
}

/// A platform that eases from where it starts to `offset` and back every `period` seconds.
#[derive(Default)]
pub struct MovingPlatform {
    pub offset: Vector,
    pub period: f64,
    start: Option<Vector>,
    elapsed: f64,
}

impl Behavior for MovingPlatform {
    fn begin_play(&mut self, me: ActorId, world: &mut World) {
        self.start = Some(world.location(me));
    }

    fn tick(&mut self, me: ActorId, world: &mut World, dt: f64) {
        let Some(start) = self.start else { return };
        if self.period <= 0.0 {
            return;
        }
        self.elapsed += dt;
        let phase = std::f64::consts::TAU * self.elapsed / self.period;
        world.set_location(me, start + self.offset * (0.5 - 0.5 * phase.cos()));
    }

    properties! { "Offset" => offset, "Period" => period }
}

/// A turret that fires bolts at the player's pawn.
pub struct HazardLauncher {
    pub interval: f64,
    pub speed: f64,
    pub range: f64,
    cooldown: f64,
}

impl Default for HazardLauncher {
    fn default() -> Self {
        Self {
            interval: 2.0,
            speed: 900.0,
            range: 2500.0,
            cooldown: 1.0,
        }
    }
}

impl Behavior for HazardLauncher {
    fn tick(&mut self, me: ActorId, world: &mut World, dt: f64) {
        self.cooldown -= dt;
        if self.cooldown > 0.0 || game(world).is_some_and(|g| g.over) {
            return;
        }
        let Some(target) = player_pawn(world) else {
            return;
        };
        let from = world.location(me);
        let to = world.location(target);
        let aim = to - from;
        if aim.size() > self.range || aim.size() < 1.0 {
            return;
        }
        self.cooldown = self.interval;
        let direction = aim / aim.size();
        // Out of the turret's own box before it can touch anything.
        let muzzle = from + direction * 80.0;
        let Ok(bolt) = world.spawn("Hazard", Transform::from_location(muzzle), None) else {
            return;
        };
        world.add_component(
            bolt,
            ShapeComponent::sphere(15.0).with_response(CollisionResponse::Overlap),
        );
        let mut movement = ProjectileMovementComponent::new(direction * self.speed);
        movement.gravity_scale = 0.0;
        world.add_component(bolt, movement);
        if let Some(actor) = world.actor_mut(bolt) {
            actor.life_span = 4.0;
            actor.tags.push("color:ff4040".into());
        }
    }

    properties! { "Interval" => interval, "Speed" => speed, "Range" => range }
}

/// A turret's bolt: knocks the player's pawn back and costs a point.
pub struct Hazard;

impl Behavior for Hazard {
    fn begin_overlap(&mut self, me: ActorId, other: ActorId, world: &mut World) {
        if !is_player(world, other) || world.actor(me).is_none() {
            return;
        }
        let push = world
            .component::<ProjectileMovementComponent>(me)
            .map_or(Vector::ZERO, |m| m.velocity);
        let push = if push.size() > 0.0 {
            push / push.size() * 500.0 + Vector::new(0.0, 0.0, 300.0)
        } else {
            Vector::new(0.0, 0.0, 300.0)
        };
        if let Some(movement) = world.component_mut::<CharacterMovementComponent>(other) {
            movement.add_impulse(push, true);
        }
        if let Some(g) = game(world) {
            g.hits += 1;
            g.score = (g.score - 1).max(0);
        }
        world.log(format!("{} hit by a bolt (-1)", world.actor_name(other)));
        world.destroy(me);
    }
}

/// The rules: score, clock, respawning, the HUD and the end of the game.
pub struct CollectorGame {
    pub time_limit: f64,
    pub respawn_z: f64,
    pub score: i64,
    pub collected: i64,
    pub hits: i64,
    pub over: bool,
    elapsed: f64,
    start: Option<Vector>,
}

impl Default for CollectorGame {
    fn default() -> Self {
        Self {
            time_limit: 90.0,
            respawn_z: -500.0,
            score: 0,
            collected: 0,
            hits: 0,
            over: false,
            elapsed: 0.0,
            start: None,
        }
    }
}

impl CollectorGame {
    fn hud(&self, left: usize) -> String {
        let time = (self.time_limit - self.elapsed).max(0.0);
        let mut text = format!(
            "Score {}    Pickups left {}    Time {:.1}",
            self.score, left, time
        );
        if self.over {
            text.push_str(if left == 0 {
                "\nAll collected - you win!"
            } else {
                "\nTime's up!"
            });
        }
        text
    }
}

impl Behavior for CollectorGame {
    fn tick(&mut self, _me: ActorId, world: &mut World, dt: f64) {
        let left = world.actors_of_class("Pickup").len();
        if let Some(pawn) = player_pawn(world) {
            let at = world.location(pawn);
            let start = *self.start.get_or_insert(at);
            if at.z < self.respawn_z {
                world.set_location(pawn, start);
                if let Some(m) = world.component_mut::<CharacterMovementComponent>(pawn) {
                    m.velocity = Vector::ZERO;
                }
                self.score = (self.score - 1).max(0);
                world.log(format!(
                    "{} fell and respawned (-1)",
                    world.actor_name(pawn)
                ));
            }
        }
        if !self.over {
            self.elapsed += dt;
            if left == 0 || self.elapsed >= self.time_limit {
                self.over = true;
                world.log(format!(
                    "GameOver score={} collected={} hits={}",
                    self.score, self.collected, self.hits
                ));
            }
        }
        world.hud = self.hud(left);
    }

    fn properties(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("TimeLimit", Value::Float(self.time_limit)),
            ("RespawnZ", Value::Float(self.respawn_z)),
            ("Score", Value::Int(self.score)),
            ("Collected", Value::Int(self.collected)),
            ("Hits", Value::Int(self.hits)),
            ("bOver", Value::Bool(self.over)),
        ]
    }

    fn set_property(&mut self, name: &str, value: &Value) -> bool {
        match (name.to_ascii_lowercase().as_str(), value.as_f64()) {
            ("timelimit", Some(v)) if v > 0.0 => self.time_limit = v,
            ("respawnz", Some(v)) => self.respawn_z = v,
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use unrealrs_engine::script::Session;

    fn world() -> World {
        let mut w = World::new();
        register(&mut w);
        w
    }

    fn scene() -> Session {
        let mut s = Session::new(world);
        let source = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/collector.ues"
        ))
        .unwrap();
        let (_, error) = s.run_script(&source);
        assert_eq!(error, None);
        s
    }

    fn rules(s: &Session) -> &CollectorGame {
        let id = s.world.actors_of_class("CollectorGame")[0];
        s.world.behavior::<CollectorGame>(id).unwrap()
    }

    fn run(s: &mut Session, lines: &str) {
        for line in lines.lines() {
            s.exec_line(line).unwrap();
        }
    }

    /// Every frame of a scene under `input`: positions, events and the HUD.
    fn frames(path: &str, input: &str) -> Vec<String> {
        let mut s = Session::new(world);
        let source = std::fs::read_to_string(format!(
            "{}/../../examples/{path}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap();
        let (_, error) = s.run_script(&source);
        assert_eq!(error, None);
        let mut out = Vec::new();
        for line in input.lines() {
            match line.strip_prefix("run ") {
                Some(n) => {
                    for _ in 0..n.parse::<u32>().unwrap() {
                        s.exec_line("run 1").unwrap();
                        let frame = s.world.frame_json();
                        out.push(format!("{frame} {}", s.world.hud));
                    }
                }
                None => {
                    s.exec_line(line).unwrap();
                }
            }
        }
        out
    }

    #[test]
    fn the_blueprint_script_collector_plays_as_the_rust_one() {
        // examples/collector_bp.ues: the same game with its logic as script.
        for input in [
            "press Player W\nrun 300\nrelease Player W\nrun 300",
            "press Player Mouse2D value=450,0\nrun 1\npress Player W\nrun 75\npress Player SpaceBar\nrun 40\nrelease Player SpaceBar\nrun 200",
            "run 1300",
        ] {
            let rust = frames("collector.ues", input);
            let script = frames("collector_bp.ues", input);
            assert_eq!(rust.len(), script.len());
            for (i, (a, b)) in rust.iter().zip(&script).enumerate() {
                // Actors spawned in play are named after their class.
                let b = b.replace("BP_Hazard_", "Hazard_");
                assert_eq!(*a, b, "frame {} of {input:?}", i + 1);
            }
        }
    }

    #[test]
    fn walking_forward_collects_the_first_pickups() {
        let mut s = scene();
        run(&mut s, "press Player W\nrun 150");
        let g = rules(&s);
        assert!(g.collected >= 2, "collected {}", g.collected);
        assert!(s.world.hud.starts_with("Score "), "{}", s.world.hud);
    }

    #[test]
    fn turning_with_the_mouse_and_jumping_reaches_a_raised_pickup() {
        let mut s = scene();
        // Face +Y (90 degrees at 0.2 deg per unit of mouse movement), walk to
        // the step and jump onto it.
        run(
            &mut s,
            "press Player Mouse2D value=450,0\nrun 1\npress Player W\nrun 75\npress Player SpaceBar\nrun 40\nrelease Player SpaceBar\nrun 40\nrelease Player W\nrun 30",
        );
        let pawn = player_pawn(&s.world).unwrap();
        let at = s.world.location(pawn);
        assert!(at.y > 500.0 && at.z > 150.0, "{at:?}");
        assert!(s.world.find_actor("StepCoin").is_none());
    }

    #[test]
    fn bolts_hit_a_player_standing_still_and_the_clock_ends_the_game() {
        let mut s = scene();
        run(&mut s, "run 1200");
        let g = rules(&s);
        assert!(g.hits >= 1, "hits {}", g.hits);
        run(&mut s, "run 6000");
        let g = rules(&s);
        assert!(g.over);
        assert!(s.world.hud.contains("Time's up!"), "{}", s.world.hud);
    }

    #[test]
    fn platforms_move_and_frames_carry_the_hud_and_view() {
        let mut s = scene();
        let lift = s.world.find_actor("Lift").unwrap();
        let before = s.world.location(lift);
        run(&mut s, "run 120");
        assert!(Vector::dist(before, s.world.location(lift)) > 50.0);
        let frame = s.world.frame_json();
        assert!(frame.contains("\"hud\":\"Score ") && frame.contains("\"view\""));
    }
}
