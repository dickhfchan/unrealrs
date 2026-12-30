//! Simulated rigid bodies (`SetSimulatePhysics`), as measured in UE 5.8.4 with
//! `conformance/unreal/probes/rigid_*.ues`.
//!
//! What matches Unreal closely: free flight (gravity, linear and angular
//! damping, spin); spheres bouncing, sliding and rolling on static geometry
//! and hitting one another on the floor; boxes landing, sliding flat, tipping
//! off edges and resting in stacks; bodies hitting each other, which share the
//! push by mass and keep momentum; settled bodies falling asleep; and a box
//! landing without friction, whose corners bounce one after the other. Not
//! known: how friction brakes a landing box, which turns it slightly out of
//! square in Unreal (see `conformance/unreal/README.md`, open difference 5).

use unrealrs_core::{Quat, Transform, Vector};

use crate::collision::Shape;
use crate::constraints;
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
    /// Whether it has settled and stopped being simulated, and how still it
    /// has been.
    sleep: Sleep,
    /// Velocity and spin (cm/s, deg/s) a steady force gives it over the next
    /// step (see `add_force_at`), cleared by the step.
    pressed: (Vector, Vector),
    /// Whether `mass` follows its shapes: a body of several shapes, or of one
    /// off its actor's origin, takes its mass from them each step unless it
    /// was given one (`mass=`).
    pub mass_from_shapes: bool,
    /// The actors its contacts pushed against last step.
    touching: Vec<ActorId>,
    /// "Simulation Generates Hit Events" (`bNotifyRigidBodyCollision`): each
    /// step it is awake, a `Hit` event for each actor its contacts pushed it
    /// against (`rigid_hit_events.ues`).
    pub notify_hits: bool,
}

/// How a body falls asleep, as UE 5.8.4's bodies with the default physical
/// material do: its speed and spin, smoothed, under 4 cm/s and 0.05 rad/s
/// (the material's `SleepAngularVelocityThreshold` default; its
/// `SleepLinearVelocityThreshold` default is 1, but bodies sleep faster than
/// that) for 10 steps in a row,
/// together with every body it touches; asleep, it neither moves nor falls
/// until something moving touches it.
#[derive(Clone, Debug, Default)]
struct Sleep {
    asleep: bool,
    /// Smoothed speed (cm/s) and spin (deg/s) over the steps it has moved.
    smoothed: Option<(f64, f64)>,
    /// Steps in a row it has been under both thresholds.
    still: u32,
    /// Steps in a row it has been under the dead-still thresholds.
    dead: u32,
}

impl Sleep {
    /// cm/s, of its centre of mass, and the smoothing (the weight of each
    /// step's speed in the smoothed one) and steps in a row under both
    /// thresholds. Fitted on when each body's hit events stop in UE 5.8.4, its
    /// sleep frame: every `rigid_*`, `compound_*`, `single_capsule`,
    /// `rock_slide` and `yaw_slide` probe recorded again with
    /// `hitevents=true`, 426 bodies that fall asleep. 374 of them sleep within
    /// 2 frames of Unreal, 280 on its frame (smoothing 0.3, 3 steps and
    /// 2.5 cm/s before: 298 and 260). A hammer standing on its handle's edge
    /// still falls asleep at frame 12, as in Unreal, with its centre of mass
    /// 65 cm up moving 2.46 cm/s (`compound_hammer.ues` `Up`), and a capsule
    /// standing on end tilted 5° still topples (`single_capsule.ues` `Tip5`).
    const LINEAR: f64 = 4.0;
    const ANGULAR: f64 = 0.05 * 180.0 / std::f64::consts::PI;
    const SMOOTHING: f64 = 0.5;
    const STEPS: u32 = 10;
    /// A body all but dead still (under 0.2 cm/s and 0.05 deg/s, smoothed)
    /// sleeps after 5 steps: one spawned resting sleeps at frame 5 in UE
    /// 5.8.4 (`rigid_hit_events.ues` `Rest`, `rigid_land_flat.ues` `Rest`,
    /// `rigid_box_stack.ues` `Rest`), where one that landed takes 11 to 14
    /// frames. Unreal's landed boxes jitter for a few frames (open
    /// difference 5), which unrealrs's do not, so the longer count stands in
    /// for it. With the tier, 382 of the 426 bodies sleep within 2 frames.
    const DEAD_LINEAR: f64 = 0.2;
    const DEAD_ANGULAR: f64 = 0.05;
    const DEAD_STEPS: u32 = 5;

    fn wake(&mut self) {
        *self = Sleep::default();
    }

    /// Counts a step moved `speed` cm/s and turned `spin` deg/s.
    fn observe(&mut self, speed: f64, spin: f64) {
        let (l, a) = match self.smoothed {
            None => (speed, spin),
            Some((l, a)) => {
                let k = Self::SMOOTHING;
                (l + (speed - l) * k, a + (spin - a) * k)
            }
        };
        self.smoothed = Some((l, a));
        if l < Self::LINEAR && a < Self::ANGULAR {
            self.still += 1;
        } else {
            self.still = 0;
        }
        if l < Self::DEAD_LINEAR && a < Self::DEAD_ANGULAR {
            self.dead += 1;
        } else {
            self.dead = 0;
        }
    }

    fn settled(&self) -> bool {
        self.still >= Self::STEPS || self.dead >= Self::DEAD_STEPS
    }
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
    /// 16.3 cm/s each frame, does not bounce, nor does one thrown down at 6
    /// cm/s (22.3); 26.3 cm/s does. Between those, `rock_slide.ues` places it:
    /// a 50 cm box sliding while it rocks at 10 deg/s meets the floor with a
    /// corner at about 21 cm/s each frame and settles in two frames in Unreal;
    /// bounced at 20, it rocks on every frame and the rocking turns it 6
    /// degrees in yaw.
    pub const BOUNCE_THRESHOLD: f64 = 24.0;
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
            sleep: Sleep::default(),
            pressed: (Vector::ZERO, Vector::ZERO),
            mass_from_shapes: false,
            touching: Vec::new(),
            notify_hits: false,
        }
    }

    /// Unreal's default mass for a shape, in kg: its mass at density
    /// 1 g/cm³ raised to the power 0.75, the default physical material's
    /// `RaiseMassToPower` (UE 5.8.4, `rigid_pairs.ues` `BS`: a 40 cm box
    /// hitting a 20 cm sphere shares momentum 1.6235 : 1, (64 / 33.51)^0.75).
    pub fn mass_of(shape: &Shape) -> f64 {
        let volume = match *shape {
            Shape::Convex(ref hull) => hull.volume(),
            Shape::Mesh(_) => 0.0,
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

/// A body's mass properties from its shapes, for a body that is not one
/// box or sphere at its actor's origin.
pub(crate) struct CompoundMass {
    /// kg, by Unreal's rule (`compound_mass`).
    pub(crate) mass: f64,
    /// Principal moments of inertia of a unit mass (cm²), about `frame`'s axes.
    pub(crate) unit_inertia: Vector,
    /// The principal axes, from the actor's rotation.
    pub(crate) frame: Quat,
    /// The centre of mass, from the actor's origin, in its rotated frame.
    pub(crate) com: Vector,
    /// The farthest a shape's centre is from the centre of mass, plus its
    /// size: what a joint's inertia conditioning takes as its extent.
    pub(crate) extent: f64,
}

/// The mass properties of the simulated body of actor `id` worked out from
/// all its blocking shapes, as Unreal works out a body's from its body
/// setup: the shapes' volumes, centroids and inertias summed with the
/// parallel-axis rule at a density of 1 g/cm³, and the summed tensor taken
/// to its principal axes. None for a body of one box or sphere at its
/// actor's origin, whose own rules are older (`mass_of`, `step_bodies`); a
/// lone convex hull or capsule there takes these, so it turns as UE 5.8.4's
/// do (`single_convex.ues`, `single_capsule.ues`).
///
/// UE 5.8.4 (`compound_mass.ues`, read through `GetMass`,
/// `GetMassSpaceLocal` and `GetBodyInertiaTensor`): the mass is the whole
/// volume's, (ΣV / 1000 cm³)^0.75 kg, the material's `RaiseMassToPower`
/// applied once to the sum (two 40 cm cubes: 128^0.75 = 38.05 kg, not
/// 2 × 64^0.75); shapes that overlap count twice; the actor's scale scales
/// the volume; the inertia is that mass times the volume-weighted inertia of
/// a unit mass, so a `mass=` override scales it too; and it is kept as its
/// principal moments about principal axes (an L of two boxes: 5709.6,
/// 17741.6 and 22086.5 kg cm², the summed tensor's eigenvalues).
pub(crate) fn compound_mass(world: &World, id: ActorId) -> Option<CompoundMass> {
    use crate::collision::CollisionResponse;
    use crate::mass::{principal, Spread};
    let actor = world.world_transform(id);
    let shapes: Vec<(Shape, Transform, bool)> = world
        .shapes(id)
        .into_iter()
        .filter(|(s, _)| s.response == CollisionResponse::Block)
        .filter_map(|(s, placed)| {
            let identity = s.name.is_empty() && s.relative == Transform::IDENTITY;
            Some((s.shape.clone(), placed?, identity))
        })
        .collect();
    if shapes.is_empty()
        || matches!(
            shapes.as_slice(),
            [(Shape::Box { .. } | Shape::Sphere { .. }, _, true)]
        )
    {
        return None;
    }
    let inv = actor.rotation.inverse();
    let mut parts = Vec::new();
    let mut reach = Vec::new();
    for (shape, placed, _) in &shapes {
        let local = Transform {
            rotation: (inv * placed.rotation).normalized(),
            translation: inv.rotate_vector(placed.translation - actor.translation),
            scale: placed.scale,
        };
        let part = Spread::of(shape).placed(&local);
        // A shape's size is its largest half extent: a capsule's half
        // height, a hull's half span along its widest axis
        // (`joint_fling_shapes.ues`: capsules of half height 50 and radius
        // 10, 20 or 30 are conditioned alike, as if 50 cm across;
        // `joint_fling_hulls.ues`: a 60 cm cube hull as a 60 cm box).
        let sc = Vector::new(
            placed.scale.x.abs(),
            placed.scale.y.abs(),
            placed.scale.z.abs(),
        );
        let size = match shape {
            Shape::Capsule { half_height, .. } => half_height * sc.x.max(sc.z),
            Shape::Sphere { radius } => radius * sc.x,
            Shape::Box { half_extent } => (half_extent.x * sc.x)
                .max(half_extent.y * sc.y)
                .max(half_extent.z * sc.z),
            Shape::Convex(hull) => {
                let span = |f: fn(&Vector) -> f64| {
                    let (lo, hi) = hull
                        .points()
                        .iter()
                        .map(f)
                        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                            (lo.min(v), hi.max(v))
                        });
                    0.5 * (hi - lo).max(0.0)
                };
                (span(|p| p.x) * sc.x)
                    .max(span(|p| p.y) * sc.y)
                    .max(span(|p| p.z) * sc.z)
            }
            Shape::Mesh(_) => {
                3.0_f64.sqrt() * (part.second[0][0] + part.second[1][1] + part.second[2][2]).sqrt()
                    / part.volume.sqrt().max(1e-300)
            }
        };
        parts.push(part);
        reach.push((part.centroid, size));
    }
    let total = Spread::sum(&parts)?;
    let (unit_inertia, frame) = principal(&total.unit_inertia());
    let extent = reach.iter().fold(0.0_f64, |m, (c, size)| {
        m.max((*c - total.centroid).size() + size)
    });
    Some(CompoundMass {
        mass: (total.volume / 1000.0).powf(0.75),
        unit_inertia,
        frame,
        com: total.centroid,
        extent,
    })
}

