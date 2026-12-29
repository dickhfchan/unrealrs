//! Physics constraints (joints) between simulated bodies, or between a body
//! and the world, after UE 5.8.4's `UPhysicsConstraintComponent`, as measured
//! with `conformance/unreal/probes/joint_*.ues`.
//!
//! A constraint has two frames: one fixed to each body (or to the world),
//! taken where the constraint and the bodies are when it is made, as
//! `SetConstrainedComponents` does. Each of the three linear axes of the
//! second frame is locked, limited or free, as are the three angular motions
//! of the first frame relative to the second: twist about x, swing1 about z
//! and swing2 about y. Limited linear axes share one limit, a distance; each
//! limited swing is limited on its own (not an elliptical cone).
//!
//! What was measured in Unreal, and how it is solved here:
//!
//! - Joints are solved on positions, inside the same position iterations as
//!   contacts and after them, Gauss-Seidel, each joint's angular part first
//!   and then its linear part (a fully locked point as one 3 × 3 block), and
//!   the moves become velocity (a turn θ as 2 sin(θ/2)/dt). Two velocity
//!   passes then stop what is left of each locked or limit-pressing motion,
//!   linear axes one at a time. Last, projection takes the linear error left
//!   out of the first body alone. A body turned by a joint is turned the way
//!   a quaternion is integrated (an angle of 2 atan(θ/2) for a step θ).
//! - A small body's inertia, jointed or free, is conditioned upward (see
//!   `physics::conditioned_inertia`): a ball hung 100 cm from the joint
//!   starts to fall at 5/7 g whatever its own shape and mass
//!   (`joint_pendulum.ues` `S`, `M`, `Box`; `joint_inertia.ues`).
//! - Angular limits stop the joint dead at the limit (the default soft
//!   limit's stiffness shows no spring), and so do linear ones.
//! - A breakable joint breaks once the impulse it has applied this step,
//!   over dt², passes its threshold (kg cm/s², kg cm²/s²); this is checked
//!   after every position iteration, and a broken joint does nothing more
//!   (`joint_break.ues`).
//! - Angular drives in acceleration mode are soft constraints solved in the
//!   position iterations (`joint_drive.ues`).

use unrealrs_core::{Quat, Transform, Value, Vector};

use crate::physics::Body;
use crate::world::{ActorId, Component, World};

/// `ELinearConstraintMotion` / `EAngularConstraintMotion`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConstraintMotion {
    Free,
    Limited,
    Locked,
}

impl ConstraintMotion {
    fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "free" => Some(Self::Free),
            "limited" => Some(Self::Limited),
            "locked" => Some(Self::Locked),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Free => "free",
            Self::Limited => "limited",
            Self::Locked => "locked",
        }
    }
}

/// A joint between `actor1`'s body and `actor2`'s, or the world when
/// `actor2` is `None` (`UPhysicsConstraintComponent`).
#[derive(Clone, Debug)]
pub struct PhysicsConstraintComponent {
    pub actor1: Option<ActorId>,
    pub actor2: Option<ActorId>,
    /// The joint's frame in `actor1`'s frame (location and rotation, unscaled).
    pub frame1: Transform,
    /// The joint's frame in `actor2`'s frame, or in the world.
    pub frame2: Transform,
    /// Linear motion along the frame's x, y and z (`LinearXMotion`, ...).
    pub linear: [ConstraintMotion; 3],
    /// cm, shared by every limited linear axis (`LinearLimit.Limit`).
    pub linear_limit: f64,
    pub swing1: ConstraintMotion,
    pub swing2: ConstraintMotion,
    pub twist: ConstraintMotion,
    /// Degrees.
    pub swing1_limit: f64,
    pub swing2_limit: f64,
    pub twist_limit: f64,
    /// Force (kg cm/s²) that breaks the joint, if it is breakable.
    pub linear_break: Option<f64>,
    /// Torque (kg cm²/s²) that breaks the joint, if it is breakable.
    pub angular_break: Option<f64>,
    /// No collision between the two bodies (`bDisableCollision`).
    pub disable_collision: bool,
    /// Linear projection (`bEnableProjection`, on by default).
    pub projection: bool,
    /// Broken: it holds nothing any more.
    pub broken: bool,
    /// Angular drive: spring (1/s²), damping (1/s) and force limit (0: none),
    /// in acceleration mode (`SetAngularDriveParams`).
    pub angular_drive: Vector,
    /// Which angular motions the drive turns: twist, swing (`SetAngularDriveMode`).
    pub drive_twist: bool,
    pub drive_swing: bool,
    /// Target angular velocity, revolutions per second about the frame's
    /// axes (`SetAngularVelocityTarget`), if the velocity drive is on.
    pub angular_velocity_target: Option<Vector>,
    /// Target orientation of the first frame relative to the second
    /// (`SetAngularOrientationTarget`), if the orientation drive is on.
    pub orientation_target: Option<Quat>,
    /// Linear drive: position strength (1/s²), velocity strength (1/s) and
    /// force limit (cm/s², 0: none), in acceleration mode, Unreal's default
    /// (`SetLinearDriveParams`).
    pub linear_drive: Vector,
    /// Which of the frame's x, y and z the linear drive drives.
    pub linear_drive_axes: [bool; 3],
    /// Where the first frame is driven to, in the second's (cm), if the
    /// position drive is on (`SetLinearPositionTarget`).
    pub linear_position_target: Option<Vector>,
    /// The first frame's target velocity in the second's (cm/s), if the
    /// velocity drive is on (`SetLinearVelocityTarget`).
    pub linear_velocity_target: Option<Vector>,
    /// A soft linear limit's stiffness (1/s²) and damping (1/s)
    /// (`LinearLimit.bSoftConstraint`), if it is soft; Unreal's is hard.
    pub soft_linear: Option<(f64, f64)>,
    /// Soft swing and twist limits' stiffness and damping, as given
    /// (`ConeLimit`, `TwistLimit`). Unreal's are soft by default, at 50 and
    /// 5, which stop the joint as the hard limit here does
    /// (`joint_soft_limits.ues`); other values are read but not modelled.
    pub soft_swing: Option<(f64, f64)>,
    pub soft_twist: Option<(f64, f64)>,
    /// `bParentDominates`: the second body (the parent) is moved by nothing
    /// the joint does, as if it had no end of mass, while the first is held
    /// to it (UE 5.8.4 `joint_parent_dominates.ues`: a parent at rest stays
    /// put while its child swings round the joint, and a child pulled
    /// straight away stops dead, whatever their masses).
    pub parent_dominates: bool,
}

