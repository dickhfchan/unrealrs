//! Skeletal animation: a stand-in for a skeletal mesh (`USkeletalMeshComponent`)
//! and the pose its anim instance gives it each frame. A skeleton is a tree
//! of bones, each placed from its parent in the reference pose; a bone clip
//! (`UAnimSequence`'s bone tracks) keys bones' local rotations and offsets
//! over time. Each frame a skeletal mesh evaluates its pose:
//!
//! - its single animation (`PlayAnimation`), looping or held at its end, or
//! - a one-dimensional blend space by speed: its idle clip blended toward
//!   its moving clip as the actor's speed nears `walk_speed`, the moving
//!   clip playing faster or slower with the speed, then
//! - the montages playing on the actor's anim instance, on top, each by its
//!   blend weight, when a bone clip has the name of the montage's sequence.
//!
//! Bones are only seen, and found (`GetSocketLocation`): they do not
//! collide, and the pose never moves the actor (root motion stays in
//! `crate::anim`). The view draws each bone as a box from its parent.

use std::collections::HashMap;
use std::rc::Rc;

use unrealrs_core::{Quat, Rotator, Transform, Vector};

use crate::world::{ActorId, Component, World};

#[derive(Clone, Debug, PartialEq)]
pub struct Bone {
    pub name: String,
    pub parent: Option<usize>,
    /// From the parent, in the reference pose.
    pub location: Vector,
    pub rotation: Rotator,
}

/// A bone tree: parents always come before their children.
#[derive(Clone, Debug, PartialEq)]
pub struct Skeleton {
    pub name: String,
    pub bones: Vec<Bone>,
    /// How thick bones are drawn, in cm.
    pub width: f64,
}

impl Skeleton {
    pub fn bone(&self, name: &str) -> Option<usize> {
        self.bones
            .iter()
            .position(|b| b.name.eq_ignore_ascii_case(name))
    }
}

/// A key: at `time`, the bone's local rotation and its offset from where the
/// reference pose puts it.
#[derive(Clone, Debug, PartialEq)]
pub struct BoneKey {
    pub time: f64,
    pub rotation: Rotator,
    pub offset: Vector,
}

/// Bone tracks over time, by bone name.
#[derive(Clone, Debug, PartialEq)]
pub struct BoneClip {
    pub name: String,
    pub length: f64,
    pub looping: bool,
    pub tracks: Vec<(String, Vec<BoneKey>)>,
}

impl BoneClip {
    /// A bone's local rotation and offset at `time`, if the clip keys it.
    fn sample(&self, bone: &str, time: f64) -> Option<(Quat, Vector)> {
        let keys = &self
            .tracks
            .iter()
            .find(|(b, _)| b.eq_ignore_ascii_case(bone))?
            .1;
        let first = keys.first()?;
        let t = if self.looping && self.length > 0.0 {
            time.rem_euclid(self.length)
        } else {
            time.clamp(0.0, self.length.max(0.0))
        };
        let last = keys.last()?;
        if t <= first.time {
            // Looping, the stretch before the first key comes from the last.
            if self.looping && keys.len() > 1 && first.time > 0.0 {
                let span = first.time + (self.length - last.time);
                let a = if span > 0.0 {
                    (t + self.length - last.time) / span
                } else {
                    0.0
                };
                return Some(blend_key(last, first, a));
            }
            return Some((first.rotation.quaternion(), first.offset));
        }
        if t >= last.time {
            if self.looping && keys.len() > 1 && self.length > last.time {
                let span = first.time + (self.length - last.time);
                let a = if span > 0.0 {
                    (t - last.time) / span
                } else {
                    0.0
                };
                return Some(blend_key(last, first, a));
            }
            return Some((last.rotation.quaternion(), last.offset));
        }
        let i = keys.iter().rposition(|k| k.time <= t)?;
        let (a, b) = (&keys[i], &keys[i + 1]);
        let span = b.time - a.time;
        let f = if span > 0.0 { (t - a.time) / span } else { 0.0 };
        Some(blend_key(a, b, f))
    }
}