/// `AddImpulseAtLocation`: gives the simulated body of actor `id` an impulse
/// (kg cm/s, world space) at `point`, changing its velocity by impulse / mass
/// and its spin by its inverse inertia (a box's from its axes, a sphere's
/// 2/5 m r², other shapes' from `compound_mass`) times the impulse's moment
/// about its centre of mass. A sleeping body wakes. Returns false if the actor simulates no body.
pub fn add_impulse_at(world: &mut World, id: ActorId, impulse: Vector, point: Vector) -> bool {
    let Some((dv, dw)) = impulse_response(world, id, impulse, point) else {
        return false;
    };
    let Some(rb) = world.component_mut::<RigidBodyComponent>(id) else {
        return false;
    };
    rb.velocity = rb.velocity + dv;
    rb.angular_velocity = rb.angular_velocity + dw;
    rb.sleep.wake();
    true
}

/// `AddForceAtLocation` for the next step: a force (kg cm/s²) at `point`
/// acting for `dt`, which the step adds to the body's velocity like
/// gravity, after free flight's approach is measured, so a contact it
/// presses into is held rather than bounced off (UE 5.8.4,
/// `push_stand.ues` `WalkOn`: a 5 kg plank stood on by a 100 kg character
/// lies still on the floor). A sleeping body wakes.
pub fn add_force_at(world: &mut World, id: ActorId, force: Vector, point: Vector, dt: f64) -> bool {
    let Some((dv, dw)) = impulse_response(world, id, force * dt, point) else {
        return false;
    };
    let Some(rb) = world.component_mut::<RigidBodyComponent>(id) else {
        return false;
    };
    rb.pressed = (rb.pressed.0 + dv, rb.pressed.1 + dw);
    rb.sleep.wake();
    true
}

/// The velocity and spin (cm/s, deg/s) an impulse at `point` gives a body.
fn impulse_response(
    world: &World,
    id: ActorId,
    impulse: Vector,
    point: Vector,
) -> Option<(Vector, Vector)> {
    let transform = world.world_transform(id);
    if let Some(props) = compound_mass(world, id) {
        let rb = world.component::<RigidBodyComponent>(id)?;
        let mass = if rb.mass_from_shapes {
            props.mass
        } else {
            rb.mass
        };
        let i = props.unit_inertia * mass;
        let axes = transform.rotation * props.frame;
        let com = transform.translation + transform.rotation.rotate_vector(props.com);
        let local = axes.inverse().rotate_vector((point - com).cross(impulse));
        let dw = axes.rotate_vector(Vector::new(local.x / i.x, local.y / i.y, local.z / i.z));
        return Some((impulse * (1.0 / mass), dw * (1.0 / TO_RAD)));
    }
    let shape = world
        .component::<ShapeComponent>(id)
        .map(|s| s.shape.clone());
    let rb = world.component::<RigidBodyComponent>(id)?;
    let s = transform.scale;
    let inertia = match shape {
        Some(Shape::Box { half_extent }) => {
            let h = Vector::new(
                half_extent.x * s.x.abs(),
                half_extent.y * s.y.abs(),
                half_extent.z * s.z.abs(),
            );
            let m = rb.mass / 3.0;
            Some(Vector::new(
                m * (h.y * h.y + h.z * h.z),
                m * (h.x * h.x + h.z * h.z),
                m * (h.x * h.x + h.y * h.y),
            ))
        }
        Some(Shape::Sphere { radius }) => {
            Some(Vector::ONE * (0.4 * rb.mass * (radius * s.x.abs()).powi(2)))
        }
        _ => None,
    };
    let dv = impulse * (1.0 / rb.mass);
    let dw = match inertia {
        Some(i) => {
            let moment = (point - transform.translation).cross(impulse);
            let local = transform.rotation.inverse().rotate_vector(moment);
            transform.rotation.rotate_vector(Vector::new(
                local.x / i.x,
                local.y / i.y,
                local.z / i.z,
            )) * (1.0 / TO_RAD)
        }
        None => Vector::ZERO,
    };
    Some((dv, dw))
}

/// A body's state while the world's bodies are stepped together.
pub(crate) struct Body {
    pub(crate) id: ActorId,
    pub(crate) rb: RigidBodyComponent,
    /// The velocity after free flight, before any contact: what a bounce reflects.
    approach: Vector,
    /// The part of the step's velocity and spin a steady force gave it, which
    /// a contact holds without bouncing.
    pressed: (Vector, Vector),
    /// Where it ends the step.
    pub(crate) x: Vector,
    /// Sphere radius: spheres turn on contact, other shapes do not.
    radius: Option<f64>,
    /// The rotation it starts the step with.
    pub(crate) start_rotation: Quat,
    /// The angular velocity (deg/s) friction gave it while it was pushed out:
    /// it turns by that in the same step.
    turned: Vector,
    /// How far friction has turned it while it was pushed out (radians).
    rub_turn: Vector,
    /// Its angular velocity after free flight.
    free_spin: Vector,
    /// Its principal moments of inertia (kg cm²) about `frame`'s axes (a
    /// box's own axes): bodies with them turn on contact through the
    /// contact points. None for a free sphere, which rolls by its own rules.
    inertia: Option<Vector>,
    /// The rotation it ends the step with, while contacts turn a box.
    pub(crate) rotation: Quat,
    /// How far contact points have pushed it this step (cm, and radians
    /// about each world axis): the push becomes velocity.
    pub(crate) push_dx: Vector,
    pub(crate) push_dth: Vector,
    /// Where it starts the step.
    pub(crate) x0: Vector,
    /// The rotation free flight gives it, where its contacts are found.
    pred_rotation: Quat,
    /// Asleep all through the step: it is left where it is.
    slept: bool,
    /// Held by a joint: its velocity comes from how far it moved and turned
    /// this step.
    jointed: bool,
    /// Its centre of mass, from its actor's origin, in the actor's rotated
    /// frame: where `x` is, and what it turns about.
    pub(crate) com: Vector,
    /// Its principal axes, from the actor's rotation: `inertia` is about them.
    frame: Quat,
    /// Of several shapes, or of one off its actor's origin (`compound_mass`).
    compound: bool,
}