impl Default for PhysicsConstraintComponent {
    /// Unreal's defaults: linear locked, angular free, limits 0 cm and 45°,
    /// not breakable, collision between the bodies on.
    fn default() -> Self {
        Self {
            actor1: None,
            actor2: None,
            frame1: Transform::IDENTITY,
            frame2: Transform::IDENTITY,
            linear: [ConstraintMotion::Locked; 3],
            linear_limit: 0.0,
            swing1: ConstraintMotion::Free,
            swing2: ConstraintMotion::Free,
            twist: ConstraintMotion::Free,
            swing1_limit: 45.0,
            swing2_limit: 45.0,
            twist_limit: 45.0,
            linear_break: None,
            angular_break: None,
            disable_collision: false,
            projection: true,
            broken: false,
            angular_drive: Vector::ZERO,
            drive_twist: true,
            drive_swing: true,
            linear_drive: Vector::ZERO,
            linear_drive_axes: [true; 3],
            linear_position_target: None,
            linear_velocity_target: None,
            soft_linear: None,
            soft_swing: None,
            soft_twist: None,
            parent_dominates: false,
            angular_velocity_target: None,
            orientation_target: None,
        }
    }
}

impl PhysicsConstraintComponent {
    /// Joins `actor1` to `actor2` (or the world) at `joint`, a world
    /// transform, taking each frame from where the bodies are now
    /// (`SetConstrainedComponents`).
    pub fn set_constrained(
        &mut self,
        world: &World,
        joint: Transform,
        actor1: ActorId,
        actor2: Option<ActorId>,
    ) {
        let frame_in = |id: Option<ActorId>| match id {
            Some(id) => {
                let t = world.world_transform(id);
                let inv = t.rotation.inverse();
                Transform {
                    rotation: (inv * joint.rotation).normalized(),
                    translation: inv.rotate_vector(joint.translation - t.translation),
                    scale: Vector::ONE,
                }
            }
            None => Transform {
                scale: Vector::ONE,
                ..joint
            },
        };
        self.actor1 = Some(actor1);
        self.actor2 = actor2;
        self.frame1 = frame_in(Some(actor1));
        self.frame2 = frame_in(actor2);
    }

    fn angular(&self) -> [(ConstraintMotion, f64); 3] {
        [
            (self.twist, self.twist_limit),
            (self.swing1, self.swing1_limit),
            (self.swing2, self.swing2_limit),
        ]
    }
}

impl Component for PhysicsConstraintComponent {
    fn type_name(&self) -> &'static str {
        "PhysicsConstraintComponent"
    }

    fn properties(&self) -> Vec<(&'static str, Value)> {
        let motion = |m: ConstraintMotion| Value::Str(m.name().to_string());
        vec![
            ("LinearXMotion", motion(self.linear[0])),
            ("LinearYMotion", motion(self.linear[1])),
            ("LinearZMotion", motion(self.linear[2])),
            ("LinearLimit", Value::Float(self.linear_limit)),
            ("Swing1Motion", motion(self.swing1)),
            ("Swing2Motion", motion(self.swing2)),
            ("TwistMotion", motion(self.twist)),
            ("Swing1LimitDegrees", Value::Float(self.swing1_limit)),
            ("Swing2LimitDegrees", Value::Float(self.swing2_limit)),
            ("TwistLimitDegrees", Value::Float(self.twist_limit)),
            (
                "LinearBreakThreshold",
                Value::Float(self.linear_break.unwrap_or(0.0)),
            ),
            (
                "AngularBreakThreshold",
                Value::Float(self.angular_break.unwrap_or(0.0)),
            ),
            ("bDisableCollision", Value::Bool(self.disable_collision)),
            ("bEnableProjection", Value::Bool(self.projection)),
            ("bBroken", Value::Bool(self.broken)),
        ]
    }
}

