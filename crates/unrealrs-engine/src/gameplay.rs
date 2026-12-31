//! Built-in classes and components of the gameplay framework.

use unrealrs_core::{PropertyType, Rotator, Transform, Value, Vector};

use std::sync::Arc;

use crate::collision::{CollisionResponse, Hull, Shape};
use crate::world::{ActorId, Behavior, Component, Hit, World};

/// A class with no overridden events (`AActor`, `APawn`, `APlayerStart`, ...).
struct Plain;
impl Behavior for Plain {}

fn plain() -> Box<dyn Behavior> {
    Box::new(Plain)
}

pub(crate) fn register_builtins(world: &mut World) {
    world.register_class("Actor", None, plain);
    world.register_class("StaticMeshActor", Some("Actor"), plain);
    world.register_class("PlayerStart", Some("Actor"), || {
        Box::new(crate::framework::PlayerStart::default())
    });
    world.register_class("Pawn", Some("Actor"), plain);
    // ACharacter: a pawn that walks (its capsule and character movement come
    // from `walk=`, as for a Pawn spawned with it).
    world.register_class("Character", Some("Pawn"), plain);
    world.register_class("Info", Some("Actor"), plain);
    world.register_class("Controller", Some("Actor"), plain);
    world.register_class("PlayerController", Some("Controller"), || {
        Box::new(crate::framework::PlayerController::default())
    });
    world.register_class("GameModeBase", Some("Info"), || {
        Box::new(crate::framework::GameModeBase::new(false))
    });
    world.register_class("GameMode", Some("GameModeBase"), || {
        Box::new(crate::framework::GameModeBase::new(true))
    });
    world.register_class("GameStateBase", Some("Info"), || {
        Box::new(crate::framework::GameStateBase::default())
    });
    world.register_class("GameState", Some("GameStateBase"), || {
        Box::new(crate::framework::GameStateBase::default())
    });
    world.register_class("PlayerState", Some("Info"), || {
        Box::new(crate::framework::PlayerState::default())
    });
    world.register_class("TickProbe", Some("Actor"), || {
        Box::new(crate::framework::TickProbe::default())
    });
    world.register_class("PhysicsVolume", Some("Actor"), || {
        Box::new(PhysicsVolume::default())
    });

    crate::nav_areas::register(world);
    crate::net::register(world);
    world.register_component("SphereComponent", || Box::new(ShapeComponent::sphere(32.0)));
    world.register_component("ModelComponent", || {
        Box::new(crate::model::ModelComponent::default())
    });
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
    world.register_component("RotatingMovementComponent", || {
        Box::new(RotatingMovementComponent::new(Vector::ZERO))
    });
}

/// `APhysicsVolume`: a region, the actor's first shape (normally a box), that
/// changes how characters move inside it. A character is in the volume when
/// its location (its capsule's centre) is inside the shape; where volumes
/// overlap, the one with the highest `priority` counts. Spawn it with
/// `box=` and the default `collision=overlap`, so that it reports overlaps
/// and blocks nothing.
pub struct PhysicsVolume {
    /// Characters inside swim (`bWaterVolume`).
    pub water: bool,
    /// How much a swimmer is slowed (`FluidFriction`): its friction is half
    /// this, times how deep it is in the water.
    pub fluid_friction: f64,
    /// The fastest a character falls inside the volume, cm/s (`TerminalVelocity`).
    pub terminal_velocity: f64,
    /// Which of two overlapping volumes counts (`Priority`, higher wins).
    pub priority: i64,
}

impl Default for PhysicsVolume {
    fn default() -> Self {
        Self {
            water: false,
            fluid_friction: Self::DEFAULT.fluid_friction,
            terminal_velocity: Self::DEFAULT.terminal_velocity,
            priority: 0,
        }
    }
}

impl PhysicsVolume {
    /// The world's default physics volume, which a character is in when it is
    /// in no other (`ADefaultPhysicsVolume`).
    pub const DEFAULT: PhysicsVolume = PhysicsVolume {
        water: false,
        fluid_friction: 0.3,
        terminal_velocity: 4000.0,
        priority: 0,
    };

    /// The volume `point` is in, and that volume's actor (`None` for the default one).
    pub fn at(world: &World, point: Vector) -> (Option<ActorId>, &PhysicsVolume) {
        let mut best: Option<(ActorId, &PhysicsVolume)> = None;
        for id in world.actors_of_class("PhysicsVolume") {
            let Some(volume) = world.behavior::<PhysicsVolume>(id) else {
                continue;
            };
            if best.is_some_and(|(_, b)| b.priority >= volume.priority) {
                continue;
            }
            if Self::span_above(world, id, point).is_some() {
                best = Some((id, volume));
            }
        }
        match best {
            Some((id, volume)) => (Some(id), volume),
            None => (None, &Self::DEFAULT),
        }
    }

    /// If `point` is inside the volume `id`'s shape, how far above it the
    /// shape's top is, straight up (for water, the depth of `point` below the
    /// surface).
    pub fn span_above(world: &World, id: ActorId, point: Vector) -> Option<f64> {
        let shape = world.component::<ShapeComponent>(id)?;
        let Shape::Box { half_extent: h } = shape.shape else {
            return None;
        };
        let t = shape.relative.compose(&world.world_transform(id));
        let inverse = t.rotation.inverse();
        let local = inverse.rotate_vector(point - t.translation) / t.scale;
        let up = inverse.rotate_vector(Vector::new(0.0, 0.0, 1.0)) / t.scale;
        let mut exit = f64::INFINITY;
        for (o, d, h) in [
            (local.x, up.x, h.x),
            (local.y, up.y, h.y),
            (local.z, up.z, h.z),
        ] {
            if o.abs() > h {
                return None;
            }
            if d.abs() > 1e-12 {
                exit = exit.min(((h * d.signum()) - o) / d);
            }
        }
        exit.is_finite().then_some(exit)
    }
}

impl Behavior for PhysicsVolume {
    crate::properties! {
        "bWaterVolume" => water,
        "FluidFriction" => fluid_friction,
        "TerminalVelocity" => terminal_velocity,
        "Priority" => priority,
    }
}

/// A collision primitive with its own transform relative to the owning actor:
/// `USphereComponent`, `UBoxComponent` or `UCapsuleComponent`, by shape.
pub struct ShapeComponent {
    pub shape: Shape,
    /// Relative to `attach_parent`, or to the actor when that is empty.
    pub relative: Transform,
    pub response: CollisionResponse,
    /// Empty for an actor's own shape; a named shape is recorded per frame as `Actor.Name`.
    pub name: String,
    /// The name of another shape on the same actor this one is attached to
    /// (`USceneComponent::AttachToComponent`); empty to attach to the actor.
    pub attach_parent: String,
    /// Its object type (`SetCollisionObjectType`), if set; otherwise a
    /// character's capsule is a `Pawn` and any other shape `WorldStatic`, as
    /// with the `BlockAll` profile scenes give shapes. Radial damage reaches
    /// only shapes of the dynamic types (see `crate::damage`).
    pub object_type: Option<ObjectType>,
    /// Its responses to particular channels, where they differ from
    /// `response` (`SetCollisionResponseToChannel`, `respond=pawn:ignore`).
    pub channel_responses: Vec<(crate::collision::Channel, CollisionResponse)>,
    /// With its actor's collision turned off (`SetActorEnableCollision`), the
    /// responses it had, to give back; it ignores everything meanwhile.
    pub(crate) collision_off: Option<(
        CollisionResponse,
        Vec<(crate::collision::Channel, CollisionResponse)>,
    )>,
}

/// A shape's collision object type (`ECollisionChannel` as an object type).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectType {
    WorldStatic,
    WorldDynamic,
    PhysicsBody,
    Pawn,
}

impl ObjectType {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "worldstatic" => Self::WorldStatic,
            "worlddynamic" => Self::WorldDynamic,
            "physicsbody" => Self::PhysicsBody,
            "pawn" => Self::Pawn,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::WorldStatic => "worldstatic",
            Self::WorldDynamic => "worlddynamic",
            Self::PhysicsBody => "physicsbody",
            Self::Pawn => "pawn",
        }
    }
}

impl ShapeComponent {
    pub fn new(shape: Shape) -> Self {
        Self {
            shape,
            relative: Transform::IDENTITY,
            response: CollisionResponse::Overlap,
            name: String::new(),
            attach_parent: String::new(),
            object_type: None,
            channel_responses: Vec::new(),
            collision_off: None,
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

/// A hull's corners as `x,y,z;x,y,z;...`, the form `convex=` takes.
pub fn convex_points(hull: &Hull) -> String {
    hull.points()
        .iter()
        .map(|p| format!("{},{},{}", p.x, p.y, p.z))
        .collect::<Vec<_>>()
        .join(";")
}

/// The hull of points written as `x,y,z;x,y,z;...`.
pub fn parse_convex_points(text: &str) -> Result<Hull, String> {
    let mut points = Vec::new();
    for corner in text.split(';').filter(|c| !c.trim().is_empty()) {
        let xyz: Vec<f64> = corner
            .split(',')
            .map(|n| n.trim().parse::<f64>())
            .collect::<Result<_, _>>()
            .map_err(|_| format!("convex: expected x,y,z;x,y,z;..., got '{corner}'"))?;
        match xyz[..] {
            [x, y, z] if x.is_finite() && y.is_finite() && z.is_finite() => {
                points.push(Vector::new(x, y, z))
            }
            _ => return Err(format!("convex: expected x,y,z, got '{corner}'")),
        }
    }
    Hull::new(&points)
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
            Shape::Convex(_) => "ConvexComponent",
            Shape::Mesh(_) => "TriangleMeshComponent",
        }
    }

    fn properties(&self) -> Vec<(&'static str, Value)> {
        let mut list = match self.shape {
            Shape::Convex(ref hull) => vec![("ConvexPoints", Value::Str(convex_points(hull)))],
            Shape::Mesh(ref mesh) => vec![("MeshTriangles", Value::Str(mesh.to_soup()))],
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
            ("ComponentName", Value::Str(self.name.clone())),
            ("AttachParent", Value::Str(self.attach_parent.clone())),
        ]);
        if let Some(object) = self.object_type {
            list.push(("ObjectType", Value::Str(object.name().to_string())));
        }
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
            ("ConvexPoints", Shape::Convex(hull)) => String::from_value(value)
                .and_then(|text| parse_convex_points(&text).ok())
                .map(|h| *hull = Arc::new(h)),
            ("MeshTriangles", Shape::Mesh(mesh)) => String::from_value(value)
                .and_then(|text| crate::trimesh::TriMesh::from_soup(&text).ok())
                .map(|m| *mesh = Arc::new(m)),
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
            ("ComponentName", _) => String::from_value(value).map(|v| self.name = v),
            ("AttachParent", _) => String::from_value(value).map(|v| self.attach_parent = v),
            ("ObjectType", _) => String::from_value(value)
                .and_then(|s| ObjectType::parse(&s))
                .map(|o| self.object_type = Some(o)),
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
///
/// A bounce that leaves the projectile moving almost along the surface turns
/// into a slide on it, on a level floor or a slope of any angle: gravity along
/// the surface speeds it up, `friction` times the gravity pressing into it slows
/// it, and it stops below `bounce_stop_speed`, or flies on once the surface is
/// no longer under it. That behaviour is measured from UE 5.8.4
/// (`conformance/unreal/probes/projectile_*.ues`).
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
    /// Scale friction by the angle of impact, more for head-on hits and less
    /// for glancing ones (`bBounceAngleAffectsFriction`, documented): a bounce
    /// then takes `friction` times the speed into the surface off the speed
    /// along it, never more than `friction` of it (see `bounce`).
    pub bounce_angle_affects_friction: bool,
    /// With `bounce_angle_affects_friction`, at least this fraction of
    /// `friction` is applied (`MinFrictionFraction`, documented; UE 5.8.4's
    /// default is 0). A slide then also keeps only `1 - friction *
    /// min_friction_fraction` of its speed each frame.
    pub min_friction_fraction: f64,
    /// Below this speed (cm/s) after a bounce the projectile stops simulating
    /// (`BounceVelocityStopSimulatingThreshold`; UE 5.8.4 uses 5).
    pub bounce_stop_speed: f64,
    /// Set once the projectile has come to rest; it then no longer moves.
    pub stopped: bool,
    /// The normal of the surface the projectile is sliding on, if it is sliding.
    sliding_on: Option<Vector>,
}

impl ProjectileMovementComponent {
    /// Below this speed (cm/s) a bounce ends the simulation instead, and so does
    /// a slide (UE 5.8.4: a sliding ball stops once braking leaves it below 5).
    pub const BOUNCE_STOP_SPEED: f64 = 5.0;
    /// A bounce off a surface facing up that leaves less speed along its normal
    /// than this share of its speed along the surface becomes a slide, and so
    /// does a hit on one the projectile was moving away from (blocked only because
    /// gravity carried the move into it). Fitted to UE 5.8.4: every share from
    /// 0.010 to 0.012 reproduces `examples/lob.ues`,
    /// `conformance/unreal/probes/projectile_settle.ues`, `projectile_slide.ues`
    /// (1.06 cm/s off a floor at 64 cm/s along it bounces) and
    /// `projectile_slope*.ues` (1.10 cm/s off a 30° slope at 111 cm/s slides).
    pub const SLIDE_RATIO: f64 = 0.011;

    pub fn new(velocity: Vector) -> Self {
        Self {
            velocity,
            gravity_scale: 1.0,
            should_bounce: false,
            bounciness: 0.6,
            friction: 0.2,
            bounce_angle_affects_friction: false,
            min_friction_fraction: 0.0,
            bounce_stop_speed: Self::BOUNCE_STOP_SPEED,
            stopped: false,
            sliding_on: None,
        }
    }

    fn stop(&mut self, owner: ActorId, world: &mut World) {
        self.velocity = Vector::ZERO;
        self.stopped = true;
        self.sliding_on = None;
        world.log(format!("ProjectileStop {}", world.actor_name(owner)));
    }

    /// Slides along the surface with normal `n` for `dt`: the projectile moves at
    /// its velocity along the surface; then gravity along the surface is added
    /// to that velocity, and the sum loses `friction` times the gravity pressing
    /// into the surface over `dt` along its own direction (so a ball sliding
    /// across a slope turns down it); the projectile stops if that leaves less
    /// than `bounce_stop_speed`. UE 5.8.4 does the same, also on the frame a
    /// bounce turns into a slide for the rest of that frame
    /// (`conformance/unreal/probes/projectile_settle.ues`, `projectile_slide.ues`,
    /// `projectile_slope.ues`: 10°–60° slopes, `Friction` 0–1, across and up them).
    /// Returns what blocked the move along the surface, if anything did, with
    /// the time left; the velocity is then the one along the surface.
    fn slide(
        &mut self,
        owner: ActorId,
        world: &mut World,
        n: Vector,
        dt: f64,
    ) -> Option<(Hit, f64)> {
        let gravity = world.settings.gravity_z * self.gravity_scale;
        let pressing = (-gravity * n.z).max(0.0);
        let along = self.velocity - n * self.velocity.dot(n);
        self.velocity = along;
        // Gravity presses a sliding projectile into its surface, so UE 5.8.4 reports
        // hitting it every frame of the slide (`projectile_settle.ues`, `projectile_slide.ues`).
        if let Some(floor) = world.sweep_actor(owner, n * -0.5) {
            world.notify_hit(owner, &floor);
        }
        if let Some(hit) = world.move_actor(owner, along * dt, true) {
            // Something in the way: the rest of the frame is a hit on it.
            self.sliding_on = None;
            let left = dt * (1.0 - hit.time);
            return Some((hit, left));
        }
        let downhill = Vector::new(0.0, 0.0, gravity) - n * (gravity * n.z);
        let pulled = along + downhill * dt;
        let speed = pulled.size();
        let mut next = if speed > 0.0 {
            pulled * ((speed - self.friction * pressing * dt).max(0.0) / speed)
        } else {
            pulled
        };
        // Observed on a level floor (`projectile_slope_opts.ues` `O0_AM5`: each
        // frame's speed is (v - 3.267) × 0.9); on slopes Unreal does it only in
        // some frames (`O10_AM5`, `O30_AM5`), which is not modelled.
        if self.bounce_angle_affects_friction {
            next = next * (1.0 - self.friction * self.min_friction_fraction).clamp(0.0, 1.0);
        }
        if next.size() < self.bounce_stop_speed {
            self.stop(owner, world);
        } else {
            self.velocity = next;
        }
        None
    }

