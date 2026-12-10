//! Built-in classes and components of the gameplay framework.

use unrealrs_core::{PropertyType, Rotator, Transform, Value, Vector};

use crate::collision::{CollisionResponse, Shape};
use crate::world::{ActorId, Behavior, Component, World};

/// A class with no overridden events (`AActor`, `APawn`, `APlayerStart`, ...).
struct Plain;
impl Behavior for Plain {}

fn plain() -> Box<dyn Behavior> {
    Box::new(Plain)
}

pub(crate) fn register_builtins(world: &mut World) {
    world.register_class("Actor", None, plain);
    world.register_class("StaticMeshActor", Some("Actor"), plain);
    world.register_class("PlayerStart", Some("Actor"), plain);
    world.register_class("Pawn", Some("Actor"), plain);
    world.register_class("Info", Some("Actor"), plain);
    world.register_class("Controller", Some("Actor"), plain);
    world.register_class("PlayerController", Some("Controller"), || {
        Box::new(PlayerController::default())
    });
    world.register_class("GameModeBase", Some("Info"), || Box::new(GameModeBase));

    world.register_component("SphereComponent", || Box::new(ShapeComponent::sphere(32.0)));
    world.register_component("BoxComponent", || {
        Box::new(ShapeComponent::cuboid(Vector::new(32.0, 32.0, 32.0)))
    });
    world.register_component("CapsuleComponent", || {
        Box::new(ShapeComponent::capsule(22.0, 44.0))
    });
    world.register_component("CharacterMovementComponent", || {
        Box::new(CharacterMovementComponent::default())
    });
    world.register_component("ProjectileMovementComponent", || {
        Box::new(ProjectileMovementComponent::new(Vector::ZERO))
    });
}

/// `APlayerController`: records the pawn it possesses.
#[derive(Default)]
pub struct PlayerController {
    pub pawn: Option<ActorId>,
    pawn_name: String,
}

impl Behavior for PlayerController {
    fn properties(&self) -> Vec<(&'static str, Value)> {
        vec![("Pawn", Value::Str(self.pawn_name.clone()))]
    }
}

/// `AGameModeBase`: at startup, spawns a PlayerController and the default
/// pawn at the first PlayerStart, and has the controller possess it.
pub struct GameModeBase;

impl GameModeBase {
    /// `RestartPlayer`. Call this from a custom game mode to reuse the default flow.
    /// The controller and pawn are transient: they are not written by `World::save_json`.
    pub fn restart_player(world: &mut World) -> Option<ActorId> {
        let start = world
            .actors_of_class("PlayerStart")
            .first()
            .map(|&s| world.world_transform(s))
            .unwrap_or(Transform::IDENTITY);
        let pawn_class = world.settings.default_pawn_class.clone();
        let controller = world
            .spawn("PlayerController", Transform::IDENTITY, None)
            .ok()?;
        let pawn = match world.spawn(&pawn_class, start, None) {
            Ok(p) => p,
            Err(e) => {
                world.log(format!("RestartPlayer failed: {e}"));
                return None;
            }
        };
        for id in [controller, pawn] {
            if let Some(actor) = world.actor_mut(id) {
                actor.transient = true;
            }
        }
        let pawn_name = world.actor_name(pawn);
        if let Some(pc) = world.behavior_mut::<PlayerController>(controller) {
            pc.pawn = Some(pawn);
            pc.pawn_name = pawn_name.clone();
        }
        world.log(format!(
            "Possess {} -> {}",
            world.actor_name(controller),
            pawn_name
        ));
        Some(pawn)
    }
}

impl Behavior for GameModeBase {
    fn construct(&mut self, _me: ActorId, world: &mut World) {
        GameModeBase::restart_player(world);
    }
}

/// A collision primitive with its own transform relative to the owning actor:
/// `USphereComponent`, `UBoxComponent` or `UCapsuleComponent`, by shape.
pub struct ShapeComponent {
    pub shape: Shape,
    pub relative: Transform,
    pub response: CollisionResponse,
}

