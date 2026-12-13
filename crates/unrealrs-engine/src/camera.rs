//! Cameras and the player's view: `UCameraComponent`, `USpringArmComponent`
//! and the player controller's view target (`SetViewTarget`,
//! `SetViewTargetWithBlend`), from their public documentation.
//!
//! Documented and followed: a camera's field of view defaults to 90 degrees;
//! a spring arm defaults to `TargetArmLength` 300, `ProbeSize` 12 and
//! `bDoCollisionTest`; it holds its end `TargetArmLength` back along its
//! rotation from its origin, `TargetOffset` (world space) moves the origin,
//! `SocketOffset` (the arm's own space) moves the end, and when the probe
//! sphere's sweep from the origin to the end is blocked the end is pulled in
//! to where the sweep stopped; `bUsePawnControlRotation` takes the
//! controller's control rotation, and `bInheritPitch`, `bInheritYaw` and
//! `bInheritRoll` choose which axes follow the parent; `bEnableCameraLag`
//! eases the origin toward its target at `CameraLagSpeed` (`VInterpTo`). A
//! view target with no camera is seen from its eyes (`BaseEyeHeight`, 64 cm,
//! above a pawn's location) along the control rotation if it is the
//! controller's pawn, along its rotation otherwise; the camera manager's
//! default field of view is 90 degrees.
//!
//! Choices of this runtime: the probe is blocked by every blocking shape
//! except characters' and projectiles' (Unreal's probe uses the Camera
//! channel), and the arm updates after the physics step, so it sees where the
//! character moved this frame.

use unrealrs_core::{json_str, num, Rotator, Transform, Vector};

use crate::collision::{CollisionResponse, Shape};
use crate::framework::PlayerController;
use crate::gameplay::{CharacterMovementComponent, ProjectileMovementComponent};
use crate::world::{ActorId, Component, TickGroup, World};

/// What the player sees (`FMinimalViewInfo`): location, rotation and the
/// horizontal field of view in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewInfo {
    pub location: Vector,
    pub rotation: Rotator,
    pub fov: f64,
}

impl ViewInfo {
    /// `{"loc":[x,y,z],"rot":[pitch,yaw,roll],"fov":f}`.
    pub fn to_json(&self) -> String {
        format!(
            "{{\"loc\":{},\"rot\":[{},{},{}],\"fov\":{}}}",
            self.location.to_json(),
            num(self.rotation.pitch),
            num(self.rotation.yaw),
            num(self.rotation.roll),
            num(self.fov)
        )
    }

    fn lerp(a: &ViewInfo, b: &ViewInfo, t: f64) -> ViewInfo {
        let angle = |x: f64, y: f64| x + Rotator::normalize_axis(y - x) * t;
        ViewInfo {
            location: a.location + (b.location - a.location) * t,
            rotation: Rotator::new(
                angle(a.rotation.pitch, b.rotation.pitch),
                angle(a.rotation.yaw, b.rotation.yaw),
                angle(a.rotation.roll, b.rotation.roll),
            ),
            fov: a.fov + (b.fov - a.fov) * t,
        }
    }
}

/// `APawn::BaseEyeHeight`'s default, cm.
pub const BASE_EYE_HEIGHT: f64 = 64.0;

/// `USpringArmComponent`.
pub struct SpringArmComponent {
    pub name: String,
    /// Relative to the actor.
    pub relative: Transform,
    pub target_arm_length: f64,
    pub socket_offset: Vector,
    pub target_offset: Vector,
    pub probe_size: f64,
    pub do_collision_test: bool,
    pub use_pawn_control_rotation: bool,
    pub inherit_pitch: bool,
    pub inherit_yaw: bool,
    pub inherit_roll: bool,
    pub enable_camera_lag: bool,
    pub camera_lag_speed: f64,
    /// The arm's end relative to the arm, as last worked out.
    socket: Transform,
    /// The lagged origin, once there is one.
    lagged: Option<Vector>,
}

impl Default for SpringArmComponent {
    fn default() -> Self {
        Self {
            name: "SpringArm".to_string(),
            relative: Transform::IDENTITY,
            target_arm_length: 300.0,
            socket_offset: Vector::ZERO,
            target_offset: Vector::ZERO,
            probe_size: 12.0,
            do_collision_test: true,
            use_pawn_control_rotation: false,
            inherit_pitch: true,
            inherit_yaw: true,
            inherit_roll: true,
            enable_camera_lag: false,
            camera_lag_speed: 10.0,
            socket: Transform::IDENTITY,
            lagged: None,
        }
    }
}