fn blend_key(a: &BoneKey, b: &BoneKey, f: f64) -> (Quat, Vector) {
    (
        slerp(a.rotation.quaternion(), b.rotation.quaternion(), f),
        a.offset + (b.offset - a.offset) * f,
    )
}

/// Spherical interpolation from `a` to `b`, the short way round.
pub fn slerp(a: Quat, b: Quat, f: f64) -> Quat {
    let mut d = a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w;
    let b = if d < 0.0 {
        d = -d;
        Quat {
            x: -b.x,
            y: -b.y,
            z: -b.z,
            w: -b.w,
        }
    } else {
        b
    };
    let (wa, wb) = if d > 0.9995 {
        (1.0 - f, f)
    } else {
        let theta = d.clamp(-1.0, 1.0).acos();
        let s = theta.sin();
        (((1.0 - f) * theta).sin() / s, (f * theta).sin() / s)
    };
    Quat {
        x: a.x * wa + b.x * wb,
        y: a.y * wa + b.y * wb,
        z: a.z * wa + b.z * wb,
        w: a.w * wa + b.w * wb,
    }
    .normalized()
}

/// The world's skeletons and bone clips, by lower-case name.
#[derive(Clone, Debug, Default)]
pub struct SkeletalLibrary {
    pub skeletons: HashMap<String, Rc<Skeleton>>,
    pub clips: HashMap<String, Rc<BoneClip>>,
}

impl SkeletalLibrary {
    pub fn skeleton(&self, name: &str) -> Option<Rc<Skeleton>> {
        self.skeletons.get(&name.to_ascii_lowercase()).cloned()
    }
    pub fn clip(&self, name: &str) -> Option<Rc<BoneClip>> {
        self.clips.get(&name.to_ascii_lowercase()).cloned()
    }
}

/// What a skeletal mesh plays when no montage covers it.
#[derive(Clone, Debug, PartialEq)]
pub enum BasePose {
    /// The reference pose.
    Reference,
    /// One clip (`PlayAnimation`).
    Single(String),
    /// A blend space by speed: idle at rest, `moving` at `walk_speed`.
    Speed {
        idle: String,
        moving: String,
        walk_speed: f64,
    },
}

/// A skeletal mesh on an actor.
pub struct SkeletalMeshComponent {
    pub skeleton: Rc<Skeleton>,
    /// Where the skeleton's root sits from the actor (a character's mesh
    /// sits at its feet: half its capsule down).
    pub relative: Transform,
    pub base: BasePose,
    /// Seconds into the base pose's clip.
    pub time: f64,
    /// Seconds into the moving clip of a blend space.
    pub moving_time: f64,
    /// Each bone's transform in the world, as of the last update.
    pub pose: Vec<Transform>,
    last_location: Option<Vector>,
    /// The speed the last update saw, in cm/s.
    pub speed: f64,
}

impl Component for SkeletalMeshComponent {
    fn type_name(&self) -> &'static str {
        "SkeletalMeshComponent"
    }
}

impl SkeletalMeshComponent {
    pub fn new(skeleton: Rc<Skeleton>) -> Self {
        SkeletalMeshComponent {
            skeleton,
            relative: Transform::IDENTITY,
            base: BasePose::Reference,
            time: 0.0,
            moving_time: 0.0,
            pose: Vec::new(),
            last_location: None,
            speed: 0.0,
        }
    }

    /// `PlayAnimation`: plays `clip` from its start.
    pub fn play(&mut self, clip: &str) {
        self.base = BasePose::Single(clip.to_string());
        self.time = 0.0;
    }

    /// A bone's place in the world (`GetSocketLocation`, `GetSocketRotation`).
    pub fn bone_transform(&self, bone: &str) -> Option<Transform> {
        self.pose.get(self.skeleton.bone(bone)?).copied()
    }
}