impl ShapeComponent {
    pub fn new(shape: Shape) -> Self {
        Self {
            shape,
            relative: Transform::IDENTITY,
            response: CollisionResponse::Overlap,
        }
    }
    pub fn sphere(radius: f64) -> Self {
        Self::new(Shape::Sphere { radius })
    }
    pub fn cuboid(half_extent: Vector) -> Self {
        Self::new(Shape::Box { half_extent })
    }
    pub fn capsule(radius: f64, half_height: f64) -> Self {
        Self::new(Shape::Capsule {
            radius,
            half_height,
        })
    }
    pub fn with_response(mut self, response: CollisionResponse) -> Self {
        self.response = response;
        self
    }
    pub fn with_relative(mut self, relative: Transform) -> Self {
        self.relative = relative;
        self
    }
}

fn positive(value: &Value) -> Option<f64> {
    f64::from_value(value).filter(|f| *f > 0.0)
}

impl Component for ShapeComponent {
    fn type_name(&self) -> &'static str {
        match self.shape {
            Shape::Sphere { .. } => "SphereComponent",
            Shape::Box { .. } => "BoxComponent",
            Shape::Capsule { .. } => "CapsuleComponent",
        }
    }

    fn properties(&self) -> Vec<(&'static str, Value)> {
        let mut list = match self.shape {
            Shape::Sphere { radius } => vec![("SphereRadius", Value::Float(radius))],
            Shape::Box { half_extent } => vec![("BoxExtent", Value::Vector(half_extent))],
            Shape::Capsule {
                radius,
                half_height,
            } => vec![
                ("CapsuleRadius", Value::Float(radius)),
                ("CapsuleHalfHeight", Value::Float(half_height)),
            ],
        };
        let r = self.relative.rotation.rotator();
        list.extend([
            ("RelativeLocation", Value::Vector(self.relative.translation)),
            (
                "RelativeRotation",
                Value::Vector(Vector::new(r.pitch, r.yaw, r.roll)),
            ),
            ("RelativeScale3D", Value::Vector(self.relative.scale)),
            (
                "CollisionResponse",
                Value::Str(self.response.name().to_string()),
            ),
        ]);
        list
    }

    fn set_property(&mut self, name: &str, value: &Value) -> bool {
        let done = match (name, &mut self.shape) {
            ("SphereRadius", Shape::Sphere { radius })
            | ("CapsuleRadius", Shape::Capsule { radius, .. }) => {
                positive(value).map(|v| *radius = v)
            }
            ("CapsuleHalfHeight", Shape::Capsule { half_height, .. }) => {
                positive(value).map(|v| *half_height = v)
            }
            ("BoxExtent", Shape::Box { half_extent }) => Vector::from_value(value)
                .filter(|v| v.x > 0.0 && v.y > 0.0 && v.z > 0.0)
                .map(|v| *half_extent = v),
            ("RelativeLocation", _) => {
                Vector::from_value(value).map(|v| self.relative.translation = v)
            }
            ("RelativeRotation", _) => Vector::from_value(value)
                .map(|v| self.relative.rotation = Rotator::new(v.x, v.y, v.z).quaternion()),
            ("RelativeScale3D", _) => Vector::from_value(value)
                .filter(|v| v.x != 0.0 && v.y != 0.0 && v.z != 0.0)
                .map(|v| self.relative.scale = v),
            ("CollisionResponse", _) => String::from_value(value)
                .and_then(|s| CollisionResponse::parse(&s))
                .map(|r| self.response = r),
            _ => None,
        };
        done.is_some()
    }
}

/// `UProjectileMovementComponent`: moves its owner by a velocity under world
/// gravity. If the owner has a blocking shape, the move is swept: the owner
/// stops at the first blocking shape and either bounces or comes to rest.
pub struct ProjectileMovementComponent {
    /// cm/s, world space.
    pub velocity: Vector,
    pub gravity_scale: f64,
    pub should_bounce: bool,
    /// Fraction of the speed along the surface normal kept after a bounce.
    pub bounciness: f64,
    /// Fraction of the speed along the surface lost at each bounce (Unreal's default is 0.2).
    /// Without it a ball with sideways speed would skim along a floor for ever.
    pub friction: f64,
    /// Set once the projectile has come to rest; it then no longer moves.
    pub stopped: bool,
}