/// Parses the joint settings of `spawn PhysicsConstraint` (see
/// `script::HELP`) into `c`, leaving the actors to the caller. Returns the
/// names given for `actor1` and `actor2`.
pub(crate) fn parse_settings<'a>(
    c: &mut PhysicsConstraintComponent,
    pairs: &[(&'a str, &'a str)],
) -> Result<(Option<&'a str>, Option<&'a str>), String> {
    let (mut a1, mut a2) = (None, None);
    let number = |k: &str, v: &str| -> Result<f64, String> {
        v.parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n >= 0.0)
            .ok_or_else(|| format!("{k}: expected a number of at least 0, got '{v}'"))
    };
    let motion = |k: &str, v: &str| {
        ConstraintMotion::parse(v)
            .ok_or_else(|| format!("{k}: expected free, limited or locked, got '{v}'"))
    };
    for &(k, v) in pairs {
        match k {
            "loc" | "rot" => {}
            "actor1" => a1 = Some(v),
            "actor2" => a2 = Some(v),
            "x" => c.linear[0] = motion(k, v)?,
            "y" => c.linear[1] = motion(k, v)?,
            "z" => c.linear[2] = motion(k, v)?,
            "limit" => c.linear_limit = number(k, v)?,
            "swing1" => c.swing1 = motion(k, v)?,
            "swing2" => c.swing2 = motion(k, v)?,
            "twist" => c.twist = motion(k, v)?,
            "swing1limit" => c.swing1_limit = number(k, v)?,
            "swing2limit" => c.swing2_limit = number(k, v)?,
            "twistlimit" => c.twist_limit = number(k, v)?,
            "linearbreak" => c.linear_break = Some(number(k, v)?),
            "angularbreak" => c.angular_break = Some(number(k, v)?),
            "angveltarget" => {
                c.angular_velocity_target = Some(
                    Vector::parse(v).ok_or_else(|| format!("{k}: expected x,y,z, got '{v}'"))?,
                )
            }
            "orienttarget" => {
                let r = unrealrs_core::Rotator::parse(v)
                    .ok_or_else(|| format!("{k}: expected pitch,yaw,roll, got '{v}'"))?;
                c.orientation_target = Some(r.quaternion());
            }
            "angdrive" => {
                c.angular_drive = Vector::parse(v)
                    .ok_or_else(|| format!("{k}: expected spring,damping,limit, got '{v}'"))?
            }
            "lindrive" => {
                c.linear_drive = Vector::parse(v)
                    .ok_or_else(|| format!("{k}: expected position,velocity,limit, got '{v}'"))?
            }
            "linpostarget" | "linveltarget" => {
                let t =
                    Vector::parse(v).ok_or_else(|| format!("{k}: expected x,y,z, got '{v}'"))?;
                if k == "linpostarget" {
                    c.linear_position_target = Some(t);
                } else {
                    c.linear_velocity_target = Some(t);
                }
            }
            "softlinear" | "softswing" | "softtwist" => {
                let n: Vec<f64> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                let pair = match n[..] {
                    [k, d] if k >= 0.0 && d >= 0.0 => (k, d),
                    _ => return Err(format!("{k}: expected stiffness,damping, got '{v}'")),
                };
                match k {
                    "softlinear" => c.soft_linear = Some(pair),
                    "softswing" => c.soft_swing = Some(pair),
                    _ => c.soft_twist = Some(pair),
                }
            }
            "lindriveaxes" => {
                if v.is_empty() || !v.chars().all(|ch| "xyz".contains(ch)) {
                    return Err(format!("{k}: expected some of x, y and z, got '{v}'"));
                }
                c.linear_drive_axes = ['x', 'y', 'z'].map(|ch| v.contains(ch));
            }
            "drivemode" => {
                (c.drive_twist, c.drive_swing) = match v {
                    "twistswing" | "slerp" => (true, true),
                    "twist" => (true, false),
                    "swing" => (false, true),
                    _ => {
                        return Err(format!(
                            "{k}: expected twistswing, twist, swing or slerp, got '{v}'"
                        ))
                    }
                }
            }
            "parentdominates" => {
                c.parent_dominates = match v {
                    "true" => true,
                    "false" => false,
                    _ => return Err(format!("{k}: expected true or false, got '{v}'")),
                }
            }
            "disablecollision" | "projection" => {
                let on = match v {
                    "true" => true,
                    "false" => false,
                    _ => return Err(format!("{k}: expected true or false, got '{v}'")),
                };
                if k == "projection" {
                    c.projection = on;
                } else {
                    c.disable_collision = on;
                }
            }
            _ => return Err(format!("PhysicsConstraint has no setting '{k}'")),
        }
    }
    Ok((a1, a2))
}

/// The world's unbroken joints as `(owner, component)`.
pub(crate) fn joints(world: &World) -> Vec<(ActorId, PhysicsConstraintComponent)> {
    world
        .actor_ids()
        .into_iter()
        .filter_map(|id| {
            world
                .component::<PhysicsConstraintComponent>(id)
                .filter(|c| !c.broken && c.actor1.is_some())
                .map(|c| (id, c.clone()))
        })
        .collect()
}

/// Whether an unbroken joint between `a` and `b` turns off their collision.
pub(crate) fn collision_disabled(
    joints: &[(ActorId, PhysicsConstraintComponent)],
    a: ActorId,
    b: ActorId,
) -> bool {
    joints.iter().any(|(_, c)| {
        c.disable_collision
            && ((c.actor1 == Some(a) && c.actor2 == Some(b))
                || (c.actor1 == Some(b) && c.actor2 == Some(a)))
    })
}

/// One side of a joint while it is solved: a simulated body, or something
/// that does not move (the world, or an actor without a body).
#[derive(Clone, Copy)]
enum Side {
    Body(usize),
    Fixed(Transform),
}

/// A joint while the world's bodies are stepped.
pub(crate) struct JointSolve {
    owner: ActorId,
    c: PhysicsConstraintComponent,
    a: usize,
    b: Side,
    /// Positional impulses so far this step (kg cm, kg cm²), for breaking.
    linear_impulse: Vector,
    angular_impulse: Vector,
    /// Whether each angular motion (twist, swing1, swing2) and the linear
    /// limit were at their limit when the position solve ended.
    at_limit: [bool; 3],
    at_linear_limit: bool,
    /// Whether it broke this step.
    pub(crate) broke: bool,
    /// The lever arms (world) where free flight put the bodies.
    levers: Option<(Vector, Vector)>,
    /// The joint's twist, swing1 and swing2 (radians) when the step began,
    /// and what the angular drive has done this step, per motion.
    drive_start: [f64; 3],
    drive_lambda: [f64; 3],
    /// The first frame's place in the second's when the step began, and what
    /// the linear drive has done this step, per axis.
    linear_start: Vector,
    linear_lambda: [f64; 3],
    /// What a soft linear limit has done this step.
    soft_lambda: f64,
}

impl JointSolve {
    /// The bodies the joint moves: the first, and the second unless it is
    /// the world or a parent that dominates.
    pub(crate) fn bodies(&self) -> (usize, Option<usize>) {
        match self.b {
            Side::Body(_) if self.c.parent_dominates => (self.a, None),
            _ => self.pair(),
        }
    }

    /// The bodies the joint joins, whichever it moves.
    pub(crate) fn pair(&self) -> (usize, Option<usize>) {
        match self.b {
            Side::Body(b) => (self.a, Some(b)),
            Side::Fixed(_) => (self.a, None),
        }
    }
}

/// The joints whose first body is among `bodies`, ready to solve.
pub(crate) fn prepare(
    world: &World,
    joints: &[(ActorId, PhysicsConstraintComponent)],
    bodies: &[Body],
) -> Vec<JointSolve> {
    let index_of = |id: ActorId| bodies.iter().position(|b| b.id == id);
    let mut out = Vec::new();
    for (owner, c) in joints {
        let Some(a) = c.actor1.and_then(index_of) else {
            continue;
        };
        let b = match c.actor2 {
            None => Side::Fixed(Transform::IDENTITY),
            Some(id) => match index_of(id) {
                Some(b) => Side::Body(b),
                None if world.is_valid(id) => Side::Fixed(world.world_transform(id)),
                None => continue,
            },
        };
        out.push(JointSolve {
            owner: *owner,
            c: c.clone(),
            a,
            b,
            linear_impulse: Vector::ZERO,
            angular_impulse: Vector::ZERO,
            at_limit: [false; 3],
            at_linear_limit: false,
            broke: false,
            levers: None,
            drive_start: [0.0; 3],
            drive_lambda: [0.0; 3],
            linear_start: Vector::ZERO,
            linear_lambda: [0.0; 3],
            soft_lambda: 0.0,
        });
    }
    for j in &mut out {
        let (f1, f2) = world_frames(bodies, j);
        let (a, b) = j.bodies();
        let ra = f1.translation - bodies[a].x;
        let rb = b.map_or(Vector::ZERO, |b| f2.translation - bodies[b].x);
        j.levers = Some((ra, rb));
        j.drive_start = joint_angles(bodies, j, true);
        j.linear_start = joint_offset(bodies, j, true);
    }
    out
}