    /// The velocity a hit with normal `normal` leaves a bouncing projectile
    /// moving at `incoming`; one moving away from the surface keeps its velocity.
    ///
    /// The speed along the surface keeps `1 - friction` of itself: a hit costs
    /// that even with no speed into the surface, so a ball resting 0.01 cm above
    /// a floor and pushed along it loses 20% at once (UE 5.8.4,
    /// `projectile_settle.ues` lane S100). With `by_impact` (a sliding
    /// projectile meeting something) or `bounce_angle_affects_friction`, it
    /// loses `friction` times the speed into the surface instead, never more
    /// than `friction` of itself, and with the latter never less than
    /// `friction * min_friction_fraction` of itself (UE 5.8.4,
    /// `projectile_slope_edges.ues`: a ball sliding down a 30° slope onto the
    /// floor at its foot at 462 cm/s along x and 267 down leaves at 408.8 along x;
    /// `projectile_slope_opts.ues` lanes `*_AF*`, `*_AM*`).
    fn bounce(&self, incoming: Vector, normal: Vector, by_impact: bool) -> Vector {
        let into = incoming.dot(normal);
        if into > 0.0 {
            return incoming;
        }
        let along_normal = normal * into;
        let along_surface = incoming - along_normal;
        let speed = along_surface.size();
        let kept = if by_impact || self.bounce_angle_affects_friction {
            let share = if speed > 0.0 {
                (-into / speed).min(1.0)
            } else {
                1.0
            };
            let share = if self.bounce_angle_affects_friction {
                share.max(self.min_friction_fraction)
            } else {
                share
            };
            1.0 - self.friction * share
        } else {
            1.0 - self.friction
        };
        along_surface * kept.clamp(0.0, 1.0) - along_normal * self.bounciness
    }

    /// Handles a blocking hit on a bouncing projectile moving at `incoming`
    /// with `remaining` seconds of the frame left: it stops, slides for the
    /// rest of the frame, or bounces. `by_impact` is for a sliding projectile
    /// (see `bounce`). Returns the time left to fly after a bounce, or `None`
    /// once the frame is done.
    fn on_hit(
        &mut self,
        owner: ActorId,
        world: &mut World,
        hit: &Hit,
        incoming: Vector,
        remaining: f64,
        by_impact: bool,
    ) -> Option<f64> {
        let (mut hit, mut incoming, mut remaining, mut by_impact) =
            (*hit, incoming, remaining, by_impact);
        // A slide blocked by something is a hit on it, at the velocity along
        // the surface; a few in a row, wedged in a corner, end the frame.
        for _ in 0..4 {
            let into = incoming.dot(hit.normal);
            let outgoing = self.bounce(incoming, hit.normal, by_impact);
            if outgoing.size() < self.bounce_stop_speed {
                self.stop(owner, world);
                return None;
            }
            self.velocity = outgoing;
            let off = outgoing.dot(hit.normal);
            let slides = hit.normal.z > 0.0
                && (into > 0.0 || off < Self::SLIDE_RATIO * (outgoing - hit.normal * off).size());
            if !slides {
                return Some(remaining);
            }
            self.sliding_on = Some(hit.normal);
            let (blocked, left) = self.slide(owner, world, hit.normal, remaining)?;
            world.notify_hit(owner, &blocked);
            if !world.is_valid(owner) {
                return None;
            }
            (hit, incoming, remaining, by_impact) = (blocked, self.velocity, left, true);
        }
        None
    }
}

impl Component for ProjectileMovementComponent {
    fn type_name(&self) -> &'static str {
        "ProjectileMovementComponent"
    }

    fn tick(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        if self.stopped || !world.check_still_in_world(owner) {
            return;
        }
        let accel = Vector::new(0.0, 0.0, world.settings.gravity_z * self.gravity_scale);
        let mut remaining = dt;
        if let Some(n) = self.sliding_on {
            // A sliding projectile flies as any other unless its free move this
            // frame would meet the surface it slides on (UE 5.8.4: a ball sliding off
            // the end of a slope falls freely from that frame, `mesh_bounce.ues` `B1`).
            let free = self.velocity * dt + accel * (0.5 * dt * dt);
            match world.sweep_actor(owner, free) {
                Some(hit) if hit.normal.dot(n) > 0.99 => {
                    // It follows the surface as it turns, rolling over a rounded edge.
                    let n = hit.normal;
                    self.sliding_on = Some(n);
                    let Some((blocked, left)) = self.slide(owner, world, n, dt) else {
                        return;
                    };
                    world.notify_hit(owner, &blocked);
                    if !world.is_valid(owner) {
                        return;
                    }
                    let incoming = self.velocity;
                    match self.on_hit(owner, world, &blocked, incoming, left, true) {
                        Some(left) => remaining = left,
                        None => return,
                    }
                }
                _ => self.sliding_on = None,
            }
        }
        let mut reported = false;
        // A few sub-steps let one frame contain a bounce and the motion after it.
        for _ in 0..4 {
            if remaining <= 1e-9 {
                break;
            }
            // A bouncing projectile that starts a move inside something is
            // pushed out of it first, to 0.125 cm clear along the shortest
            // way out; if it was moving into it, that is a hit and a bounce
            // taking no time, otherwise it just moves on (UE 5.8.4,
            // `penetration.ues` `PBounce`, `PBounceAlong`: 5 cm into a wall).
            // One that does not bounce stops there, with a hit, as for any.
            if self.should_bounce {
                if let Some((other, normal, _)) = world.depenetrate(owner, |_| true) {
                    let into = self.velocity.dot(normal);
                    if into < 0.0 {
                        let at = world.location(owner);
                        let hit = Hit {
                            actor: other,
                            time: 0.0,
                            impact_time: 0.0,
                            location: at,
                            normal,
                            distance: 0.0,
                            start_penetrating: true,
                            face: None,
                        };
                        world.notify_hit(owner, &hit);
                        reported = true;
                        if !world.is_valid(owner) {
                            return;
                        }
                        self.velocity = self.bounce(self.velocity, normal, false);
                        if self.velocity.size() < self.bounce_stop_speed {
                            self.stop(owner, world);
                            return;
                        }
                    }
                }
            }
            let v0 = self.velocity;
            let delta = v0 * remaining + accel * (0.5 * remaining * remaining);
            let Some(hit) = world.move_actor(owner, delta, true) else {
                self.velocity = v0 + accel * remaining;
                break;
            };
            // The velocity and the time left are those of where the projectile
            // stopped, short of the contact, not of the contact itself (UE 5.8.4:
            // `examples/lob.ues` matches to 0.0001 cm only this way).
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
            match self.on_hit(owner, world, &hit, incoming, remaining, false) {
                Some(left) => remaining = left,
                None => return,
            }
        }
    }

    crate::properties! {
        "Velocity" => velocity,
        "ProjectileGravityScale" => gravity_scale,
        "bShouldBounce" => should_bounce,
        "Bounciness" => bounciness,
        "Friction" => friction,
        "bBounceAngleAffectsFriction" => bounce_angle_affects_friction,
        "MinFrictionFraction" => min_friction_fraction,
        "BounceVelocityStopSimulatingThreshold" => bounce_stop_speed,
        "bStopped" => stopped,
    }
}

/// `URotatingMovementComponent`: turns its owner at a constant rate, in its
/// own (local) frame, without sweeping.
pub struct RotatingMovementComponent {
    /// Degrees per second about pitch, yaw and roll (x, y, z) (`RotationRate`).
    pub rotation_rate: Vector,
}

impl RotatingMovementComponent {
    pub fn new(rotation_rate: Vector) -> Self {
        Self { rotation_rate }
    }
}

impl Component for RotatingMovementComponent {
    fn type_name(&self) -> &'static str {
        "RotatingMovementComponent"
    }

    fn tick(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        let r = self.rotation_rate * dt;
        if r == Vector::ZERO {
            return;
        }
        let mut transform = world.world_transform(owner);
        let step = Rotator::new(r.x, r.y, r.z).quaternion();
        transform.rotation = (transform.rotation * step).normalized();
        world.set_world_transform(owner, transform);
    }

    crate::properties! {
        "RotationRate" => rotation_rate,
    }
}

/// A floor under a character: how far below it is, and the height of the contact
/// (on an edge, the edge's height rather than the point under the capsule's axis).
struct Floor {
    gap: f64,
    height: f64,
    /// What the character stands on, its movement base.
    actor: ActorId,
    /// The contact's normal.
    normal: Vector,
    /// The normal of the walkable surface stood on: the contact's, or on an
    /// edge, that of the surface the edge belongs to.
    plane: Vector,
    /// For a floor only a line trace found, the swept shape's own gap to
    /// what it met first (that it could not stand on).
    sweep_gap: Option<f64>,
}

impl Floor {
    /// Whether the floor check moves the character to `FLOOR_GAP` above it:
    /// when the gap is outside the band, but not, on a floor only a line
    /// trace found, when the swept shape is nearer than the band to what it
    /// met while the line's floor is not (UE 5.8.4, `mesh_back_walk.ues`
    /// `T3` walking down terrain whose triangles face down: 1.79 cm from
    /// the swept shape and 3.05 by the line, it keeps its height; the next
    /// frame, 2.7 and 4.0, it drops by the line's).
    fn adjusts(&self) -> bool {
        !self.sweep_gap.is_some_and(|swept| {
            swept < CharacterMovementComponent::MIN_FLOOR_DIST
                && self.gap >= CharacterMovementComponent::MIN_FLOOR_DIST
        })
    }
}

/// How a character pushes the simulated bodies it walks into and stands on
/// (`bEnablePhysicsInteraction` and the forces it enables), with UE 5.8.4's
/// defaults.
#[derive(Clone, Debug)]
pub struct PhysicsInteraction {
    pub enabled: bool,
    pub push_force_factor: f64,
    pub initial_push_force_factor: f64,
    pub push_force_scaled_to_mass: bool,
    pub push_force_using_z_offset: bool,
    pub push_force_point_z_offset_factor: f64,
    pub scale_push_force_to_velocity: bool,
    pub touch_force_factor: f64,
    pub touch_force_scaled_to_mass: bool,
    pub min_touch_force: f64,
    pub max_touch_force: f64,
    pub repulsion_force: f64,
    pub standing_downward_force_scale: f64,
    /// kg.
    pub mass: f64,
}

impl Default for PhysicsInteraction {
    fn default() -> Self {
        Self {
            enabled: true,
            push_force_factor: 750000.0,
            initial_push_force_factor: 500.0,
            push_force_scaled_to_mass: false,
            push_force_using_z_offset: false,
            push_force_point_z_offset_factor: -0.75,
            scale_push_force_to_velocity: true,
            touch_force_factor: 1.0,
            touch_force_scaled_to_mass: true,
            min_touch_force: -1.0,
            max_touch_force: 250.0,
            repulsion_force: 2.5,
            standing_downward_force_scale: 1.0,
            mass: 100.0,
        }
    }
}

/// What drives a character's horizontal velocity: on the ground or in the air.
struct Lateral {
    /// Turns the velocity toward the input.
    friction: f64,
    /// Brakes the velocity, with `braking`: the friction, or
    /// `BrakingFriction`, times `BrakingFrictionFactor` (see `braking_friction`).
    braking_friction: f64,
    /// cm/s² of braking on top of friction, without input.
    braking: f64,
    /// cm/s² at full input.
    acceleration: f64,
}

/// A much-reduced `UCharacterMovementComponent`: walking and falling for an
/// actor whose first blocking shape (normally a capsule) is swept through the world.
///
/// Walking accelerates toward `walk_input * max_walk_speed` and brakes to a
/// stop without input (see `update_walking_velocity`), slides along walls, climbs and descends walkable slopes, steps down onto floors up
/// to `FLOOR_REACH` below, and starts falling when there is none. It hovers
/// `MIN_FLOOR_DIST`..`MAX_FLOOR_DIST` above its floor, as Unreal's characters
/// do. Falling applies gravity, lets input steer under air control, and lands on
/// walkable surfaces. Walking climbs steps up to `max_step_height`. Crouching
/// shrinks the capsule and slows walking. There is no swimming.
///
/// The floor constants and the acceleration model are measured from UE 5.8.4 with the probe scenes in
/// `conformance/unreal/probes`.
pub struct CharacterMovementComponent {
    /// cm/s, world space.
    pub velocity: Vector,
    /// Desired direction of travel in the XY plane; length above 1 is clamped (`AddMovementInput`).
    pub walk_input: Vector,
    /// The input the last tick moved with (held and added), which a
    /// predicting client saves and sends as its move.
    pub(crate) last_input: Vector,
    /// A velocity asked for by path following for the next walking move, in
    /// place of `walk_input` (`RequestDirectMove`); used up by that move.
    pub requested_velocity: Option<Vector>,
    pub max_walk_speed: f64,
    /// The highest step (cm above its floor) a walking character climbs (`MaxStepHeight`).
    pub max_step_height: f64,
    /// cm/s² of acceleration at full input (`MaxAcceleration`).
    pub max_acceleration: f64,
    /// How quickly walking turns toward the input, and, scaled by
    /// `braking_friction_factor`, how quickly it brakes (`GroundFriction`).
    pub ground_friction: f64,
    /// cm/s² of braking on top of friction, without input (`BrakingDecelerationWalking`).
    pub braking_deceleration_walking: f64,
    /// Multiplies the friction used while braking, `ground_friction` (or
    /// `falling_lateral_friction`) or, with `use_separate_braking_friction`,
    /// `braking_friction` (`BrakingFrictionFactor`).
    pub braking_friction_factor: f64,
    /// Brake by `braking_friction` rather than by the friction that turns
    /// the velocity, walking and falling (`bUseSeparateBrakingFriction`).
    pub use_separate_braking_friction: bool,
    /// The friction used for braking with `use_separate_braking_friction`
    /// (`BrakingFriction`).
    pub braking_friction: f64,
    /// Braking is applied in steps of at most this many seconds
    /// (`BrakingSubStepTime`).
    pub braking_sub_step_time: f64,
    /// The share of `max_acceleration` available while falling (`AirControl`).
    pub air_control: f64,
    /// `air_control` is multiplied by this, up to full control, while the
    /// horizontal speed is below `air_control_boost_velocity_threshold`
    /// (`AirControlBoostMultiplier`).
    pub air_control_boost_multiplier: f64,
    /// cm/s (`AirControlBoostVelocityThreshold`).
    pub air_control_boost_velocity_threshold: f64,
    /// `ground_friction`'s counterpart while falling (`FallingLateralFriction`).
    pub falling_lateral_friction: f64,
    /// `braking_deceleration_walking`'s counterpart while falling (`BrakingDecelerationFalling`).
    pub braking_deceleration_falling: f64,
    pub jump_z_velocity: f64,
    pub gravity_scale: f64,
    /// Turn the character toward its acceleration, the direction of its input,
    /// at `rotation_rate` (`bOrientRotationToMovement`).
    pub orient_rotation_to_movement: bool,
    /// Degrees per second for pitch, yaw and roll (x, y, z) when orienting to
    /// movement; 0 never turns that axis, a negative rate turns it at once
    /// (`RotationRate`).
    pub rotation_rate: Vector,
    /// Falling rather than walking (`MOVE_Falling`). On its first tick a
    /// character walks if a floor is within `FLOOR_REACH`, and falls otherwise.
    pub falling: bool,
    /// Swimming (`MOVE_Swimming`): its location is inside a water volume
    /// (`PhysicsVolume::water`). Takes precedence over `falling`.
    pub swimming: bool,
    /// Whether its last swimming move slid along something it was blocked by
    /// (see `swim`).
    swim_against_wall: bool,
    /// Flying (`MOVE_Flying`): it moves in 3D by its input, with no gravity.
    /// Takes precedence over `swimming` and `falling`.
    pub flying: bool,
    /// The mode it starts in (`DefaultLandMovementMode`): `MOVE_Walking`,
    /// or `MOVE_Flying` to start flying.
    pub default_land_movement_mode: String,
    /// The top flying speed, cm/s (`MaxFlySpeed`).
    pub max_fly_speed: f64,
    /// cm/s² of braking while flying without input (`BrakingDecelerationFlying`).
    pub braking_deceleration_flying: f64,
    /// The top swimming speed, cm/s (`MaxSwimSpeed`).
    pub max_swim_speed: f64,
    /// How much of gravity water cancels, fully immersed: 1 floats where it
    /// is, more rises, less sinks (`Buoyancy`).
    pub buoyancy: f64,
    /// cm/s² of braking while swimming without input (`BrakingDecelerationSwimming`).
    pub braking_deceleration_swimming: f64,
    /// Not modelled: kept so scenes can set them (`JumpOutOfWaterPitch`,
    /// `OutofWaterZ`, `MaxOutOfWaterStepHeight`); a character without a
    /// controller never jumps out of water in UE 5.8.4 (`swim_shore.ues`).
    pub jump_out_of_water_pitch: f64,
    pub out_of_water_z: f64,
    pub max_out_of_water_step_height: f64,
    /// Set to jump on the next tick, if walking (`ACharacter::Jump`).
    pub jump_pressed: bool,
    /// Crouch, or stand up again when there is room (`ACharacter::Crouch`,
    /// `UnCrouch`).
    pub wants_to_crouch: bool,
    /// The capsule half-height while crouched (`CrouchedHalfHeight`).
    pub crouched_half_height: f64,
    /// The top walking speed while crouched, whatever `max_walk_speed` is
    /// (`MaxWalkSpeedCrouched`).
    pub max_walk_speed_crouched: f64,
    /// Whether a crouched character may walk off a ledge
    /// (`bCanWalkOffLedgesWhenCrouching`).
    pub can_walk_off_ledges_when_crouching: bool,
    /// Last frame's floor check left the character standing on its floor, not in it.
    floor_accepted: bool,
    /// The capsule half-height to stand up to, while crouched (`bIsCrouched`).
    standing_half_height: Option<f64>,
    /// Whether a walking character may walk off a ledge; if not, a move that
    /// would leave it without a floor is undone (`bCanWalkOffLedges`).
    pub can_walk_off_ledges: bool,
    /// An edge less than this far (cm) inside the capsule's rim holds the
    /// character only over walkable ground within `max_step_height +
    /// perch_additional_height` below it (`PerchRadiusThreshold`).
    pub perch_radius_threshold: f64,
    /// See `perch_radius_threshold` (`PerchAdditionalHeight`).
    pub perch_additional_height: f64,
    /// Follow the base's moves but not its turning (`bIgnoreBaseRotation`).
    pub ignore_base_rotation: bool,
    /// How the character pushes simulated bodies (see `PhysicsInteraction`).
    pub physics: PhysicsInteraction,
    /// What the character stands on, and that actor's transform when it was
    /// last checked, so its moves since then can be followed.
    base: Option<(ActorId, Transform)>,
    /// cm/s and rad/s: how fast the base moved and turned last frame.
    base_velocity: Vector,
    base_spin: Vector,
    /// Everything the character has stood on (see `set_base`).
    stood_on: Vec<ActorId>,
    /// The actor blocking the character last tick, so a wall is reported once, not every frame.
    last_blocker: Option<ActorId>,
    /// The floor the last walking floor check found: its actor and surface normal.
    floor_surface: Option<(ActorId, Vector)>,
    /// The walkable plane the last walking floor check stood the character on
    /// (`Floor::plane`): its moves follow it.
    floor_plane: Option<Vector>,
    /// Whether the first tick has looked for a floor to start out walking on.
    started: bool,
    /// This frame's step-up settled a tilted character on the floor its own
    /// shape found, so the frame's floor check is skipped (see `step_up`).
    step_found_floor: bool,
    /// The velocity does not become the ground covered this frame: a tilted
    /// character's step-up found no floor below its tilted shape (see `step_up`),
    /// or it started the frame with its upright capsule in the floor (see `walk`).
    keeps_velocity: bool,
    /// The moves being made report no hits: a move along a ledge, which is
    /// undone if anything blocks it (see `move_along_ledge`).
    silent: bool,
    /// The step of the tick under way, for the pushes its moves give.
    tick_dt: f64,
    /// A body (not a ball) given initial pushes in a row, the frame of the
    /// last one and the speed they are reckoned to have left it (see
    /// `push_body`).
    nudged: Option<(ActorId, u64, f64)>,
    /// How fast a simulated base carried the character after the physics
    /// step (see `after_physics`), for the next tick.
    physics_carry: Option<(Vector, Vector)>,
    /// Possessed by a controller (`ai=true` or `player=true` in a scene).
    pub(crate) controlled: bool,
    /// The controller's control rotation (`AController::SetControlRotation`).
    pub control_rotation: Rotator,
    /// The pawn turns to the controller's yaw, pitch and roll
    /// (`APawn::bUseControllerRotationYaw`, `...Pitch`, `...Roll`; Unreal's
    /// defaults: yaw only), for a player controller; an AI controller turns
    /// it to its yaw only.
    pub use_controller_rotation_pitch: bool,
    pub use_controller_rotation_yaw: bool,
    pub use_controller_rotation_roll: bool,
    /// `AddMovementInput` since the last tick (`ControlInputVector`): added to
    /// `walk_input` for one tick, then used up.
    pending_input: Vector,
    /// Velocity changes from impulses since the last tick, applied at the
    /// start of the next (`AddImpulse`, see `crate::damage`).
    pub(crate) pending_impulse: Vector,
    /// Root motion sources applied and not yet finished (`ApplyRootMotionSource`).
    pub root_motion_sources: Vec<crate::anim::RootMotionSource>,
    /// This tick's root motion from the anim instance's montages.
    anim_root_motion: Option<crate::anim::RootMotion>,
    /// This tick's root motion velocity, in place of the character's own,
    /// and whether its vertical part replaces gravity's.
    root_velocity: Option<Vector>,
    root_sets_z: bool,
    /// This tick's velocity added by additive root motion sources.
    added_velocity: Vector,
}

