//! Headless animation: only what changes gameplay state. Animation sequences
//! are timed data (a length, a root bone track and notifies), montages play
//! them in sections on a character's anim instance (`AnimInstanceComponent`)
//! and report their events, and root motion (from montages, and root motion
//! sources) drives `CharacterMovementComponent`. Bones and their pose are in
//! `crate::skeleton`; there is no skinning.
//!
//! Clean-room: from Unreal's public documentation (Animation Montage,
//! Montage sections, Animation Notifies, Root Motion, the
//! `UAnimInstance::Montage_*` and `FRootMotionSource` API reference), not its
//! source. Documented: a montage plays its slot's sections in order, a section
//! goes on to its next section or ends the montage, `Montage_JumpToSection`
//! and `Montage_SetNextSection` change that, `Montage_Play` stops the montages
//! already playing, the montage blends in and out over its blend times and
//! blends out by itself before its end (`bEnableAutoBlendOut`), and it reports
//! `OnMontageStarted`, `OnMontageBlendedIn`, `OnMontageBlendingOut` and
//! `OnMontageEnded` (interrupted or not); notifies fire when playback passes
//! them and notify states begin and end with their window. With
//! `RootMotionFromMontagesOnly` (the default) a montage's root motion moves
//! the character in place of its velocity; while falling, gravity still
//! acts. Root motion sources override or add to the velocity for a duration
//! and leave a finish velocity behind.
//!
//! Observed in UE 5.8.4 (`conformance/unreal/probes/anim_montage.ues`,
//! `anim_rootmotion.ues`, `rootmotion_sources.ues`), where the documentation
//! is silent: montage positions, blend times and source times are single
//! precision and accumulate the frame's step; a montage advances in the frame
//! it is played; blends follow a cubic (`3a² - 2a³`) curve; the automatic blend
//! out starts once the time left is at most the blend out time (or the
//! position is within 1e-4 of the end) and then lasts only the time left; a
//! montage ends once its weight is at most 1e-5; an interrupted montage ends
//! its notify states at once and fires no more notifies; a notify fires when
//! the frame's span `(previous, current]` passes it, and a notify state is
//! active while its window overlaps that span; root motion is not scaled by
//! the blend weight and counts until the update after the montage stops; on
//! the ground only its horizontal part is used; root motion sources run while
//! their time is below their duration, lift a walking character off when
//! they push it up, and a move-to force stops at its target.

use std::collections::HashMap;
use std::rc::Rc;

use unrealrs_core::{Quat, Rotator, Vector};

use crate::gameplay::CharacterMovementComponent;
use crate::world::{ActorId, Component, World};

/// A notify or notify state on a sequence or montage (`FAnimNotifyEvent`).
#[derive(Clone, Debug, PartialEq)]
pub struct AnimNotifyDef {
    pub name: String,
    /// Seconds into the asset.
    pub time: f64,
    /// Seconds; 0 for a plain notify, more for a notify state.
    pub duration: f64,
}

/// A root bone key: where the root is, and how it is turned, at a time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RootKey {
    pub time: f64,
    pub location: Vector,
    pub rotation: Rotator,
}

/// `UAnimSequence` as timed data: its length, frame rate, root bone track
/// (keys interpolated linearly, sampled at the frame rate as Unreal stores
/// them) and notifies.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimSequence {
    pub name: String,
    /// Seconds.
    pub length: f64,
    /// Frames per second of the stored track.
    pub fps: f64,
    /// Whether montages take root motion from it (`bEnableRootMotion`).
    pub root_motion: bool,
    pub keys: Vec<RootKey>,
    pub notifies: Vec<AnimNotifyDef>,
}

impl AnimSequence {
    pub fn new(name: &str, length: f64) -> Self {
        Self {
            name: name.to_string(),
            length,
            fps: 30.0,
            root_motion: true,
            keys: Vec::new(),
            notifies: Vec::new(),
        }
    }

    /// The root's pose between the keys, linearly (rotators component by component).
    fn keyed_pose(&self, time: f64) -> (Vector, Rotator) {
        let (Some(first), Some(last)) = (self.keys.first(), self.keys.last()) else {
            return (Vector::ZERO, Rotator::ZERO);
        };
        if time <= first.time {
            return (first.location, first.rotation);
        }
        for pair in self.keys.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            if time <= b.time {
                let s = if b.time > a.time {
                    (time - a.time) / (b.time - a.time)
                } else {
                    1.0
                };
                let lerp = |x: f64, y: f64| x + (y - x) * s;
                return (
                    a.location + (b.location - a.location) * s,
                    Rotator::new(
                        lerp(a.rotation.pitch, b.rotation.pitch),
                        lerp(a.rotation.yaw, b.rotation.yaw),
                        lerp(a.rotation.roll, b.rotation.roll),
                    ),
                );
            }
        }
        (last.location, last.rotation)
    }

    /// The stored frames: the keyed pose at each multiple of 1/fps.
    fn frames(&self) -> Vec<(Vector, Quat)> {
        let count = ((self.length * self.fps).round() as usize).max(1);
        (0..=count)
            .map(|i| {
                let (l, r) = self.keyed_pose(i as f64 / self.fps);
                (l, r.quaternion())
            })
            .collect()
    }
}

/// A section of a montage (`FCompositeSection`).
#[derive(Clone, Debug, PartialEq)]
pub struct MontageSection {
    pub name: String,
    /// Seconds into the montage.
    pub start: f64,
    /// The section played after this one; none ends the montage.
    pub next: Option<String>,
}

