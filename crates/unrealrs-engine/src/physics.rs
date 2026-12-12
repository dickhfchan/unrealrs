//! Simulated rigid bodies (`SetSimulatePhysics`), as measured in UE 5.8.4 with
//! `conformance/unreal/probes/rigid_*.ues`.
//!
//! What matches Unreal closely: free flight (gravity, linear and angular
//! damping, spin), and spheres bouncing, sliding and rolling on static
//! geometry. Other shapes collide and slide, but contacts never turn them,
//! and bodies hitting each other only exchange speed along the contact normal;
//! Unreal's solver also tips boxes over and makes them chatter on landing,
//! which is not modelled (see `conformance/unreal/README.md`).

use unrealrs_core::{Quat, Transform, Vector};

use crate::collision::Shape;
use crate::gameplay::ShapeComponent;
use crate::world::{ActorId, Component, World};

/// A simulated body on its actor's own (root) shape.
pub struct RigidBodyComponent {
    /// cm/s, world space.
    pub velocity: Vector,
    /// Degrees per second about the world x, y and z axes, as
    /// `SetPhysicsAngularVelocityInDegrees` takes them.
    pub angular_velocity: Vector,
    /// kg. Only the ratio between two bodies that hit each other matters.
    pub mass: f64,
    /// Coulomb friction, averaged with the other surface's.
    pub friction: f64,
    /// Fraction of the approach speed kept in a bounce, averaged with the other surface's.
    pub restitution: f64,
    /// Fraction of the velocity lost per second (`LinearDamping`).
    pub linear_damping: f64,
    /// Fraction of the angular velocity lost per second (`AngularDamping`).
    pub angular_damping: f64,
    pub enable_gravity: bool,
}

impl RigidBodyComponent {
    /// The default physical material's friction and restitution, which every
    /// surface without its own has (UE 5.8.4: a body given friction 0 slides
    /// as if it had 0.35 on the stock floor, and restitution 0.8 bounces as if
    /// 0.55; `rigid_drop.ues`, `rigid_spheres.ues`).
    pub const DEFAULT_FRICTION: f64 = 0.7;
    pub const DEFAULT_RESTITUTION: f64 = 0.3;
    /// cm/s: a contact approached slower than this does not bounce, so a body
    /// resting on a floor stays on it. UE 5.8.4 (`rigid_bounce_threshold.ues`,
    /// `rigid_spheres.ues`): a resting sphere, meeting the floor at g × dt =
    /// 16.3 cm/s each frame, does not bounce; 26.3 cm/s does.
    pub const BOUNCE_THRESHOLD: f64 = 20.0;
    /// cm/s: the fastest a contact pushes a body out of what it overlaps. UE
    /// 5.8.4 (`rigid_drop.ues` `Thrown`): a sphere ending a frame 21.58 cm into
    /// the floor is pushed out 16.67 cm, 1000 × dt, and left 4.9 cm inside.
    pub const MAX_DEPENETRATION_SPEED: f64 = 1000.0;
    /// Contacts resolved per frame: a floor and a wall, or a corner.
    const MAX_CONTACTS: usize = 4;

    /// The settings of a body of `mass` kg with Unreal's defaults.
    pub fn new(mass: f64) -> Self {
        Self {
            velocity: Vector::ZERO,
            angular_velocity: Vector::ZERO,
            mass,
            friction: Self::DEFAULT_FRICTION,
            restitution: Self::DEFAULT_RESTITUTION,
            linear_damping: 0.01,
            angular_damping: 0.0,
            enable_gravity: true,
        }
    }

    /// Mass in kg of a shape of density 1 g/cm³.
    pub fn mass_of(shape: &Shape) -> f64 {
        let volume = match *shape {
            Shape::Sphere { radius } => 4.0 / 3.0 * std::f64::consts::PI * radius.powi(3),
            Shape::Box { half_extent } => 8.0 * half_extent.x * half_extent.y * half_extent.z,
            Shape::Capsule {
                radius,
                half_height,
            } => {
                let cylinder = 2.0 * (half_height - radius);
                std::f64::consts::PI * radius * radius * (cylinder + 4.0 / 3.0 * radius)
            }
        };
        volume / 1000.0
    }

    /// The other side's friction and restitution: its body's if it has one,
    /// otherwise the default material's.
    fn other_material(world: &World, other: ActorId) -> (f64, f64) {
        world
            .component::<RigidBodyComponent>(other)
            .map_or((Self::DEFAULT_FRICTION, Self::DEFAULT_RESTITUTION), |b| {
                (b.friction, b.restitution)
            })
    }

    /// Turns `rotation` by the angular velocity for `dt`, the way integrating
    /// a quaternion and normalising it does: an angle of 2 atan(w dt / 2) a
    /// step rather than w dt (UE 5.8.4, `rigid_drop.ues` `Spin`: 90 deg/s
    /// turns 1.499914 degrees a frame).
    fn spin(rotation: Quat, omega_deg: Vector, dt: f64) -> Quat {
        let w = omega_deg * (std::f64::consts::PI / 180.0);
        if w.size() == 0.0 {
            return rotation;
        }
        let spin = Quat {
            x: w.x,
            y: w.y,
            z: w.z,
            w: 0.0,
        } * rotation;
        let half = 0.5 * dt;
        Quat {
            x: rotation.x + spin.x * half,
            y: rotation.y + spin.y * half,
            z: rotation.z + spin.z * half,
            w: rotation.w + spin.w * half,
        }
        .normalized()
    }