/// The control rotation of the pawn's controller, if a player controls it.
fn control_rotation(world: &World, pawn: ActorId) -> Option<Rotator> {
    let pc = world.player_controller_of(pawn)?;
    world
        .behavior::<PlayerController>(pc)
        .map(|c| c.control_rotation)
        .or_else(|| {
            world
                .component::<CharacterMovementComponent>(pawn)
                .filter(|m| m.has_controller())
                .map(|m| m.control_rotation)
        })
}

impl SpringArmComponent {
    /// The arm's own world transform.
    pub fn arm_transform(&self, world: &World, owner: ActorId) -> Transform {
        self.relative.compose(&world.world_transform(owner))
    }

    /// The end of the arm in world space, as last worked out.
    pub fn socket_transform(&self, world: &World, owner: ActorId) -> Transform {
        self.socket.compose(&self.arm_transform(world, owner))
    }

    /// Works out where the arm's end is now (`UpdateDesiredArmLocation`).
    pub fn update(&mut self, world: &World, owner: ActorId, dt: f64) {
        let arm = self.arm_transform(world, owner);
        let own = arm.rotation.rotator();
        let mut rotation = match self.use_pawn_control_rotation {
            true => control_rotation(world, owner).unwrap_or(own),
            false => own,
        };
        let relative = self.relative.rotation.rotator();
        if !self.inherit_pitch {
            rotation.pitch = relative.pitch;
        }
        if !self.inherit_yaw {
            rotation.yaw = relative.yaw;
        }
        if !self.inherit_roll {
            rotation.roll = relative.roll;
        }
        let target = arm.translation + self.target_offset;
        let origin = match (self.enable_camera_lag, self.lagged) {
            (true, Some(previous)) if dt > 0.0 => {
                let alpha = (dt * self.camera_lag_speed).clamp(0.0, 1.0);
                previous + (target - previous) * alpha
            }
            _ => target,
        };
        self.lagged = Some(origin);
        let quat = rotation.quaternion();
        let desired = origin - rotation.vector() * self.target_arm_length
            + quat.rotate_vector(self.socket_offset);
        let end = if self.do_collision_test && self.target_arm_length != 0.0 {
            let ignore: Vec<ActorId> = world
                .actor_ids()
                .into_iter()
                .filter(|&id| {
                    id == owner
                        || world.component::<CharacterMovementComponent>(id).is_some()
                        || world.component::<ProjectileMovementComponent>(id).is_some()
                })
                .collect();
            match world.sweep_sphere(origin, desired, self.probe_size, &ignore) {
                Some(hit) => origin + (desired - origin) * hit.time,
                None => desired,
            }
        } else {
            desired
        };
        let socket = Transform {
            rotation: quat,
            translation: end,
            scale: Vector::ONE,
        };
        self.socket = socket.relative_to(&Transform {
            scale: Vector::ONE,
            ..arm
        });
    }
}

impl Component for SpringArmComponent {
    fn type_name(&self) -> &'static str {
        "SpringArmComponent"
    }
    fn tick_group(&self) -> TickGroup {
        TickGroup::PostPhysics
    }
    fn begin_play(&mut self, owner: ActorId, world: &mut World) {
        self.update(world, owner, 0.0);
    }
    fn tick(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        self.update(world, owner, dt);
    }
    crate::properties! {
        "TargetArmLength" => target_arm_length,
        "SocketOffset" => socket_offset,
        "TargetOffset" => target_offset,
        "ProbeSize" => probe_size,
        "bDoCollisionTest" => do_collision_test,
        "bUsePawnControlRotation" => use_pawn_control_rotation,
        "bInheritPitch" => inherit_pitch,
        "bInheritYaw" => inherit_yaw,
        "bInheritRoll" => inherit_roll,
        "bEnableCameraLag" => enable_camera_lag,
        "CameraLagSpeed" => camera_lag_speed,
    }
}