/// Where the first frame is in the second's (cm), now or when the step began.
fn joint_offset(bodies: &[Body], j: &JointSolve, at_start: bool) -> Vector {
    let place = |i: usize| {
        let b = &bodies[i];
        if at_start {
            (
                b.start_rotation,
                b.x0 - b.start_rotation.rotate_vector(b.com),
            )
        } else {
            (b.rotation, b.origin())
        }
    };
    let (ra, pa) = place(j.a);
    let p1 = pa + ra.rotate_vector(j.c.frame1.translation);
    let (rb, pb) = match j.b {
        Side::Body(b) => place(b),
        Side::Fixed(t) => (t.rotation, t.translation),
    };
    let r2 = (rb * j.c.frame2.rotation).normalized();
    let p2 = pb + rb.rotate_vector(j.c.frame2.translation);
    r2.inverse().rotate_vector(p1 - p2)
}

/// The joint's twist, swing1 and swing2 (radians), now or when the step
/// began.
fn joint_angles(bodies: &[Body], j: &JointSolve, at_start: bool) -> [f64; 3] {
    let rotation = |i: usize| {
        if at_start {
            bodies[i].start_rotation
        } else {
            bodies[i].rotation
        }
    };
    let r1 = (rotation(j.a) * j.c.frame1.rotation).normalized();
    let r2 = match j.b {
        Side::Body(b) => (rotation(b) * j.c.frame2.rotation).normalized(),
        Side::Fixed(t) => (t.rotation * j.c.frame2.rotation).normalized(),
    };
    let (twist, swing) = swing_twist((r2.inverse() * r1).normalized());
    [twist, swing.z, swing.y]
}

/// The lever arms a joint's linear impulses act through.
fn levers(bodies: &[Body], j: &JointSolve, f1: &Transform, f2: &Transform) -> (Vector, Vector) {
    if let Some(l) = j.levers {
        return l;
    }
    let (a, b) = j.bodies();
    let ra = f1.translation - bodies[a].x;
    let rb = b.map_or(Vector::ZERO, |b| f2.translation - bodies[b].x);
    (ra, rb)
}

/// The farthest any joint holds each body from its centre (cm), for its
/// inertia conditioning.
pub(crate) fn joint_reach(joints: &[(ActorId, PhysicsConstraintComponent)], id: ActorId) -> f64 {
    joints
        .iter()
        .map(|(_, c)| {
            let mut r: f64 = 0.0;
            if c.actor1 == Some(id) {
                r = r.max(c.frame1.translation.size());
            }
            if c.actor2 == Some(id) {
                r = r.max(c.frame2.translation.size());
            }
            r
        })
        .fold(0.0, f64::max)
}

/// The inverse mass and world inverse inertia of one side.
fn inv_mass(bodies: &[Body], side: Option<usize>) -> f64 {
    side.map_or(0.0, |i| bodies[i].inv_mass())
}

fn inv_inertia(bodies: &[Body], side: Option<usize>, v: Vector) -> Vector {
    side.map_or(Vector::ZERO, |i| bodies[i].inv_inertia(v))
}

/// The two frames in the world now.
fn world_frames(bodies: &[Body], j: &JointSolve) -> (Transform, Transform) {
    let a = &bodies[j.a];
    let f1 = Transform {
        rotation: (a.rotation * j.c.frame1.rotation).normalized(),
        translation: a.origin() + a.rotation.rotate_vector(j.c.frame1.translation),
        scale: Vector::ONE,
    };
    let (rot, pos) = match j.b {
        Side::Body(b) => (bodies[b].rotation, bodies[b].origin()),
        Side::Fixed(t) => (t.rotation, t.translation),
    };
    let f2 = Transform {
        rotation: (rot * j.c.frame2.rotation).normalized(),
        translation: pos + rot.rotate_vector(j.c.frame2.translation),
        scale: Vector::ONE,
    };
    (f1, f2)
}

/// Turns `q` by the rotation vector `theta` the way a quaternion is
/// integrated: `q + ½ θ q`, normalised.
fn turn(q: Quat, theta: Vector) -> Quat {
    let s = Quat {
        x: theta.x,
        y: theta.y,
        z: theta.z,
        w: 0.0,
    } * q;
    Quat {
        x: q.x + 0.5 * s.x,
        y: q.y + 0.5 * s.y,
        z: q.z + 0.5 * s.z,
        w: q.w + 0.5 * s.w,
    }
    .normalized()
}

/// Moves and turns a body by a joint's correction.
fn shift(bodies: &mut [Body], side: Option<usize>, dx: Vector, dth: Vector) {
    if let Some(i) = side {
        let b = &mut bodies[i];
        b.x = b.x + dx;
        b.rotation = turn(b.rotation, dth);
        b.push_dx = b.push_dx + dx;
        b.push_dth = b.push_dth + dth;
    }
}

/// The rotation vector (radians) of `q`, the shorter way round.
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

/// The twist (radians, about x) and swing (rotation vector in the y-z plane)
/// of `q`, a rotation in the second frame: `q = swing * twist`.
fn swing_twist(q: Quat) -> (f64, Vector) {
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
    let twist = 2.0 * q.x.atan2(q.w);
    let half = 0.5 * twist;
    let t = Quat {
        x: half.sin(),
        y: 0.0,
        z: 0.0,
        w: half.cos(),
    };
    let swing = rotation_vector(q * t.inverse());
    (twist, Vector::new(0.0, swing.y, swing.z))
}