impl Default for CharacterMovementComponent {
    fn default() -> Self {
        Self {
            velocity: Vector::ZERO,
            walk_input: Vector::ZERO,
            last_input: Vector::ZERO,
            requested_velocity: None,
            max_walk_speed: 600.0,
            max_step_height: 45.0,
            max_acceleration: 2048.0,
            ground_friction: 8.0,
            braking_deceleration_walking: 2048.0,
            braking_friction_factor: 2.0,
            use_separate_braking_friction: false,
            braking_friction: 0.0,
            braking_sub_step_time: 1.0 / 33.0,
            air_control: 0.05,
            air_control_boost_multiplier: 2.0,
            air_control_boost_velocity_threshold: 25.0,
            falling_lateral_friction: 0.0,
            braking_deceleration_falling: 0.0,
            jump_z_velocity: 420.0,
            gravity_scale: 1.0,
            orient_rotation_to_movement: false,
            rotation_rate: Vector::new(0.0, 360.0, 0.0),
            falling: true,
            swimming: false,
            swim_against_wall: false,
            flying: false,
            default_land_movement_mode: "MOVE_Walking".into(),
            max_fly_speed: 600.0,
            braking_deceleration_flying: 0.0,
            max_swim_speed: 300.0,
            buoyancy: 1.0,
            braking_deceleration_swimming: 0.0,
            jump_out_of_water_pitch: 11.25,
            out_of_water_z: 420.0,
            max_out_of_water_step_height: 40.0,
            jump_pressed: false,
            wants_to_crouch: false,
            crouched_half_height: 40.0,
            max_walk_speed_crouched: 300.0,
            can_walk_off_ledges_when_crouching: false,
            floor_accepted: false,
            standing_half_height: None,
            can_walk_off_ledges: true,
            perch_radius_threshold: 0.0,
            perch_additional_height: 40.0,
            ignore_base_rotation: false,
            physics: PhysicsInteraction::default(),
            base: None,
            base_velocity: Vector::ZERO,
            base_spin: Vector::ZERO,
            stood_on: Vec::new(),
            last_blocker: None,
            floor_surface: None,
            floor_plane: None,
            started: false,
            step_found_floor: false,
            keeps_velocity: false,
            silent: false,
            tick_dt: 0.0,
            nudged: None,
            physics_carry: None,
            controlled: false,
            control_rotation: Rotator::ZERO,
            use_controller_rotation_pitch: false,
            use_controller_rotation_yaw: true,
            use_controller_rotation_roll: false,
            pending_input: Vector::ZERO,
            pending_impulse: Vector::ZERO,
            root_motion_sources: Vec::new(),
            anim_root_motion: None,
            root_velocity: None,
            root_sets_z: false,
            added_velocity: Vector::ZERO,
        }
    }
}

impl CharacterMovementComponent {
    /// A surface is walkable if its normal's Z is at least this (about 45 degrees).
    pub const WALKABLE_FLOOR_Z: f64 = 0.71;
    /// A walking character keeps the gap between its shape and its floor within
    /// `MIN_FLOOR_DIST..=MAX_FLOOR_DIST` (cm); outside that band it moves to
    /// `FLOOR_GAP` (UE 5.8.4: gaps of 1.9 and 2.4 stay, 1.88 and 2.45 become 2.15).
    pub const MIN_FLOOR_DIST: f64 = 1.9;
    pub const MAX_FLOOR_DIST: f64 = 2.4;
    pub const FLOOR_GAP: f64 = 2.15;
    /// How far below a walking character a floor may be and still be stepped
    /// down onto, rather than fallen to (UE 5.8.4: 47.4 cm steps down, 47.5 falls).
    pub const FLOOR_REACH: f64 = 47.4;
    /// Added to the edges of the floor band and reach (cm), so a gap measured
    /// right on an edge is not decided by rounding error.
    const ROUNDING_SLACK: f64 = 1e-6;

    /// A character stands on the edge of a walkable surface, however steep the
    /// contact with its rounded bottom, if the edge is at least this far (cm)
    /// inside the rim of its capsule, horizontally (UE 5.8.4, capsule radii 10,
    /// 20 and 40: 0.15 stands, 0.14 falls, `conformance/unreal/probes/edge_limit*.ues`;
    /// a 20/50 capsule, 0.149 falls, `character_block.ues` `E*`; the corner of a
    /// platform 0.151 in holds and 0.1482 does not, `ledge_settings.ues` `NLdiag`).
    const EDGE_INSET: f64 = 0.1495;
    /// How far (cm) the surface past an edge contact may be from the contact's
    /// height and still count as the surface the edge belongs to.
    const EDGE_SURFACE_TOLERANCE: f64 = 1.0;

    /// Whether a steep downward contact is the edge of a walkable surface the
    /// character can stand on: far enough inside its rim, with walkable ground
    /// just past the contact at the contact's height.
    fn stands_on_edge(owner: ActorId, world: &World, hit: &Hit, reach: f64) -> Option<Vector> {
        // The back of a mesh triangle is no edge to stand on (UE 5.8.4,
        // `mesh_back_walk.ues` `R*`: a step-up onto a ramp of triangles facing
        // down finds no floor).
        if hit.walk_normal() != hit.normal {
            return None;
        }
        let (inset, contact_z, surface) = world.surface_past_contact(owner, hit, reach)?;
        let surface = surface?;
        (inset >= Self::EDGE_INSET
            && surface.walk_normal().z >= Self::WALKABLE_FLOOR_Z
            && (surface.location.z - contact_z).abs() <= Self::EDGE_SURFACE_TOLERANCE)
            .then_some(surface.normal)
    }

    /// Whether the character may stand on what its floor sweep met, as far as
    /// `perch_radius_threshold` goes: a contact at least that far inside the
    /// capsule's rim (and at least `EDGE_INSET`) always holds it; one nearer the
    /// rim holds it only over walkable ground close enough below. That is, the
    /// capsule narrowed by the threshold, bottom kept, swept straight down,
    /// meets a walkable floor at most `max_step_height + perch_additional_height
    /// + MAX_FLOOR_DIST` below the contact (UE 5.8.4, `ledge_settings.ues`,
    /// `perch_fine.ues`, `perch_height.ues`: with a threshold of 5 a 20/50
    /// capsule stays on an edge 5.01 cm inside its rim and falls at 4.99; with
    /// 10, on an edge 2, 5 or 8 cm inside the rim, it stays over a floor 87.39 cm
    /// below the edge and falls over one 87.41 cm below, or 67.39 and 67.41 with
    /// `PerchAdditionalHeight` 20).
    ///
    /// `swept` is whether `hit` comes from a sweep the character has not moved
    /// along (a floor check) rather than from a move that stopped at it.
    fn perch_allows(&self, owner: ActorId, world: &World, hit: &Hit, swept: bool) -> bool {
        let threshold = self.perch_radius_threshold;
        if threshold <= 0.0 {
            return true;
        }
        let at_contact = Hit {
            distance: if swept { hit.distance } else { 0.0 },
            ..*hit
        };
        let (Some(offset), Some(radius), Some(contact_z)) = (
            world.contact_offset(owner, hit),
            world.round_radius(owner),
            world.sweep_contact_z(owner, &at_contact),
        ) else {
            return true;
        };
        if radius - offset >= threshold - Self::ROUNDING_SLACK {
            return true;
        }
        let depth = self.max_step_height + self.perch_additional_height + Self::MAX_FLOOR_DIST;
        let lowest = contact_z - depth - Self::ROUNDING_SLACK;
        let reach = world.location(owner).z - lowest;
        world
            .sweep_floor_narrowed(owner, threshold, reach.max(0.0))
            .is_some_and(|(floor, z)| {
                floor.walk_normal().z >= Self::WALKABLE_FLOOR_Z && z >= lowest
            })
    }

    /// The gap down to the walkable floor within `FLOOR_REACH`, if any. A steep
    /// contact still counts if it is the edge of a walkable surface the character
    /// is perched on (`stands_on_edge`). Otherwise, when the swept shape first
    /// meets a surface too steep to stand on (such as a steep slope beside the
    /// character), a line straight down from the bottom of the shape decides.
    /// The plane a move follows over a floor only a line trace found: none, the
    /// move stays level (`ComputeGroundMovementDelta` leaves a move along a
    /// floor hit by a line trace as it is, as its documentation says).
    const LINE_FLOOR_PLANE: Vector = Vector::new(0.0, 0.0, 1.0);

    fn find_floor(&self, owner: ActorId, world: &World) -> Option<Floor> {
        self.find_floor_within(owner, world, Self::FLOOR_REACH, false)
    }

    /// `find_floor`, looking down `reach` cm. After a step-up (`stepped_up`), only
    /// what the swept shape itself comes to rest on counts, and a shape it passes
    /// touching side on stops it: UE 5.8.4 does not climb a step whose edge the
    /// capsule's straight side slides down exactly against
    /// (`conformance/unreal/probes/step_touch.ues`, the `e0` lanes; walking off a
    /// ledge, such a contact does not count, `step_up.ues` `H30`).
    fn find_floor_within(
        &self,
        owner: ActorId,
        world: &World,
        reach: f64,
        stepped_up: bool,
    ) -> Option<Floor> {
        let walkable = |hit: &Hit| hit.walk_normal().z >= Self::WALKABLE_FLOOR_Z;
        let walkable_normal = |n: &Vector| n.z >= Self::WALKABLE_FLOOR_Z;
        let reach = reach + Self::ROUNDING_SLACK;
        let swept = |hit: Hit, plane: Vector| Floor {
            gap: hit.distance,
            height: world.sweep_contact_z(owner, &hit).unwrap_or(hit.location.z),
            actor: hit.actor,
            normal: hit.normal,
            plane,
            sweep_gap: None,
        };
        let hit = world.sweep_floor(owner, Vector::new(0.0, 0.0, -reach), stepped_up)?;
        // A sweep that starts inside something the character could not stand
        // on (a wall it overlaps) does not find the floor: a line straight
        // down from the character's centre does, and none if that starts
        // inside something too (UE 5.8.4, `penetration.ues`: 5 or 15 cm into
        // a wall it stands on the floor 2.15 cm below, 5 cm into it 250 cm up
        // it falls, its axis 10 cm inside it it falls; `sweep_shapes.ues`
        // `RChar`: a bar turning through a standing character's middle).
        if hit.start_penetrating
            && world
                .start_penetration(owner, |n| n.z < Self::WALKABLE_FLOOR_Z)
                .is_some_and(|(actor, _, _)| actor == hit.actor)
        {
            let half = Self::half_height(owner, world);
            let at = world.location(owner);
            let line = world.line_trace_as(
                owner,
                at,
                at - Vector::new(0.0, 0.0, half + reach),
                &[owner],
            )?;
            return (!line.start_penetrating && walkable(&line)).then_some(Floor {
                gap: line.distance - half,
                height: line.location.z,
                actor: line.actor,
                normal: line.normal,
                plane: Self::LINE_FLOOR_PLANE,
                sweep_gap: None,
            });
        }
        let plane = if walkable(&hit) {
            Some(if world.hit_on_edge(&hit) {
                world
                    .surface_past_contact(owner, &hit, reach)
                    .and_then(|(_, _, surface)| surface)
                    .map(|surface| surface.normal)
                    .filter(walkable_normal)
                    .unwrap_or(Vector::new(0.0, 0.0, 1.0))
            } else {
                hit.normal
            })
        } else {
            Self::stands_on_edge(owner, world, &hit, reach)
        };
        match plane {
            Some(plane) => self
                .perch_allows(owner, world, &hit, true)
                .then(|| swept(hit, plane)),
            None if stepped_up => None,
            None => world
                .line_trace_below(owner, reach)
                .filter(walkable)
                .map(|line| Floor {
                    gap: line.distance,
                    height: line.location.z,
                    actor: line.actor,
                    normal: line.normal,
                    plane: Self::LINE_FLOOR_PLANE,
                    sweep_gap: Some(hit.distance),
                }),
        }
    }