impl ProjectileMovementComponent {
    /// Below this speed (cm/s) a bounce ends the simulation instead.
    pub const BOUNCE_STOP_SPEED: f64 = 5.0;

    pub fn new(velocity: Vector) -> Self {
        Self {
            velocity,
            gravity_scale: 1.0,
            should_bounce: false,
            bounciness: 0.6,
            friction: 0.2,
            stopped: false,
        }
    }

    fn stop(&mut self, owner: ActorId, world: &mut World) {
        self.velocity = Vector::ZERO;
        self.stopped = true;
        world.log(format!("ProjectileStop {}", world.actor_name(owner)));
    }
}

impl Component for ProjectileMovementComponent {
    fn type_name(&self) -> &'static str {
        "ProjectileMovementComponent"
    }

    fn tick(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        if self.stopped {
            return;
        }
        let accel = Vector::new(0.0, 0.0, world.settings.gravity_z * self.gravity_scale);
        let mut remaining = dt;
        let mut reported = false;
        // A few sub-steps let one frame contain a bounce and the motion after it.
        for _ in 0..4 {
            if remaining <= 1e-9 {
                break;
            }
            let v0 = self.velocity;
            let delta = v0 * remaining + accel * (0.5 * remaining * remaining);
            let Some(hit) = world.move_actor(owner, delta, true) else {
                self.velocity = v0 + accel * remaining;
                break;
            };
            let incoming = v0 + accel * (remaining * hit.time);
            remaining *= 1.0 - hit.time;
            // A ball settling on a surface touches it in every sub-step; report one hit a frame.
            if !reported {
                world.notify_hit(owner, &hit);
                reported = true;
            }
            if !world.is_valid(owner) {
                return;
            }
            if !self.should_bounce {
                self.stop(owner, world);
                return;
            }
            let into = incoming.dot(hit.normal);
            let outgoing = if into < 0.0 {
                let along_normal = hit.normal * into;
                let along_surface = incoming - along_normal;
                along_surface * (1.0 - self.friction).clamp(0.0, 1.0)
                    - along_normal * self.bounciness
            } else {
                incoming
            };
            if outgoing.size() < Self::BOUNCE_STOP_SPEED {
                self.stop(owner, world);
                return;
            }
            self.velocity = outgoing;
        }
    }

    crate::properties! {
        "Velocity" => velocity,
        "ProjectileGravityScale" => gravity_scale,
        "bShouldBounce" => should_bounce,
        "Bounciness" => bounciness,
        "Friction" => friction,
        "bStopped" => stopped,
    }
}

/// A much-reduced `UCharacterMovementComponent`: walking and falling for an
/// actor whose first blocking shape (normally a capsule) is swept through the world.
///
/// Walking moves at `walk_input * max_walk_speed` with no acceleration, slides
/// along walls, climbs and descends walkable slopes, and starts falling when
/// the floor ends. Falling applies gravity and lands on walkable surfaces.
/// There is no step-up, crouching, swimming or air control.
pub struct CharacterMovementComponent {
    /// cm/s, world space.
    pub velocity: Vector,
    /// Desired direction of travel in the XY plane; length above 1 is clamped (`AddMovementInput`).
    pub walk_input: Vector,
    pub max_walk_speed: f64,
    pub jump_z_velocity: f64,
    pub gravity_scale: f64,
    /// Falling rather than walking (`MOVE_Falling`). Characters start out falling.
    pub falling: bool,
    /// Set to jump on the next tick, if walking (`ACharacter::Jump`).
    pub jump_pressed: bool,
    /// The actor blocking the character last tick, so a wall is reported once, not every frame.
    last_blocker: Option<ActorId>,
}

impl Default for CharacterMovementComponent {
    fn default() -> Self {
        Self {
            velocity: Vector::ZERO,
            walk_input: Vector::ZERO,
            max_walk_speed: 600.0,
            jump_z_velocity: 420.0,
            gravity_scale: 1.0,
            falling: true,
            jump_pressed: false,
            last_blocker: None,
        }
    }
}