impl Body {
    pub(crate) fn inv_mass(&self) -> f64 {
        1.0 / self.rb.mass
    }

    /// The inverse inertia applied to `v`, in world space: from its
    /// principal moments, or a free sphere's 2/5 m r².
    pub(crate) fn inv_inertia(&self, v: Vector) -> Vector {
        if let Some(i) = self.inertia {
            let axes = self.rotation * self.frame;
            let local = axes.inverse().rotate_vector(v);
            let local = Vector::new(local.x / i.x, local.y / i.y, local.z / i.z);
            axes.rotate_vector(local)
        } else if let Some(r) = self.radius {
            v * (2.5 / (self.rb.mass * r * r))
        } else {
            Vector::ZERO
        }
    }

    /// How hard a push along `dir` at offset `r` from the centre is to give:
    /// 1/m + (r × dir) · I⁻¹ (r × dir).
    fn inv_mass_at(&self, r: Vector, dir: Vector) -> f64 {
        let rd = r.cross(dir);
        self.inv_mass() + rd.dot(self.inv_inertia(rd))
    }

    /// Moves and turns it as a manifold's solve worked out. Friction's part
    /// also changes its velocity, on a contact it moves into.
    fn apply_motion(&mut self, m: &Motion, moving_in: bool, dt: f64) {
        self.x = self.x + m.push_dx + m.rub_dx;
        if self.inertia.is_some() {
            self.rotation = turned_by(self.rotation, m.push_dth + m.rub_dth);
        }
        self.push_dx = self.push_dx + m.push_dx;
        self.push_dth = self.push_dth + m.push_dth;
        self.rub_turn = self.rub_turn + m.rub_dth;
        if moving_in {
            self.rb.velocity = self.rb.velocity + m.rub_dx * (1.0 / dt);
            let dw = m.rub_dth * (1.0 / (dt * TO_RAD));
            self.rb.angular_velocity = self.rb.angular_velocity + dw;
            if self.inertia.is_none() {
                self.turned = self.turned + dw;
            }
        }
    }

    /// Changes its velocity by an impulse (kg cm/s) and its moment.
    pub(crate) fn kick_by(&mut self, impulse: Vector, moment: Vector) {
        self.rb.velocity = self.rb.velocity + impulse * self.inv_mass();
        let dw = self.inv_inertia(moment);
        self.rb.angular_velocity = self.rb.angular_velocity + dw * (1.0 / TO_RAD);
    }

    /// How far the point now at offset `r` has moved this step.
    fn displacement_at(&self, r: Vector, dt: f64) -> Vector {
        self.x - self.x0 + self.turn_since_start(dt).cross(r)
    }

    /// How far it has turned this step (radians about each world axis).
    fn turn_since_start(&self, dt: f64) -> Vector {
        if self.inertia.is_some() {
            rotation_vector(self.rotation * self.start_rotation.inverse())
        } else if self.radius.is_some() {
            (self.free_spin + self.turned) * (TO_RAD * dt)
        } else {
            Vector::ZERO
        }
    }

    /// The rotation it ends the step with.
    fn rotation_now(&self, dt: f64) -> Quat {
        if self.inertia.is_some() {
            self.rotation
        } else {
            RigidBodyComponent::spin(self.start_rotation, self.free_spin + self.turned, dt)
        }
    }

    /// The velocity of the point at offset `r`.
    pub(crate) fn velocity_at(&self, r: Vector) -> Vector {
        self.rb.velocity + (self.rb.angular_velocity * TO_RAD).cross(r)
    }

    /// Where its actor's origin is now.
    pub(crate) fn origin(&self) -> Vector {
        self.x - self.rotation.rotate_vector(self.com)
    }
}

/// The rotation vector (radians) of `q`.
fn rotation_vector(q: Quat) -> Vector {
    let q = if q.w < 0.0 {
        Quat {
            x: -q.x,
            y: -q.y,
            z: -q.z,
            w: -q.w,
        }
    } else {
        q
    };
    let v = Vector::new(q.x, q.y, q.z);
    let s = v.size();
    if s < 1e-15 {
        return v * 2.0;
    }
    v * (2.0 * s.atan2(q.w) / s)
}