    /// Whether a walking move's `hit` is the walkable surface the last floor check
    /// stood the character on: the same actor, with the same normal.
    fn walks_along_floor(&self, hit: &Hit) -> bool {
        hit.walk_normal().z >= Self::WALKABLE_FLOOR_Z
            && self.floor_surface.is_some_and(|(actor, normal)| {
                actor == hit.actor && normal.dot(hit.normal) > 1.0 - 1e-6
            })
    }

    /// Whether a falling character's contact with what it fell onto is inside its
    /// radius, horizontally, so that it can land there. UE 5.8.4
    /// (`conformance/unreal/probes/tilted_land.ues`, tilted capsules falling onto a
    /// floor): a 20/50 capsule pitched 40 degrees, touching 19.28 cm from its axis,
    /// lands and stands up; pitched 45 (21.21 cm) it does not, and stays falling,
    /// lying on the floor; a 10/50 capsule pitched 20 (13.7 cm) does not, a 30/50
    /// one pitched 90 (20 cm) does. An upright capsule always touches inside it.
    fn touches_within_radius(owner: ActorId, world: &World, hit: &Hit) -> bool {
        match (world.contact_offset(owner, hit), world.round_radius(owner)) {
            (Some(offset), Some(radius)) => offset < radius,
            _ => true,
        }
    }

    /// Moves vertically to `FLOOR_GAP` above the floor if the gap is outside the band.
    fn keep_floor_gap(owner: ActorId, world: &mut World, floor: &Floor) {
        let slack = Self::ROUNDING_SLACK;
        let gap = floor.gap;
        if floor.adjusts()
            && !(Self::MIN_FLOOR_DIST - slack..=Self::MAX_FLOOR_DIST + slack).contains(&gap)
        {
            world.move_actor(owner, Vector::new(0.0, 0.0, Self::FLOOR_GAP - gap), true);
        }
    }

    /// Braking without input stops a character once its speed would fall to
    /// this (cm/s) or below, when `braking_deceleration_walking` is set
    /// (UE 5.8.4: 10.0 stops, 10.56 carries on).
    const BRAKING_STOP_SPEED: f64 = 10.0;
    /// The same, braking by friction alone (UE 5.8.4: 0.0219 stops, 0.0243 carries on).
    const FRICTION_STOP_SPEED: f64 = 0.023;
    /// How far above its maximum, as a ratio of squared speeds, a character
    /// must be to count as over it (and so brake rather than turn), and after
    /// over-speed braking to keep its braked speed as its limit; nearer the
    /// maximum it is held to the maximum (UE 5.8.4, `overspeed_cap.ues` and
    /// `overspeed_cap_fine.ues`: 1.004985 times the maximum is held to it,
    /// 1.004988 keeps its speed; `swim_jump.ues` `Free`: swimming along at
    /// 300 cm/s and rising at 28, 0.1% over, its rise is turned toward the
    /// input by friction like any speed under the maximum).
    const OVER_SPEED_KEPT_SQUARED: f64 = 1.01;

    /// Whether a controller possesses the character.
    pub fn has_controller(&self) -> bool {
        self.controlled
    }

    /// `APawn::AddMovementInput`: `direction * scale` (world space) is added to
    /// this tick's input, on top of the held `walk_input`, and used up by the
    /// next tick. The sum is clamped to length 1, as `walk_input` is.
    pub fn add_movement_input(&mut self, direction: Vector, scale: f64) {
        self.pending_input = self.pending_input + direction * scale;
    }

    /// `AddImpulse`: an impulse (kg cm/s; with `velocity_change`, cm/s)
    /// added to the velocity at the start of the next tick, divided by
    /// `Mass`. Impulses given before a tick add up (UE 5.8.4,
    /// `damage_impulse.ues` `M1`, `M2`, `M11`, `M12`).
    pub fn add_impulse(&mut self, impulse: Vector, velocity_change: bool) {
        let dv = if velocity_change || self.physics.mass <= 0.0 {
            impulse
        } else {
            impulse / self.physics.mass
        };
        self.pending_impulse = self.pending_impulse + dv;
    }

    /// `AddRadialImpulse` for a character at `at`: an impulse away from
    /// `origin`, of `strength` at the origin falling off linearly to nothing at
    /// `radius` (or `strength` throughout, not `linear`), toward the
    /// character's location; nothing beyond the radius (UE 5.8.4,
    /// `damage_impulse.ues` `M7`–`M9`).
    pub fn add_radial_impulse(
        &mut self,
        at: Vector,
        origin: Vector,
        radius: f64,
        strength: f64,
        linear: bool,
        velocity_change: bool,
    ) {
        let delta = at - origin;
        let distance = delta.size();
        if distance > radius || distance <= 0.0 {
            return;
        }
        let size = if linear {
            strength * (1.0 - distance / radius)
        } else {
            strength
        };
        self.add_impulse(delta / distance * size, velocity_change);
    }

    /// Adds the impulses given since the last tick to the velocity. A walking
    /// character still rising once a frame of gravity is taken off starts
    /// falling: 16.4 cm/s up launches it, 16.3 does not (gravity 980, 60 Hz),
    /// 8.3 and 8.1 at half gravity, 0.1 without gravity (UE 5.8.4,
    /// `damage_impulse.ues` `U*`, `G*`).
    fn apply_impulses(&mut self, owner: ActorId, world: &mut World) {
        if self.pending_impulse == Vector::ZERO {
            return;
        }
        self.velocity = self.velocity + self.pending_impulse;
        self.pending_impulse = Vector::ZERO;
        let rise = self.velocity.z + world.settings.gravity_z * self.gravity_scale * self.tick_dt;
        if !self.falling && !self.swimming && rise > 1e-4 {
            self.leave_base(owner, world);
            self.falling = true;
            world.log(format!("StartFalling {}", world.actor_name(owner)));
        }
    }

    /// The settings that drive horizontal velocity while walking.
    /// Whether the character is crouched (`bIsCrouched`).
    pub fn is_crouched(&self) -> bool {
        self.standing_half_height.is_some()
    }

    /// How much lower than its crouched bottom a character standing up on the
    /// ground ends up (UE 5.8.4, `crouch.ues`: crouched at 42.15 or 62.15 cm,
    /// a 90 cm capsule stands up at 90.151 cm).
    const STAND_UP_SINK: f64 = 1.999;

    /// Crouches or stands up as `wants_to_crouch` asks, before the frame's
    /// move. On the ground the capsule keeps its bottom where it is; in the
    /// air its centre (UE 5.8.4, `crouch.ues`). It stands up only where the
    /// full capsule fits.
    fn update_crouch(&mut self, owner: ActorId, world: &mut World) {
        let Some(Shape::Capsule {
            radius,
            half_height,
        }) = world
            .component::<ShapeComponent>(owner)
            .map(|s| s.shape.clone())
        else {
            return;
        };
        let set_half_height = |world: &mut World, h: f64| {
            if let Some(shape) = world.component_mut::<ShapeComponent>(owner) {
                shape.shape = Shape::Capsule {
                    radius,
                    half_height: h,
                };
            }
        };
        match (self.wants_to_crouch, self.standing_half_height) {
            (true, None) => {
                let crouched = self.crouched_half_height.clamp(radius, half_height);
                set_half_height(world, crouched);
                if !self.falling {
                    let at = world.location(owner);
                    world.set_location(
                        owner,
                        Vector::new(at.x, at.y, at.z - (half_height - crouched)),
                    );
                }
                self.standing_half_height = Some(half_height);
            }
            (false, Some(standing)) => {
                let at = world.location(owner);
                let rise = if self.falling {
                    0.0
                } else {
                    standing - half_height - Self::STAND_UP_SINK
                };
                let to = Vector::new(at.x, at.y, at.z + rise);
                set_half_height(world, standing);
                let blocked = world
                    .penetrations(owner, to)
                    .iter()
                    .any(|&(_, _, depth)| depth > 1e-6);
                if blocked {
                    set_half_height(world, half_height);
                } else {
                    world.set_location(owner, to);
                    self.standing_half_height = None;
                }
            }
            _ => {}
        }
    }

    /// The friction braking uses when `friction` turns the velocity: that
    /// friction, or `braking_friction` with `use_separate_braking_friction`,
    /// times `braking_friction_factor`, in every movement mode (documented;
    /// UE 5.8.4, `conformance/unreal/probes/braking_friction.ues`: walking,
    /// falling, over speed with input; a separate one leaves turning to
    /// `friction`).
    fn braking_friction(&self, friction: f64) -> f64 {
        let friction = if self.use_separate_braking_friction {
            self.braking_friction
        } else {
            friction
        };
        friction * self.braking_friction_factor
    }

    fn walking_settings(&self) -> Lateral {
        Lateral {
            friction: self.ground_friction,
            braking_friction: self.braking_friction(self.ground_friction),
            braking: self.braking_deceleration_walking,
            acceleration: self.max_acceleration,
        }
    }

    /// The settings that drive horizontal velocity while falling: air control
    /// scales acceleration, boosted (up to full control) below a horizontal speed
    /// (UE 5.8.4: 0.05 acts as 0.1 at 23.9 cm/s, as 0.05 at 27.3 cm/s; 1.0 is not
    /// raised; `conformance/unreal/probes/air_control.ues`).
    fn falling_settings(&self) -> Lateral {
        let speed = Vector::new(self.velocity.x, self.velocity.y, 0.0).size();
        let boost = if speed < self.air_control_boost_velocity_threshold {
            self.air_control_boost_multiplier
        } else {
            1.0
        };
        Lateral {
            friction: self.falling_lateral_friction,
            braking_friction: self.braking_friction(self.falling_lateral_friction),
            braking: self.braking_deceleration_falling,
            acceleration: self.max_acceleration * (self.air_control * boost).min(1.0),
        }
    }

    /// The horizontal velocity after one frame, as UE 5.8.4 computes it both
    /// walking and falling, with the friction, braking and acceleration of `how`
    /// (`conformance/unreal/probes/acceleration.ues`, `overspeed.ues`,
    /// `braking_stop.ues`, `air_control.ues`).
    ///
    /// With input, friction first turns the velocity toward the input direction,
    /// keeping its speed, then acceleration (scaled by the input's length) is added
    /// and the speed is capped at `max_walk_speed` times the input's length. A
    /// character already over that cap brakes instead of turning. If it is moving at
    /// all along the input, braking stops at the cap; acceleration then steers it
    /// without raising its speed. Without input it brakes, and stops at
    /// `BRAKING_STOP_SPEED` (`FRICTION_STOP_SPEED` with no braking deceleration).
    fn next_lateral_velocity(&self, how: &Lateral, dt: f64) -> Vector {
        let top = match self.standing_half_height {
            Some(_) if !self.falling => self.max_walk_speed_crouched,
            _ => self.max_walk_speed,
        };
        Self::next_velocity(
            Vector::new(self.velocity.x, self.velocity.y, 0.0),
            Vector::new(self.walk_input.x, self.walk_input.y, 0.0),
            top,
            how,
            self.braking_sub_step_time,
            false,
            dt,
        )
    }

    /// `next_lateral_velocity` for any velocity `v` and `input`, in three
    /// dimensions, capped at `top` times the input's length. In a fluid
    /// (`fluid`, swimming) the velocity also loses `friction * dt` of itself
    /// after friction has turned or braked it, before acceleration is added
    /// (UE 5.8.4, `swim_*.ues`: a swimmer coasting at 300 cm/s in a volume of
    /// `FluidFriction` 0.3 keeps `(1 - 0.3 dt)(1 - 0.15 dt)` of its speed a
    /// frame, one braking by 500 cm/s² loses `(0.3 v + 500) dt` and then
    /// `0.15 dt` of what is left).
    fn next_velocity(
        v: Vector,
        input: Vector,
        top: f64,
        how: &Lateral,
        braking_sub_step: f64,
        fluid: bool,
        dt: f64,
    ) -> Vector {
        // Braking is applied in steps: one if the frame is no longer than
        // `BrakingSubStepTime` (held to 1/75..1/20 s), otherwise steps of at
        // most that long and at most half of what is left; a step that would
        // reverse the velocity stops it (UE 5.8.4, `braking_friction.ues`:
        // `BrakingSubStepTime` 0.005 and 0.01 both brake a 1/60 s frame in two
        // halves, 1/33 in one; fitted).
        let max_step = braking_sub_step.clamp(1.0 / 75.0, 0.05);
        let braked_speed = |speed: f64| {
            let mut speed = speed;
            let mut left = dt;
            while left > 1e-6 {
                let step = if left > max_step {
                    max_step.min(0.5 * left)
                } else {
                    left
                };
                speed -= (how.braking_friction * speed + how.braking) * step;
                if speed <= 0.0 {
                    return speed;
                }
                left -= step;
            }
            speed
        };
        let kept = if fluid {
            1.0 - (how.friction * dt).min(1.0)
        } else {
            1.0
        };
        let drag = |v: Vector| v * kept;
        let amount = input.size().min(1.0);
        let speed = v.size();
        if amount <= 0.0 {
            let braked = braked_speed(speed);
            let stop = if how.braking > 0.0 {
                Self::BRAKING_STOP_SPEED
            } else {
                Self::FRICTION_STOP_SPEED
            };
            if speed == 0.0 || braked <= stop {
                Vector::ZERO
            } else {
                drag(v * (braked / speed))
            }
        } else {
            let dir = input / input.size();
            let max_speed = top * amount;
            let over = Self::OVER_SPEED_KEPT_SQUARED * max_speed * max_speed;
            let (steered, limit) = if speed * speed > over {
                let mut braked = braked_speed(speed).max(0.0);
                if v.dot(dir) > 0.0 {
                    braked = braked.max(max_speed);
                }
                // The limit is the speed left after the fluid's drag too (UE
                // 5.8.4, `swim_shore.ues` `WalkIn`: walking into water at 600
                // cm/s it keeps (1 - 0.3 dt)(1 - 0.15 dt) of its speed a frame).
                let braked_on = braked * kept;
                let limit = if braked_on * braked_on > over {
                    braked_on
                } else {
                    max_speed
                };
                (v * (braked / speed), limit)
            } else {
                let pull = (how.friction * dt).min(1.0);
                (v - (v - dir * speed) * pull, max_speed)
            };
            let next = drag(steered) + dir * (how.acceleration * amount * dt);
            if next.size() > limit {
                next * (limit / next.size())
            } else {
                next
            }
        }
    }

    /// A character about to make a move (`delta`) that starts inside
    /// something it could not stand on is first pushed out of it, to 0.125 cm
    /// clear along the shortest way out, without a hit; the push is not part
    /// of the ground covered (UE 5.8.4, `conformance/unreal/probes/penetration.ues`:
    /// 5 and 8 cm into a wall, walking into, away from, along or diagonally
    /// at it, falling beside it, its axis 10 cm inside it, or teleported 90 cm
    /// into it). One that does not move stays inside (`CStill*`, `CTele`, `CLid`).
    fn push_out_to_move(owner: ActorId, world: &mut World, delta: Vector) {
        if delta.size() >= 1e-9 {
            world.depenetrate(owner, |normal| normal.z < Self::WALKABLE_FLOOR_Z);
        }
    }