    fn step(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        let start = world.world_transform(owner);
        let x0 = start.translation;
        // Free flight: gravity, then damping on the new velocity, then the
        // move at that velocity (UE 5.8.4, `rigid_drop.ues`: a body falls
        // g dt² (1 - c dt) the first frame and its speed keeps a factor
        // 1 - c dt a frame for damping c).
        if self.enable_gravity {
            self.velocity.z += world.settings.gravity_z * dt;
        }
        self.velocity = self.velocity * (1.0 - self.linear_damping * dt).max(0.0);
        self.angular_velocity = self.angular_velocity * (1.0 - self.angular_damping * dt).max(0.0);
        let rotation = Self::spin(start.rotation, self.angular_velocity, dt);
        world.set_world_transform(owner, Transform { rotation, ..start });

        let radius = world
            .component::<ShapeComponent>(owner)
            .and_then(|s| match s.shape {
                Shape::Sphere { radius } => Some(radius),
                _ => None,
            });
        let approach = self.velocity;
        let mut target = x0 + self.velocity * dt;
        // Contacts are found where the move ends, not along it, each pushing
        // the body out along its shortest way out at no more than
        // `MAX_DEPENETRATION_SPEED`. That push moves the body without adding to
        // its velocity, so a box that gets more than halfway through a thin
        // floor is pushed on through it and keeps falling (UE 5.8.4,
        // `rigid_drop.ues` `Free`: 16.67 cm further down, then free fall).
        let mut resolved: Vec<ActorId> = Vec::new();
        for _ in 0..Self::MAX_CONTACTS {
            let Some(&(other, n, depth)) = world
                .penetrations(owner, target)
                .iter()
                .find(|(a, _, d)| *d > 1e-9 && !resolved.contains(a))
            else {
                break;
            };
            resolved.push(other);
            let (other_friction, other_restitution) = Self::other_material(world, other);
            let friction = 0.5 * (self.friction + other_friction);
            let restitution = 0.5 * (self.restitution + other_restitution);
            // Against another simulated body each side takes the share of the
            // push the other's mass gives it.
            let other_mass = world.component::<RigidBodyComponent>(other).map(|b| b.mass);
            let share_of_depth = other_mass.map_or(1.0, |m| m / (m + self.mass));
            let push = depth.min(Self::MAX_DEPENETRATION_SPEED * dt) * share_of_depth;
            target = target + n * push;
            // Friction: undo the slip of the contact point over the step, up
            // to friction × the push. A sphere shares that between moving and
            // turning (inertia 2/5 m r², so 2/7 of the slip comes off its centre
            // and it spins up to rolling at 5/7 of its speed, as in
            // `rigid_spheres.ues`); other shapes do not turn.
            let point_velocity = match radius {
                Some(r) => {
                    self.velocity
                        + (self.angular_velocity * (std::f64::consts::PI / 180.0)).cross(n * -r)
                }
                None => self.velocity,
            };
            let slip = (point_velocity - n * point_velocity.dot(n)) * dt;
            let wanted = slip * if radius.is_some() { 2.0 / 7.0 } else { 1.0 };
            let limit = friction * push;
            let correction = if wanted.size() > limit {
                wanted * (limit / wanted.size())
            } else {
                wanted
            };
            target = target - correction;
            // Friction changes the velocity, and turns a sphere, only on a
            // contact the body is moving into; pushed on through one, it keeps
            // its speed along it (UE 5.8.4, `rigid_drop.ues` `Heavy`).
            if -self.velocity.dot(n) > 0.0 {
                self.velocity = self.velocity - correction * (1.0 / dt);
                if let Some(r) = radius {
                    // The friction impulse at the contact point turns the sphere.
                    let dw = n.cross(correction) * (2.5 / (r * dt));
                    self.angular_velocity =
                        self.angular_velocity + dw * (180.0 / std::f64::consts::PI);
                }
            }
            // The push slows the approach along the normal by push / dt, but
            // never past stopping it (UE 5.8.4: a sphere settling 0.01 cm onto
            // the floor leaves at -0.6 cm/s, `rigid_spheres.ues` `Roll`; a box
            // pushed on through the floor keeps its falling speed, `Free`). A
            // fast enough approach then bounces back at restitution × its
            // speed (`rigid_drop.ues` `DropBall`/`Bouncy`, every bounce to rest).
            let approach_speed = -approach.dot(n);
            let into = -self.velocity.dot(n);
            if into > 0.0 {
                self.velocity = self.velocity + n * (push / dt).min(into);
            }
            if approach_speed > Self::BOUNCE_THRESHOLD {
                let along = self.velocity.dot(n);
                self.velocity = self.velocity + n * (restitution * approach_speed - along);
            }
            // Another simulated body takes its share of the hit.
            let my_mass = self.mass;
            if let Some(body) = world.component_mut::<RigidBodyComponent>(other) {
                let closing = (approach - body.velocity).dot(n);
                if closing < 0.0 {
                    let theirs = my_mass / (my_mass + body.mass);
                    body.velocity = body.velocity + n * ((1.0 + restitution) * closing * theirs);
                }
            }
        }
        world.set_location(owner, target);
    }
}

impl Component for RigidBodyComponent {
    fn type_name(&self) -> &'static str {
        "RigidBodyComponent"
    }

    fn tick(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        if dt <= 0.0 || !world.check_still_in_world(owner) {
            return;
        }
        self.step(owner, world, dt);
    }

    crate::properties! {
        "PhysicsLinearVelocity" => velocity,
        "PhysicsAngularVelocityInDegrees" => angular_velocity,
        "Mass" => mass,
        "Friction" => friction,
        "Restitution" => restitution,
        "LinearDamping" => linear_damping,
        "AngularDamping" => angular_damping,
        "bEnableGravity" => enable_gravity,
    }
}