/// `UAnimMontage` with one slot track playing one sequence.
#[derive(Clone, Debug)]
pub struct AnimMontage {
    pub name: String,
    pub sequence: Rc<AnimSequence>,
    /// Seconds (`BlendIn`, `BlendOut`).
    pub blend_in: f64,
    pub blend_out: f64,
    /// Seconds before the end the automatic blend out starts; negative: the
    /// blend out time (`BlendOutTriggerTime`).
    pub blend_out_trigger: f64,
    pub auto_blend_out: bool,
    /// `RateScale`.
    pub rate_scale: f64,
    pub sections: Vec<MontageSection>,
    pub notifies: Vec<AnimNotifyDef>,
    /// The sequence's root track, sampled once.
    frames: Vec<(Vector, Quat)>,
}

impl AnimMontage {
    /// A montage of `sequence` with Unreal's defaults: blends of 0.25 s, one
    /// section, `Default`, at the start.
    pub fn new(name: &str, sequence: Rc<AnimSequence>) -> Self {
        let frames = sequence.frames();
        Self {
            name: name.to_string(),
            sequence,
            blend_in: 0.25,
            blend_out: 0.25,
            blend_out_trigger: -1.0,
            auto_blend_out: true,
            rate_scale: 1.0,
            sections: vec![MontageSection {
                name: "Default".into(),
                start: 0.0,
                next: None,
            }],
            notifies: Vec::new(),
            frames,
        }
    }

    pub fn length(&self) -> f64 {
        self.sequence.length
    }

    /// Adds a section; the section just before it in time goes on to it
    /// unless it has a next section already (as `AddAnimCompositeSection`
    /// links sections in UE 5.8.4). The first one added replaces `Default`.
    pub fn add_section(&mut self, name: &str, start: f64, next: Option<Option<String>>) {
        if self.sections.len() == 1 && self.sections[0].name == "Default" {
            self.sections.clear();
        }
        let before = self
            .sections
            .iter()
            .enumerate()
            .filter(|(_, s)| s.start <= start)
            .max_by(|a, b| a.1.start.total_cmp(&b.1.start))
            .map(|(i, _)| i);
        if let Some(i) = before {
            if self.sections[i].next.is_none() {
                self.sections[i].next = Some(name.to_string());
            }
        }
        self.sections.push(MontageSection {
            name: name.to_string(),
            start,
            next: next.unwrap_or(None),
        });
        self.sections.sort_by(|a, b| a.start.total_cmp(&b.start));
    }

    fn section_index(&self, name: &str) -> Option<usize> {
        self.sections.iter().position(|s| s.name == name)
    }

    fn section_bounds(&self, i: usize) -> (f32, f32) {
        let end = self.sections.get(i + 1).map_or(self.length(), |s| s.start);
        (self.sections[i].start as f32, end as f32)
    }

    fn section_at(&self, position: f64) -> usize {
        self.sections
            .iter()
            .rposition(|s| s.start <= position)
            .unwrap_or(0)
    }

    /// Every notify the montage fires: its own and its sequence's.
    fn all_notifies(&self) -> impl Iterator<Item = &AnimNotifyDef> {
        self.notifies.iter().chain(self.sequence.notifies.iter())
    }

    /// The root's pose at a montage position.
    fn root_pose(&self, position: f64) -> (Vector, Quat) {
        let fps = self.sequence.fps;
        let last = self.frames.len() - 1;
        let at = (position * fps).clamp(0.0, last as f64);
        let i = (at.floor() as usize).min(last.saturating_sub(1));
        let s = at - i as f64;
        let (l0, q0) = self.frames[i];
        let (l1, q1) = self.frames[(i + 1).min(last)];
        (l0 + (l1 - l0) * s, nlerp(q0, q1, s))
    }

    /// The root's motion from one position to another, in the root's frame
    /// at the first: its move and its turn.
    fn root_motion(&self, from: f32, to: f32) -> (Vector, Quat) {
        let (l0, q0) = self.root_pose(from as f64);
        let (l1, q1) = self.root_pose(to as f64);
        let inv = q0.inverse();
        (inv.rotate_vector(l1 - l0), (inv * q1).normalized())
    }
}

/// Interpolates two rotations linearly, the shorter way, and normalises.
fn nlerp(a: Quat, b: Quat, s: f64) -> Quat {
    let dot = a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w;
    let b = if dot < 0.0 {
        Quat {
            x: -b.x,
            y: -b.y,
            z: -b.z,
            w: -b.w,
        }
    } else {
        b
    };
    Quat {
        x: a.x + (b.x - a.x) * s,
        y: a.y + (b.y - a.y) * s,
        z: a.z + (b.z - a.z) * s,
        w: a.w + (b.w - a.w) * s,
    }
    .normalized()
}

/// Sequences and montages defined so far, by name.
#[derive(Default)]
pub struct AnimLibrary {
    sequences: HashMap<String, Rc<AnimSequence>>,
    montages: HashMap<String, Rc<AnimMontage>>,
}

impl AnimLibrary {
    pub fn sequence(&self, name: &str) -> Option<Rc<AnimSequence>> {
        self.sequences.get(name).cloned()
    }
    pub fn montage(&self, name: &str) -> Option<Rc<AnimMontage>> {
        self.montages.get(name).cloned()
    }
    pub fn add_sequence(&mut self, sequence: AnimSequence) {
        self.sequences
            .insert(sequence.name.clone(), Rc::new(sequence));
    }
    pub fn add_montage(&mut self, montage: AnimMontage) {
        self.montages.insert(montage.name.clone(), Rc::new(montage));
    }
}

/// `ERootMotionMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootMotionMode {
    NoRootMotionExtraction,
    IgnoreRootMotion,
    RootMotionFromEverything,
    RootMotionFromMontagesOnly,
}

