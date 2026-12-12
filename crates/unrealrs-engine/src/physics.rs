//! Simulated rigid bodies (`SetSimulatePhysics`), as measured in UE 5.8.4 with
//! `conformance/unreal/probes/rigid_*.ues`.
//!
//! What matches Unreal closely: free flight (gravity, linear and angular
//! damping, spin); spheres bouncing, sliding and rolling on static geometry;
//! boxes landing and sliding flat; and bodies hitting each other, which share
//! the push by mass and keep momentum. Contacts never turn a box, though, so
//! Unreal's boxes chattering on landing or tipping over while sliding are not
//! modelled, nor is a ball being pressed into the floor by another one rolling
//! into it (see `conformance/unreal/README.md`).

use unrealrs_core::{Quat, Transform, Vector};

use crate::collision::Shape;
use crate::gameplay::ShapeComponent;
use crate::world::{ActorId, Component, World};

/// A simulated body on its actor's own (root) shape.
#[derive(Clone, Debug)]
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

    /// Unreal's default mass for a shape, in kg: its mass at density
    /// 1 g/cm³ raised to the power 0.75, the default physical material's
    /// `RaiseMassToPower` (UE 5.8.4, `rigid_pairs.ues` `BS`: a 40 cm box
    /// hitting a 20 cm sphere shares momentum 1.6235 : 1, (64 / 33.51)^0.75).
    pub fn mass_of(shape: &Shape) -> f64 {
        let volume = match *shape {
            Shape::Convex(ref hull) => hull.volume(),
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
        (volume / 1000.0).powf(0.75)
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
}

/// One contact between a body and what it overlaps, the other side another
/// simulated body (`Some`) or static geometry (`None`).
struct Contact {
    a: usize,
    b: Option<usize>,
    /// Out of `b`, towards `a`.
    n: Vector,
    /// How far the two were pushed apart (cm).
    push: f64,
}

/// A body's state while the world's bodies are stepped together.
struct Body {
    id: ActorId,
    rb: RigidBodyComponent,
    /// The velocity after free flight, before any contact: what a bounce reflects.
    approach: Vector,
    /// Where it ends the step.
    x: Vector,
    /// Sphere radius: spheres turn on contact, other shapes do not.
    radius: Option<f64>,
    /// The rotation it starts the step with.
    start_rotation: Quat,
    /// The angular velocity (deg/s) friction gave it while it was pushed out:
    /// it turns by that in the same step.
    turned: Vector,
    /// Its angular velocity after free flight.
    free_spin: Vector,
}

impl Body {
    fn inv_mass(&self) -> f64 {
        1.0 / self.rb.mass
    }

    /// How much harder a sideways push at the contact is to give than one
    /// through the centre, × the inverse mass: 1 + r²/I, 7/2 for a sphere
    /// (inertia 2/5 m r²).
    fn tangential_factor(&self) -> f64 {
        if self.radius.is_some() {
            3.5
        } else {
            1.0
        }
    }

    /// The velocity of its surface at the contact on its side `out` of it.
    fn point_velocity(&self, out: Vector) -> Vector {
        match self.radius {
            Some(r) => self.rb.velocity + (self.rb.angular_velocity * TO_RAD).cross(out * r),
            None => self.rb.velocity,
        }
    }

    /// Turns a sphere as a sideways velocity change `dv` of its centre,
    /// caused at its surface on the side `out`, does.
    /// `now`: the change is made while pushing out, so it turns it this step too.
    fn turn_by(&mut self, out: Vector, dv: Vector, now: bool) {
        if let Some(r) = self.radius {
            let dw = out.cross(dv) * (2.5 / r / TO_RAD);
            self.rb.angular_velocity = self.rb.angular_velocity + dw;
            if now {
                self.turned = self.turned + dw;
            }
        }
    }
}

const TO_RAD: f64 = std::f64::consts::PI / 180.0;

/// Steps every simulated body of the world one frame, together, as Unreal's
/// physics scene does between the pre-physics and during-physics tick groups.
///
/// Each body first flies freely to where its velocity takes it; then each
/// overlap found there is pushed apart, with the bodies' inverse masses
/// sharing the push (UE 5.8.4, `rigid_pairs.ues`: masses 10 and 40 move 4/5
/// and 1/5 of it), friction undoing the slip; the push becomes velocity up to
/// stopping the approach; and an approach faster than
/// `BOUNCE_THRESHOLD` bounces at restitution × its speed, conserving momentum.
pub(crate) fn step_bodies(world: &mut World, dt: f64) {
    if dt <= 0.0 {
        return;
    }
    let mut bodies: Vec<Body> = Vec::new();
    for id in world.actor_ids() {
        if !world.has_begun(id) {
            continue;
        }
        let Some(rb) = world.component::<RigidBodyComponent>(id).cloned() else {
            continue;
        };
        if !world.check_still_in_world(id) {
            continue;
        }
        let radius = world
            .component::<ShapeComponent>(id)
            .and_then(|s| match s.shape {
                Shape::Sphere { radius } => Some(radius),
                _ => None,
            });
        bodies.push(Body {
            id,
            rb,
            approach: Vector::ZERO,
            x: Vector::ZERO,
            radius,
            start_rotation: Quat::IDENTITY,
            turned: Vector::ZERO,
            free_spin: Vector::ZERO,
        });
    }
    // Free flight: gravity, then damping on the new velocity, then the move
    // at that velocity (UE 5.8.4, `rigid_drop.ues`: a body falls
    // g dt² (1 - c dt) the first frame and its speed keeps a factor
    // 1 - c dt a frame for damping c).
    for body in &mut bodies {
        let rb = &mut body.rb;
        if rb.enable_gravity {
            rb.velocity.z += world.settings.gravity_z * dt;
        }
        rb.velocity = rb.velocity * (1.0 - rb.linear_damping * dt).max(0.0);
        rb.angular_velocity = rb.angular_velocity * (1.0 - rb.angular_damping * dt).max(0.0);
        let start = world.world_transform(body.id);
        body.start_rotation = start.rotation;
        let rotation = RigidBodyComponent::spin(start.rotation, rb.angular_velocity, dt);
        body.approach = rb.velocity;
        body.free_spin = rb.angular_velocity;
        body.x = start.translation + rb.velocity * dt;
        world.set_world_transform(
            body.id,
            Transform {
                rotation,
                translation: body.x,
                ..start
            },
        );
    }
    let index_of = |bodies: &[Body], id: ActorId| bodies.iter().position(|b| b.id == id);
    let mut done: Vec<(ActorId, ActorId)> = Vec::new();
    let mut contacts: Vec<Contact> = Vec::new();
    for a in 0..bodies.len() {
        for _ in 0..RigidBodyComponent::MAX_CONTACTS {
            let me = bodies[a].id;
            let found = world
                .penetrations(me, bodies[a].x)
                .into_iter()
                .find(|(o, _, d)| *d > 1e-9 && !done.contains(&(me.min(*o), me.max(*o))));
            let Some((other, n, depth)) = found else {
                break;
            };
            done.push((me.min(other), me.max(other)));
            let b = index_of(&bodies, other);
            let mut contact = Contact { a, b, n, push: 0.0 };
            push_apart(&mut bodies, &mut contact, depth, dt);
            contacts.push(contact);
        }
    }
    // Every overlap is pushed apart before any contact changes velocities.
    for contact in &contacts {
        settle(&mut bodies, contact, dt);
    }
    for body in bodies {
        if body.turned != Vector::ZERO {
            // Friction while pushing out turns a sphere in the same step
            // (UE 5.8.4, `rigid_pairs.ues` `Spin`).
            let start = world.world_transform(body.id);
            let omega = body.free_spin + body.turned;
            let rotation = RigidBodyComponent::spin(body.start_rotation, omega, dt);
            world.set_world_transform(body.id, Transform { rotation, ..start });
        }
        world.set_location(body.id, body.x);
        if let Some(rb) = world.component_mut::<RigidBodyComponent>(body.id) {
            *rb = body.rb;
        }
    }
}

/// The friction and restitution of a contact: the two sides' averaged.
fn materials(bodies: &[Body], c: &Contact) -> (f64, f64) {
    let (other_friction, other_restitution) = match c.b {
        Some(b) => (bodies[b].rb.friction, bodies[b].rb.restitution),
        None => (
            RigidBodyComponent::DEFAULT_FRICTION,
            RigidBodyComponent::DEFAULT_RESTITUTION,
        ),
    };
    (
        0.5 * (bodies[c.a].rb.friction + other_friction),
        0.5 * (bodies[c.a].rb.restitution + other_restitution),
    )
}

/// Inverse masses of the two sides along the normal and, scaled by how
/// much harder they are to move sideways at the contact, across it.
fn inverse_masses(bodies: &[Body], c: &Contact) -> (f64, f64, f64, f64) {
    let wa = bodies[c.a].inv_mass();
    let wb = c.b.map_or(0.0, |b| bodies[b].inv_mass());
    let ka = wa * bodies[c.a].tangential_factor();
    let kb = c.b.map_or(0.0, |b| wb * bodies[b].tangential_factor());
    (wa, wb, ka, kb)
}

/// The two sides' relative velocity at the contact, across the normal.
fn slip_velocity(bodies: &[Body], c: &Contact) -> Vector {
    let pa = bodies[c.a].point_velocity(-c.n);
    let pb = c.b.map_or(Vector::ZERO, |b| bodies[b].point_velocity(c.n));
    let rel = pa - pb;
    rel - c.n * rel.dot(c.n)
}

/// How fast the two sides part along the normal (negative: approaching).
fn relative_normal(bodies: &[Body], c: &Contact) -> f64 {
    let vb = c.b.map_or(Vector::ZERO, |b| bodies[b].rb.velocity);
    (bodies[c.a].rb.velocity - vb).dot(c.n)
}

/// Pushes one overlap apart, with the friction that comes with the push.
fn push_apart(bodies: &mut [Body], c: &mut Contact, depth: f64, dt: f64) {
    let n = c.n;
    let (friction, _) = materials(bodies, c);
    let (wa, wb, ka, kb) = inverse_masses(bodies, c);
    let w = wa + wb;

    // The push, at most `MAX_DEPENETRATION_SPEED`, shared by inverse mass.
    let push = depth.min(RigidBodyComponent::MAX_DEPENETRATION_SPEED * dt);
    c.push = push;
    let normal_impulse = push / w;
    bodies[c.a].x = bodies[c.a].x + n * (push * wa / w);
    if let Some(b) = c.b {
        bodies[b].x = bodies[b].x - n * (push * wb / w);
    }

    // Friction: undo the slip of the contact points over the step, up to
    // friction × the push. A sphere shares that between moving and turning
    // (2/7 of a slip on static ground comes off its centre, and it spins up
    // to rolling at 5/7 of its speed, as in `rigid_spheres.ues`).
    let slip = slip_velocity(bodies, c) * dt;
    let wanted = slip.size() / (ka + kb);
    let impulse = wanted.min(friction * normal_impulse);
    // Friction changes velocities, and turns spheres, only on a contact the
    // bodies are moving into; pushed on through one, a body keeps its speed
    // along it (UE 5.8.4, `rigid_drop.ues` `Heavy`).
    let approaching = relative_normal(bodies, c) < 0.0;
    if impulse > 0.0 {
        let dir = slip * (1.0 / slip.size());
        let move_a = dir * (impulse * wa);
        bodies[c.a].x = bodies[c.a].x - move_a;
        if approaching {
            let dv = move_a * (-1.0 / dt);
            bodies[c.a].rb.velocity = bodies[c.a].rb.velocity + dv;
            bodies[c.a].turn_by(-n, dv, true);
        }
        if let Some(b) = c.b {
            let move_b = dir * (impulse * wb);
            bodies[b].x = bodies[b].x + move_b;
            if approaching {
                let dv = move_b * (1.0 / dt);
                bodies[b].rb.velocity = bodies[b].rb.velocity + dv;
                bodies[b].turn_by(n, dv, true);
            }
        }
    }
}

/// Gives the two sides of a contact the velocity the push, a bounce and the
/// bounce's friction leave them.
fn settle(bodies: &mut [Body], c: &Contact, dt: f64) {
    let n = c.n;
    let push = c.push;
    let (friction, restitution) = materials(bodies, c);
    let (wa, wb, ka, kb) = inverse_masses(bodies, c);
    let w = wa + wb;
    // The push slows the approach by push / dt, but never past stopping it
    // (UE 5.8.4: a sphere settling 0.01 cm onto the floor leaves at
    // -0.6 cm/s, `rigid_spheres.ues` `Roll`; a box pushed on through the
    // floor keeps its falling speed, `Free`). A fast enough approach then
    // bounces back at restitution × its speed (`rigid_drop.ues`
    // `DropBall`/`Bouncy`; `rigid_pairs.ues`).
    let into = -relative_normal(bodies, c);
    if into > 0.0 {
        apply_normal(bodies, c, (push / dt).min(into), wa, wb);
    }
    let approach_b = c.b.map_or(Vector::ZERO, |b| bodies[b].approach);
    let approach_speed = -(bodies[c.a].approach - approach_b).dot(n);
    if approach_speed > RigidBodyComponent::BOUNCE_THRESHOLD {
        let kick = restitution * approach_speed - relative_normal(bodies, c);
        apply_normal(bodies, c, kick, wa, wb);
        // A bounce also brakes the slip, by friction × the speed it added
        // along the normal, never past stopping the slip (UE 5.8.4,
        // `rigid_drop.ues` `Slide*`: a box landing at 32.66 cm/s while
        // sliding loses 0.35 × 23.47 cm/s more).
        let slip = slip_velocity(bodies, c);
        let size = slip.size();
        if size > 0.0 && kick > 0.0 {
            let impulse = (friction * kick / w).min(size / (ka + kb));
            let dir = slip * (1.0 / size);
            let dv = dir * (-impulse * wa);
            bodies[c.a].rb.velocity = bodies[c.a].rb.velocity + dv;
            bodies[c.a].turn_by(-n, dv, false);
            if let Some(b) = c.b {
                let dv = dir * (impulse * wb);
                bodies[b].rb.velocity = bodies[b].rb.velocity + dv;
                bodies[b].turn_by(n, dv, false);
            }
        }
    }
}

/// Changes the speed at which the two sides part along the normal by `kick`,
/// shared by inverse mass so momentum is kept.
fn apply_normal(bodies: &mut [Body], c: &Contact, kick: f64, wa: f64, wb: f64) {
    let w = wa + wb;
    bodies[c.a].rb.velocity = bodies[c.a].rb.velocity + c.n * (kick * wa / w);
    if let Some(b) = c.b {
        bodies[b].rb.velocity = bodies[b].rb.velocity - c.n * (kick * wb / w);
    }
}

impl Component for RigidBodyComponent {
    fn type_name(&self) -> &'static str {
        "RigidBodyComponent"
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