/// One angular correction: turns the two sides apart about the world axis
/// `k` (unit) to take `error` (radians) out of body a's turn relative to b.
fn solve_angle(bodies: &mut [Body], j: &mut JointSolve, k: Vector, error: f64) {
    let (a, b) = j.bodies();
    let w = k.dot(inv_inertia(bodies, Some(a), k)) + k.dot(inv_inertia(bodies, b, k));
    if w <= 0.0 {
        return;
    }
    let lambda = -error / w;
    j.angular_impulse = j.angular_impulse + k * lambda;
    let da = inv_inertia(bodies, Some(a), k * lambda);
    let db = inv_inertia(bodies, b, k * -lambda);
    shift(bodies, Some(a), Vector::ZERO, da);
    shift(bodies, b, Vector::ZERO, db);
}

/// One linear correction along the world axis `n` (unit) taking `error`
/// (cm) out of the anchors' separation along it.
fn solve_along(bodies: &mut [Body], j: &mut JointSolve, n: Vector, error: f64) {
    let (a, b) = j.bodies();
    let (f1, f2) = world_frames(bodies, j);
    let (ra, rb) = levers(bodies, j, &f1, &f2);
    let w = inv_mass(bodies, Some(a))
        + inv_mass(bodies, b)
        + ra.cross(n).dot(inv_inertia(bodies, Some(a), ra.cross(n)))
        + rb.cross(n).dot(inv_inertia(bodies, b, rb.cross(n)));
    if w <= 0.0 {
        return;
    }
    let lambda = -error / w;
    let p = n * lambda;
    j.linear_impulse = j.linear_impulse + p;
    let (ma, mb) = (inv_mass(bodies, Some(a)), inv_mass(bodies, b));
    let da = inv_inertia(bodies, Some(a), ra.cross(p));
    let db = inv_inertia(bodies, b, rb.cross(-p));
    shift(bodies, Some(a), p * ma, da);
    shift(bodies, b, -p * mb, db);
}

/// A 3 × 3 matrix, rows.
type Mat3 = [[f64; 3]; 3];

fn solve3(m: Mat3, v: Vector) -> Option<Vector> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det.abs() < 1e-300 {
        return None;
    }
    let col = |c: usize, v: Vector| {
        let mut n = m;
        for (r, row) in n.iter_mut().enumerate() {
            row[c] = [v.x, v.y, v.z][r];
        }
        n[0][0] * (n[1][1] * n[2][2] - n[1][2] * n[2][1])
            - n[0][1] * (n[1][0] * n[2][2] - n[1][2] * n[2][0])
            + n[0][2] * (n[1][0] * n[2][1] - n[1][1] * n[2][0])
    };
    Some(Vector::new(
        col(0, v) / det,
        col(1, v) / det,
        col(2, v) / det,
    ))
}

/// How far a unit impulse along each world axis at offset `r` moves the
/// point: 1/m + [r]× I⁻¹ [r]×ᵀ, as columns of a matrix.
fn point_matrix(bodies: &[Body], side: Option<usize>, r: Vector) -> Mat3 {
    let mut m = [[0.0; 3]; 3];
    let Some(_) = side else { return m };
    let axes = [Vector::FORWARD, Vector::RIGHT, Vector::UP];
    for (c, &e) in axes.iter().enumerate() {
        let moved = e * inv_mass(bodies, side) + inv_inertia(bodies, side, r.cross(e)).cross(r);
        m[0][c] = moved.x;
        m[1][c] = moved.y;
        m[2][c] = moved.z;
    }
    m
}

fn add3(a: Mat3, b: Mat3) -> Mat3 {
    let mut m = a;
    for r in 0..3 {
        for c in 0..3 {
            m[r][c] += b[r][c];
        }
    }
    m
}

/// Locks the anchors together at once (every linear axis locked).
fn solve_point(bodies: &mut [Body], j: &mut JointSolve) {
    let (a, b) = j.bodies();
    let (f1, f2) = world_frames(bodies, j);
    let (ra, rb) = levers(bodies, j, &f1, &f2);
    let k = add3(
        point_matrix(bodies, Some(a), ra),
        point_matrix(bodies, b, rb),
    );
    let Some(p) = solve3(k, f2.translation - f1.translation) else {
        return;
    };
    j.linear_impulse = j.linear_impulse + p;
    let (ma, mb) = (inv_mass(bodies, Some(a)), inv_mass(bodies, b));
    let da = inv_inertia(bodies, Some(a), ra.cross(p));
    let db = inv_inertia(bodies, b, rb.cross(-p));
    shift(bodies, Some(a), p * ma, da);
    shift(bodies, b, -p * mb, db);
}