impl RootMotionMode {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "NoRootMotionExtraction" => Self::NoRootMotionExtraction,
            "IgnoreRootMotion" => Self::IgnoreRootMotion,
            "RootMotionFromEverything" => Self::RootMotionFromEverything,
            "RootMotionFromMontagesOnly" => Self::RootMotionFromMontagesOnly,
            _ => return None,
        })
    }

    fn moves(self) -> bool {
        matches!(
            self,
            Self::RootMotionFromEverything | Self::RootMotionFromMontagesOnly
        )
    }
}

/// A weight's blend toward 0 or 1 (`FAlphaBlend`, cubic), in single precision.
#[derive(Clone, Copy, Debug)]
struct Blend {
    weight: f32,
    begin: f32,
    desired: f32,
    time: f32,
    remaining: f32,
}

impl Blend {
    fn to(&mut self, desired: f32, time: f32) {
        self.begin = self.weight;
        self.desired = desired;
        self.time = time.max(0.0);
        self.remaining = self.time;
        if self.time <= 0.0 {
            self.weight = desired;
        }
    }

    /// Advances the blend; true when it reaches its target this step.
    fn advance(&mut self, dt: f32) -> bool {
        if self.weight == self.desired {
            return false;
        }
        self.remaining -= dt;
        let alpha = if self.time > 0.0 {
            (1.0 - self.remaining / self.time).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let curve = alpha * alpha * (3.0 - 2.0 * alpha);
        self.weight = if self.remaining <= 0.0 {
            self.desired
        } else {
            self.begin + (self.desired - self.begin) * curve
        };
        self.weight == self.desired
    }
}

/// Weights at or below this count as none (`ZERO_ANIMWEIGHT_THRESH`).
const ZERO_WEIGHT: f32 = 0.00001;
/// A montage this near its end (s) blends out automatically, whatever its
/// blend out time (UE 5.8.4, `anim_montage.ues` `L`: with no blend out, the
/// blend out starts 3e-7 s before the end; fitted).
const END_TOLERANCE: f32 = 1e-4;
/// Where a montage that does not blend out stops, short of its end (UE 5.8.4,
/// `anim_montage.ues` `H`: 0.99995 of a 1 s montage).
const HOLD_SHORT_OF_END: f32 = 5e-5;

/// A montage playing on an anim instance (`FAnimMontageInstance`).
#[derive(Clone, Debug)]
struct MontageInstance {
    montage: Rc<AnimMontage>,
    position: f32,
    play_rate: f32,
    playing: bool,
    blend: Blend,
    blending_in: bool,
    /// Stopped by `Montage_Stop` or another montage: no more notifies.
    interrupted: bool,
    /// Whether it had been stopped by the end of the last update: it may end
    /// in this one.
    stopped_before: bool,
    section: usize,
    /// Each section's next section, as `Montage_SetNextSection` left them.
    next: Vec<Option<usize>>,
    /// The indices (into `all_notifies`) of the notify states now active.
    active_states: Vec<usize>,
}

impl MontageInstance {
    fn stopped(&self) -> bool {
        self.blend.desired == 0.0
    }

    fn rate(&self) -> f32 {
        self.play_rate * self.montage.rate_scale as f32
    }

    /// Seconds of playback left before the montage ends, following the
    /// sections' links; none if they loop.
    fn time_left(&self) -> Option<(f32, f32)> {
        let rate = self.rate();
        if rate == 0.0 {
            return None;
        }
        let m = &self.montage;
        let left = if rate > 0.0 {
            let mut left = m.section_bounds(self.section).1 - self.position;
            let mut seen = vec![self.section];
            let mut at = self.next[self.section];
            while let Some(i) = at {
                if seen.contains(&i) {
                    return None;
                }
                seen.push(i);
                let (s, e) = m.section_bounds(i);
                left += e - s;
                at = self.next[i];
            }
            left
        } else {
            self.position
        };
        Some((left / rate.abs(), left))
    }
}

/// A character's anim instance (`UAnimInstance` with a `DefaultSlot` in its
/// graph): the montages playing, and how root motion is taken.
pub struct AnimInstanceComponent {
    pub root_motion_mode: RootMotionMode,
    montages: Vec<MontageInstance>,
}

impl Default for AnimInstanceComponent {
    fn default() -> Self {
        Self {
            root_motion_mode: RootMotionMode::RootMotionFromMontagesOnly,
            montages: Vec::new(),
        }
    }
}

impl Component for AnimInstanceComponent {
    fn type_name(&self) -> &'static str {
        "AnimInstanceComponent"
    }
}

impl AnimInstanceComponent {
    /// The montages now showing: each one's sequence name, position in
    /// seconds and blend weight, oldest first (for a skeleton's pose).
    pub fn montage_poses(&self) -> Vec<(String, f64, f64)> {
        self.montages
            .iter()
            .filter(|m| m.blend.weight > 0.0)
            .map(|m| {
                (
                    m.montage.sequence.name.clone(),
                    f64::from(m.position),
                    f64::from(m.blend.weight),
                )
            })
            .collect()
    }

    /// The montage most recently played that has not ended, its position
    /// and weight.
    pub fn current(&self) -> Option<(&str, f64, f64)> {
        self.montages.last().map(|m| {
            (
                m.montage.name.as_str(),
                m.position as f64,
                m.blend.weight as f64,
            )
        })
    }

    /// The montage instances for `montage`, or all.
    fn matching<'a>(
        &'a mut self,
        montage: Option<&'a str>,
    ) -> impl Iterator<Item = &'a mut MontageInstance> {
        self.montages
            .iter_mut()
            .filter(move |m| montage.is_none_or(|n| m.montage.name == n))
    }
}