    /// Moves by `delta`, sliding along whatever blocks the way. On landing, returns
    /// the fraction of the move made before touching down. What is left after the
    /// first blocking hit is that share of `after_hit` rather than of `delta`:
    /// falling, `delta` moves at the frame's average velocity, `after_hit` at its
    /// final one (UE 5.8.4, `examples/walk.ues` frames 118-121 and
    /// `conformance/unreal/probes/edges.ues`: a character jumping along a wall that
    /// it touches rises g * dt * dt / 2 less, 0.136 cm, in a frame it is blocked
    /// at the start of).
    fn slide(
        &mut self,
        owner: ActorId,
        world: &mut World,
        delta: Vector,
        after_hit: Vector,
    ) -> Option<f64> {
        let mut remaining = delta;
        let mut blocker = None;
        // Fraction of the move made so far, each slide taking up part of what was left.
        let mut used = 0.0;
        for attempt in 0..3 {
            if remaining.size() < 1e-9 {
                break;
            }
            let before = world.location(owner);
            let Some(hit) = world.move_actor(owner, remaining, true) else {
                break;
            };
            if blocker.is_none() {
                blocker = Some(hit.actor);
                // Every frame a move is blocked is a hit, also while the
                // character keeps pressing into the same wall (UE 5.8.4,
                // `events.ues` `Bumper`); but walking up the slope it already
                // stands on is not (UE 5.8.4, an exported level's 15 degree ramp:
                // only the frame it walks onto the ramp hits it).
                if !self.silent && (self.falling || !self.walks_along_floor(&hit)) {
                    world.notify_hit(owner, &hit);
                }
            }
            if !world.is_valid(owner) {
                return None;
            }
            if !self.silent {
                self.push_body(owner, world, &hit);
            }
            used += (1.0 - used) * hit.time;
            // It lands on what it can stand on even while still rising (UE
            // 5.8.4, `swim_shore.ues` `RampUp`: swimming up a ramp out of the
            // water, it falls at 100 cm/s up and lands on the ramp next frame).
            if self.falling
                && hit.walk_normal().z >= Self::WALKABLE_FLOOR_Z
                && Self::touches_within_radius(owner, world, &hit)
                && self.perch_allows(owner, world, &hit, false)
            {
                self.last_blocker = blocker;
                return Some(used);
            }
            // A walker treats anything too steep to stand on as a vertical wall, so that
            // sliding along it cannot carry the character up the slope.
            let mut normal = hit.normal;
            if !self.falling && hit.walk_normal().z < Self::WALKABLE_FLOOR_Z {
                let flat = Vector::new(normal.x, normal.y, 0.0);
                if flat.size() < 1e-6 {
                    break;
                }
                normal = flat / flat.size();
            }
            let left = if attempt == 0 {
                after_hit * (1.0 - hit.time)
            } else {
                remaining * (1.0 - hit.time)
            };
            // A step-up makes the rest of the blocked move, so the climb loses none of it.
            // A character is not stepped up onto: walking into one, the rest of the
            // move only slides along it (UE 5.8.4, `character_block.ues` `P*`: walking
            // into a standing character stops one pull-back short, where a static
            // capsule (`C*`) is pressed up to again; `ledge_settings.ues` `NLdiag`).
            if !self.falling
                && hit.walk_normal().z < Self::WALKABLE_FLOOR_Z
                && world
                    .component::<CharacterMovementComponent>(hit.actor)
                    .is_none()
                && self.step_up(owner, world, left)
            {
                break;
            }
            if !self.falling && normal.z >= Self::WALKABLE_FLOOR_Z {
                // Walking into something it can walk up, such as a ramp or an edge
                // it is perched on: redo the whole move, keeping its horizontal
                // length and its speed, and rise with the surface.
                world.set_location(owner, before);
                let rise = -(normal.x * remaining.x + normal.y * remaining.y) / normal.z;
                remaining = Vector::new(remaining.x, remaining.y, rise.max(remaining.z));
                continue;
            }
            remaining = left - normal * left.dot(normal);
            let into = self.velocity.dot(normal);
            // Root motion's velocity is kept whatever blocks it (UE 5.8.4,
            // `rootmotion_sources.ues` `S11`: held at a wall, a move-to force
            // leaves its full velocity, and the next frame hits the wall again).
            if into < 0.0 && self.root_velocity.is_none() {
                self.velocity = self.velocity - normal * into;
            }
        }
        self.last_blocker = blocker;
        None
    }

    /// Tries to climb onto what blocked a walking move, from where the move
    /// stopped: lift until the bottom of the capsule is `max_step_height` above
    /// the floor (by `max_step_height` less the floor gap), make the rest of the move
    /// (`delta`) horizontally, stopping short of anything in the way as every
    /// blocked move does, then look down for a floor (an edge counts, as in
    /// `find_floor`). The step is kept if that floor is at most `max_step_height`
    /// above the one the character stood on; otherwise the character goes back to
    /// where it was blocked. UE 5.8.4 (`conformance/unreal/probes/step_up.ues`,
    /// `step_limit.ues`): a step whose top is 45.0 cm above the floor is climbed
    /// in one frame, 45.2 is not, however high the character stands within its
    /// floor band; the climb keeps the whole move, so a character ends the frame
    /// perched on the step's edge.
    ///
    /// Against a wall too high to climb, the lifted move is blocked by the wall
    /// and the floor found is the one the character was on, so the step is kept:
    /// UE 5.8.4 makes the rest of a blocked move again, stopping short of the
    /// wall a second time (`conformance/unreal/probes/blocked_walk.ues`: walking
    /// 10 cm a frame into a wall 5 cm away ends 0.607 cm from it, the pull-back of
    /// the 6.01 cm left after first stopping 1.01 cm short; `examples/walk.ues`
    /// frame 67 likewise). In one lane there (`Wf9`, 9 cm away) Unreal does
    /// not make that second move. That is down to where the lane is, not to how
    /// it moves: the same approach repeated at 30 places along the same wall
    /// skips it only at y = -3500 (`blocked_repeat.ues`), and 24 lanes before
    /// another wall all make it (`blocked_redo.ues`); unrealrs always makes it.
    ///
    /// The lift is what decides a step too high to climb whose edge is still
    /// below the lifted capsule's middle (UE 5.8.4, `step_fail.ues`, a 20/50
    /// capsule 2.15 cm above the floor): lifted 42.85 cm, the capsule's rounded
    /// bottom meets the edge of a 60 cm step 5 cm below the centre of its lower
    /// hemisphere, 19.36 cm out from its axis, so the rest of the move ends
    /// nearer the face than a flat wall allows (0.375 cm from it for a move of
    /// 10 cm begun 0.5 cm away); a 55 cm step's edge is met far enough in for the
    /// capsule to stand on it, too high, so the step and the rest of the move are
    /// both undone (1.01 cm); from 65 cm up the edge meets the capsule's straight
    /// side and it is a wall.
    ///
    /// A step-up whose lifted move makes no headway (less than
    /// `World::MIN_BLOCKED_ADVANCE`) against a flat face is undone, and its hits
    /// with it: a character pressing straight into a wall hits only the wall each
    /// frame (UE 5.8.4, `events.ues` `Bumper`; `press_floor_hits.ues`, gaps of
    /// 0.001 to 0.1 cm, walls and boxes 60 to 400 cm high). Stopped by an edge or
    /// corner instead (a box turned to face it with a vertical edge, a convex
    /// pillar, a step's top edge met by the lifted capsule's rounded bottom), the
    /// step-up is kept without headway, and stepping back down hits the floor
    /// every frame (`press_floor_hits.ues` `Y*`; `blocked_walk.ues` `Hf0_05`,
    /// frame 6).
    ///
    /// A tilted character looks down for
    /// the floor with its own tilted shape, `max_step_height + 2 * MAX_FLOOR_DIST`
    /// from the lifted height (6.95 cm below where it started, for a 2.15 cm floor
    /// gap). If that finds a walkable floor, the character ends the frame
    /// `FLOOR_GAP` above it, measured with the tilted shape, and the frame's own
    /// floor check is skipped; the next one stands it back at its upright height.
    /// If it finds none, the upright floor check below decides, and the velocity
    /// does not become the ground covered. UE 5.8.4 (`tilted.ues`, 20/50 capsules
    /// walking 5 cm a frame into a wall): pitched 20 degrees (lowest point 3.96 cm
    /// above the floor) it sits at 50.34 cm for the frame it reaches the wall,
    /// rolled 30 (6.17 cm) at 48.13; pitched 20 and rolled 30 (7.74 cm), pitched 60
    /// or 90, or rolled 60, it stays at 52.15 and does not move the next frame.
    /// The floor hit of the step back down is that look's: it hits the floor only
    /// if the tilted shape found it (`tilted.ues` `WP20`, `WR30`;
    /// `tilted_step_reach.ues`: rolled 32.8 degrees, 6.95 cm up, hits it, rolled
    /// 33.1, 7.04 cm up, does not), even where the upright check then keeps it on
    /// the floor.
    fn step_up(&mut self, owner: ActorId, world: &mut World, delta: Vector) -> bool {
        let Some(old) = self.find_floor_within(owner, world, Self::FLOOR_REACH, false) else {
            return false;
        };
        let start = world.location(owner);
        let lift = (self.max_step_height - old.gap).max(0.0);
        world.move_actor(owner, Vector::new(0.0, 0.0, lift), true);
        let lifted = world.location(owner);
        let forward = Vector::new(delta.x, delta.y, 0.0);
        // Whether the lifted move was stopped by an edge or corner of what is in the way.
        let mut against_edge = false;
        if let Some(hit) = world.move_actor(owner, forward, true) {
            against_edge = world.hit_on_edge(&hit);
            // Blocked while lifted: slide what is left along the obstacle, as a
            // vertical wall (UE 5.8.4, `blocked_walk.ues`: walking at 30 degrees into
            // a wall, the frame that reaches it still covers the move's full length along it).
            let flat = Vector::new(hit.normal.x, hit.normal.y, 0.0);
            if flat.size() > 1e-6 {
                let normal = flat / flat.size();
                let left = forward * (1.0 - hit.time);
                world.move_actor(owner, left - normal * left.dot(normal), true);
            }
        }
        let moved = world.location(owner);
        let progress = Vector::new(moved.x - lifted.x, moved.y - lifted.y, 0.0);
        // Moved by a montage's root motion, it keeps such a step-up too, and
        // hits the floor stepping back down every frame (UE 5.8.4,
        // `anim_rootmotion.ues` `R8`, pressed into a flat wall at 300 cm/s);
        // moved by a root motion source it does not (`rootmotion_sources.ues`
        // `S11`, at 1700 cm/s). Fitted to those two cases.
        if progress.size() < World::MIN_BLOCKED_ADVANCE
            && !against_edge
            && self.anim_root_motion.is_none()
        {
            world.set_location(owner, start);
            return false;
        }
        // Whether the step-down hits the floor it lands on (see below).
        let mut hits_floor = true;
        if world.is_tilted(owner) {
            let down = self.max_step_height + 2.0 * Self::MAX_FLOOR_DIST;
            let found = world
                .sweep_actor(owner, Vector::new(0.0, 0.0, -down))
                .filter(|hit| hit.walk_normal().z >= Self::WALKABLE_FLOOR_Z);
            match (found, world.shape_bottom(owner)) {
                (Some(hit), Some(bottom)) => {
                    let rise = bottom - hit.distance - old.height;
                    if rise > self.max_step_height + Self::ROUNDING_SLACK {
                        world.set_location(owner, start);
                        return false;
                    }
                    world.move_actor(
                        owner,
                        Vector::new(0.0, 0.0, Self::FLOOR_GAP - hit.distance),
                        true,
                    );
                    if !self.silent {
                        world.notify_hit(owner, &hit);
                    }
                    self.step_found_floor = true;
                    return true;
                }
                _ => {
                    self.keeps_velocity = true;
                    hits_floor = false;
                }
            }
        }
        let reach = moved.z - start.z + Self::FLOOR_REACH;
        // It must come to rest on what it stepped onto: a slope too steep to
        // stand on does not count, whatever lies below it.
        let stepped = match self.find_floor_within(owner, world, reach, true) {
            Some(floor) => {
                let rise = floor.height - old.height;
                (rise <= self.max_step_height + Self::ROUNDING_SLACK).then_some(floor.gap)
            }
            _ => None,
        };
        match stepped {
            Some(gap) => {
                world.move_actor(owner, Vector::new(0.0, 0.0, Self::FLOOR_GAP - gap), true);
                // Stepping down onto what it stepped up to hits it (UE 5.8.4,
                // `events.ues` `Bumper`: the frame it reaches the wall it also
                // hits the floor).
                if let Some(hit) = world
                    .sweep_actor(owner, Vector::new(0.0, 0.0, -Self::FLOOR_REACH))
                    .filter(|_| hits_floor && !self.silent)
                {
                    world.notify_hit(owner, &hit);
                }
                true
            }
            None => {
                world.set_location(owner, start);
                false
            }
        }
    }

    fn walk(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        let requested = self.requested_velocity.take();
        self.velocity = match requested {
            // Root motion replaces the velocity; walking, only its
            // horizontal part (UE 5.8.4, `anim_rootmotion.ues` `R5`: a root
            // rising as it moves forward moves the character forward only).
            _ if self.root_velocity.is_some() => {
                let v = self.root_velocity.unwrap_or(Vector::ZERO);
                Vector::new(v.x, v.y, 0.0)
            }
            Some(requested) => crate::ai::requested_move_velocity(
                self.velocity,
                requested,
                self.max_acceleration,
                self.ground_friction,
                dt,
            ),
            None => self.next_lateral_velocity(&self.walking_settings(), dt),
        };
        // Additive root motion sources add to the move, not to the velocity
        // kept for the next frame (UE 5.8.4, `rootmotion_sources.ues` `S2`:
        // walking speeds up to `MaxWalkSpeed` along its input meanwhile).
        let added = Vector::new(self.added_velocity.x, self.added_velocity.y, 0.0);
        let velocity = self.velocity + added;
        Self::push_out_to_move(owner, world, velocity * dt);
        let before = world.location(owner);
        self.step_found_floor = false;
        // A tilted character that starts the frame with its upright capsule in the
        // floor (sat on its tilted capsule by last frame's step-up) keeps its
        // velocity this frame (UE 5.8.4, `tilted.ues` `WR30` and
        // `tilted_step_reach.ues` `P32_8`, 1.87 and 2.63 cm in: a second frame
        // without moving; `tilted.ues` `WP20`, 0.34 cm clear of it: one).
        self.keeps_velocity =
            world.is_tilted(owner) && self.find_floor(owner, world).is_some_and(|f| f.gap < 0.0);
        // The move follows the plane of the floor it stands on, keeping its
        // horizontal length: up or down a slope, and off the end of one, still
        // rising or sinking with it for that frame (UE 5.8.4, an exported level's
        // 15 degree ramp, `export/meshes.ues`: walking off its high end at 10 cm a
        // frame, perched on its top edge, the character rises 2.68 cm the frame it
        // finds no floor, then falls from there).
        let mut delta = velocity * dt;
        if let Some(n) = self.floor_plane.filter(|n| n.z > 0.0) {
            delta.z = -(n.x * delta.x + n.y * delta.y) / n.z;
        }
        self.slide(owner, world, delta, delta);
        // After a blocked move the velocity becomes the ground covered this frame
        // (UE 5.8.4, `conformance/unreal/probes/blocked_walk.ues`: after covering
        // 4.39 cm of a 10 cm move, the next move is (4.39 * 60 + 2048 / 60) / 60 cm,
        // and after a frame without moving it is 2048 / 60 / 60 cm), unless
        // `keeps_velocity`, or root motion moved it: its velocity stays the
        // root motion's (UE 5.8.4, `anim_rootmotion.ues` `R8`: pressed into a
        // wall by root motion, the frame after it ends it still moves on).
        if self.last_blocker.is_some()
            && self.root_velocity.is_none()
            && dt > 0.0
            && world.is_valid(owner)
        {
            let moved = world.location(owner) - before;
            self.velocity = if self.keeps_velocity {
                velocity
            } else {
                Vector::new(moved.x, moved.y, 0.0) / dt
            };
        }
        if self.step_found_floor {
            return;
        }
        // Stay on the floor: follow it down a slope or step, or start falling
        // (from the next tick) where there is none within reach. A character
        // standing still on a floor last frame's check accepted keeps whatever
        // gap it has (UE 5.8.4, `crouch.ues`: stood up 0.151 cm above the
        // floor, it stays there); after landing, or starting in the floor, it
        // checks again.
        let still = velocity == Vector::ZERO && self.walk_input == Vector::ZERO;
        let keep = still && self.floor_accepted;
        let found = self.find_floor(owner, world);
        self.floor_surface = found.as_ref().map(|floor| (floor.actor, floor.normal));
        self.floor_plane = found.as_ref().map(|floor| floor.plane);
        match found {
            Some(floor) => {
                if !keep {
                    Self::keep_floor_gap(owner, world, &floor);
                    self.floor_accepted = floor.gap >= 0.0;
                }
                self.press_base(owner, world, floor.actor, floor.height);
                self.set_base(world, floor.actor);
            }
            None if !self.can_walk_off_ledges() => {
                // The move is undone and made along the ledge instead (UE 5.8.4,
                // `ledge_settings.ues`; crouched, `crouch.ues` `Ledge`).
                world.set_location(owner, before);
                self.move_along_ledge(owner, world, velocity * dt, dt);
            }
            None => {
                self.falling = true;
                self.leave_base(owner, world);
                world.log(format!("StartFalling {}", world.actor_name(owner)));
            }
        }
    }