/// One position iteration over a joint: its angular motions, then its
/// linear ones.
pub(crate) fn solve_position(bodies: &mut [Body], j: &mut JointSolve) {
    if j.broke {
        return;
    }
    // Angular: body a's frame relative to b's.
    let (f1, f2) = world_frames(bodies, j);
    let rel = (f2.rotation.inverse() * f1.rotation).normalized();
    let angular = j.c.angular();
    let all_locked = angular.iter().all(|(m, _)| *m == ConstraintMotion::Locked);
    if all_locked {
        // Every angular motion locked: take out the whole turn.
        let theta = f2.rotation.rotate_vector(rotation_vector(rel));
        let size = theta.size();
        if size > 1e-15 {
            solve_angle(bodies, j, theta * (1.0 / size), size);
        }
    } else {
        let (twist, swing) = swing_twist(rel);
        let axis = |v: Vector| f2.rotation.rotate_vector(v);
        let (tm, tl) = angular[0];
        match tm {
            ConstraintMotion::Locked => solve_angle(bodies, j, axis(Vector::FORWARD), twist),
            ConstraintMotion::Limited => {
                let lim = tl.to_radians();
                j.at_limit[0] = twist.abs() >= lim;
                if twist.abs() > lim {
                    let e = twist - lim.copysign(twist);
                    solve_angle(bodies, j, axis(Vector::FORWARD), e);
                }
            }
            ConstraintMotion::Free => {}
        }
        // Swings: swing1 about z, swing2 about y.
        let (s1m, s1l) = angular[1];
        let (s2m, s2l) = angular[2];
        let (s1, s2) = (swing.z, swing.y);
        // Each swing on its own: two limited swings make a box, not a cone
        // (UE 5.8.4, `joint_pendulum.ues` `Cone`: swing1 stops at its 30°
        // while swing2 goes on to 31°, past an ellipse through 30° and 45°).
        for (k, (m, l, s, local)) in [(s1m, s1l, s1, Vector::UP), (s2m, s2l, s2, Vector::RIGHT)]
            .into_iter()
            .enumerate()
        {
            match m {
                ConstraintMotion::Locked => solve_angle(bodies, j, axis(local), s),
                ConstraintMotion::Limited => {
                    let lim = l.to_radians();
                    j.at_limit[1 + k] = s.abs() >= lim;
                    if s.abs() > lim {
                        solve_angle(bodies, j, axis(local), s - lim.copysign(s));
                    }
                }
                ConstraintMotion::Free => {}
            }
        }
    }
    // Linear: the anchors' separation along the second frame's axes.
    let lin = j.c.linear;
    if lin.iter().all(|m| *m == ConstraintMotion::Locked) {
        solve_point(bodies, j);
        return;
    }
    let axes = [Vector::FORWARD, Vector::RIGHT, Vector::UP];
    for (i, &m) in lin.iter().enumerate() {
        if m == ConstraintMotion::Locked {
            let (f1, f2) = world_frames(bodies, j);
            let n = f2.rotation.rotate_vector(axes[i]);
            solve_along(bodies, j, n, (f1.translation - f2.translation).dot(n));
        }
    }
    if lin.contains(&ConstraintMotion::Limited) && j.c.soft_linear.is_none() {
        let (f1, f2) = world_frames(bodies, j);
        let d = f1.translation - f2.translation;
        let mut off = Vector::ZERO;
        for (i, &m) in lin.iter().enumerate() {
            if m == ConstraintMotion::Limited {
                let n = f2.rotation.rotate_vector(axes[i]);
                off = off + n * d.dot(n);
            }
        }
        let r = off.size();
        j.at_linear_limit = r >= j.c.linear_limit;
        if r > j.c.linear_limit && r > 1e-15 {
            solve_along(bodies, j, off * (1.0 / r), r - j.c.linear_limit);
        }
    }
}

/// Breaks the joint if the impulse it has applied this step passes a
/// threshold.
pub(crate) fn check_break(j: &mut JointSolve, dt: f64) {
    if j.broke {
        return;
    }
    let force = j.linear_impulse.size() / (dt * dt);
    let torque = j.angular_impulse.size() / (dt * dt);
    if j.c.linear_break.is_some_and(|t| force > t) || j.c.angular_break.is_some_and(|t| torque > t)
    {
        j.broke = true;
    }
}

/// The velocity of the point at offset `r` on one side (cm/s).
fn point_velocity(bodies: &[Body], side: Option<usize>, r: Vector) -> Vector {
    side.map_or(Vector::ZERO, |i| bodies[i].velocity_at(r))
}

fn angular_velocity(bodies: &[Body], side: Option<usize>) -> Vector {
    side.map_or(Vector::ZERO, |i| bodies[i].rb.angular_velocity * TO_RAD)
}

const TO_RAD: f64 = std::f64::consts::PI / 180.0;

/// Of the velocity passes over the world's contacts, those that also solve
/// joints, each locked linear axis on its own in the second frame's x, y, z
/// order (fitted: UE 5.8.4 `joint_pendulum.ues` `S` 0.11 cm over 150 frames,
/// against 0.46 settling the anchor's velocity at once; `joint_inertia.ues`
/// plates 1.8 cm at frame 60, against 4.3; `joint_chain.ues` 2.4 cm).
pub(crate) const VELOCITY_PASSES: usize = 2;

/// Velocity impulse `p` at offsets `ra`, `rb` (on a; b takes the opposite)
/// and angular impulse `l`.
fn kick(bodies: &mut [Body], j: &JointSolve, ra: Vector, rb: Vector, p: Vector, l: Vector) {
    let (a, b) = j.bodies();
    bodies[a].kick_by(p, ra.cross(p) + l);
    if let Some(b) = b {
        bodies[b].kick_by(-p, rb.cross(-p) - l);
    }
}

/// One velocity pass over a joint: what is left of each locked motion's
/// velocity, and of a limited one's at its limit going on past it, stops.
pub(crate) fn solve_velocity(bodies: &mut [Body], j: &mut JointSolve) {
    if j.broke {
        return;
    }
    let (a, b) = j.bodies();
    // The second body's motion counts even when the joint does not move it
    // (a dominating parent).
    let (_, other) = j.pair();
    let (f1, f2) = world_frames(bodies, j);
    // Angular.
    let angular = j.c.angular();
    let axes = [Vector::FORWARD, Vector::UP, Vector::RIGHT];
    for (i, &(m, _)) in angular.iter().enumerate() {
        let held =
            m == ConstraintMotion::Locked || (m == ConstraintMotion::Limited && j.at_limit[i]);
        if !held {
            continue;
        }
        let k = f2.rotation.rotate_vector(axes[i]);
        let w = angular_velocity(bodies, Some(a)) - angular_velocity(bodies, other);
        let wk = w.dot(k);
        if m == ConstraintMotion::Limited {
            // Only going on past the limit.
            let (twist, swing) = swing_twist((f2.rotation.inverse() * f1.rotation).normalized());
            let angle = [twist, swing.z, swing.y][i];
            if wk * angle <= 0.0 {
                continue;
            }
        }
        let wsum = k.dot(inv_inertia(bodies, Some(a), k)) + k.dot(inv_inertia(bodies, b, k));
        if wsum > 0.0 {
            kick(
                bodies,
                j,
                Vector::ZERO,
                Vector::ZERO,
                Vector::ZERO,
                k * (-wk / wsum),
            );
        }
    }
    // Linear.
    let ra = f1.translation - bodies[a].x;
    let rb = b.map_or(Vector::ZERO, |b| f2.translation - bodies[b].x);
    let rv = other.map_or(Vector::ZERO, |b| f2.translation - bodies[b].x);
    let lin = j.c.linear;
    let local = [Vector::FORWARD, Vector::RIGHT, Vector::UP];
    let mut dirs: Vec<Vector> = Vec::new();
    for (i, &m) in lin.iter().enumerate() {
        if m == ConstraintMotion::Locked {
            dirs.push(f2.rotation.rotate_vector(local[i]));
        }
    }
    if j.at_linear_limit {
        let d = f1.translation - f2.translation;
        let mut off = Vector::ZERO;
        for (i, &m) in lin.iter().enumerate() {
            if m == ConstraintMotion::Limited {
                let n = f2.rotation.rotate_vector(local[i]);
                off = off + n * d.dot(n);
            }
        }
        if off.size() > 1e-12 {
            let n = off * (1.0 / off.size());
            let v = point_velocity(bodies, Some(a), ra) - point_velocity(bodies, other, rv);
            if v.dot(n) > 0.0 {
                dirs.push(n);
            }
        }
    }
    for n in dirs {
        let v = point_velocity(bodies, Some(a), ra) - point_velocity(bodies, other, rv);
        let w = inv_mass(bodies, Some(a))
            + inv_mass(bodies, b)
            + ra.cross(n).dot(inv_inertia(bodies, Some(a), ra.cross(n)))
            + rb.cross(n).dot(inv_inertia(bodies, b, rb.cross(n)));
        if w > 0.0 {
            kick(bodies, j, ra, rb, n * (-v.dot(n) / w), Vector::ZERO);
        }
    }
}