fn event(world: &mut World, owner: ActorId, text: String) {
    let name = world.actor_name(owner);
    world.log(text.replacen("{}", &name, 1));
}

fn stop_instance(
    world: &mut World,
    owner: ActorId,
    m: &mut MontageInstance,
    blend_time: f32,
    interrupted: bool,
) {
    if m.stopped() {
        return;
    }
    m.blend.to(0.0, blend_time);
    m.blending_in = false;
    let how = if interrupted {
        "Interrupted"
    } else {
        "Completed"
    };
    event(
        world,
        owner,
        format!("MontageBlendingOut {{}} {} {how}", m.montage.name),
    );
    if interrupted {
        m.interrupted = true;
        let notifies: Vec<AnimNotifyDef> = m.montage.all_notifies().cloned().collect();
        for i in std::mem::take(&mut m.active_states) {
            event(
                world,
                owner,
                format!("AnimNotifyEnd {{}} {}", notifies[i].name),
            );
        }
    }
}

/// `Montage_Play`: plays `montage` from `start` seconds (in `section` if
/// given) at `rate`, stopping the montages playing (they blend out over this
/// one's blend in, interrupted).
pub fn play_montage(
    world: &mut World,
    owner: ActorId,
    montage: Rc<AnimMontage>,
    rate: f64,
    start: f64,
    section: Option<&str>,
) -> Result<(), String> {
    let Some(mut anim) = take_anim(world, owner)? else {
        return Err(format!(
            "'{}' has no anim instance (spawn it with anim=true)",
            world.actor_name(owner)
        ));
    };
    for m in anim.montages.iter_mut() {
        stop_instance(world, owner, m, montage.blend_in as f32, true);
    }
    let mut position = start as f32;
    let mut section_index = montage.section_at(start);
    if let Some(name) = section {
        let i = montage
            .section_index(name)
            .ok_or_else(|| format!("montage '{}' has no section '{name}'", montage.name))?;
        section_index = i;
        position = montage.sections[i].start as f32;
    }
    let next = montage
        .sections
        .iter()
        .map(|s| s.next.as_deref().and_then(|n| montage.section_index(n)))
        .collect();
    let mut blend = Blend {
        weight: 0.0,
        begin: 0.0,
        desired: 0.0,
        time: 0.0,
        remaining: 0.0,
    };
    blend.to(1.0, montage.blend_in as f32);
    let instant = blend.weight == 1.0;
    let name = montage.name.clone();
    anim.montages.push(MontageInstance {
        montage,
        position,
        play_rate: rate as f32,
        playing: true,
        blend,
        blending_in: !instant,
        interrupted: false,
        stopped_before: false,
        section: section_index,
        next,
        active_states: Vec::new(),
    });
    event(world, owner, format!("MontageStarted {{}} {name}"));
    if instant {
        event(world, owner, format!("MontageBlendedIn {{}} {name}"));
    }
    put_anim(world, owner, anim);
    Ok(())
}

/// `Montage_Stop`: blends out `montage` (or every montage) over `blend_out`
/// seconds, or each montage's own blend out time.
pub fn stop_montage(
    world: &mut World,
    owner: ActorId,
    blend_out: Option<f64>,
    montage: Option<&str>,
) {
    let Ok(Some(mut anim)) = take_anim(world, owner) else {
        return;
    };
    for m in anim.matching(montage) {
        let time = blend_out.unwrap_or(m.montage.blend_out) as f32;
        stop_instance(world, owner, m, time, true);
    }
    put_anim(world, owner, anim);
}

/// `Montage_JumpToSection`.
pub fn jump_to_section(
    world: &mut World,
    owner: ActorId,
    section: &str,
    montage: Option<&str>,
) -> Result<(), String> {
    let anim = world
        .component_mut::<AnimInstanceComponent>(owner)
        .ok_or("no anim instance")?;
    for m in anim.matching(montage).filter(|m| !m.stopped()) {
        let i = m
            .montage
            .section_index(section)
            .ok_or_else(|| format!("montage '{}' has no section '{section}'", m.montage.name))?;
        m.section = i;
        let (start, end) = m.montage.section_bounds(i);
        m.position = if m.rate() < 0.0 { end } else { start };
        m.playing = true;
    }
    Ok(())
}

/// `Montage_SetNextSection`.
pub fn set_next_section(
    world: &mut World,
    owner: ActorId,
    section: &str,
    next: &str,
    montage: Option<&str>,
) -> Result<(), String> {
    let anim = world
        .component_mut::<AnimInstanceComponent>(owner)
        .ok_or("no anim instance")?;
    for m in anim.matching(montage).filter(|m| !m.stopped()) {
        let from = m
            .montage
            .section_index(section)
            .ok_or_else(|| format!("montage '{}' has no section '{section}'", m.montage.name))?;
        m.next[from] = m.montage.section_index(next);
    }
    Ok(())
}

/// `Montage_SetPlayRate`.
pub fn set_play_rate(
    world: &mut World,
    owner: ActorId,
    rate: f64,
    montage: Option<&str>,
) -> Result<(), String> {
    let anim = world
        .component_mut::<AnimInstanceComponent>(owner)
        .ok_or("no anim instance")?;
    for m in anim.matching(montage) {
        m.play_rate = rate as f32;
    }
    Ok(())
}

fn take_anim(world: &mut World, owner: ActorId) -> Result<Option<AnimInstanceComponent>, String> {
    Ok(world
        .component_mut::<AnimInstanceComponent>(owner)
        .map(std::mem::take))
}