/// Updates every skeletal mesh's pose.
pub fn tick(world: &mut World, dt: f64) {
    let ids: Vec<ActorId> = world
        .actor_ids()
        .into_iter()
        .filter(|&id| world.component::<SkeletalMeshComponent>(id).is_some())
        .collect();
    for id in ids {
        let at = world.world_transform(id);
        let montages = world
            .component::<crate::anim::AnimInstanceComponent>(id)
            .map(|a| a.montage_poses())
            .unwrap_or_default();
        let library = &world.skeletal;
        let Some(mesh) = world.component::<SkeletalMeshComponent>(id) else {
            continue;
        };
        let speed = match mesh.last_location {
            Some(before) if dt > 0.0 => {
                let d = at.translation - before;
                Vector::new(d.x, d.y, 0.0).size() / dt
            }
            _ => 0.0,
        };
        let skeleton = mesh.skeleton.clone();
        let (time, moving_time) = match &mesh.base {
            BasePose::Speed { walk_speed, .. } if *walk_speed > 0.0 => {
                (mesh.time + dt, mesh.moving_time + dt * speed / walk_speed)
            }
            _ => (mesh.time + dt, mesh.moving_time),
        };
        // Each bone's local pose: the base, then the montages over it.
        let mut local: Vec<(Quat, Vector)> = skeleton
            .bones
            .iter()
            .map(|b| (b.rotation.quaternion(), b.location))
            .collect();
        let apply = |local: &mut Vec<(Quat, Vector)>, clip: &BoneClip, t: f64, weight: f64| {
            for (i, b) in skeleton.bones.iter().enumerate() {
                if let Some((q, offset)) = clip.sample(&b.name, t) {
                    let target = (q, b.location + offset);
                    let (cq, cl) = local[i];
                    local[i] = (slerp(cq, target.0, weight), cl + (target.1 - cl) * weight);
                }
            }
        };
        match &mesh.base {
            BasePose::Reference => {}
            BasePose::Single(name) => {
                if let Some(clip) = library.clip(name) {
                    apply(&mut local, &clip, time, 1.0);
                }
            }
            BasePose::Speed {
                idle,
                moving,
                walk_speed,
            } => {
                if let Some(clip) = library.clip(idle) {
                    apply(&mut local, &clip, time, 1.0);
                }
                let alpha = if *walk_speed > 0.0 {
                    (speed / walk_speed).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                if let Some(clip) = library.clip(moving).filter(|_| alpha > 0.0) {
                    apply(&mut local, &clip, moving_time, alpha);
                }
            }
        }
        for (sequence, position, weight) in &montages {
            if let Some(clip) = library.clip(sequence) {
                apply(&mut local, &clip, *position, weight.clamp(0.0, 1.0));
            }
        }
        let root = mesh.relative.compose(&at);
        let mut pose: Vec<Transform> = Vec::with_capacity(local.len());
        for (i, b) in skeleton.bones.iter().enumerate() {
            let (q, l) = local[i];
            let parent = b.parent.map_or(root, |p| pose[p]);
            let t = Transform {
                rotation: q,
                translation: l,
                scale: Vector::ONE,
            };
            pose.push(t.compose(&parent));
        }
        if let Some(mesh) = world.component_mut::<SkeletalMeshComponent>(id) {
            mesh.time = time;
            mesh.moving_time = moving_time;
            mesh.pose = pose;
            mesh.speed = speed;
            mesh.last_location = Some(at.translation);
        }
    }
}

/// The boxes that draw a skeletal mesh: one from each bone's parent to it,
/// and a cube on each bone with no children (a head, a hand). Each is its
/// centre, rotation and half extent.
pub fn bone_boxes(mesh: &SkeletalMeshComponent) -> Vec<(Vector, Quat, Vector)> {
    let s = &mesh.skeleton;
    let half = s.width * 0.5;
    let mut out = Vec::new();
    for (i, b) in s.bones.iter().enumerate() {
        let Some(at) = mesh.pose.get(i) else { continue };
        if let Some(parent) = b.parent.and_then(|p| mesh.pose.get(p)) {
            let d = at.translation - parent.translation;
            let length = d.size();
            if length > 1e-6 {
                let yaw = d.y.atan2(d.x).to_degrees();
                let pitch = d.z.atan2(Vector::new(d.x, d.y, 0.0).size()).to_degrees();
                out.push((
                    (at.translation + parent.translation) * 0.5,
                    Rotator::new(pitch, yaw, 0.0).quaternion(),
                    Vector::new(length * 0.5, half, half),
                ));
            }
        }
        if !s.bones.iter().any(|c| c.parent == Some(i)) {
            out.push((
                at.translation,
                at.rotation,
                Vector::new(half * 1.6, half * 1.6, half * 1.6),
            ));
        }
    }
    out
}

fn vector(key: &str, v: &str) -> Result<Vector, String> {
    Vector::parse(v).ok_or_else(|| format!("{key}: expected x,y,z, got '{v}'"))
}

/// The scene commands: `skeleton`, `boneanim`, `bonekey` and `skelmesh`.
pub fn command(
    world: &mut World,
    command: &str,
    positional: &[&str],
    pairs: &[(&str, &str)],
) -> Result<Vec<String>, String> {
    match (command, positional) {
        // skeleton <Name> <Bone>:<Parent|->:x,y,z ... [width=cm]
        ("skeleton", [name, bones @ ..]) if !bones.is_empty() => {
            let mut s = Skeleton {
                name: name.to_string(),
                bones: Vec::new(),
                width: 6.0,
            };
            for &(k, v) in pairs {
                match k {
                    "width" => {
                        s.width = v
                            .parse::<f64>()
                            .ok()
                            .filter(|w| *w > 0.0 && w.is_finite())
                            .ok_or_else(|| format!("width: expected cm, got '{v}'"))?
                    }
                    _ => return Err(format!("unknown skeleton option '{k}'")),
                }
            }
            for spec in bones {
                let mut parts = spec.splitn(3, ':');
                let (Some(bone), Some(parent), Some(at)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    return Err(format!(
                        "skeleton: expected Bone:Parent:x,y,z, got '{spec}'"
                    ));
                };
                if s.bone(bone).is_some() {
                    return Err(format!("skeleton: bone '{bone}' is named twice"));
                }
                let parent = match parent {
                    "-" | "" => None,
                    p => Some(s.bone(p).ok_or_else(|| {
                        format!("skeleton: bone '{bone}': parent '{p}' must come before it")
                    })?),
                };
                if parent.is_none() && !s.bones.is_empty() {
                    return Err(format!(
                        "skeleton: only the first bone is the root ('{bone}')"
                    ));
                }
                s.bones.push(Bone {
                    name: bone.to_string(),
                    parent,
                    location: vector(bone, at)?,
                    rotation: Rotator::ZERO,
                });
            }
            world
                .skeletal
                .skeletons
                .insert(name.to_ascii_lowercase(), Rc::new(s));
            Ok(Vec::new())
        }
        // boneanim <Clip> length=<s> [loop=true]
        ("boneanim", [name]) => {
            let mut clip = BoneClip {
                name: name.to_string(),
                length: 1.0,
                looping: false,
                tracks: Vec::new(),
            };
            for &(k, v) in pairs {
                match k {
                    "length" => {
                        clip.length = v
                            .parse::<f64>()
                            .ok()
                            .filter(|l| *l > 0.0 && l.is_finite())
                            .ok_or_else(|| format!("length: expected seconds, got '{v}'"))?
                    }
                    "loop" => clip.looping = v == "true",
                    _ => return Err(format!("unknown boneanim option '{k}'")),
                }
            }
            world
                .skeletal
                .clips
                .insert(name.to_ascii_lowercase(), Rc::new(clip));
            Ok(Vec::new())
        }
        // bonekey <Clip> <Bone> <time> [rot=p,y,r] [loc=x,y,z]
        ("bonekey", [clip, bone, time]) => {
            let time: f64 = time
                .parse()
                .ok()
                .filter(|t: &f64| t.is_finite() && *t >= 0.0)
                .ok_or_else(|| format!("bonekey: bad time '{time}'"))?;
            let mut key = BoneKey {
                time,
                rotation: Rotator::ZERO,
                offset: Vector::ZERO,
            };
            for &(k, v) in pairs {
                match k {
                    "rot" => {
                        key.rotation = Rotator::parse(v)
                            .ok_or_else(|| format!("rot: expected pitch,yaw,roll, got '{v}'"))?
                    }
                    "loc" => key.offset = vector(k, v)?,
                    _ => return Err(format!("unknown bonekey option '{k}'")),
                }
            }
            let slot = world
                .skeletal
                .clips
                .get_mut(&clip.to_ascii_lowercase())
                .ok_or_else(|| format!("no bone clip '{clip}' (boneanim makes one)"))?;
            let c = Rc::make_mut(slot);
            if time > c.length + 1e-9 {
                return Err(format!(
                    "bonekey: {time} is past the clip's end ({})",
                    c.length
                ));
            }
            let track = match c
                .tracks
                .iter()
                .position(|(b, _)| b.eq_ignore_ascii_case(bone))
            {
                Some(i) => &mut c.tracks[i].1,
                None => {
                    c.tracks.push((bone.to_string(), Vec::new()));
                    &mut c.tracks.last_mut().expect("just pushed").1
                }
            };
            track.retain(|k| (k.time - time).abs() > 1e-9);
            track.push(key);
            track.sort_by(|a, b| a.time.total_cmp(&b.time));
            Ok(Vec::new())
        }
        // skelmesh <Actor> <Skeleton> [offset=x,y,z] [anim=<Clip>]
        //   [idle=<Clip> walk=<Clip> walkspeed=<cm/s>]
        ("skelmesh", [actor, skeleton]) => {
            let id = world
                .find_actor(actor)
                .ok_or_else(|| format!("no actor '{actor}'"))?;
            let s = world
                .skeletal
                .skeleton(skeleton)
                .ok_or_else(|| format!("no skeleton '{skeleton}'"))?;
            let mut mesh = SkeletalMeshComponent::new(s);
            let (mut idle, mut walk, mut walk_speed) = (None, None, 300.0);
            for &(k, v) in pairs {
                match k {
                    "offset" => mesh.relative = Transform::from_location(vector(k, v)?),
                    "anim" => mesh.base = BasePose::Single(v.to_string()),
                    "idle" => idle = Some(v.to_string()),
                    "walk" => walk = Some(v.to_string()),
                    "walkspeed" => {
                        walk_speed = v
                            .parse::<f64>()
                            .ok()
                            .filter(|s| *s > 0.0 && s.is_finite())
                            .ok_or_else(|| format!("walkspeed: expected cm/s, got '{v}'"))?
                    }
                    _ => return Err(format!("unknown skelmesh option '{k}'")),
                }
            }
            match (idle, walk) {
                (Some(idle), Some(moving)) => {
                    mesh.base = BasePose::Speed {
                        idle,
                        moving,
                        walk_speed,
                    }
                }
                (None, None) => {}
                _ => return Err("skelmesh: give both idle= and walk=".into()),
            }
            world.add_component(id, mesh);
            // A skeletal mesh has an anim instance, for montages.
            if world
                .component::<crate::anim::AnimInstanceComponent>(id)
                .is_none()
            {
                world.add_component(id, crate::anim::AnimInstanceComponent::default());
            }
            // The reference pose at once, before the first frame.
            tick(world, 0.0);
            Ok(Vec::new())
        }
        _ => Err(format!("bad {command} command")),
    }
}