impl CharacterMovementComponent {
    /// A surface is walkable if its normal's Z is at least this (about 45 degrees).
    pub const WALKABLE_FLOOR_Z: f64 = 0.71;
    /// How far below the capsule a floor may be and still count as stood on (cm).
    pub const MAX_FLOOR_DIST: f64 = 2.4;

    /// The ground velocity the current input asks for.
    fn walking_velocity(&self) -> Vector {
        let input = Vector::new(self.walk_input.x, self.walk_input.y, 0.0);
        let scale = if input.size() > 1.0 {
            1.0 / input.size()
        } else {
            1.0
        };
        input * (scale * self.max_walk_speed)
    }

    /// Moves by `delta`, sliding along whatever blocks the way. Returns true on landing.
    fn slide(&mut self, owner: ActorId, world: &mut World, delta: Vector) -> bool {
        let mut remaining = delta;
        let mut blocker = None;
        for _ in 0..3 {
            if remaining.size() < 1e-9 {
                break;
            }
            let Some(hit) = world.move_actor(owner, remaining, true) else {
                break;
            };
            if blocker.is_none() {
                blocker = Some(hit.actor);
                if self.last_blocker != blocker {
                    world.notify_hit(owner, &hit);
                }
            }
            if !world.is_valid(owner) {
                return false;
            }
            if self.falling && self.velocity.z <= 0.0 && hit.normal.z >= Self::WALKABLE_FLOOR_Z {
                self.last_blocker = blocker;
                return true;
            }
            // A walker treats anything too steep to stand on as a vertical wall, so that
            // sliding along it cannot carry the character up the slope.
            let mut normal = hit.normal;
            if !self.falling && normal.z < Self::WALKABLE_FLOOR_Z {
                let flat = Vector::new(normal.x, normal.y, 0.0);
                if flat.size() < 1e-6 {
                    break;
                }
                normal = flat / flat.size();
            }
            let left = remaining * (1.0 - hit.time);
            remaining = left - normal * left.dot(normal);
            let into = self.velocity.dot(normal);
            if into < 0.0 {
                self.velocity = self.velocity - normal * into;
            }
        }
        self.last_blocker = blocker;
        false
    }

    fn walk(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        self.velocity = self.walking_velocity();
        self.slide(owner, world, self.velocity * dt);
        // Stay on the floor: follow it down a slope, or start falling where it ends.
        let before = world.location(owner);
        let floor = world.move_actor(owner, Vector::new(0.0, 0.0, -Self::MAX_FLOOR_DIST), true);
        if !floor.is_some_and(|hit| hit.normal.z >= Self::WALKABLE_FLOOR_Z) {
            world.set_location(owner, before);
            self.falling = true;
            world.log(format!("StartFalling {}", world.actor_name(owner)));
        }
    }

    fn fall(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        let accel = Vector::new(0.0, 0.0, world.settings.gravity_z * self.gravity_scale);
        let v0 = self.velocity;
        self.velocity = v0 + accel * dt;
        if self.slide(owner, world, v0 * dt + accel * (0.5 * dt * dt)) {
            self.falling = false;
            self.velocity = Vector::ZERO;
            world.log(format!("Landed {}", world.actor_name(owner)));
        }
    }
}

impl Component for CharacterMovementComponent {
    fn type_name(&self) -> &'static str {
        "CharacterMovementComponent"
    }

    fn tick(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        if self.jump_pressed && !self.falling {
            // Take off with the speed the input asks for now, not last frame's.
            self.velocity = self.walking_velocity();
            self.velocity.z = self.jump_z_velocity;
            self.falling = true;
            world.log(format!("Jump {}", world.actor_name(owner)));
        }
        self.jump_pressed = false;
        if self.falling {
            self.fall(owner, world, dt);
        } else {
            self.walk(owner, world, dt);
        }
    }

    crate::properties! {
        "Velocity" => velocity,
        "WalkInput" => walk_input,
        "MaxWalkSpeed" => max_walk_speed,
        "JumpZVelocity" => jump_z_velocity,
        "GravityScale" => gravity_scale,
        "bFalling" => falling,
        "bPressedJump" => jump_pressed,
    }
}