fn put_anim(world: &mut World, owner: ActorId, anim: AnimInstanceComponent) {
    if let Some(slot) = world.component_mut::<AnimInstanceComponent>(owner) {
        *slot = anim;
    }
}

/// Advances a montage's position by `delta` through its sections: the spans
/// played (one more each time it moves on to another section) and whether
/// it reached its end.
fn advance_position(m: &mut MontageInstance, delta: f32) -> (Vec<(f32, f32)>, bool) {
    let montage = m.montage.clone();
    let mut spans = Vec::new();
    let mut delta = delta;
    for _ in 0..64 {
        let (start, end) = montage.section_bounds(m.section);
        let to = m.position + delta;
        if delta >= 0.0 {
            if to < end {
                spans.push((m.position, to));
                m.position = to;
                return (spans, false);
            }
            spans.push((m.position, end));
            match m.next[m.section] {
                Some(n) => {
                    delta = to - end;
                    m.section = n;
                    m.position = montage.sections[n].start as f32;
                }
                None => {
                    m.position = end;
                    return (spans, true);
                }
            }
        } else {
            if to > start {
                spans.push((m.position, to));
                m.position = to;
                return (spans, false);
            }
            spans.push((m.position, start));
            if m.section == 0 {
                m.position = start;
                return (spans, true);
            }
            delta = to - start;
            m.section -= 1;
            m.position = montage.section_bounds(m.section).1;
        }
        if delta == 0.0 {
            return (spans, false);
        }
    }
    (spans, false)
}

/// Whether a notify at `time` fires in the span `from..to` of a frame.
fn passes(from: f32, to: f32, time: f32) -> bool {
    if from <= to {
        from < time && time <= to
    } else {
        to <= time && time < from
    }
}

/// Whether a notify state's window `start..end` overlaps a frame's span.
fn overlaps(from: f32, to: f32, start: f32, end: f32) -> bool {
    if from <= to {
        start <= to && end > from
    } else {
        start < from && end >= to
    }
}

/// Root motion taken this frame: the move, in the actor's frame, and the turn.
pub(crate) type RootMotion = (Vector, Quat);

/// Updates a character's montages by `dt` (blends, positions, notifies,
/// automatic blend out, ending), reporting their events; returns the root
/// motion to move the character by, if its root motion mode takes any.
pub(crate) fn update(world: &mut World, owner: ActorId, dt: f64) -> Option<RootMotion> {
    let mut anim = take_anim(world, owner).ok().flatten()?;
    let dt32 = dt as f32;
    let mut root: Option<RootMotion> = None;
    let mut montages = std::mem::take(&mut anim.montages);
    let mut ending = Vec::with_capacity(montages.len());
    for m in montages.iter_mut() {
        let was_stopped = m.stopped();
        // Blending.
        let blended = m.blend.advance(dt32);
        if blended && m.blend.desired == 0.0 {
            ending.push(true);
        } else {
            ending.push(m.stopped_before);
        }
        if blended && m.blending_in && m.blend.desired == 1.0 {
            m.blending_in = false;
            event(
                world,
                owner,
                format!("MontageBlendedIn {{}} {}", m.montage.name),
            );
        }
        if !m.playing {
            continue;
        }
        let i = ending.len() - 1;
        // Playing.
        let delta = dt32 * m.rate();
        let (spans, reached_end) = advance_position(m, delta);
        if anim.root_motion_mode.moves() && m.montage.sequence.root_motion && !was_stopped {
            let mut total = (Vector::ZERO, Quat::IDENTITY);
            for &(a, b) in &spans {
                let (t, q) = m.montage.root_motion(a, b);
                total = (
                    total.0 + total.1.rotate_vector(t),
                    (total.1 * q).normalized(),
                );
            }
            root = Some(total);
        }
        if !m.interrupted {
            let notifies: Vec<AnimNotifyDef> = m.montage.all_notifies().cloned().collect();
            let mut now = Vec::new();
            for (i, n) in notifies.iter().enumerate() {
                let start = n.time as f32;
                if n.duration > 0.0 {
                    let end = (n.time + n.duration) as f32;
                    if spans.iter().any(|&(a, b)| overlaps(a, b, start, end)) {
                        now.push(i);
                    }
                } else if spans.iter().any(|&(a, b)| passes(a, b, start)) {
                    event(world, owner, format!("AnimNotify {{}} {}", n.name));
                }
            }
            for &i in &m.active_states {
                if !now.contains(&i) {
                    event(
                        world,
                        owner,
                        format!("AnimNotifyEnd {{}} {}", notifies[i].name),
                    );
                }
            }
            for &i in &now {
                if !m.active_states.contains(&i) {
                    event(
                        world,
                        owner,
                        format!("AnimNotifyBegin {{}} {}", notifies[i].name),
                    );
                }
            }
            m.active_states = now;
        }
        if reached_end && !m.montage.auto_blend_out {
            m.playing = false;
            m.position += if delta >= 0.0 {
                -HOLD_SHORT_OF_END
            } else {
                HOLD_SHORT_OF_END
            };
        }
        // The automatic blend out, lasting only the time left.
        if m.montage.auto_blend_out && !m.stopped() {
            let trigger = if m.montage.blend_out_trigger >= 0.0 {
                m.montage.blend_out_trigger
            } else {
                m.montage.blend_out
            } as f32;
            if let Some((time, left)) = m.time_left() {
                if reached_end || time <= trigger || left < END_TOLERANCE {
                    let blend = (m.montage.blend_out as f32).min(time);
                    stop_instance(
                        world,
                        owner,
                        m,
                        if reached_end { 0.0 } else { blend },
                        false,
                    );
                    // Stopped at its end, it ends at once; else at the next
                    // update at the soonest (UE 5.8.4, `anim_montage.ues`
                    // `L`).
                    ending[i] = reached_end;
                }
            }
        }
    }
    // Ending.
    let mut kept = Vec::new();
    for (mut m, may_end) in montages.into_iter().zip(ending) {
        if m.stopped() && m.blend.weight <= ZERO_WEIGHT && may_end {
            let notifies: Vec<AnimNotifyDef> = m.montage.all_notifies().cloned().collect();
            for i in std::mem::take(&mut m.active_states) {
                event(
                    world,
                    owner,
                    format!("AnimNotifyEnd {{}} {}", notifies[i].name),
                );
            }
            let how = if m.interrupted {
                "Interrupted"
            } else {
                "Completed"
            };
            event(
                world,
                owner,
                format!("MontageEnded {{}} {} {how}", m.montage.name),
            );
        } else {
            m.stopped_before = m.stopped();
            kept.push(m);
        }
    }
    // Montages played by notifies' handlers would go here; none exist.
    kept.append(&mut anim.montages);
    anim.montages = kept;
    put_anim(world, owner, anim);
    root
}