    /// A walking character that may not walk off a ledge, back where it was
    /// before a move (`delta`) that would have left it without a floor, makes
    /// the move along the ledge instead: without its part across the edge it is
    /// perched on. If that keeps it on a floor, its velocity becomes that move;
    /// otherwise the move is undone and it stops. UE 5.8.4 (`ledge_settings.ues`
    /// `NL200`: walking straight at the edge at 10 cm a frame it ends perched
    /// 19.3156 cm past it, the last move that kept a floor, and each later move
    /// is undone again; `ledge_angle.ues`: walking at 45 degrees to the edge it
    /// slides along it, the next frame's velocity being that slide).
    ///
    /// `delta` is the frame's whole move, at the velocity before the undone move
    /// was blocked. A move along the ledge that anything blocks is undone too,
    /// with its hits, and the character stops (UE 5.8.4, `character_block.ues`
    /// `KW*`, `KP*`: walking at 45 degrees along a ledge into a wall or a
    /// standing character, it stays where it was each frame, from rest again;
    /// `ledge_settings.ues` `NLdiag`).
    fn move_along_ledge(&mut self, owner: ActorId, world: &mut World, delta: Vector, dt: f64) {
        let before = world.location(owner);
        let across = self
            .find_floor(owner, world)
            .map(|floor| Vector::new(floor.normal.x, floor.normal.y, 0.0))
            .filter(|n| n.size() > 1e-6)
            .map(|n| n / n.size());
        let flat = Vector::new(delta.x, delta.y, 0.0);
        let along = match across {
            Some(n) if flat.dot(n) > 0.0 => flat - n * flat.dot(n),
            _ => Vector::ZERO,
        };
        if along.size() > 1e-9 && dt > 0.0 {
            self.silent = true;
            self.slide(owner, world, along, along);
            self.silent = false;
            if self.last_blocker.is_none() {
                if let Some(floor) = self.find_floor(owner, world) {
                    Self::keep_floor_gap(owner, world, &floor);
                    let moved = world.location(owner) - before;
                    self.velocity = Vector::new(moved.x, moved.y, 0.0) / dt;
                    return;
                }
            }
            world.set_location(owner, before);
        }
        self.velocity = Vector::ZERO;
    }

    /// Whether a walking character may walk off a ledge, where there is no floor
    /// within reach (`bCanWalkOffLedges`).
    fn can_walk_off_ledges(&self) -> bool {
        self.can_walk_off_ledges
            && !(self.is_crouched() && !self.can_walk_off_ledges_when_crouching)
    }

    /// Stands on `actor`: from now on the character follows its moves.
    ///
    /// This also stands in for Unreal's tick order. A character ticks after
    /// anything it has stood on, but before other movers, so the first time it
    /// stands on something, that base's moves are followed from the start of
    /// the frame: the base has not made this frame's move yet when the character
    /// lands. UE 5.8.4, `moving_base2.ues`: landing on a platform moving 1.667 cm
    /// a frame, a character is carried 3.333 cm the next frame, then 1.667 a
    /// frame (`LandOn`); landing back on the platform it jumped from, only one
    /// frame's move (`JumpX`).
    fn set_base(&mut self, world: &World, actor: ActorId) {
        let reference = match self.base {
            Some((old, _)) if old == actor => world.world_transform(actor),
            _ if self.stood_on.contains(&actor) => world.world_transform(actor),
            _ => {
                self.stood_on.push(actor);
                world.frame_start_transform(actor)
            }
        };
        self.base = Some((actor, reference));
    }

    /// Leaves its movement base, taking the base's velocity at the character
    /// along: the velocity and spin it moved with the frame before, the spin
    /// turned into the speed of the point where the character is (UE 5.8.4,
    /// `moving_base.ues` `WalkAgainst`, `WalkAcross`: walking off a platform
    /// moving at 200 or 300 cm/s, the character falls on at its walking velocity
    /// plus the platform's; `WalkWith`: still 200 cm/s when the platform was
    /// stopped short that frame; `moving_base2.ues` `JumpX`: jumping off one,
    /// likewise; `SpinOff`: walking off a platform turning at 90 deg/s, 135.6 cm
    /// from its centre, it takes 213 cm/s along the turn).
    fn leave_base(&mut self, owner: ActorId, world: &World) {
        let around = match self.base {
            Some((base, _)) if world.is_valid(base) => world.location(owner) - world.location(base),
            _ => Vector::ZERO,
        };
        self.velocity = self.velocity + self.base_velocity + self.base_spin.cross(around);
        self.base = None;
        self.base_velocity = Vector::ZERO;
        self.base_spin = Vector::ZERO;
    }

    /// Based movement: a character standing on something that has moved or
    /// turned since its last floor check is carried with it first, keeping its
    /// place relative to the base, and turned by the base's change in yaw
    /// unless `ignore_base_rotation`. Its own velocity is left as it was
    /// (UE 5.8.4, `moving_base.ues`, `moving_spin.ues`: carried in the same frame
    /// the base moves, up, down, sideways or around, to 0.0001 cm; a character
    /// walking on a turning platform keeps walking straight in the world).
    ///
    /// Returns the base's velocity (cm/s) and spin (rad/s) over the frame.
    fn follow_base(&mut self, owner: ActorId, world: &mut World, dt: f64) -> (Vector, Vector) {
        let still = (Vector::ZERO, Vector::ZERO);
        let Some((base, old)) = self.base else {
            return still;
        };
        if !world.is_valid(base) {
            // Gone: nothing to follow, and nothing to take along when falling
            // (UE 5.8.4, `moving_base.ues` `Gone`).
            self.base = None;
            self.base_velocity = Vector::ZERO;
            self.base_spin = Vector::ZERO;
            return still;
        }
        let now = world.world_transform(base);
        if now == old {
            return still;
        }
        let at = world.world_transform(owner);
        // The bottom of the capsule is carried, the capsule kept upright
        // (UE 5.8.4, `push_stand.ues` `Saw`: on a plank tipping 1.221
        // degrees about a hinge 70 cm off, a character 2.15 cm above it
        // moves 0.137 cm along it, as its bottom does, not 1.2 cm as its
        // centre would).
        let feet = Vector::new(0.0, 0.0, -Self::half_height(owner, world));
        let local = old
            .rotation
            .inverse()
            .rotate_vector(at.translation + feet - old.translation)
            / old.scale;
        let delta = now.transform_position(local) - feet - at.translation;
        world.move_actor(owner, delta, true);
        let change = (now.rotation * old.rotation.inverse()).normalized();
        if !self.ignore_base_rotation {
            let turn = change.rotator().yaw;
            if turn != 0.0 {
                let r = at.rotation.rotator();
                let location = world.location(owner);
                world.set_world_transform(
                    owner,
                    Transform::new(
                        Rotator::new(r.pitch, r.yaw + turn, r.roll),
                        location,
                        at.scale,
                    ),
                );
            }
        }
        self.base = Some((base, now));
        if dt <= 0.0 {
            return still;
        }
        // The spin as an axis times an angle, the shorter way round.
        let sign = if change.w < 0.0 { -1.0 } else { 1.0 };
        let axis = Vector::new(change.x, change.y, change.z) * sign;
        let half = axis.size().atan2(change.w * sign);
        let spin = if axis.size() > 1e-12 {
            axis * (2.0 * half / axis.size() / dt)
        } else {
            Vector::ZERO
        };
        ((now.translation - old.translation) / dt, spin)
    }

    /// The half-height of the character's capsule (its radius for a sphere).
    fn half_height(owner: ActorId, world: &World) -> f64 {
        let s = world.world_transform(owner).scale;
        match world.component::<ShapeComponent>(owner).map(|c| &c.shape) {
            Some(Shape::Capsule { half_height, .. }) => half_height * s.z.abs(),
            Some(Shape::Sphere { radius }) => radius * s.z.abs(),
            _ => 0.0,
        }
    }

    fn fall(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        self.floor_accepted = false;
        self.floor_surface = None;
        self.floor_plane = None;
        self.base = None;
        let gravity = world.settings.gravity_z * self.gravity_scale;
        let v0 = self.velocity;
        let lateral = match self.root_velocity {
            Some(v) => v,
            None => self.next_lateral_velocity(&self.falling_settings(), dt),
        };
        // No faster down than the volume's terminal velocity (UE 5.8.4,
        // `swim_volumes.ues` `AirFall`: in a volume with `TerminalVelocity`
        // 200 a falling character's vertical speed stops at 200 cm/s, its
        // move that frame being the average of the last speed and 200; its
        // horizontal speed is not limited).
        let terminal = PhysicsVolume::at(world, world.location(owner))
            .1
            .terminal_velocity;
        let z = match self.root_velocity {
            Some(v) if self.root_sets_z => v.z,
            _ => (v0.z + gravity * dt).max(-terminal),
        };
        self.velocity = Vector::new(lateral.x, lateral.y, z);
        // A falling character moves by the average of its old and new velocity
        // (UE 5.8.4: half of each frame's change in speed shows in that frame's move);
        // root motion moves it by its own velocity, but for gravity's part
        // (UE 5.8.4, `anim_rootmotion.ues` `R6`, `R7`; `rootmotion_sources.ues`
        // `S3`, `S5`).
        let mut delta = (v0 + self.velocity) * (0.5 * dt);
        if self.root_velocity.is_some() {
            delta.x = self.velocity.x * dt;
            delta.y = self.velocity.y * dt;
            if self.root_sets_z {
                delta.z = self.velocity.z * dt;
            }
        }
        delta = delta + self.added_velocity * dt;
        let after_hit = (self.velocity + self.added_velocity) * dt;
        Self::push_out_to_move(owner, world, delta);
        if let Some(used) = self.slide(owner, world, delta, after_hit) {
            self.falling = false;
            self.velocity.z = 0.0;
            world.log(format!("Landed {}", world.actor_name(owner)));
            // Walk for the rest of the frame, as UE 5.8.4 does: a character landing
            // mid-frame still covers the frame's full walking distance
            // (conformance/unreal/probes/ledges.ues, Drop50).
            self.walk(owner, world, dt * (1.0 - used));
        }
    }
}

/// Pushing simulated bodies (`bEnablePhysicsInteraction`), as measured in UE
/// 5.8.4 with `conformance/unreal/probes/push_*.ues`.
impl CharacterMovementComponent {
    /// cm/s: a body none of whose velocity's components is faster than this
    /// is at rest, and a character's hit gives it only the initial push
    /// (UE 5.8.4, `push_walk.ues`: a 200 kg box and ball nudged to 0.86 and
    /// 0.89 cm/s by one are given another initial push at the next hit; at
    /// 1.34 and 1.78 cm/s the full push).
    const AT_REST_SPEED: f64 = 1.0;
    /// The share of `InitialPushForceFactor` a body at rest is given as an
    /// impulse (kg cm/s): UE 5.8.4 (`push_walk.ues` `Ball`, `BallM200`): 23 kg
    /// and 200 kg balls walked into at 600 and 417 cm/s all take 250 kg cm/s
    /// with the default factor 500; `push_props.ues` `Init0`: with 0 a box is
    /// never pushed at all.
    const INITIAL_PUSH_SHARE: f64 = 0.5;
    /// The share of an initial push's speed a box keeps in Unreal, which
    /// rocks on the floor where unrealrs's static friction stops it (UE
    /// 5.8.4, `push_walk.ues`: 37, 50 and 5 kg boxes keep 3.5, 3.3 and 36
    /// cm/s of 6.7, 5 and 50, and are pushed in full at the next hit; a
    /// 200 kg box, nudged 1.25 cm/s a hit, after four).
    const NUDGE_KEPT: f64 = 0.5;

    /// Where a move of the character's capsule met `body`: on a tilted box
    /// face, where the capsule first touches it (`tilted_face_contact`);
    /// otherwise the point of the capsule's axis nearest the body (on a level
    /// face, as low as the face reaches, which is the centre of the capsule's
    /// lower hemisphere above the floor; UE 5.8.4 mostly reports that height),
    /// out to the surface along the hit normal.
    fn impact_point(owner: ActorId, world: &World, hit: &Hit, body: ActorId) -> Vector {
        let at = world.location(owner);
        let (radius, half) = match world.component::<ShapeComponent>(owner).map(|s| &s.shape) {
            Some(Shape::Capsule {
                radius,
                half_height,
            }) => {
                let s = world.world_transform(owner).scale;
                (radius * s.x.abs(), half_height * s.z.abs())
            }
            Some(Shape::Sphere { radius }) => (*radius, *radius),
            _ => (0.0, 0.0),
        };
        let (lower, upper) = (at.z - (half - radius), at.z + (half - radius));
        let t = world.world_transform(body);
        let z = match world.component::<ShapeComponent>(body).map(|s| &s.shape) {
            Some(Shape::Sphere { .. }) => t.translation.z,
            Some(Shape::Box { half_extent }) => {
                let ends = (
                    Vector::new(at.x, at.y, lower),
                    Vector::new(at.x, at.y, upper),
                );
                if let Some(point) = tilted_face_contact(&t, *half_extent, hit.normal, ends) {
                    return point;
                }
                let (bottom, top) = body_extent_z(world, body);
                lower.max(bottom).min(top)
            }
            _ => {
                let (bottom, top) = body_extent_z(world, body);
                lower.max(bottom).min(top)
            }
        };
        Vector::new(at.x, at.y, z.clamp(lower, upper)) - hit.normal * radius
    }

    /// A blocking hit on a simulated body pushes it, along the hit normal at
    /// the impact point (UE 5.8.4, `push_walk.ues`, `push_props.ues`): a body
    /// at rest (`AT_REST_SPEED`) gets `INITIAL_PUSH_SHARE` ×
    /// `InitialPushForceFactor` as an impulse; a moving one
    /// `PushForceFactor` for the frame (750000 × 1/60 = 12500 kg cm/s, which
    /// a 37 kg box takes as 334 cm/s), however fast the character goes or
    /// the body already moves. Both are per kg of the body with
    /// `bPushForceScaledToMass`. `bPushForceUsingZOffset` moves the point to
    /// `PushForcePointZOffsetFactor` of the body's height above or below its
    /// centre. The character's own move is blocked as by anything else.
    /// `bScalePushForceToVelocity`, the touch forces and `Mass` change
    /// nothing in these probes and are not modelled.
    fn push_body(&mut self, owner: ActorId, world: &mut World, hit: &Hit) {
        if !self.physics.enabled || self.tick_dt <= 0.0 {
            return;
        }
        let body = hit.actor;
        let Some(rb) = world.component::<crate::physics::RigidBodyComponent>(body) else {
            return;
        };
        let v = rb.velocity;
        let mass = rb.mass;
        let ball = matches!(
            world.component::<ShapeComponent>(body).map(|s| &s.shape),
            Some(Shape::Sphere { .. })
        );
        // What earlier initial pushes left a box or other non-ball body
        // moving, which static friction stops here at once, and Unreal's
        // solver only partly: the body counts as moving once that is above
        // `AT_REST_SPEED`.
        let frame = world.frame();
        let nudged = match self.nudged {
            Some((b, f, speed)) if b == body && f + 1 >= frame => speed,
            _ => 0.0,
        };
        let at_rest = v.x.abs() <= Self::AT_REST_SPEED
            && v.y.abs() <= Self::AT_REST_SPEED
            && v.z.abs() <= Self::AT_REST_SPEED
            && nudged <= Self::AT_REST_SPEED;
        let per_kg = if self.physics.push_force_scaled_to_mass {
            mass
        } else {
            1.0
        };
        let size = if at_rest {
            Self::INITIAL_PUSH_SHARE * self.physics.initial_push_force_factor
        } else {
            self.physics.push_force_factor * self.tick_dt
        } * per_kg;
        self.nudged =
            (at_rest && !ball).then_some((body, frame, nudged + Self::NUDGE_KEPT * size / mass));
        if size == 0.0 {
            return;
        }
        let mut point = Self::impact_point(owner, world, hit, body);
        if self.physics.push_force_using_z_offset {
            let (bottom, top) = body_extent_z(world, body);
            point.z = 0.5 * (bottom + top)
                + self.physics.push_force_point_z_offset_factor * 0.5 * (top - bottom);
        }
        crate::physics::add_impulse_at(world, body, -hit.normal * size, point);
    }

    /// A walking character presses down on the simulated body it stands on
    /// with its weight, `Mass` × gravity × `StandingDownwardForceScale`, at
    /// the floor under it (UE 5.8.4, `push_stand.ues` `Saw*`: a hinged plank
    /// stood on 70 cm off its pivot turns as if 100 kg stood there; scale 0,
    /// or `bEnablePhysicsInteraction` off, leaves it level).
    fn press_base(&self, owner: ActorId, world: &mut World, base: ActorId, floor_z: f64) {
        if !self.physics.enabled || self.tick_dt <= 0.0 {
            return;
        }
        if world
            .component::<crate::physics::RigidBodyComponent>(base)
            .is_none()
        {
            return;
        }
        let force = self.physics.mass
            * world.settings.gravity_z
            * self.gravity_scale
            * self.physics.standing_downward_force_scale;
        if force == 0.0 {
            return;
        }
        let at = world.location(owner);
        crate::physics::add_force_at(
            world,
            base,
            Vector::new(0.0, 0.0, force),
            Vector::new(at.x, at.y, floor_z),
            self.tick_dt,
        );
    }
}