/// `q` turned by the rotation vector `theta` (radians, world space).
fn turned_by(q: Quat, theta: Vector) -> Quat {
    let angle = theta.size();
    if angle < 1e-15 {
        return q;
    }
    let (s, c) = (0.5 * angle).sin_cos();
    let axis = theta * (s / angle);
    (Quat {
        x: axis.x,
        y: axis.y,
        z: axis.z,
        w: c,
    } * q)
        .normalized()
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
    let joints = constraints::joints(world);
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
        if let Some(props) = compound_mass(world, id) {
            let mut rb = rb;
            if rb.mass_from_shapes {
                rb.mass = props.mass;
            }
            let jointed = joints
                .iter()
                .any(|(_, c)| c.actor1 == Some(id) || c.actor2 == Some(id));
            let reach = constraints::joint_reach(&joints, id);
            let inertia = conditioned_inertia(
                props.unit_inertia * rb.mass,
                rb.mass,
                reach,
                props.extent,
                true,
            );
            bodies.push(Body {
                id,
                rb,
                approach: Vector::ZERO,
                pressed: (Vector::ZERO, Vector::ZERO),
                x: Vector::ZERO,
                radius: None,
                start_rotation: Quat::IDENTITY,
                turned: Vector::ZERO,
                rub_turn: Vector::ZERO,
                free_spin: Vector::ZERO,
                inertia: Some(inertia),
                rotation: Quat::IDENTITY,
                push_dx: Vector::ZERO,
                push_dth: Vector::ZERO,
                x0: Vector::ZERO,
                pred_rotation: Quat::IDENTITY,
                slept: false,
                jointed,
                com: props.com,
                frame: props.frame,
                compound: true,
            });
            continue;
        }
        let shape = world
            .component::<ShapeComponent>(id)
            .map(|s| s.shape.clone());
        // As the actor's scale makes it (a 50 cm sphere scaled by 0.3, as
        // `/Engine/BasicShapes/Sphere` at 0.3 is, is a 15 cm ball).
        let radius = match shape {
            Some(Shape::Sphere { radius }) => {
                Some(radius * world.world_transform(id).scale.x.abs())
            }
            _ => None,
        };
        let inertia = match shape {
            Some(Shape::Box { half_extent }) => {
                let s = world.world_transform(id).scale;
                let h = Vector::new(
                    half_extent.x * s.x.abs(),
                    half_extent.y * s.y.abs(),
                    half_extent.z * s.z.abs(),
                );
                let m = rb.mass / 3.0;
                Some(Vector::new(
                    m * (h.y * h.y + h.z * h.z),
                    m * (h.x * h.x + h.z * h.z),
                    m * (h.x * h.x + h.y * h.y),
                ))
            }
            Some(Shape::Sphere { radius }) => {
                let s = world.world_transform(id).scale.x.abs();
                Some(Vector::ONE * (0.4 * rb.mass * (radius * s).powi(2)))
            }
            _ => None,
        };
        let reach = constraints::joint_reach(&joints, id);
        let jointed = joints
            .iter()
            .any(|(_, c)| c.actor1 == Some(id) || c.actor2 == Some(id));
        let extent = match shape {
            Some(Shape::Sphere { radius }) => radius * world.world_transform(id).scale.x.abs(),
            Some(Shape::Box { half_extent }) => {
                let s = world.world_transform(id).scale;
                (half_extent.x * s.x.abs())
                    .max(half_extent.y * s.y.abs())
                    .max(half_extent.z * s.z.abs())
            }
            _ => 0.0,
        };
        // A free sphere left as it is keeps no moments: `inv_inertia` gives
        // it 2/5 m r².
        let inertia = inertia
            .map(|i| (i, conditioned_inertia(i, rb.mass, reach, extent, false)))
            .and_then(|(i, c)| (jointed || radius.is_none() || c != i).then_some(c));
        bodies.push(Body {
            id,
            rb,
            approach: Vector::ZERO,
            pressed: (Vector::ZERO, Vector::ZERO),
            x: Vector::ZERO,
            radius,
            start_rotation: Quat::IDENTITY,
            turned: Vector::ZERO,
            rub_turn: Vector::ZERO,
            free_spin: Vector::ZERO,
            inertia,
            rotation: Quat::IDENTITY,
            push_dx: Vector::ZERO,
            push_dth: Vector::ZERO,
            x0: Vector::ZERO,
            pred_rotation: Quat::IDENTITY,
            slept: false,
            jointed,
            com: Vector::ZERO,
            frame: Quat::IDENTITY,
            compound: false,
        });
    }
    for body in &mut bodies {
        let rb = &mut body.rb;
        if rb.sleep.asleep
            && (rb.velocity != Vector::ZERO
                || rb.angular_velocity != Vector::ZERO
                || rb.pressed != (Vector::ZERO, Vector::ZERO))
        {
            // Given a velocity, it wakes.
            rb.sleep.wake();
        }
        let start = world.world_transform(body.id);
        body.start_rotation = start.rotation;
        body.x0 = start.translation + start.rotation.rotate_vector(body.com);
        body.x = body.x0;
        body.rotation = start.rotation;
        body.pred_rotation = start.rotation;
        if !body.rb.sleep.asleep {
            fly(world, body, dt);
        }
    }
    // Something awake about to touch a sleeping body wakes it, before its
    // contacts are found.
    loop {
        let mut woke = false;
        for i in 0..bodies.len() {
            if !bodies[i].rb.sleep.asleep {
                continue;
            }
            let me = bodies[i].id;
            let awake = |id: ActorId| bodies.iter().any(|b| b.id == id && !b.rb.sleep.asleep);
            // Jointed bodies wake together.
            let held = joints.iter().any(|(_, c)| {
                (c.actor1 == Some(me) && c.actor2.is_some_and(awake))
                    || (c.actor2 == Some(me) && c.actor1.is_some_and(awake))
            });
            let touched = held
                || world
                    .body_manifolds(me, CONTACT_REACH)
                    .iter()
                    .any(|(other, ..)| awake(*other));
            if touched {
                bodies[i].rb.sleep.wake();
                fly(world, &mut bodies[i], dt);
                woke = true;
            }
        }
        if !woke {
            break;
        }
    }
    let index_of = |bodies: &[Body], id: ActorId| bodies.iter().position(|b| b.id == id);
    let mut done: Vec<(ActorId, ActorId)> = Vec::new();
    let mut manifolds: Vec<ManifoldContact> = Vec::new();
    for a in 0..bodies.len() {
        let me = bodies[a].id;
        let mut found = pressed_manifolds(world, &bodies[a], dt);
        let deepest =
            |m: &crate::collision::Manifold| m.points.iter().map(|p| p.1).fold(f64::MIN, f64::max);
        found.sort_by(|x, y| deepest(&y.3).total_cmp(&deepest(&x.3)));
        // A body of one shape meets each other actor once, at its deepest
        // contact; a body of several shapes, or one meeting such a body, has a
        // contact for each pair of shapes that touch.
        let mut taken: Vec<(ActorId, usize, usize)> = Vec::new();
        for (other, sa, sb, m) in found {
            let per_shape =
                bodies[a].compound || index_of(&bodies, other).is_some_and(|b| bodies[b].compound);
            let key = if per_shape {
                (other, sa, sb)
            } else {
                (other, usize::MAX, usize::MAX)
            };
            if taken.iter().filter(|k| k.1 == sa || !per_shape).count()
                >= RigidBodyComponent::MAX_CONTACTS
                || taken.contains(&key)
                || done.contains(&(me.min(other), me.max(other)))
                || constraints::collision_disabled(&joints, me, other)
            {
                continue;
            }
            taken.push(key);
            let b = index_of(&bodies, other);
            let fresh = !bodies[a].rb.touching.contains(&other);
            let mut contact = new_manifold_contact(&bodies, a, b, &m, fresh, dt);
            contact.other = other;
            manifolds.push(contact);
        }
        for (other, _, _) in taken {
            if !done.contains(&(me.min(other), me.max(other))) {
                done.push((me.min(other), me.max(other)));
            }
        }
    }
    manifolds.retain(|c| !bodies[c.a].rb.sleep.asleep);
    for body in &mut bodies {
        body.slept = body.rb.sleep.asleep;
    }
    let mut solves = constraints::prepare(world, &joints, &bodies);
    solves.retain(|j| {
        let (a, b) = j.pair();
        !bodies[a].slept || b.is_some_and(|b| !bodies[b].slept)
    });
    // Joints are solved in the same position iterations as contacts, after
    // them, and a breakable joint is checked after each.
    for iteration in 0..POSITION_ITERATIONS {
        for contact in &mut manifolds {
            position_pass(&mut bodies, contact, iteration, dt);
        }
        for joint in &mut solves {
            constraints::drive(&mut bodies, joint, dt);
            constraints::linear_drive(&mut bodies, joint, dt);
            constraints::soft_linear_limit(&mut bodies, joint, dt);
            constraints::solve_position(&mut bodies, joint);
            constraints::check_break(joint, dt);
        }
    }
    // The pushes become velocity.
    for body in &mut bodies {
        if body.jointed && !body.slept {
            // How far it moved and turned (UE 5.8.4, `joint_pendulum.ues`:
            // a pendulum keeps its swing as a turn taken as 2 sin(θ/2)).
            body.rb.velocity = (body.x - body.x0) * (1.0 / dt);
            let q = body.rotation * body.start_rotation.inverse();
            let q = if q.w < 0.0 {
                Quat {
                    x: -q.x,
                    y: -q.y,
                    z: -q.z,
                    w: -q.w,
                }
            } else {
                q
            };
            body.rb.angular_velocity = Vector::new(q.x, q.y, q.z) * (2.0 / (dt * TO_RAD));
            continue;
        }
        if body.push_dx != Vector::ZERO || body.push_dth != Vector::ZERO {
            body.rb.velocity = body.rb.velocity + body.push_dx * (1.0 / dt);
            body.rb.angular_velocity =
                body.rb.angular_velocity + body.push_dth * (1.0 / (dt * TO_RAD));
        }
    }
    // Every overlap is pushed apart before any contact changes velocities;
    // the bounces settle before their friction brakes the slip.
    for pass in 0..VELOCITY_ITERATIONS {
        for contact in &mut manifolds {
            solve_velocities(&mut bodies, contact, pass, dt);
            velocity_friction(&mut bodies, contact, dt);
        }
        if pass < constraints::VELOCITY_PASSES {
            for joint in &mut solves {
                constraints::solve_velocity(&mut bodies, joint);
            }
        }
    }
    for joint in &mut solves {
        constraints::project(&mut bodies, joint);
    }
    for contact in &mut manifolds {
        if touches_ball(&bodies, contact) {
            ball_bounce_friction(&mut bodies, contact);
        }
    }
    let held: Vec<(usize, usize)> = solves
        .iter()
        .filter(|j| !j.broke)
        .filter_map(|j| match j.pair() {
            (a, Some(b)) => Some((a, b)),
            _ => None,
        })
        .collect();
    // Which contacts pushed, so the next step knows them (`position_pass`).
    for body in bodies.iter_mut() {
        if !body.slept {
            body.rb.touching.clear();
        }
    }
    for c in &manifolds {
        if c.points.iter().any(|p| p.lambda > 0.0) {
            let pairs = [(Some(c.a), c.other), (c.b, bodies[c.a].id)];
            for (i, other) in pairs {
                if let Some(i) = i {
                    if !bodies[i].rb.touching.contains(&other) {
                        bodies[i].rb.touching.push(other);
                    }
                }
            }
        }
    }
    // Hit events: each contact that pushed, for each awake body of it that
    // generates them, about the actor on the other side.
    let mut hits: Vec<(ActorId, ActorId, Vector)> = Vec::new();
    for c in &manifolds {
        if !c.points.iter().any(|p| p.lambda > 0.0) {
            continue;
        }
        let a = &bodies[c.a];
        if a.rb.notify_hits && !a.slept && !hits.iter().any(|h| (h.0, h.1) == (a.id, c.other)) {
            hits.push((a.id, c.other, c.n));
        }
        if let Some(b) = c.b.map(|b| &bodies[b]) {
            if b.rb.notify_hits && !b.slept && !hits.iter().any(|h| (h.0, h.1) == (b.id, a.id)) {
                hits.push((b.id, a.id, -c.n));
            }
        }
    }
    for (me, other, normal) in hits {
        world.notify_body_hit(me, other, normal);
    }
    fall_asleep(&mut bodies, &manifolds, &held, dt);
    constraints::finish(world, &solves);
    for body in bodies {
        if body.slept {
            if let Some(rb) = world.component_mut::<RigidBodyComponent>(body.id) {
                *rb = body.rb;
            }
            continue;
        }
        if body.inertia.is_some() {
            let start = world.world_transform(body.id);
            world.set_world_transform(
                body.id,
                Transform {
                    rotation: body.rotation,
                    translation: body.origin(),
                    ..start
                },
            );
            if let Some(rb) = world.component_mut::<RigidBodyComponent>(body.id) {
                *rb = body.rb;
            }
            continue;
        } else if body.turned != Vector::ZERO {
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

/// Inertia conditioning, as UE 5.8.4 applies it: each principal moment is
/// raised to at least 0.4 m a max(a, 20) (kg cm²), where a = max(d, e) for
/// the body's farthest joint d cm from its centre (0 with none) and its own
/// extent e (a box's or ball's largest half extent, a capsule's half height).
/// A body whose largest moment reaches 10000 kg cm² is left as it is, and so
/// is a free body of several shapes, a hull or a capsule more than 20 cm in
/// extent (fitted: `single_capsule.ues`, `compound_offset.ues`; free boxes of
/// half extent 40 are conditioned, `rigid_box_slide.ues` `Tall`, `Slab`).
///
/// Free bodies (`inertia_roll.ues`, `mesh_roll.ues`): a ball of radius r
/// under 20 cm rolls as if its moment were 0.4 m r · 20, not 0.4 m r² (down a
/// slope a 15 cm ball gains 0.649 g sin θ, a 5 cm one 0.383, a 30 cm one 5/7
/// as a solid sphere; thrown along a floor at 200 cm/s a 15 cm ball rolls on
/// at 129.6 cm/s, not 141.8), whatever its mass, but a 10 cm ball of 250 kg
/// (10000 kg cm²) rolls as a solid sphere where one of 249 kg does not.
///
/// Jointed bodies (`joint_inertia.ues`, `joint_fling.ues`,
/// `joint_fling_shapes.ues`): balls of 5-20 cm and boxes of 10-60 cm flung
/// round a joint 12-60 cm away turn as each other at the same distance,
/// as if their moment were 0.4 m d² from 20 cm out and 0.4 m · 20 · d nearer
/// in, a box's own larger moment notwithstanding; capsules of half height 50
/// turn alike whatever their radius, as if 0.4 m 50² (a = e = 50); a 100 ×
/// 100 × 10 plate and a 30 cm ball, both over 10000 kg cm², keep their own.
fn conditioned_inertia(i: Vector, mass: f64, reach: f64, extent: f64, compound: bool) -> Vector {
    const DISTANCE: f64 = 20.0;
    const RATIO: f64 = 0.4;
    const HEAVY: f64 = 10_000.0;
    let most = i.x.max(i.y).max(i.z);
    if most >= HEAVY || (compound && reach == 0.0 && extent > DISTANCE) {
        return i;
    }
    let across = reach.max(extent);
    let least = RATIO * mass * across * across.max(DISTANCE);
    Vector::new(i.x.max(least), i.y.max(least), i.z.max(least))
}

/// The body's contacts, as `World::body_manifolds` finds them where free
/// flight put it; for a body pressed on this step (a character's weight),
/// where free flight would have put it without the press, carried to where
/// it is: the press is pushed back out by the contact (`pressed`), so the
/// points are those of the pose the press is undone to. A 5 kg plank with a
/// 100 kg character at one end is otherwise tipped so far in the step that
/// its other end is out of reach and is then turned through the floor
/// (`push_stand.ues` `WalkOn`).
fn pressed_manifolds(
    world: &mut World,
    body: &Body,
    dt: f64,
) -> Vec<(ActorId, usize, usize, crate::collision::Manifold)> {
    if body.pressed == (Vector::ZERO, Vector::ZERO) {
        return world.body_manifolds(body.id, CONTACT_REACH);
    }
    let now = world.world_transform(body.id);
    let rotation =
        RigidBodyComponent::spin(body.start_rotation, body.free_spin - body.pressed.1, dt);
    let x = body.x - body.pressed.0 * dt;
    let unpressed = Transform {
        rotation,
        translation: x - rotation.rotate_vector(body.com),
        ..now
    };
    world.set_world_transform(body.id, unpressed);
    let mut found = world.body_manifolds(body.id, CONTACT_REACH);
    world.set_world_transform(body.id, now);
    let carry = |(p, depth): (Vector, f64), n: Vector| {
        let q = body.x
            + body
                .rotation
                .rotate_vector(rotation.inverse().rotate_vector(p - x));
        (q, depth + (p - q).dot(n))
    };
    for (_, _, _, m) in &mut found {
        let n = m.normal;
        m.points = m.points.iter().map(|&p| carry(p, n)).collect();
        m.settled = m.settled.iter().map(|&p| carry(p, n)).collect();
    }
    found
}

/// Free flight: gravity, then damping on the new velocity, then the move at
/// that velocity (UE 5.8.4, `rigid_drop.ues`: a body falls g dt² (1 - c dt)
/// the first frame and its speed keeps a factor 1 - c dt a frame for
/// damping c).
fn fly(world: &mut World, body: &mut Body, dt: f64) {
    let rb = &mut body.rb;
    if rb.enable_gravity {
        rb.velocity.z += world.settings.gravity_z * dt;
    }
    rb.velocity = rb.velocity * (1.0 - rb.linear_damping * dt).max(0.0);
    rb.angular_velocity = rb.angular_velocity * (1.0 - rb.angular_damping * dt).max(0.0);
    body.pressed = std::mem::take(&mut rb.pressed);
    rb.velocity = rb.velocity + body.pressed.0;
    rb.angular_velocity = rb.angular_velocity + body.pressed.1;
    let start = world.world_transform(body.id);
    let rotation = RigidBodyComponent::spin(start.rotation, rb.angular_velocity, dt);
    body.approach = rb.velocity;
    body.free_spin = rb.angular_velocity;
    body.x = start.translation + start.rotation.rotate_vector(body.com) + rb.velocity * dt;
    body.rotation = rotation;
    body.pred_rotation = rotation;
    world.set_world_transform(
        body.id,
        Transform {
            rotation,
            translation: body.origin(),
            ..start
        },
    );
}

/// Counts how still each body was this step, and puts to sleep every group
/// of touching bodies that have all been still long enough.
fn fall_asleep(
    bodies: &mut [Body],
    manifolds: &[ManifoldContact],
    held: &[(usize, usize)],
    dt: f64,
) {
    for body in bodies.iter_mut() {
        if body.rb.sleep.asleep {
            continue;
        }
        let speed = (body.x - body.x0).size() / dt;
        let spin = rotation_vector(body.rotation_now(dt) * body.start_rotation.inverse()).size()
            / (dt * TO_RAD);
        body.rb.sleep.observe(speed, spin);
    }
    // Groups of bodies touching one another.
    let mut group: Vec<usize> = (0..bodies.len()).collect();
    fn root(group: &mut [usize], i: usize) -> usize {
        let mut i = i;
        while group[i] != i {
            group[i] = group[group[i]];
            i = group[i];
        }
        i
    }
    for c in manifolds {
        if let Some(b) = c.b {
            let (ra, rb) = (root(&mut group, c.a), root(&mut group, b));
            group[ra] = rb;
        }
    }
    // Jointed bodies too.
    for &(a, b) in held {
        let (ra, rb) = (root(&mut group, a), root(&mut group, b));
        group[ra] = rb;
    }
    let roots: Vec<usize> = (0..bodies.len()).map(|i| root(&mut group, i)).collect();
    for i in 0..bodies.len() {
        if bodies[i].rb.sleep.asleep {
            continue;
        }
        let all_still = (0..bodies.len())
            .filter(|&j| roots[j] == roots[i])
            .all(|j| bodies[j].rb.sleep.settled());
        if all_still {
            let rb = &mut bodies[i].rb;
            rb.sleep.asleep = true;
            rb.velocity = Vector::ZERO;
            rb.angular_velocity = Vector::ZERO;
        }
    }
}

/// Passes over a manifold's points pushing them apart.
const POSITION_ITERATIONS: usize = 8;
/// Passes over every manifold's points settling their velocities.
const VELOCITY_ITERATIONS: usize = 3;
/// How far apart two shapes may be and still have a contact: one that only
/// pushes if the solve brings them together (a box resting on another that
/// a contact below lifts).
const CONTACT_REACH: f64 = 3.0;
/// Sweeps settling a manifold's points' velocities against each other.
const BLOCK_SWEEPS: usize = 16;
/// Passes over a bouncing contact's points, one point after another.
const BOUNCE_SWEEPS: usize = 2;
/// The last position iterations, in which friction holds the points.
const FRICTION_ITERATIONS: usize = 4;
/// The part of a point's slip friction takes back each time it is solved.
const FRICTION_STIFFNESS: f64 = 0.5;

/// One point of a manifold contact.
struct PointContact {
    /// The point on `a`, in `a`'s own frame (from its centre).
    on_a: Vector,
    /// The point on `b`: in `b`'s own frame, or in the world if `b` is static.
    on_b: Vector,
    /// Penetration left in place: the part beyond `MAX_DEPENETRATION_SPEED`.
    allowed: f64,
    /// Positional impulse so far along the normal (kg cm).
    lambda: f64,
    /// How fast the point approached before the contact (cm/s).
    approach: f64,
    /// How much of that a steady force pressing the bodies together made:
    /// it is never bounced off.
    pressed: f64,
    /// Velocity impulses so far (kg cm/s): along the normal, and friction.
    jn: f64,
    jt: Vector,
    /// Friction's positional impulse so far (kg cm).
    held: Vector,
}

/// A contact on several points, where a body turns as it is pushed.
struct ManifoldContact {
    a: usize,
    b: Option<usize>,
    /// Out of `b`, towards `a`.
    n: Vector,
    points: Vec<PointContact>,
    /// Whether friction's positional impulse became velocity.
    rubbed: bool,
    /// The actor on the other side.
    other: ActorId,
}

fn new_manifold_contact(
    bodies: &[Body],
    a: usize,
    b: Option<usize>,
    m: &crate::collision::Manifold,
    fresh: bool,
    dt: f64,
) -> ManifoldContact {
    let n = m.normal;
    let budget = RigidBodyComponent::MAX_DEPENETRATION_SPEED * dt;
    let body_a = &bodies[a];
    // A contact that goes on from the step before solves a face's points by
    // their place on it, a new one deepest first (`settled_order`).
    let ordered = if fresh || m.settled.is_empty() {
        &m.points
    } else {
        &m.settled
    };
    let points = ordered
        .iter()
        .map(|&(p, depth)| {
            let q = p + n * depth;
            let ra = p - body_a.x;
            let free_a = body_a.approach + (body_a.free_spin * TO_RAD).cross(ra);
            let press_a = body_a.pressed.0 + (body_a.pressed.1 * TO_RAD).cross(ra);
            let (on_b, free_b, press_b) = match b {
                Some(b) => {
                    let body_b = &bodies[b];
                    let rb = q - body_b.x;
                    (
                        body_b.rotation.inverse().rotate_vector(rb),
                        body_b.approach + (body_b.free_spin * TO_RAD).cross(rb),
                        body_b.pressed.0 + (body_b.pressed.1 * TO_RAD).cross(rb),
                    )
                }
                None => (q, Vector::ZERO, Vector::ZERO),
            };
            // What a steady force pressed in this step is pushed back out.
            let pressed = (-(press_a - press_b).dot(n)).max(0.0);
            PointContact {
                on_a: body_a.rotation.inverse().rotate_vector(ra),
                on_b,
                allowed: (depth - budget - pressed * dt).max(0.0),
                lambda: 0.0,
                approach: -(free_a - free_b).dot(n),
                pressed,
                jn: 0.0,
                jt: Vector::ZERO,
                held: Vector::ZERO,
            }
        })
        .collect();
    ManifoldContact {
        a,
        b,
        n,
        points,
        rubbed: false,
        other: bodies[a].id,
    }
}

/// The offsets of a point from each side's centre, the lever arms its
/// impulses act through, and its separation.
///
/// The separation follows the bodies as they turn, but the lever arms stay
/// where the contact was found, at the end of free flight (UE 5.8.4,
/// `rigid_ledge.ues` `O25`: a box turning at 271 deg/s that lands on its
/// corner leaves the floor at the velocity and spin of one Coulomb impact,
/// friction stopping the corner, through the corner where free flight put
/// it, 0.77 cm behind the centre, not where the push turned it to, 0.03 cm
/// ahead of it).
fn point_offsets(bodies: &[Body], c: &ManifoldContact, p: &PointContact) -> (Vector, Vector, f64) {
    let a = &bodies[c.a];
    let (pb, lever_b) = match c.b {
        Some(b) => {
            let b = &bodies[b];
            (
                b.x + b.rotation.rotate_vector(p.on_b),
                b.pred_rotation.rotate_vector(p.on_b),
            )
        }
        None => (p.on_b, Vector::ZERO),
    };
    let sep = (a.x + a.rotation.rotate_vector(p.on_a) - pb).dot(c.n);
    (a.pred_rotation.rotate_vector(p.on_a), lever_b, sep)
}

fn inv_mass_pair(bodies: &[Body], c: &ManifoldContact, ra: Vector, rb: Vector, d: Vector) -> f64 {
    bodies[c.a].inv_mass_at(ra, d) + c.b.map_or(0.0, |b| bodies[b].inv_mass_at(rb, d))
}

fn relative_velocity(bodies: &[Body], c: &ManifoldContact, ra: Vector, rb: Vector) -> Vector {
    bodies[c.a].velocity_at(ra) - c.b.map_or(Vector::ZERO, |b| bodies[b].velocity_at(rb))
}

/// A body's motion while a manifold is solved: how far it moves and turns
/// (radians) through the pushes along the normal and through friction.
#[derive(Clone, Copy, Default)]
struct Motion {
    push_dx: Vector,
    push_dth: Vector,
    rub_dx: Vector,
    rub_dth: Vector,
}

impl Motion {
    fn at(&self, r: Vector) -> Vector {
        let dx = self.push_dx + self.rub_dx;
        let dth = self.push_dth + self.rub_dth;
        dx + dth.cross(r)
    }
}

/// Two balls touch along the line between their centres, wherever the
/// solve has moved them: friction pushing one up and the other down turns
/// the contact over the frame (UE 5.8.4, `rigid_pairs.ues` `Spin`: the
/// pushed ball drops 6% more than friction alone gives, as if pushed along a
/// normal turned about 2.3 degrees, the 1.5 cm they slide past each other
/// over 40).
fn turn_round_normal(bodies: &[Body], c: &mut ManifoldContact) {
    let Some(b) = c.b else { return };
    let (a, b) = (&bodies[c.a], &bodies[b]);
    let (Some(ra), Some(rb)) = (a.radius, b.radius) else {
        return;
    };
    let d = a.x - b.x;
    let len = d.size();
    if len < 1e-9 {
        return;
    }
    let n = d * (1.0 / len);
    c.n = n;
    let p = &mut c.points[0];
    p.on_a = a.pred_rotation.inverse().rotate_vector(n * -ra);
    p.on_b = b.pred_rotation.inverse().rotate_vector(n * rb);
}

/// Pushes a manifold's points apart and lets friction hold them: one
/// position iteration. Each point is pushed out in turn, the bodies' motion
/// taken as linear in the impulses; then, in the last `FRICTION_ITERATIONS`
/// iterations, each point's friction in turn takes back `FRICTION_STIFFNESS`
/// of its slip since the start of the step, along world x and y (on a level
/// contact) through the point's own effective mass along each, the pair
/// capped together by friction × the point's push. The result then moves
/// and turns the bodies at once.
///
/// UE 5.8.4 (`rigid_fric_edge.ues`, `rigid_fric_flat.ues`,
/// `rigid_fric_hold.ues`, the landing frame, where only the position
/// iterations have acted): a box landing on an edge while sliding 5 cm/s
/// along it keeps 0.0348 cm of its 0.0833 cm slip that frame and turns
/// -0.0471 degrees, its edge keeping 14% of the slip, because the push of the
/// edge's two ends, each in turn, undoes part of the turn friction gives it;
/// one sliding across the edge, free to turn, keeps 1/16 of it; a box landing
/// flat at 100 cm/s keeps 0.4431 cm and turns (0.0216, 0.6070, -0.2183)
/// degrees. One sweep over the points an iteration, as here, gives all of
/// these to 0.001 cm and degree; more sweeps, or friction in every
/// iteration, hold far more of the slip.
///
/// A contact that pushed last step is swept the same way, its points taken
/// in a fixed order (`collision::settled_order`): the box resting or sliding
/// on its face is left tilted by a few thousandths of a degree, as in UE
/// 5.8.4 (`rigid_box_slide.ues`), where settling its points more fully each
/// pass held it level.
///
/// On an edge (a manifold of two points) each point rubs, in the friction
/// iterations, straight after it is pushed out, before the next point is
/// looked at: a 50 cm box at rest given 12500 kg cm/s 20 cm below its centre
/// (`rigid_push_point.ues` `Z5`) digs its back edge in and turns 3.5 degrees
/// that frame in UE 5.8.4, where pushing both ends out before either rubs
/// left friction and the push undoing each other's turn pass after pass, and
/// the box at 6.8 degrees.
fn position_pass(bodies: &mut [Body], c: &mut ManifoldContact, iteration: usize, dt: f64) {
    turn_round_normal(bodies, c);
    let n = c.n;
    let (friction, _) = manifold_materials(bodies, c);
    struct Point {
        ra: Vector,
        rb: Vector,
        sep: f64,
        slip: Vector,
        wn: f64,
        wt: [f64; 2],
    }
    let axes = tangent_axes(n);
    let moving_in = c.points.iter().any(|p| p.approach > 0.0);
    let points: Vec<Point> = c
        .points
        .iter()
        .map(|p| {
            let (ra, rb, sep) = point_offsets(bodies, c, p);
            let rel = if !moving_in {
                // How far its centre has moved, and how far friction has
                // turned it, this step: a spinning box pushed on through the
                // floor keeps turning (`rigid_drop.ues` `Spin`), but a heavy
                // ball pushed through it turns by its friction (`Heavy`).
                let moved = |b: &Body, r: Vector| b.x - b.x0 + b.rub_turn.cross(r);
                moved(&bodies[c.a], ra) - c.b.map_or(Vector::ZERO, |b| moved(&bodies[b], rb))
            } else {
                bodies[c.a].displacement_at(ra, dt)
                    - c.b
                        .map_or(Vector::ZERO, |b| bodies[b].displacement_at(rb, dt))
            };
            Point {
                ra,
                rb,
                sep,
                slip: rel - n * rel.dot(n),
                wn: inv_mass_pair(bodies, c, ra, rb, n),
                wt: axes.map(|t| inv_mass_pair(bodies, c, ra, rb, t)),
            }
        })
        .collect();
    let (mut ma, mut mb) = (Motion::default(), Motion::default());
    let moved = |ma: &Motion, mb: &Motion, pt: &Point| {
        ma.at(pt.ra) - c.b.map_or(Vector::ZERO, |_| mb.at(pt.rb))
    };
    let rubbing = iteration + FRICTION_ITERATIONS >= POSITION_ITERATIONS;
    // On an edge (two points) each point's friction follows its own push
    // out; otherwise every point is pushed out before any rubs (see above).
    let interleave = points.len() <= 2;
    let count = points.len();
    let order: Vec<(usize, bool)> = if interleave {
        (0..count)
            .flat_map(|i| std::iter::once((i, false)).chain(rubbing.then_some((i, true))))
            .collect()
    } else {
        (0..count)
            .map(|i| (i, false))
            .chain((0..count).filter(|_| rubbing).map(|i| (i, true)))
            .collect()
    };
    for (i, rub) in order {
        let pt = &points[i];
        if !rub {
            let sep = pt.sep + moved(&ma, &mb, pt).dot(n);
            let p = &mut c.points[i];
            let dl = ((-p.allowed - sep) / pt.wn).max(-p.lambda);
            p.lambda += dl;
            ma.push_dx = ma.push_dx + n * (dl * bodies[c.a].inv_mass());
            ma.push_dth = ma.push_dth + bodies[c.a].inv_inertia(pt.ra.cross(n * dl));
            if let Some(b) = c.b {
                mb.push_dx = mb.push_dx - n * (dl * bodies[b].inv_mass());
                mb.push_dth = mb.push_dth + bodies[b].inv_inertia(pt.rb.cross(n * -dl));
            }
        } else {
            let d = pt.slip + moved(&ma, &mb, pt);
            let p = &mut c.points[i];
            let mut want = p.held;
            for (t, w) in axes.iter().zip(pt.wt) {
                want = want - *t * (FRICTION_STIFFNESS * d.dot(*t) / w);
            }
            let cap = friction * p.lambda.max(0.0);
            if want.size() > cap {
                want = if cap > 0.0 {
                    want * (cap / want.size())
                } else {
                    Vector::ZERO
                };
            }
            let dj = want - p.held;
            p.held = want;
            ma.rub_dx = ma.rub_dx + dj * bodies[c.a].inv_mass();
            ma.rub_dth = ma.rub_dth + bodies[c.a].inv_inertia(pt.ra.cross(dj));
            if let Some(b) = c.b {
                mb.rub_dx = mb.rub_dx - dj * bodies[b].inv_mass();
                mb.rub_dth = mb.rub_dth + bodies[b].inv_inertia(pt.rb.cross(-dj));
            }
        }
    }
    if rubbing {
        c.rubbed = moving_in;
    }
    // Pushed on through a contact it does not move into, a body is moved by
    // friction but keeps its speed (UE 5.8.4, `rigid_drop.ues` `Heavy`).
    bodies[c.a].apply_motion(&ma, moving_in, dt);
    if let Some(b) = c.b {
        bodies[b].apply_motion(&mb, moving_in, dt);
    }
}

/// One pass over a manifold's points settling their velocities along the
/// normal. A contact that bounces is solved point by point, in the
/// manifold's order, each point's impulse applied before the next is looked
/// at, and only twice over (`BOUNCE_SWEEPS`); any other is settled.
///
/// UE 5.8.4 (`rigid_land_air.ues` `B1`, `B2`): a box landing flat on its
/// face leaves turning as two such passes over its corners leave it, the
/// first corner's bounce tipping the box onto the opposite one: 1.5% more
/// bounce than its restitution, and 9.1 and 4.1 deg/s of spin about its own
/// x and y axes per 300 cm/s of bounce.
fn solve_velocities(bodies: &mut [Body], c: &mut ManifoldContact, pass: usize, dt: f64) {
    let bouncing = c
        .points
        .iter()
        .any(|p| p.lambda > 0.0 && p.approach - p.pressed > RigidBodyComponent::BOUNCE_THRESHOLD);
    if !bouncing {
        solve_block(bodies, c);
    } else if pass < BOUNCE_SWEEPS {
        let friction = pass + 1 == BOUNCE_SWEEPS && !touches_ball(bodies, c);
        solve_in_order(bodies, c, friction, dt);
    }
}

/// Two directions square to `n` and to each other: world x and y on a
/// level contact.
fn tangent_axes(n: Vector) -> [Vector; 2] {
    let along = if n.x.abs() < 0.9 {
        Vector::new(1.0, 0.0, 0.0)
    } else {
        Vector::new(0.0, 1.0, 0.0)
    };
    let t0 = n.cross(along);
    let t0 = t0 * (1.0 / t0.size());
    [t0, n.cross(t0)]
}

/// One pass over a bouncing manifold's points, each point's impulse applied
/// before the next point is looked at. On the last pass, `friction`, each
/// point is also braked: its normal impulse and its friction are worked out
/// from the same velocities and applied together.
///
/// UE 5.8.4 (`rigid_fric_edge.ues`, `rigid_fric_flat.ues`,
/// `rigid_fric_mu.ues`, `rigid_land_air*.ues`): friction is two 1D
/// constraints, along world x and y on a level contact, each stopping the
/// point's slip along it through the point's own effective mass along it,
/// the pair capped together by friction × (the point's push, as velocity,
/// plus its normal impulse so far). A box landing flat on its face at
/// 300 cm/s, friction 1, thus leaves drifting -14.46 cm/s and turning
/// (16.65, -13.58, -3.18) deg/s; one landing on an edge turns 59.34 deg/s
/// from friction 0.7 up, and 41.3 yawed 45 degrees, where its slip is
/// shared between the axes (all within 0.01 of UE).
fn solve_in_order(bodies: &mut [Body], c: &mut ManifoldContact, friction: bool, dt: f64) {
    let n = c.n;
    let (mu, restitution) = manifold_materials(bodies, c);
    let axes = tangent_axes(n);
    for i in 0..c.points.len() {
        if c.points[i].lambda <= 0.0 {
            continue;
        }
        let (ra, rb, _) = point_offsets(bodies, c, &c.points[i]);
        let v = relative_velocity(bodies, c, ra, rb);
        let vn = v.dot(n);
        let w = inv_mass_pair(bodies, c, ra, rb, n);
        let wt = axes.map(|t| inv_mass_pair(bodies, c, ra, rb, t));
        let p = &mut c.points[i];
        let bounce = p.approach - p.pressed > RigidBodyComponent::BOUNCE_THRESHOLD;
        let cap = (-p.approach).max(0.0);
        let d = if bounce {
            ((restitution * (p.approach - p.pressed) - vn) / w).max(-p.jn)
        } else if vn > cap || p.jn < 0.0 {
            ((cap - vn) / w).min(-p.jn)
        } else {
            0.0
        };
        let mut kick = n * d;
        p.jn += d;
        if friction {
            // A sliding box's push already held its slip by friction
            // (`position_pass`); that impulse shares the point's budget.
            let pos = if c.rubbed {
                p.held * (1.0 / dt)
            } else {
                Vector::ZERO
            };
            let mut want = [0.0; 2];
            for (k, t) in axes.iter().enumerate() {
                want[k] = (pos + p.jt).dot(*t) - v.dot(*t) / wt[k];
            }
            let cap = mu * (p.lambda / dt + p.jn).max(0.0);
            let size = (want[0] * want[0] + want[1] * want[1]).sqrt();
            if size > cap {
                want = [want[0] * cap / size, want[1] * cap / size];
            }
            let total = axes[0] * want[0] + axes[1] * want[1] - pos;
            kick = kick + total - p.jt;
            p.jt = total;
        }
        if kick != Vector::ZERO {
            apply_kicks(bodies, c, &[(kick, ra, rb)]);
        }
    }
}

/// One pass over a manifold's points: a point approached faster than
/// `BOUNCE_THRESHOLD` leaves at restitution × that speed, braked by
/// friction × the impulse; any other point stops parting.
fn solve_block(bodies: &mut [Body], c: &mut ManifoldContact) {
    let n = c.n;
    let (_, restitution) = manifold_materials(bodies, c);
    // Along the normal, the points solved together: each point's impulse
    // changes every point's speed (through the turn it gives), and they are
    // settled against each other from the same velocities, then applied at
    // once. A tall box's four corners share one push rather than each
    // giving all of it.
    let active: Vec<usize> = (0..c.points.len())
        .filter(|&i| c.points[i].lambda > 0.0)
        .collect();
    let offsets: Vec<(Vector, Vector)> = active
        .iter()
        .map(|&i| {
            let (ra, rb, _) = point_offsets(bodies, c, &c.points[i]);
            (ra, rb)
        })
        .collect();
    let vn0: Vec<f64> = offsets
        .iter()
        .map(|&(ra, rb)| relative_velocity(bodies, c, ra, rb).dot(n))
        .collect();
    // How fast point `i` parts per unit impulse at point `j`.
    let k = |i: usize, j: usize| {
        let (rai, rbi) = offsets[i];
        let (raj, rbj) = offsets[j];
        let a = &bodies[c.a];
        let mut v = a.inv_mass() + n.dot(a.inv_inertia(raj.cross(n)).cross(rai));
        if let Some(b) = c.b {
            let b = &bodies[b];
            v += b.inv_mass() + n.dot(b.inv_inertia(rbj.cross(n)).cross(rbi));
        }
        v
    };
    let m = active.len();
    let kk: Vec<f64> = (0..m * m).map(|ij| k(ij / m, ij % m)).collect();
    let mut dj = vec![0.0; m];
    for _ in 0..BLOCK_SWEEPS {
        for i in 0..m {
            let vn = vn0[i] + (0..m).map(|j| kk[i * m + j] * dj[j]).sum::<f64>();
            let w = kk[i * m + i];
            let p = &c.points[active[i]];
            let jn = p.jn + dj[i];
            let bounce = p.approach - p.pressed > RigidBodyComponent::BOUNCE_THRESHOLD;
            // The push parts the point no faster than it was parting anyway.
            let cap = (-p.approach).max(0.0);
            let d = if bounce {
                ((restitution * (p.approach - p.pressed) - vn) / w).max(-jn)
            } else if vn > cap || jn < 0.0 {
                ((cap - vn) / w).min(-jn)
            } else {
                0.0
            };
            dj[i] += d;
        }
    }
    let mut kicks = Vec::new();
    for (i, &pi) in active.iter().enumerate() {
        c.points[pi].jn += dj[i];
        kicks.push((n * dj[i], offsets[i].0, offsets[i].1));
    }
    apply_kicks(bodies, c, &kicks);
}

/// Friction in the velocity solve, point by point, as the bounce pass's:
/// each point's slip stopped along world x and y (on a level contact)
/// through its own effective mass along each, its friction and its push's
/// capped together by friction × the normal impulse it keeps (its push, as
/// velocity, less what the velocity solve took back). Whatever the push's
/// friction left unused stops the slip now, and friction the push gave
/// beyond the budget is taken back.
///
/// UE 5.8.4 (`rigid_ball_hit.ues` `F0`): a ball resting on the floor that a
/// frictionless ball hits leaves at the speed of the hit alone, yet spinning
/// at about two steps of floor friction (81.9 deg/s, one step is 40.9): the
/// push used little of the step's friction, the bounce set it sliding, and
/// the rest of the budget spun it up, while the bounce, settled again, kept
/// the balls' parting speed. The ball that hit loses as much more spin.
/// (`rigid_ledge.ues` `O25`/`O35`): a box turning fast over the ledge's edge
/// is pressed into it by its own turning, a push that does not become
/// velocity, so it is not braked by friction on that push either.
fn velocity_friction(bodies: &mut [Body], c: &mut ManifoldContact, dt: f64) {
    let n = c.n;
    let bounce = c
        .points
        .iter()
        .any(|p| p.lambda > 0.0 && p.approach - p.pressed > RigidBodyComponent::BOUNCE_THRESHOLD);
    if !c.rubbed || bounce {
        return;
    }
    let (friction, _) = manifold_materials(bodies, c);
    let axes = tangent_axes(n);
    for i in 0..c.points.len() {
        if c.points[i].lambda <= 0.0 {
            continue;
        }
        let (ra, rb, _) = point_offsets(bodies, c, &c.points[i]);
        let v = relative_velocity(bodies, c, ra, rb);
        let wt = axes.map(|t| inv_mass_pair(bodies, c, ra, rb, t));
        let p = &mut c.points[i];
        let pos = p.held * (1.0 / dt);
        let mut want = pos + p.jt;
        for (t, w) in axes.iter().zip(wt) {
            want = want - *t * (v.dot(*t) / w);
        }
        let cap = friction * (p.lambda / dt + p.jn).max(0.0);
        if want.size() > cap {
            want = if cap > 0.0 {
                want * (cap / want.size())
            } else {
                Vector::ZERO
            };
        }
        let total = want - pos;
        let d = total - p.jt;
        p.jt = total;
        if d != Vector::ZERO {
            apply_kicks(bodies, c, &[(d, ra, rb)]);
        }
    }
}

/// Whether a sphere is one side of the contact.
fn touches_ball(bodies: &[Body], c: &ManifoldContact) -> bool {
    bodies[c.a].radius.is_some() || c.b.is_some_and(|b| bodies[b].radius.is_some())
}

/// A sphere's bounce brakes the slip, by friction × the impulse, after the
/// bounce. Not measured as boxes are: the per-axis rule of `solve_in_order`
/// brakes a spinning ball's hit harder than UE 5.8.4 (`rigid_pairs.ues`
/// `Spin` 1.53 cm, 0.78 this way).
fn ball_bounce_friction(bodies: &mut [Body], c: &mut ManifoldContact) {
    let n = c.n;
    let (friction, _) = manifold_materials(bodies, c);
    for i in 0..c.points.len() {
        let p = &c.points[i];
        if p.lambda <= 0.0 || p.approach <= RigidBodyComponent::BOUNCE_THRESHOLD {
            continue;
        }
        let (ra, rb, _) = point_offsets(bodies, c, p);
        let rel = relative_velocity(bodies, c, ra, rb);
        let slip = rel - n * rel.dot(n);
        let size = slip.size();
        if size < 1e-12 {
            continue;
        }
        let t = slip * (1.0 / size);
        let wt = inv_mass_pair(bodies, c, ra, rb, t);
        let p = &mut c.points[i];
        let mut total = p.jt - t * (size / wt);
        let cap = friction * p.jn.max(0.0);
        if total.size() > cap {
            total = total * (cap / total.size());
        }
        let d = total - p.jt;
        p.jt = total;
        apply_kicks(bodies, c, &[(d, ra, rb)]);
    }
}

/// Velocity impulses at contact points (on `a`; `b` takes the opposite).
fn apply_kicks(bodies: &mut [Body], c: &ManifoldContact, kicks: &[(Vector, Vector, Vector)]) {
    let (mut fa, mut ta, mut fb, mut tb) = (Vector::ZERO, Vector::ZERO, Vector::ZERO, Vector::ZERO);
    for &(j, ra, rb) in kicks {
        fa = fa + j;
        ta = ta + ra.cross(j);
        fb = fb - j;
        tb = tb + rb.cross(-j);
    }
    bodies[c.a].kick_by(fa, ta);
    if let Some(b) = c.b {
        bodies[b].kick_by(fb, tb);
    }
}

/// The friction and restitution of a contact: the two sides' averaged.
fn manifold_materials(bodies: &[Body], c: &ManifoldContact) -> (f64, f64) {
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