/// `UCameraComponent`: on the end of the actor's spring arm if it has one,
/// else on the actor.
pub struct CameraComponent {
    pub name: String,
    /// Relative to the spring arm's end, or to the actor.
    pub relative: Transform,
    /// Horizontal, degrees (`FieldOfView`).
    pub field_of_view: f64,
    pub use_pawn_control_rotation: bool,
}

impl Default for CameraComponent {
    fn default() -> Self {
        Self {
            name: "Camera".to_string(),
            relative: Transform::IDENTITY,
            field_of_view: 90.0,
            use_pawn_control_rotation: false,
        }
    }
}

impl CameraComponent {
    /// The camera's world transform now.
    pub fn world_transform(&self, world: &World, owner: ActorId) -> Transform {
        let parent = match world.component::<SpringArmComponent>(owner) {
            Some(arm) => arm.socket_transform(world, owner),
            None => world.world_transform(owner),
        };
        let mut t = self.relative.compose(&parent);
        if self.use_pawn_control_rotation {
            if let Some(r) = control_rotation(world, owner) {
                t.rotation = r.quaternion();
            }
        }
        t
    }

    /// What this camera sees (`GetCameraView`).
    pub fn view(&self, world: &World, owner: ActorId) -> ViewInfo {
        let t = self.world_transform(world, owner);
        ViewInfo {
            location: t.translation,
            rotation: t.rotation.rotator(),
            fov: self.field_of_view,
        }
    }
}

impl Component for CameraComponent {
    fn type_name(&self) -> &'static str {
        "CameraComponent"
    }
    crate::properties! {
        "FieldOfView" => field_of_view,
        "bUsePawnControlRotation" => use_pawn_control_rotation,
    }
}

/// What `target` shows a player (`AActor::CalcCamera`).
pub fn actor_view(world: &World, target: ActorId) -> ViewInfo {
    if let Some(camera) = world.component::<CameraComponent>(target) {
        return camera.view(world, target);
    }
    let t = world.world_transform(target);
    let pawn = world
        .component::<CharacterMovementComponent>(target)
        .is_some()
        || world.class_of_is_a(target, "Pawn");
    let rotation = control_rotation(world, target).unwrap_or(t.rotation.rotator());
    ViewInfo {
        location: t.translation
            + if pawn {
                Vector::new(0.0, 0.0, BASE_EYE_HEIGHT)
            } else {
                Vector::ZERO
            },
        rotation,
        fov: 90.0,
    }
}

impl PlayerController {
    /// The view this frame (`APlayerCameraManager::GetCameraCacheView`):
    /// the view target's, blended from the previous one while a blend runs.
    pub fn view(&self, world: &World) -> Option<ViewInfo> {
        let target = self
            .view_target
            .filter(|&t| world.is_valid(t))
            .or(self.pawn.filter(|&p| world.is_valid(p)))?;
        let now = actor_view(world, target);
        match (self.blend_from, self.blend_time) {
            (Some(from), time) if time > 0.0 && self.blend_elapsed < time => {
                let old = if world.is_valid(from) {
                    actor_view(world, from)
                } else {
                    now
                };
                Some(ViewInfo::lerp(&old, &now, self.blend_elapsed / time))
            }
            _ => Some(now),
        }
    }

    /// `SetViewTargetWithBlend` with a linear blend (`VTBlend_Linear`), or
    /// `SetViewTarget` when `blend_time` is 0.
    pub fn set_view_target(&mut self, target: ActorId, blend_time: f64) {
        self.blend_from = self.view_target.or(self.pawn);
        self.view_target = Some(target);
        self.blend_time = blend_time.max(0.0);
        self.blend_elapsed = 0.0;
    }
}

/// The camera components' world poses, as `"Actor.Name":{"loc":..,"rot":..}`
/// entries for the frame JSON.
pub(crate) fn camera_entries(world: &World) -> Vec<String> {
    world
        .actor_ids()
        .into_iter()
        .filter_map(|id| {
            let camera = world.component::<CameraComponent>(id)?;
            let t = camera.world_transform(world, id);
            let r = t.rotation.rotator();
            Some(format!(
                "{}:{{\"loc\":{},\"rot\":[{},{},{}]}}",
                json_str(&format!("{}.{}", world.actor_name(id), camera.name)),
                t.translation.to_json(),
                num(r.pitch),
                num(r.yaw),
                num(r.roll)
            ))
        })
        .collect()
}