/// Marks the joints that broke this step broken, logging
/// `ConstraintBroken <Name>` for each (`OnConstraintBroken`).
pub(crate) fn finish(world: &mut World, joints: &[JointSolve]) {
    for j in joints.iter().filter(|j| j.broke) {
        if let Some(c) = world.component_mut::<PhysicsConstraintComponent>(j.owner) {
            c.broken = true;
        }
        let name = world.actor_name(j.owner);
        world.log(format!("ConstraintBroken {name}"));
    }
}

/// Projection (`bEnableProjection`, on by default with linear alpha 1):
/// what linear error is left once the velocities are solved is taken out of
/// the first body alone, as if the second could not move, without changing
/// any velocity. UE 5.8.4 (`joint_chain.ues` `K`): a chain of boxes hanging
/// from the world, its last link thrown sideways, keeps its first link
/// exactly 15 cm below the joint, where the iterations alone leave it 0.09 cm
/// low.
pub(crate) fn project(bodies: &mut [Body], j: &mut JointSolve) {
    if j.broke || !j.c.projection || !j.c.linear.iter().all(|m| *m == ConstraintMotion::Locked) {
        return;
    }
    let a = j.a;
    let (f1, f2) = world_frames(bodies, j);
    let ra = f1.translation - bodies[a].x;
    let k = point_matrix(bodies, Some(a), ra);
    let Some(p) = solve3(k, f2.translation - f1.translation) else {
        return;
    };
    let dx = p * inv_mass(bodies, Some(a));
    let dth = inv_inertia(bodies, Some(a), ra.cross(p));
    shift(bodies, Some(a), dx, dth);
}

/// How much harder a drive in acceleration mode turns a jointed body than
/// a lone body of unit angular mass would turn: fitted, UE 5.8.4
/// `joint_drive.ues` (a 40 cm box held 30 cm out on a vertical hinge, under
/// velocity drives of damping 1, 10 and 100 per second, turns 0.021, 0.200
/// and 1.244 degrees in the first frame, and its later frames follow to
/// 0.2 %).
const DRIVE_GAIN: f64 = 1.5;

/// The angular drive (`SetAngularDriveParams` in acceleration mode), solved
/// in each position iteration before the joint: a soft constraint per driven
/// motion, its spring pulling toward the orientation target and its damping
/// toward the velocity target. Damping acts only with a velocity target
/// (UE 5.8.4 `joint_drive.ues` `Ori100`: spring 100, damping 10 and no
/// velocity target swings as if undamped).
pub(crate) fn drive(bodies: &mut [Body], j: &mut JointSolve, dt: f64) {
    let spring = if j.c.orientation_target.is_some() {
        j.c.angular_drive.x
    } else {
        0.0
    };
    let damping = if j.c.angular_velocity_target.is_some() {
        j.c.angular_drive.y
    } else {
        0.0
    };
    if j.broke || (spring <= 0.0 && damping <= 0.0) {
        return;
    }
    let (a, b) = j.bodies();
    let (_, f2) = world_frames(bodies, j);
    let now = joint_angles(bodies, j, false);
    let target = j.c.orientation_target.map_or([0.0; 3], |q| {
        let (twist, swing) = swing_twist(q);
        [twist, swing.z, swing.y]
    });
    let speed = j.c.angular_velocity_target.unwrap_or(Vector::ZERO) * (2.0 * std::f64::consts::PI);
    let speed = [speed.x, speed.z, speed.y];
    let angular = j.c.angular();
    let driven = [j.c.drive_twist, j.c.drive_swing, j.c.drive_swing];
    let axes = [Vector::FORWARD, Vector::UP, Vector::RIGHT];
    for i in 0..3 {
        if !driven[i] || angular[i].0 == ConstraintMotion::Locked {
            continue;
        }
        let k = f2.rotation.rotate_vector(axes[i]);
        let wa = k.dot(inv_inertia(bodies, Some(a), k));
        let wb = k.dot(inv_inertia(bodies, b, k));
        if wa + wb <= 0.0 {
            continue;
        }
        let to_go = wrap(now[i] - target[i]);
        let moved = wrap(now[i] - j.drive_start[i]) - speed[i] * dt;
        let stiff = spring * dt * dt;
        let damp = damping * dt;
        let dl = -(stiff * to_go + damp * moved + j.drive_lambda[i]) / (1.0 + stiff + damp);
        j.drive_lambda[i] += dl;
        let turn = k * (DRIVE_GAIN * dl / (wa + wb));
        shift(bodies, Some(a), Vector::ZERO, turn * wa);
        shift(bodies, b, Vector::ZERO, turn * -wb);
    }
}