/// What a root motion source does (`FRootMotionSource_*`).
#[derive(Clone, Debug, PartialEq)]
pub enum RootMotionKind {
    /// A constant velocity, cm/s (`FRootMotionSource_ConstantForce::Force`).
    ConstantForce(Vector),
    /// To a location from where the character was when the source was
    /// applied, in a straight line over the duration (`MoveToForce`).
    /// `restrict_speed` (`bRestrictSpeedToExpected`) caps its speed at the
    /// path's (documented; not seen to matter in `rootmotion_sources.ues`).
    MoveToForce {
        start: Vector,
        target: Vector,
        restrict_speed: bool,
    },
    /// Along `rotation`'s forward axis by `distance`, rising `height` at
    /// the half way point on a parabola (`JumpForce`).
    JumpForce {
        rotation: Rotator,
        distance: f64,
        height: f64,
    },
}

/// `ERootMotionFinishVelocityMode` and its settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FinishVelocity {
    MaintainLastRootMotionVelocity,
    SetVelocity(Vector),
    ClampVelocity(f64),
}

/// A root motion source applied to a character
/// (`UCharacterMovementComponent::ApplyRootMotionSource`).
#[derive(Clone, Debug, PartialEq)]
pub struct RootMotionSource {
    pub name: String,
    pub kind: RootMotionKind,
    /// Seconds.
    pub duration: f64,
    /// Adds to the velocity rather than replacing it (`Additive`).
    pub additive: bool,
    /// Leaves the vertical velocity to gravity (`IgnoreZAccumulate`).
    pub ignore_z: bool,
    pub finish: FinishVelocity,
    /// Seconds run, in single precision.
    time: f32,
    /// The velocity it gave last frame.
    last: Vector,
}

impl RootMotionSource {
    pub fn new(name: &str, kind: RootMotionKind, duration: f64) -> Self {
        Self {
            name: name.to_string(),
            kind,
            duration,
            additive: false,
            ignore_z: false,
            finish: FinishVelocity::MaintainLastRootMotionVelocity,
            time: 0.0,
            last: Vector::ZERO,
        }
    }

    /// The velocity it gives this frame, for a character at `location`: a
    /// jump force's path's progress over the frame, a move-to force's way
    /// from where the character is to where the path is at the end of the
    /// frame (so a character held back by a wall keeps pressing into it).
    /// Paths are not clamped at their end, but a move-to force's last frame
    /// only runs on to 1e-4 s past its duration (UE 5.8.4,
    /// `rootmotion_sources.ues` `S9`, `S10`: 0.04 cm past the target of a 400
    /// cm move; `S11`: held back, it hits the wall in that frame too; `S12`:
    /// a jump force's last frame a whole frame's worth).
    fn velocity(&self, location: Vector, dt: f64) -> Vector {
        let t0 = self.time as f64;
        let mut t1 = (self.time + dt as f32) as f64;
        if let RootMotionKind::MoveToForce { .. } = self.kind {
            t1 = t1.min((self.duration as f32 + 1e-4) as f64);
        }
        let (f0, f1) = (t0 / self.duration, t1 / self.duration);
        match &self.kind {
            RootMotionKind::ConstantForce(force) => *force,
            RootMotionKind::MoveToForce {
                start,
                target,
                restrict_speed,
            } => {
                let v = (*start + (*target - *start) * f1 - location) / dt;
                let expected = Vector::dist(*start, *target) / self.duration;
                if *restrict_speed && v.size() > expected && v.size() > 0.0 {
                    v * (expected / v.size())
                } else {
                    v
                }
            }
            RootMotionKind::JumpForce {
                rotation,
                distance,
                height,
            } => {
                let path = |f: f64| Vector::new(distance * f, 0.0, height * 4.0 * f * (1.0 - f));
                rotation.quaternion().rotate_vector(path(f1) - path(f0)) / dt
            }
        }
    }

    /// Whether it keeps the vertical velocity it gives, rather than gravity's.
    pub(crate) fn sets_z(&self) -> bool {
        !self.additive && !self.ignore_z
    }
}

/// This frame's root motion from sources, for the movement: the velocity
/// that replaces the character's (and whether its vertical part does), and
/// the velocity added to it.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SourceMotion {
    pub(crate) velocity: Option<Vector>,
    pub(crate) sets_z: bool,
    pub(crate) added: Vector,
}