fn number(key: &str, value: &str) -> Result<f64, String> {
    value
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or_else(|| format!("{key}: expected a number, got '{value}'"))
}

fn vec3(key: &str, value: &str) -> Result<Vector, String> {
    Vector::parse(value)
        .filter(|v| v.x.is_finite() && v.y.is_finite() && v.z.is_finite())
        .ok_or_else(|| format!("{key}: expected x,y,z, got '{value}'"))
}

fn flag(key: &str, value: &str) -> Result<bool, String> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("{key}: expected true or false, got '{value}'")),
    }
}

/// The camera scene commands (see `script::HELP`): `camera` and `viewtarget`;
/// `view` prints the player's view.
pub(crate) fn command(
    world: &mut World,
    command: &str,
    positional: &[&str],
    pairs: &[(&str, &str)],
) -> Result<Vec<String>, String> {
    match (command, positional) {
        ("camera", [actor, rest @ ..]) if rest.len() <= 1 => {
            let id = world
                .find_actor(actor)
                .ok_or_else(|| format!("no actor named '{actor}'"))?;
            if world.component::<CameraComponent>(id).is_some() {
                return Err(format!("'{actor}' already has a camera"));
            }
            let mut camera = CameraComponent::default();
            if let Some(name) = rest.first() {
                camera.name = name.to_string();
            }
            // Any spring arm setting gives the camera an arm to sit on; loc=,
            // rot= and pawncontrol= then place the arm rather than the camera.
            let mut arm = pairs
                .iter()
                .any(|(k, _)| {
                    matches!(
                        *k,
                        "arm" | "socket" | "target" | "probe" | "collision" | "lag" | "inherit"
                    )
                })
                .then(SpringArmComponent::default);
            for &(k, v) in pairs {
                match k {
                    "loc" => {
                        let l = vec3(k, v)?;
                        match &mut arm {
                            Some(arm) => arm.relative.translation = l,
                            None => camera.relative.translation = l,
                        }
                    }
                    "rot" => {
                        let r = vec3(k, v)?;
                        let q = Rotator::new(r.x, r.y, r.z).quaternion();
                        match &mut arm {
                            Some(arm) => arm.relative.rotation = q,
                            None => camera.relative.rotation = q,
                        }
                    }
                    "fov" => camera.field_of_view = number(k, v)?,
                    "pawncontrol" => {
                        let f = flag(k, v)?;
                        match &mut arm {
                            Some(arm) => arm.use_pawn_control_rotation = f,
                            None => camera.use_pawn_control_rotation = f,
                        }
                    }
                    "arm" => {
                        arm.get_or_insert_with(SpringArmComponent::default)
                            .target_arm_length = number(k, v)?
                    }
                    "socket" => {
                        arm.get_or_insert_with(SpringArmComponent::default)
                            .socket_offset = vec3(k, v)?
                    }
                    "target" => {
                        arm.get_or_insert_with(SpringArmComponent::default)
                            .target_offset = vec3(k, v)?
                    }
                    "probe" => {
                        arm.get_or_insert_with(SpringArmComponent::default)
                            .probe_size = number(k, v)?
                    }
                    "collision" => {
                        arm.get_or_insert_with(SpringArmComponent::default)
                            .do_collision_test = flag(k, v)?
                    }
                    "lag" => {
                        let arm = arm.get_or_insert_with(SpringArmComponent::default);
                        let speed = number(k, v)?;
                        arm.enable_camera_lag = speed > 0.0;
                        arm.camera_lag_speed = speed;
                    }
                    "inherit" => {
                        let arm = arm.get_or_insert_with(SpringArmComponent::default);
                        arm.inherit_pitch = v.contains('p');
                        arm.inherit_yaw = v.contains('y');
                        arm.inherit_roll = v.contains('r');
                    }
                    _ => return Err(format!("unknown camera option '{k}'")),
                }
            }
            if let Some(mut arm) = arm {
                if world.has_begun_play() {
                    arm.update(world, id, 0.0);
                }
                world.add_component(id, arm);
            }
            world.add_component(id, camera);
        }
        ("viewtarget", [player, target]) => {
            let pc = crate::input::controller_for(world, player)?;
            let target = world
                .find_actor(target)
                .ok_or_else(|| format!("no actor named '{target}'"))?;
            let mut blend = 0.0;
            for &(k, v) in pairs {
                match k {
                    "blend" => blend = number(k, v)?,
                    _ => return Err(format!("unknown viewtarget option '{k}'")),
                }
            }
            if let Some(c) = world.behavior_mut::<PlayerController>(pc) {
                c.set_view_target(target, blend);
            }
        }
        ("view", []) => {
            if let Some((k, _)) = pairs.first() {
                return Err(format!("unexpected argument '{k}='"));
            }
            return Ok(vec![world
                .player_view()
                .map_or("NoView".to_string(), |v| v.to_json())]);
        }
        _ => return Err(format!("bad {command} command")),
    }
    Ok(Vec::new())
}