/// The lowest and highest z of an actor's root shape.
/// Below this, a box face's normal is taken as level: the capsule's side
/// lies flat along it and touches the whole height they share, where Unreal
/// reports no one point (UE 5.8.4, `push_walk.ues`: z 22.15 mostly, 37.34
/// on some flat boxes). A face pitched 0.0013° (2.3e-5) is tilted.
const LEVEL_FACE_NORMAL_Z: f64 = 1e-6;

/// Where a capsule whose axis runs between `ends` (lower, upper) first
/// touches the face of the box `t`, `half_extent` that faces `normal` (the
/// hit normal, out of the box), when that face is tilted: the end of the
/// axis nearer the face's plane, projected onto it and kept within the face,
/// so the capsule's lower hemisphere meets a face leaning away from it below
/// its centre, and its side the top edge of one leaning towards it. UE 5.8.4
/// pushes there (`push_walk.ues`: pitched back 0.0013–0.055° the point is
/// the top edge, z 49.97–50.0; pitched forward 2.41° and 6.0°, 21.31 and
/// 20.06, the hemisphere's centre 22.15 less 20 × the sine). `None` for a
/// level face.
fn tilted_face_contact(
    t: &Transform,
    half_extent: Vector,
    normal: Vector,
    ends: (Vector, Vector),
) -> Option<Vector> {
    let axes = [
        t.rotation.rotate_vector(Vector::new(1.0, 0.0, 0.0)),
        t.rotation.rotate_vector(Vector::new(0.0, 1.0, 0.0)),
        t.rotation.rotate_vector(Vector::new(0.0, 0.0, 1.0)),
    ];
    let h = [
        half_extent.x * t.scale.x.abs(),
        half_extent.y * t.scale.y.abs(),
        half_extent.z * t.scale.z.abs(),
    ];
    let (face, sign) = (0..3).flat_map(|i| [(i, 1.0), (i, -1.0)]).max_by(|a, b| {
        let da = axes[a.0].dot(normal) * a.1;
        let db = axes[b.0].dot(normal) * b.1;
        da.total_cmp(&db)
    })?;
    let n = axes[face] * sign;
    if n.z.abs() < LEVEL_FACE_NORMAL_Z {
        return None;
    }
    let centre = t.translation + n * h[face];
    let end = if n.z < 0.0 { ends.1 } else { ends.0 };
    let on_plane = end - n * (end - centre).dot(n);
    let offset = on_plane - centre;
    Some((0..3).filter(|&j| j != face).fold(centre, |p, j| {
        p + axes[j] * offset.dot(axes[j]).clamp(-h[j], h[j])
    }))
}

fn body_extent_z(world: &World, id: ActorId) -> (f64, f64) {
    let t = world.world_transform(id);
    let c = t.translation.z;
    let reach = match world.component::<ShapeComponent>(id).map(|s| &s.shape) {
        Some(Shape::Sphere { radius }) => radius * t.scale.x.abs(),
        Some(Shape::Box { half_extent }) => {
            let axes = [
                Vector::new(1.0, 0.0, 0.0),
                Vector::new(0.0, 1.0, 0.0),
                Vector::new(0.0, 0.0, 1.0),
            ];
            let h = [
                half_extent.x * t.scale.x.abs(),
                half_extent.y * t.scale.y.abs(),
                half_extent.z * t.scale.z.abs(),
            ];
            (0..3)
                .map(|i| t.rotation.rotate_vector(axes[i]).z.abs() * h[i])
                .sum()
        }
        Some(Shape::Capsule { half_height, .. }) => half_height * t.scale.z.abs(),
        _ => 0.0,
    };
    (c - reach, c + reach)
}

impl CharacterMovementComponent {
    /// A swimmer's input along `z` is cut to this (cm/s² of acceleration) while
    /// it is less than `SURFACE_DEPTH` immersed, so it cannot swim up out of
    /// the water (UE 5.8.4, `swim_basics.ues` `Up`: back in the water after
    /// leaving it, swimming up, it brakes as without input).
    const SURFACE_ACCELERATION_Z: f64 = 0.1;
    const SURFACE_DEPTH: f64 = 0.65;
    /// A swimmer rising faster than this share of `max_swim_speed` while
    /// buoyed at all has its rise cut to its speed times its immersion
    /// squared, but not below that share (UE 5.8.4, `swim_basics.ues` `Up`,
    /// `B2`, `Rise`: reaching the surface at 300, 802 and 400 cm/s).
    const SURFACE_RISE_SHARE: f64 = 0.33;
    /// See `swim`: how far clear of what it touches a swimmer is pushed.
    const SWIM_DEPENETRATION: f64 = 0.25;
    const SWIM_TOUCH: f64 = 1e-5;

    /// The water volume the character's location is in, if any.
    fn water_at(owner: ActorId, world: &World) -> Option<ActorId> {
        let (id, volume) = PhysicsVolume::at(world, world.location(owner));
        if volume.water {
            id
        } else {
            None
        }
    }

    /// How much of the capsule is under the water's surface, 0 to 1
    /// (`ImmersionDepth`): the share of its height (twice its half-height)
    /// below the top of the water volume straight above its location.
    fn immersion(owner: ActorId, world: &World, water: ActorId) -> f64 {
        let at = world.location(owner);
        let Some(depth) = PhysicsVolume::span_above(world, water, at) else {
            return 0.0;
        };
        let half_height = match world.component::<ShapeComponent>(owner).map(|s| &s.shape) {
            Some(Shape::Capsule { half_height, .. }) => *half_height,
            Some(Shape::Sphere { radius }) => *radius,
            _ => return 1.0,
        };
        if half_height <= 0.0 {
            return 1.0;
        }
        ((depth + half_height) / (2.0 * half_height)).clamp(0.0, 1.0)
    }

    /// After a walking or falling move: a character whose location is now in
    /// water swims from the next frame, keeping its velocity (UE 5.8.4,
    /// `swim_basics.ues` `Diver`: falling into water, the frame it enters is a
    /// whole falling move; `swim_shore.ues` `WalkIn`: walking in likewise).
    fn enter_water(&mut self, owner: ActorId, world: &mut World) {
        if !world.is_valid(owner) || Self::water_at(owner, world).is_none() {
            return;
        }
        self.swimming = true;
        self.falling = false;
        self.base = None;
        self.floor_accepted = false;
        self.floor_surface = None;
        self.floor_plane = None;
        world.log(format!("StartSwimming {}", world.actor_name(owner)));
    }

    /// `SetMovementMode(MOVE_Flying)`, or back to falling (`flying` false),
    /// from which it lands as a falling character does.
    pub fn set_flying(&mut self, owner: ActorId, world: &mut World, flying: bool) {
        if self.flying == flying {
            return;
        }
        self.flying = flying;
        if flying {
            self.swimming = false;
            self.falling = false;
            self.leave_base(owner, world);
            self.base = None;
        } else {
            self.falling = true;
        }
    }

    /// One frame of flying: the velocity follows the input in 3D as a
    /// swimmer's does, with the friction of the volume it is in (half its
    /// fluid friction), `MaxFlySpeed` and `BrakingDecelerationFlying`, and no
    /// gravity; blocked, it slides along what it hit and does not step up.
    /// Its velocity is then the move it made. It stays flying on the ground,
    /// hitting it each frame it presses on it (UE 5.8.4, `fly_basics.ues`:
    /// 2048 cm/s² with friction 0.15 to 600 cm/s; `T`, flying into a 40 cm
    /// step, stops at it).
    fn fly(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        let friction = 0.5 * PhysicsVolume::DEFAULT.fluid_friction;
        let mut input = self.walk_input;
        if input.size() > 1.0 {
            input = input / input.size();
        }
        let how = Lateral {
            friction,
            braking_friction: self.braking_friction(friction),
            braking: self.braking_deceleration_flying,
            acceleration: self.max_acceleration,
        };
        let velocity = Self::next_velocity(
            self.velocity,
            input,
            self.max_fly_speed,
            &how,
            self.braking_sub_step_time,
            true,
            dt,
        );
        let before = world.location(owner);
        self.swim_move(owner, world, velocity * dt, false, false);
        if !world.is_valid(owner) {
            return;
        }
        self.velocity = velocity;
        if dt > 0.0 {
            self.velocity = (world.location(owner) - before) / dt;
        }
    }

    /// A frame of swimming, as UE 5.8.4 does it (`swim_*.ues`), for a
    /// character immersed `d` (`immersion`) in a volume of fluid friction `F`:
    ///
    /// 1. Rising faster than `SURFACE_RISE_SHARE` of `max_swim_speed` while
    ///    buoyed, the rise is cut to `max(share, v.z d²)`; otherwise, less than
    ///    `SURFACE_DEPTH` immersed, input up is all but cut.
    /// 2. The velocity changes as walking does (`next_velocity`), in three
    ///    dimensions, with friction `F d / 2`, braking
    ///    `braking_deceleration_swimming`, top speed `max_swim_speed`, and the
    ///    fluid's drag on top.
    /// 3. Gravity is added less the buoyancy, `g (1 - buoyancy d)`.
    /// 4. The character moves by the velocity (not, as falling, the average of
    ///    the old and new), sliding along or stepping up what is in the way
    ///    (`swim_move`), and its velocity becomes the move it made, less any
    ///    move up or down a step-up made.
    /// 5. If its location has left the water it falls from the next frame.
    fn swim(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        let Some(water) = Self::water_at(owner, world) else {
            self.swimming = false;
            self.falling = true;
            self.fall(owner, world, dt);
            return;
        };
        let fluid_friction = world
            .behavior::<PhysicsVolume>(water)
            .map_or(PhysicsVolume::DEFAULT.fluid_friction, |v| v.fluid_friction);
        let depth = Self::immersion(owner, world, water);
        let buoyed = self.buoyancy * depth;
        let mut input = self.walk_input;
        if input.size() > 1.0 {
            input = input / input.size();
        }
        // The top speed follows the input's length before any cut below (UE
        // 5.8.4, `swim_shore.ues` `L20up`: swimming up and along at the surface,
        // its input up cut, it keeps 300 cm/s, not 300 times the input left).
        let amount = input.size();
        let share = Self::SURFACE_RISE_SHARE * self.max_swim_speed;
        if self.velocity.z > share && buoyed != 0.0 {
            self.velocity.z = share.max(self.velocity.z * depth * depth);
        } else if depth < Self::SURFACE_DEPTH
            && !(self.velocity.z > 0.0 && self.swim_against_wall)
            && self.max_acceleration > 0.0
        {
            // Not while rising along a wall it slid up last frame (UE 5.8.4,
            // `swim_shore.ues` `L20up`: sunk to 0.65 immersed at a ledge, it
            // swims up at full acceleration until the rise is cut, above;
            // `swim_jump.ues` `Aup03`, stepping at the wall instead, is cut).
            input.z = input
                .z
                .min(Self::SURFACE_ACCELERATION_Z / self.max_acceleration);
        }
        let top = if input.size() > 0.0 {
            self.max_swim_speed * amount / input.size()
        } else {
            self.max_swim_speed
        };
        let how = Lateral {
            friction: 0.5 * fluid_friction * depth,
            braking_friction: self.braking_friction(0.5 * fluid_friction * depth),
            braking: self.braking_deceleration_swimming,
            acceleration: self.max_acceleration,
        };
        let mut velocity = Self::next_velocity(
            self.velocity,
            input,
            top,
            &how,
            self.braking_sub_step_time,
            true,
            dt,
        );
        velocity.z += world.settings.gravity_z * self.gravity_scale * (1.0 - buoyed) * dt;
        self.velocity = velocity;
        // A swimmer that has come to within `SWIM_TOUCH` of what is below it,
        // or sunk into it by rounding, is first pushed out along the contact
        // to `SWIM_DEPENETRATION` clear of it (UE 5.8.4, `swim_basics.ues`
        // `Over`: swimming along the bottom while sinking ever more slowly
        // onto it, 4.3e-5 cm above it it swims on, 3e-6 cm above it it rises
        // to 0.25 cm, and the push is not part of its velocity).
        let at = world.location(owner);
        let probe = at - Vector::new(0.0, 0.0, Self::SWIM_TOUCH);
        if let Some(&(_, normal, depth)) = world.penetrations(owner, probe).first() {
            let gap = Self::SWIM_TOUCH * normal.z - depth;
            if normal.z > 0.0 && depth > 0.0 && gap < Self::SWIM_TOUCH {
                let out = normal * (Self::SWIM_DEPENETRATION - gap);
                world.set_location(owner, at + out);
            }
        }
        let before = world.location(owner);
        // Swimming up (input up beyond the cut above) and rising, it slides up
        // a wall rather than stepping (see `swim_move`).
        let swimming_up = input.z * self.max_acceleration > Self::SURFACE_ACCELERATION_Z;
        let (slid, step) = self.swim_move(owner, world, velocity * dt, swimming_up, true);
        self.swim_against_wall = slid;
        if !world.is_valid(owner) {
            return;
        }
        // Its velocity is the move it made, less what a step-up moved it up or
        // down: stepping at a wall it keeps only the rise or sink it made
        // before reaching it (UE 5.8.4: `swim_jump.ues` `Dn`, swimming along
        // into a wall from deep water, ends each frame at rest and creeps up
        // by one frame of buoyancy; `swim_steps.ues` `Dn`, swimming down into
        // one, sinks by one frame's acceleration from rest; `swim_shore.ues`
        // `L20up`, bobbing at a ledge, -7.42, -5.19, -7.40 then -4.7 cm/s).
        if dt > 0.0 {
            let moved = (world.location(owner) - before) / dt;
            let step_z = step.unwrap_or(0.0) / dt;
            self.velocity = Vector::new(moved.x, moved.y, moved.z - step_z);
        }
        if Self::water_at(owner, world).is_none() {
            self.swimming = false;
            self.falling = true;
            world.log(format!("StartFalling {}", world.actor_name(owner)));
        }
    }

    /// A swimmer's move by `delta`. Blocked by something too steep to stand
    /// on, it steps up (`swim_step_up`); otherwise, or if that fails, it
    /// slides along what blocked it. Every blocked move is a hit
    /// (UE 5.8.4, `swim_shore.ues` `S30`: pressed against the bottom by its
    /// own weight, a swimmer reaching a step hits the bottom and then the
    /// step every frame). A swimmer swimming up (`swimming_up`) whose move
    /// rises does not step but slides up (UE 5.8.4, `swim_wallrise.ues`: input
    /// up 0.1 to 0.6 into a wall from deep water, it keeps rising at the wall;
    /// `swim_jump.ues` `Aup03`, sinking at the surface with input up, steps).
    ///
    /// Returns whether it slid along what blocked it, and how far a step-up
    /// moved it up (or down) if it stepped.
    fn swim_move(
        &mut self,
        owner: ActorId,
        world: &mut World,
        delta: Vector,
        swimming_up: bool,
        can_step: bool,
    ) -> (bool, Option<f64>) {
        let mut remaining = delta;
        let mut slid = false;
        for attempt in 0..3 {
            if remaining.size() < 1e-9 {
                break;
            }
            let Some(hit) = world.move_actor_closing(owner, remaining) else {
                break;
            };
            world.notify_hit(owner, &hit);
            if !world.is_valid(owner) {
                return (false, None);
            }
            let left = remaining * (1.0 - hit.time);
            if attempt == 0
                && can_step
                && (hit.walk_normal().z < Self::WALKABLE_FLOOR_Z || world.hit_on_edge(&hit))
                && !(swimming_up && remaining.z > 0.0)
            {
                let from = world.location(owner).z;
                if self.swim_step_up(owner, world, left) {
                    return (false, Some(world.location(owner).z - from));
                }
            }
            slid = true;
            remaining = left - hit.normal * left.dot(hit.normal);
        }
        (slid, None)
    }