/// Runs a character's root motion sources for a frame: ends those whose
/// time is up (leaving their finish velocity in `velocity`) and returns what
/// the rest give.
pub(crate) fn prepare_sources(
    sources: &mut Vec<RootMotionSource>,
    velocity: &mut Vector,
    location: Vector,
    dt: f64,
) -> SourceMotion {
    let mut motion = SourceMotion::default();
    sources.retain(|s| {
        if (s.time as f64) < s.duration {
            return true;
        }
        match s.finish {
            FinishVelocity::MaintainLastRootMotionVelocity => {
                if s.additive {
                    *velocity = *velocity + s.last;
                }
            }
            FinishVelocity::SetVelocity(v) => *velocity = v,
            FinishVelocity::ClampVelocity(c) => {
                if velocity.size() > c {
                    let z = velocity.z;
                    *velocity = *velocity * (c / velocity.size());
                    if z < 0.0 {
                        velocity.z = z;
                    }
                }
            }
        }
        false
    });
    for s in sources.iter_mut() {
        let v = s.velocity(location, dt);
        s.last = v;
        if s.additive {
            motion.added = motion.added + v;
        } else {
            motion.velocity = Some(v);
            motion.sets_z = s.sets_z();
        }
        s.time += dt as f32;
    }
    motion
}

/// `ApplyRootMotionSource` on a character.
pub fn apply_root_motion_source(
    world: &mut World,
    owner: ActorId,
    source: RootMotionSource,
) -> Result<(), String> {
    let movement = world
        .component_mut::<CharacterMovementComponent>(owner)
        .ok_or("root motion sources need a character (walk=)")?;
    movement.root_motion_sources.push(source);
    Ok(())
}

fn number(key: &str, value: &str) -> Result<f64, String> {
    value
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or_else(|| format!("{key}: expected a number, got '{value}'"))
}

fn flag(key: &str, value: &str) -> Result<bool, String> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("{key}: expected true or false, got '{value}'")),
    }
}

fn vector(key: &str, value: &str) -> Result<Vector, String> {
    Vector::parse(value).ok_or_else(|| format!("{key}: expected x,y,z, got '{value}'"))
}

fn montage_arg<'a>(pairs: &[(&str, &'a str)]) -> Result<Option<&'a str>, String> {
    let mut out = None;
    for &(k, v) in pairs {
        match k {
            "montage" => out = Some(v),
            "blendout" => {}
            _ => return Err(format!("unknown setting '{k}'")),
        }
    }
    Ok(out)
}

/// The scene script's animation commands: `animseq`, `animkey`,
/// `animnotify`, `montage`, `section`, `playmontage`, `stopmontage`,
/// `jumpsection`, `nextsection`, `montagerate` and `rootmotion`.
pub fn command(
    library: &mut AnimLibrary,
    world: &mut World,
    command: &str,
    positional: &[&str],
    pairs: &[(&str, &str)],
) -> Result<(), String> {
    let find = |world: &World, name: &str| {
        world
            .find_actor(name)
            .ok_or_else(|| format!("no actor named '{name}'"))
    };
    match (command, positional) {
        ("animseq", [name]) => {
            let mut seq = AnimSequence::new(name, 1.0);
            for &(k, v) in pairs {
                match k {
                    "length" => seq.length = number(k, v)?,
                    "fps" => seq.fps = number(k, v)?,
                    "rootmotion" => seq.root_motion = flag(k, v)?,
                    _ => return Err(format!("animseq: unknown setting '{k}'")),
                }
            }
            if seq.length <= 0.0 || seq.fps <= 0.0 {
                return Err("animseq: length and fps must be positive".into());
            }
            library.add_sequence(seq);
        }
        ("animkey", [name, time]) => {
            let mut key = RootKey {
                time: number("time", time)?,
                location: Vector::ZERO,
                rotation: Rotator::ZERO,
            };
            for &(k, v) in pairs {
                match k {
                    "loc" => key.location = vector(k, v)?,
                    "rot" => {
                        let r = vector(k, v)?;
                        key.rotation = Rotator::new(r.x, r.y, r.z);
                    }
                    _ => return Err(format!("animkey: unknown setting '{k}'")),
                }
            }
            let seq = sequence_mut(library, name)?;
            seq.keys.push(key);
            seq.keys.sort_by(|a, b| a.time.total_cmp(&b.time));
        }
        ("animnotify", [asset, name, time]) => {
            let mut notify = AnimNotifyDef {
                name: name.to_string(),
                time: number("time", time)?,
                duration: 0.0,
            };
            for &(k, v) in pairs {
                match k {
                    "duration" => notify.duration = number(k, v)?,
                    _ => return Err(format!("animnotify: unknown setting '{k}'")),
                }
            }
            if library.sequences.contains_key(*asset) {
                sequence_mut(library, asset)?.notifies.push(notify);
            } else if let Some(m) = library.montages.get_mut(*asset) {
                Rc::make_mut(m).notifies.push(notify);
            } else {
                return Err(format!("animnotify: no sequence or montage '{asset}'"));
            }
        }
        ("montage", [name, seq]) => {
            let sequence = library
                .sequence(seq)
                .ok_or_else(|| format!("montage: no sequence '{seq}'"))?;
            let mut montage = AnimMontage::new(name, sequence);
            for &(k, v) in pairs {
                match k {
                    "blendin" => montage.blend_in = number(k, v)?,
                    "blendout" => montage.blend_out = number(k, v)?,
                    "rate" => montage.rate_scale = number(k, v)?,
                    "blendouttrigger" => montage.blend_out_trigger = number(k, v)?,
                    "autoblendout" => montage.auto_blend_out = flag(k, v)?,
                    _ => return Err(format!("montage: unknown setting '{k}'")),
                }
            }
            library.add_montage(montage);
        }
        ("section", [montage, name, time]) => {
            let start = number("time", time)?;
            let mut next = None;
            for &(k, v) in pairs {
                match k {
                    "next" => next = Some((v != "None").then(|| v.to_string())),
                    _ => return Err(format!("section: unknown setting '{k}'")),
                }
            }
            let m = library
                .montages
                .get_mut(*montage)
                .ok_or_else(|| format!("section: no montage '{montage}'"))?;
            Rc::make_mut(m).add_section(name, start, next);
        }
        ("playmontage", [pawn, montage]) => {
            let id = find(world, pawn)?;
            let m = library
                .montage(montage)
                .ok_or_else(|| format!("playmontage: no montage '{montage}'"))?;
            let (mut rate, mut start, mut section) = (1.0, 0.0, None);
            for &(k, v) in pairs {
                match k {
                    "rate" => rate = number(k, v)?,
                    "start" => start = number(k, v)?,
                    "section" => section = Some(v),
                    _ => return Err(format!("playmontage: unknown setting '{k}'")),
                }
            }
            play_montage(world, id, m, rate, start, section)?;
        }
        ("stopmontage", [pawn]) => {
            let id = find(world, pawn)?;
            let montage = montage_arg(pairs)?;
            let blend = pairs
                .iter()
                .find(|(k, _)| *k == "blendout")
                .map(|(k, v)| number(k, v))
                .transpose()?;
            stop_montage(world, id, blend, montage);
        }
        ("jumpsection", [pawn, section]) => {
            let id = find(world, pawn)?;
            jump_to_section(world, id, section, montage_arg(pairs)?)?;
        }
        ("nextsection", [pawn, section, next]) => {
            let id = find(world, pawn)?;
            set_next_section(world, id, section, next, montage_arg(pairs)?)?;
        }
        ("montagerate", [pawn, rate]) => {
            let id = find(world, pawn)?;
            set_play_rate(world, id, number("rate", rate)?, montage_arg(pairs)?)?;
        }
        ("rootmotion", [pawn, kind]) => {
            let id = find(world, pawn)?;
            let source = root_motion_source(world.location(id), kind, pairs)?;
            apply_root_motion_source(world, id, source)?;
        }
        _ => {
            return Err(format!(
                "{command}: wrong arguments (see the script reference)"
            ))
        }
    }
    Ok(())
}