/// Every collision shape in world space, as a JSON list for a renderer:
/// `{"a":actor,"k":"box"|"sphere"|"capsule"|"convex","c":[x,y,z] centre,
/// "q":[x,y,z,w] rotation,"s":[x,y,z] scale,"e":[hx,hy,hz] | "r":radius
/// [,"h":half height] | "f":[[[x,y,z],...],...] faces,"t":kind,"o":overlap}`
/// where the kind is `player`, `pawn`, `body`, `proj` or `static`, or the
/// colour an actor's `color:rrggbb` tag gives.
pub fn draw_list_json(world: &World) -> String {
    let triple = |v: Vector| format!("[{},{},{}]", num(v.x), num(v.y), num(v.z));
    let mut items = Vec::new();
    for id in world.actor_ids() {
        let Some(actor) = world.actor(id) else {
            continue;
        };
        let kind = if let Some(tag) = actor.tags.iter().find_map(|t| t.strip_prefix("color:")) {
            format!("#{tag}")
        } else if world.player_controller_of(id).is_some() {
            "player".into()
        } else if world.component::<CharacterMovementComponent>(id).is_some() {
            "pawn".into()
        } else if world
            .component::<crate::physics::RigidBodyComponent>(id)
            .is_some()
        {
            "body".into()
        } else if world.component::<ProjectileMovementComponent>(id).is_some() {
            "proj".into()
        } else {
            "static".into()
        };
        for (shape, t) in world.shapes(id) {
            let Some(t) = t else { continue };
            if shape.response == CollisionResponse::Ignore {
                continue;
            }
            let q = t.rotation;
            let geometry = match &shape.shape {
                Shape::Box { half_extent } => {
                    format!("\"k\":\"box\",\"e\":{}", triple(*half_extent))
                }
                Shape::Sphere { radius } => format!("\"k\":\"sphere\",\"r\":{}", num(*radius)),
                Shape::Capsule {
                    radius,
                    half_height,
                } => format!(
                    "\"k\":\"capsule\",\"r\":{},\"h\":{}",
                    num(*radius),
                    num(*half_height)
                ),
                Shape::Convex(hull) => {
                    let faces: Vec<String> = hull
                        .faces()
                        .iter()
                        .map(|f| {
                            let corners: Vec<String> = f.iter().map(|&p| triple(p)).collect();
                            format!("[{}]", corners.join(","))
                        })
                        .collect();
                    format!("\"k\":\"convex\",\"f\":[{}]", faces.join(","))
                }
                // A triangle mesh draws as its triangles, as a hull draws as its faces.
                Shape::Mesh(mesh) => {
                    let points = mesh.points();
                    let faces: Vec<String> = mesh
                        .triangles()
                        .iter()
                        .map(|tri| {
                            let corners: Vec<String> =
                                tri.iter().map(|&i| triple(points[i])).collect();
                            format!("[{}]", corners.join(","))
                        })
                        .collect();
                    format!("\"k\":\"convex\",\"f\":[{}]", faces.join(","))
                }
            };
            items.push(format!(
                "{{\"a\":{},{},\"c\":{},\"q\":[{},{},{},{}],\"s\":{},\"t\":{},\"o\":{}}}",
                json_str(&actor.name),
                geometry,
                triple(t.translation),
                num(q.x),
                num(q.y),
                num(q.z),
                num(q.w),
                triple(t.scale),
                json_str(&kind),
                shape.response == CollisionResponse::Overlap
            ));
        }
    }
    format!("[{}]", items.join(","))
}