/// The linear drive (`SetLinearDriveParams`, acceleration mode), solved in
/// each position iteration before the joint, as the angular drive is: a soft
/// constraint per driven axis of the second frame, its position strength
/// pulling the first frame toward the position target and its velocity
/// strength toward the velocity target. In acceleration mode the bodies'
/// relative motion is driven the same whatever their masses; one step from
/// rest is the implicit spring-damper `v = dt (k (target - x) + d v_target) /
/// (1 + d dt + k dt²)`, and the force limit caps the drive's acceleration
/// (UE 5.8.4 `joint_linear_drive.ues`, every lane to 0.001 cm). As for the
/// angular drive, damping acts only with a velocity target.
pub(crate) fn linear_drive(bodies: &mut [Body], j: &mut JointSolve, dt: f64) {
    let spring = if j.c.linear_position_target.is_some() {
        j.c.linear_drive.x
    } else {
        0.0
    };
    let damping = if j.c.linear_velocity_target.is_some() {
        j.c.linear_drive.y
    } else {
        0.0
    };
    if j.broke || (spring <= 0.0 && damping <= 0.0) {
        return;
    }
    let (a, b) = j.bodies();
    let (f1, f2) = world_frames(bodies, j);
    let now = joint_offset(bodies, j, false);
    let target = j.c.linear_position_target.unwrap_or(Vector::ZERO);
    let speed = j.c.linear_velocity_target.unwrap_or(Vector::ZERO);
    let axes = [Vector::FORWARD, Vector::RIGHT, Vector::UP];
    let along = |v: Vector, i: usize| [v.x, v.y, v.z][i];
    // The most it may add to the relative motion this step (cm).
    let cap = if j.c.linear_drive.z > 0.0 {
        j.c.linear_drive.z * dt * dt
    } else {
        f64::INFINITY
    };
    let ra = f1.translation - bodies[a].x;
    let rb = b.map_or(Vector::ZERO, |b| f2.translation - bodies[b].x);
    for (i, &axis) in axes.iter().enumerate() {
        if !j.c.linear_drive_axes[i] || j.c.linear[i] == ConstraintMotion::Locked {
            continue;
        }
        let k = f2.rotation.rotate_vector(axis);
        let w = |side: Option<usize>, r: Vector| {
            let rk = r.cross(k);
            inv_mass(bodies, side) + rk.dot(inv_inertia(bodies, side, rk))
        };
        let (wa, wb) = (w(Some(a), ra), b.map_or(0.0, |b| w(Some(b), rb)));
        if wa + wb <= 0.0 {
            continue;
        }
        let to_go = along(now, i) - along(target, i);
        let moved = along(now - j.linear_start, i) - along(speed, i) * dt;
        let stiff = spring * dt * dt;
        let damp = damping * dt;
        let mut dl = -(stiff * to_go + damp * moved + j.linear_lambda[i]) / (1.0 + stiff + damp);
        let total = (j.linear_lambda[i] + dl).clamp(-cap, cap);
        dl = total - j.linear_lambda[i];
        j.linear_lambda[i] = total;
        // An impulse along k through the frame's point, moving the frames
        // apart by dl.
        let p = k * (dl / (wa + wb));
        shift(
            bodies,
            Some(a),
            p * inv_mass(bodies, Some(a)),
            inv_inertia(bodies, Some(a), ra.cross(p)),
        );
        if let Some(b) = b {
            let q = -p;
            shift(
                bodies,
                Some(b),
                q * inv_mass(bodies, Some(b)),
                inv_inertia(bodies, Some(b), rb.cross(q)),
            );
        }
    }
}

/// How much stiffer and more damped a soft linear limit acts than its
/// stiffness and damping as an acceleration-mode spring: fitted, UE 5.8.4
/// `joint_soft_limits.ues`, where every frame a box spends past the limit
/// gives 1.50 and 1.20 to three decimals, at stiffness 50 and 500 and damping
/// 5 and 50, 8 kg or 80. The 1.5 is the angular drive's gain too.
const SOFT_STIFFNESS_GAIN: f64 = 1.5;
const SOFT_DAMPING_GAIN: f64 = 1.2;

/// A soft linear limit, solved in each position iteration after the linear
/// drive: past the limit, a spring-damper on the distance past it, both ways
/// (its damping resists the way back in too), whatever the masses; inside
/// it, nothing (UE 5.8.4 `joint_soft_limits.ues` `L*`, within 0.15 cm over
/// 120 frames of bouncing).
pub(crate) fn soft_linear_limit(bodies: &mut [Body], j: &mut JointSolve, dt: f64) {
    let Some((stiffness, damping)) = j.c.soft_linear else {
        return;
    };
    if j.broke {
        return;
    }
    let limited = j.c.linear.map(|m| m == ConstraintMotion::Limited);
    let only = |v: Vector| {
        Vector::new(
            if limited[0] { v.x } else { 0.0 },
            if limited[1] { v.y } else { 0.0 },
            if limited[2] { v.z } else { 0.0 },
        )
    };
    let now = only(joint_offset(bodies, j, false));
    let r = now.size();
    if r <= j.c.linear_limit || r < 1e-15 {
        return;
    }
    let n = now * (1.0 / r);
    let moved = (now - only(j.linear_start)).dot(n);
    let stiff = SOFT_STIFFNESS_GAIN * stiffness * dt * dt;
    let damp = SOFT_DAMPING_GAIN * damping * dt;
    let dl =
        -(stiff * (r - j.c.linear_limit) + damp * moved + j.soft_lambda) / (1.0 + stiff + damp);
    j.soft_lambda += dl;
    let (a, b) = j.bodies();
    let (f1, f2) = world_frames(bodies, j);
    let k = f2.rotation.rotate_vector(n);
    let ra = f1.translation - bodies[a].x;
    let rb = b.map_or(Vector::ZERO, |b| f2.translation - bodies[b].x);
    let w = |bodies: &[Body], side: Option<usize>, r: Vector| {
        let rk = r.cross(k);
        inv_mass(bodies, side) + rk.dot(inv_inertia(bodies, side, rk))
    };
    let (wa, wb) = (
        w(bodies, Some(a), ra),
        b.map_or(0.0, |b| w(bodies, Some(b), rb)),
    );
    if wa + wb <= 0.0 {
        return;
    }
    let p = k * (dl / (wa + wb));
    shift(
        bodies,
        Some(a),
        p * inv_mass(bodies, Some(a)),
        inv_inertia(bodies, Some(a), ra.cross(p)),
    );
    if let Some(b) = b {
        let q = -p;
        shift(
            bodies,
            Some(b),
            q * inv_mass(bodies, Some(b)),
            inv_inertia(bodies, Some(b), rb.cross(q)),
        );
    }
}

/// `angle` (radians) brought into (-π, π].
fn wrap(angle: f64) -> f64 {
    let tau = 2.0 * std::f64::consts::PI;
    let a = angle.rem_euclid(tau);
    if a > std::f64::consts::PI {
        a - tau
    } else {
        a
    }
}