fn sequence_mut<'a>(
    library: &'a mut AnimLibrary,
    name: &str,
) -> Result<&'a mut AnimSequence, String> {
    let seq = library
        .sequences
        .get_mut(name)
        .ok_or_else(|| format!("no sequence '{name}'"))?;
    // A montage made from it has sampled it already, as Unreal builds the
    // sequence when it is first used.
    Rc::get_mut(seq).ok_or_else(|| format!("sequence '{name}' is already used by a montage"))
}

fn root_motion_source(
    location: Vector,
    kind: &str,
    pairs: &[(&str, &str)],
) -> Result<RootMotionSource, String> {
    let get = |key: &str| pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    let kind_value = match kind {
        "constantforce" => RootMotionKind::ConstantForce(vector(
            "force",
            get("force").ok_or("constantforce: needs force=x,y,z")?,
        )?),
        "movetoforce" => RootMotionKind::MoveToForce {
            start: location,
            target: vector(
                "target",
                get("target").ok_or("movetoforce: needs target=x,y,z")?,
            )?,
            restrict_speed: get("restrict")
                .map(|v| flag("restrict", v))
                .transpose()?
                .unwrap_or(false),
        },
        "jumpforce" => {
            let r = get("rot")
                .map(|v| vector("rot", v))
                .transpose()?
                .unwrap_or(Vector::ZERO);
            RootMotionKind::JumpForce {
                rotation: Rotator::new(r.x, r.y, r.z),
                distance: get("distance")
                    .map(|v| number("distance", v))
                    .transpose()?
                    .unwrap_or(0.0),
                height: get("height")
                    .map(|v| number("height", v))
                    .transpose()?
                    .unwrap_or(0.0),
            }
        }
        _ => return Err(format!("rootmotion: unknown source '{kind}'")),
    };
    let mut source = RootMotionSource::new(kind, kind_value, 1.0);
    let mut finish_mode = "maintain";
    let (mut finish_velocity, mut clamp) = (Vector::ZERO, 0.0);
    for &(k, v) in pairs {
        match k {
            "force" | "target" | "restrict" | "rot" | "distance" | "height" | "notimeout"
            | "liftoff" | "partialend" | "priority" => {}
            "duration" => source.duration = number(k, v)?,
            "name" => source.name = v.to_string(),
            "additive" => source.additive = flag(k, v)?,
            "ignorez" => source.ignore_z = flag(k, v)?,
            "finish" => finish_mode = v,
            "finishvel" => finish_velocity = vector(k, v)?,
            "clamp" => clamp = number(k, v)?,
            _ => return Err(format!("rootmotion: unknown setting '{k}'")),
        }
    }
    source.finish = match finish_mode {
        "maintain" => FinishVelocity::MaintainLastRootMotionVelocity,
        "set" => FinishVelocity::SetVelocity(finish_velocity),
        "clamp" => FinishVelocity::ClampVelocity(clamp),
        _ => return Err(format!("rootmotion: unknown finish '{finish_mode}'")),
    };
    if source.duration <= 0.0 {
        return Err("rootmotion: duration must be positive".into());
    }
    Ok(source)
}