    /// A swimmer's step-up onto what blocked it, with `delta` left to move:
    /// rise `max_step_height` (and any rise in `delta`), make the rest of the
    /// move across, then sink back as far (and any sink in `delta`), all swept. It needs no floor (UE 5.8.4, `swim_steps.ues`: a swimmer
    /// in open water meeting a step 30 or 44 cm above its bottom ends the frame
    /// with the whole move made, resting on the step's edge; at 46 cm it would
    /// come down on the edge more than a step up, and the step is undone).
    ///
    /// The step is undone, with its hits, if it would make no headway, across
    /// or up and down (UE 5.8.4: `swim_shore.ues` `W`, swimming level into a
    /// wall, hits it once a frame; `swim_steps.ues` `Dn`, swimming down into
    /// it, and `swim_shore.ues` `L*`, bobbing at a ledge, twice), if what it
    /// comes down on is more than a step above its bottom before the step-up,
    /// or if it comes down on an edge at its capsule's rim.
    fn swim_step_up(&mut self, owner: ActorId, world: &mut World, delta: Vector) -> bool {
        let start = world.location(owner);
        let up = self.max_step_height + delta.z.max(0.0);
        world.move_actor(owner, Vector::new(0.0, 0.0, up), true);
        let raised = world.location(owner);
        let rise = raised.z - start.z;
        let blocked = world.move_actor(owner, Vector::new(delta.x, delta.y, 0.0), true);
        let moved = world.location(owner);
        let progress = Vector::new(moved.x - raised.x, moved.y - raised.y, delta.z);
        if progress.size() < World::MIN_BLOCKED_ADVANCE {
            world.set_location(owner, start);
            return false;
        }
        let down = Vector::new(0.0, 0.0, delta.z - rise);
        let landing = world.sweep_actor(owner, down);
        if let (Some(hit), Some(bottom)) = (&landing, world.shape_bottom(owner)) {
            // What it comes down on may be no higher than a step above its
            // bottom before the step-up.
            let contact = world
                .sweep_contact_z(owner, hit)
                .unwrap_or(bottom - hit.distance);
            let lowest = bottom - rise;
            // Nor may it come down on an edge at the very rim of its capsule
            // (UE 5.8.4, `swim_steps.ues`: `Sl44`, edging onto a step 44 cm up
            // at 15 cm/s, would land on it 19.98 cm out and stays below it;
            // `H44`, at 300 cm/s, lands 19.64 cm out and steps up).
            let rim = match (world.contact_offset(owner, hit), world.round_radius(owner)) {
                (Some(offset), Some(radius)) => offset > radius - Self::EDGE_INSET,
                _ => false,
            };
            if rim || contact - lowest > self.max_step_height + Self::ROUNDING_SLACK {
                world.set_location(owner, start);
                return false;
            }
        }
        if let Some(hit) = blocked {
            world.notify_hit(owner, &hit);
        }
        if let Some(hit) = world.move_actor(owner, down, true) {
            world.notify_hit(owner, &hit);
        }
        true
    }
}

/// `current` turned toward `target` (degrees) by at most `step`, the shorter way
/// round. Exactly half a turn away goes the negative way (UE 5.8.4,
/// `conformance/unreal/probes/orient_rotation.ues`: `T180` and `Diag` both turn
/// toward lower yaw). A negative `step` arrives at once; zero stays put.
fn turn_toward(current: f64, target: f64, step: f64) -> f64 {
    if step < 0.0 {
        return target;
    }
    let delta = (target - current + 180.0).rem_euclid(360.0) - 180.0;
    if delta.abs() <= step {
        current + delta
    } else {
        current + step * delta.signum()
    }
}

impl CharacterMovementComponent {
    /// `bOrientRotationToMovement`, as UE 5.8.4 does it
    /// (`conformance/unreal/probes/orient_rotation.ues`): yaw turns toward the
    /// input direction at `rotation_rate`, walking or falling, and holds while
    /// there is no input even if the character is still moving; pitch and roll
    /// turn back to level at their own rates, input or not.
    fn orient_to_movement(&self, owner: ActorId, world: &mut World, dt: f64) {
        let transform = world.world_transform(owner);
        let now = transform.rotation.rotator();
        let input = Vector::new(self.walk_input.x, self.walk_input.y, 0.0);
        let yaw = if input.size() > 0.0 {
            input.y.atan2(input.x).to_degrees()
        } else {
            now.yaw
        };
        let rate = self.rotation_rate * dt;
        let next = Rotator::new(
            turn_toward(now.pitch, 0.0, rate.x),
            turn_toward(now.yaw, yaw, rate.y),
            turn_toward(now.roll, 0.0, rate.z),
        );
        if next.pitch != now.pitch || next.yaw != now.yaw || next.roll != now.roll {
            world.set_world_transform(
                owner,
                Transform::new(next, transform.translation, transform.scale),
            );
        }
    }
}

impl CharacterMovementComponent {
    /// Moves the character again with a saved move's input, as a client
    /// does replaying its moves after a correction (`ClientUpdatePosition`).
    pub(crate) fn replay(&mut self, owner: ActorId, world: &mut World, input: Vector, dt: f64) {
        let held = std::mem::replace(&mut self.walk_input, input);
        self.tick_moving(owner, world, dt);
        self.walk_input = held;
    }

    fn tick_moving(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        if !world.check_still_in_world(owner) {
            return;
        }
        self.tick_dt = dt;
        self.apply_impulses(owner, world);
        // Based movement comes first, except on the frame the character jumps
        // off (UE 5.8.4, `moving_base2.ues` `JumpX`: it moves only by the
        // platform's velocity, taken along, that frame).
        let jumping = self.jump_pressed && !self.falling && !self.swimming && !self.flying;
        let mut carried =
            if (!self.falling || !self.started) && !jumping && !self.swimming && !self.flying {
                self.follow_base(owner, world, dt)
            } else {
                (Vector::ZERO, Vector::ZERO)
            };
        if let Some(carry) = self.physics_carry.take() {
            if carried == (Vector::ZERO, Vector::ZERO) {
                carried = carry;
            }
        }
        if !self.started {
            self.started = true;
            // `DefaultLandMovementMode=MOVE_Flying`: it starts flying where it
            // is (UE 5.8.4, `fly_basics.ues`).
            if self
                .default_land_movement_mode
                .eq_ignore_ascii_case("MOVE_Flying")
            {
                self.set_flying(owner, world, true);
            }
            // A character that starts in water swims from the first frame,
            // even standing on the bottom (UE 5.8.4, `swim_*.ues`).
            if Self::water_at(owner, world).is_some() {
                self.swimming = true;
                self.falling = false;
                self.base = None;
            }
            // The first floor check already keeps the floor gap (UE 5.8.4: a
            // tilted character whose upright capsule starts buried rises two
            // checks' worth on the first frame, `tilted_buried.ues`).
            else if self.falling {
                if let Some(floor) = self.find_floor(owner, world) {
                    self.falling = false;
                    Self::keep_floor_gap(owner, world, &floor);
                    self.set_base(world, floor.actor);
                }
            }
        }
        self.update_crouch(owner, world);
        // Jumping takes off from the ground only: a swimmer ignores it (UE
        // 5.8.4, `swim_basics.ues` `Jump`).
        if self.jump_pressed && !self.falling && !self.swimming && !self.flying {
            // Take off with the ground velocity it has, and the base's.
            self.leave_base(owner, world);
            self.velocity.z = self.jump_z_velocity;
            self.falling = true;
            world.log(format!("Jump {}", world.actor_name(owner)));
        }
        self.jump_pressed = false;
        self.take_root_motion(owner, world, dt);
        if self.orient_rotation_to_movement {
            self.orient_to_movement(owner, world, dt);
        }
        if self.flying {
            self.requested_velocity = None;
            self.fly(owner, world, dt);
        } else if self.swimming {
            // Path following asks for walking moves only.
            self.requested_velocity = None;
            self.swim(owner, world, dt);
        } else {
            if self.falling {
                self.requested_velocity = None;
                self.fall(owner, world, dt);
            } else {
                self.walk(owner, world, dt);
            }
            self.enter_water(owner, world);
        }
        (self.base_velocity, self.base_spin) = if self.base.is_some() {
            carried
        } else {
            (Vector::ZERO, Vector::ZERO)
        };
        self.finish_root_motion(owner, world);
    }

    /// Upward root motion faster than this (cm/s) lifts a walking character
    /// off; a move-to force on a flat floor, correcting the floor gap by a
    /// hair, does not (UE 5.8.4, `rootmotion_sources.ues` `S9`; fitted).
    const ROOT_MOTION_LIFT_OFF: f64 = 0.1;

    /// This tick's root motion: from the sources running (which replace a
    /// montage's), else from the montages. A source pushing a walking
    /// character up lifts it off (UE 5.8.4, `rootmotion_sources.ues` `S3`,
    /// `S10`, `S12`).
    fn take_root_motion(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        let anim = self.anim_root_motion.take();
        let location = world.location(owner);
        let sources = crate::anim::prepare_sources(
            &mut self.root_motion_sources,
            &mut self.velocity,
            location,
            dt,
        );
        self.root_velocity = None;
        self.root_sets_z = false;
        self.added_velocity = sources.added;
        if let Some(v) = sources.velocity {
            self.root_velocity = Some(v);
            self.root_sets_z = sources.sets_z;
        } else if let Some((moved, turn)) = anim {
            // The root's move, in the mesh's frame, turned into the world's
            // and made a velocity over the frame; the turn is taken after
            // the move.
            if dt > 0.0 {
                let rotation = world.world_transform(owner).rotation;
                self.root_velocity = Some(rotation.rotate_vector(moved) / dt);
                self.anim_root_motion = Some((Vector::ZERO, turn));
            }
        }
        if self.root_sets_z
            && !self.falling
            && !self.swimming
            && self
                .root_velocity
                .is_some_and(|v| v.z > Self::ROOT_MOTION_LIFT_OFF)
        {
            self.leave_base(owner, world);
            self.falling = true;
            world.log(format!("StartFalling {}", world.actor_name(owner)));
        }
    }

    /// Turns the character by its montage's root motion, after the move.
    fn finish_root_motion(&mut self, owner: ActorId, world: &mut World) {
        if let Some((_, turn)) = self.anim_root_motion.take() {
            if world.is_valid(owner) {
                let mut transform = world.world_transform(owner);
                transform.rotation = (transform.rotation * turn).normalized();
                world.set_world_transform(owner, transform);
            }
        }
        self.root_velocity = None;
        self.root_sets_z = false;
        self.added_velocity = Vector::ZERO;
    }
}

impl Component for CharacterMovementComponent {
    fn type_name(&self) -> &'static str {
        "CharacterMovementComponent"
    }

    /// Notes what the character starts out standing on, so that the base's
    /// first move is followed (UE 5.8.4, `moving_base.ues`: a character on a
    /// platform is carried from the first frame).
    fn begin_play(&mut self, owner: ActorId, world: &mut World) {
        if let Some(floor) = self.find_floor(owner, world) {
            self.set_base(world, floor.actor);
        }
    }

    fn tick(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        // The anim instance's montages advance first, their root motion
        // moving the character this tick (UE 5.8.4, `anim_rootmotion.ues`: a
        // montage played in a frame moves the character in that frame).
        self.anim_root_motion = crate::anim::update(world, owner, dt);
        let pending = std::mem::replace(&mut self.pending_input, Vector::ZERO);
        if pending == Vector::ZERO {
            self.last_input = self.walk_input;
            self.tick_moving(owner, world, dt);
        } else {
            // This tick's movement input on top of the held input.
            let held = self.walk_input;
            let mut input = held + pending;
            if input.size_squared() > 1.0 {
                input = input / input.size();
            }
            self.walk_input = input;
            self.last_input = input;
            self.tick_moving(owner, world, dt);
            self.walk_input = held;
        }
    }
    /// A walking character on a simulated body is carried by it in the same
    /// frame, after the physics step (UE 5.8.4, `push_stand.ues` `Ride`: on a
    /// box sliding to a stop it keeps its place on the box every frame,
    /// from the first).
    fn after_physics(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        if self.falling || self.swimming || self.flying || !world.is_valid(owner) {
            return;
        }
        let simulated = self.base.is_some_and(|(base, _)| {
            world
                .component::<crate::physics::RigidBodyComponent>(base)
                .is_some()
        });
        if simulated {
            self.physics_carry = Some(self.follow_base(owner, world, dt));
        }
    }

    crate::properties! {
        "Velocity" => velocity,
        "WalkInput" => walk_input,
        "bWantsToCrouch" => wants_to_crouch,
        "CrouchedHalfHeight" => crouched_half_height,
        "MaxWalkSpeedCrouched" => max_walk_speed_crouched,
        "bCanWalkOffLedgesWhenCrouching" => can_walk_off_ledges_when_crouching,
        "MaxWalkSpeed" => max_walk_speed,
        "MaxStepHeight" => max_step_height,
        "MaxAcceleration" => max_acceleration,
        "GroundFriction" => ground_friction,
        "BrakingDecelerationWalking" => braking_deceleration_walking,
        "BrakingFrictionFactor" => braking_friction_factor,
        "bUseSeparateBrakingFriction" => use_separate_braking_friction,
        "BrakingFriction" => braking_friction,
        "BrakingSubStepTime" => braking_sub_step_time,
        "AirControl" => air_control,
        "AirControlBoostMultiplier" => air_control_boost_multiplier,
        "AirControlBoostVelocityThreshold" => air_control_boost_velocity_threshold,
        "FallingLateralFriction" => falling_lateral_friction,
        "BrakingDecelerationFalling" => braking_deceleration_falling,
        "JumpZVelocity" => jump_z_velocity,
        "GravityScale" => gravity_scale,
        "bOrientRotationToMovement" => orient_rotation_to_movement,
        "RotationRate" => rotation_rate,
        "bFalling" => falling,
        "bPressedJump" => jump_pressed,
        "bCanWalkOffLedges" => can_walk_off_ledges,
        "PerchRadiusThreshold" => perch_radius_threshold,
        "PerchAdditionalHeight" => perch_additional_height,
        "bIgnoreBaseRotation" => ignore_base_rotation,
        "bUseControllerRotationPitch" => use_controller_rotation_pitch,
        "bUseControllerRotationYaw" => use_controller_rotation_yaw,
        "bUseControllerRotationRoll" => use_controller_rotation_roll,
        "bEnablePhysicsInteraction" => physics.enabled,
        "PushForceFactor" => physics.push_force_factor,
        "InitialPushForceFactor" => physics.initial_push_force_factor,
        "bPushForceScaledToMass" => physics.push_force_scaled_to_mass,
        "bPushForceUsingZOffset" => physics.push_force_using_z_offset,
        "PushForcePointZOffsetFactor" => physics.push_force_point_z_offset_factor,
        "bScalePushForceToVelocity" => physics.scale_push_force_to_velocity,
        "TouchForceFactor" => physics.touch_force_factor,
        "bTouchForceScaledToMass" => physics.touch_force_scaled_to_mass,
        "MinTouchForce" => physics.min_touch_force,
        "MaxTouchForce" => physics.max_touch_force,
        "RepulsionForce" => physics.repulsion_force,
        "StandingDownwardForceScale" => physics.standing_downward_force_scale,
        "Mass" => physics.mass,
        "bSwimming" => swimming,
        "bFlying" => flying,
        "DefaultLandMovementMode" => default_land_movement_mode,
        "MaxFlySpeed" => max_fly_speed,
        "BrakingDecelerationFlying" => braking_deceleration_flying,
        "MaxSwimSpeed" => max_swim_speed,
        "Buoyancy" => buoyancy,
        "BrakingDecelerationSwimming" => braking_deceleration_swimming,
        "JumpOutOfWaterPitch" => jump_out_of_water_pitch,
        "OutofWaterZ" => out_of_water_z,
        "MaxOutOfWaterStepHeight" => max_out_of_water_step_height,
        "bUseControllerRotationYaw" => use_controller_rotation_yaw,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 50 cm box of `push_walk.ues` and a capsule (radius 20, half
    /// height 50) standing at z 52.15 behind its -x face.
    fn push(pitch: f64) -> Option<Vector> {
        let t = Transform {
            rotation: Rotator::new(pitch, 0.0, 0.0).quaternion(),
            translation: Vector::new(0.0, 0.0, 25.0),
            scale: Vector::new(1.0, 1.0, 1.0),
        };
        let ends = (
            Vector::new(-45.0, 0.0, 22.15),
            Vector::new(-45.0, 0.0, 82.15),
        );
        tilted_face_contact(
            &t,
            Vector::new(25.0, 25.0, 25.0),
            Vector::new(-1.0, 0.0, 0.0),
            ends,
        )
    }

    #[test]
    fn level_face_has_no_tilted_contact() {
        assert!(push(0.0).is_none());
    }

    #[test]
    fn face_pitched_back_is_pushed_at_its_top_edge() {
        let p = push(0.017).expect("tilted");
        assert!((p.z - 50.0).abs() < 0.01, "{p:?}");
    }

    #[test]
    fn face_pitched_away_is_pushed_below_the_hemisphere_centre() {
        let p = push(-2.4067).expect("tilted");
        assert!((p.z - 21.31).abs() < 0.01, "{p:?}");
    }
}
