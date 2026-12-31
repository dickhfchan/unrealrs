//! AI perception: `UAIPerceptionComponent` with sight (`UAISenseConfig_Sight`),
//! hearing (`UAISenseConfig_Hearing`, `UAISense_Hearing::ReportNoiseEvent`),
//! damage (`UAISense_Damage::ReportDamageEvent`) and touch
//! (`UAISense_Touch::ReportTouchEvent`), reporting `OnTargetPerceptionUpdated`
//! as `TargetPerceptionUpdated <Listener> <Target> <Sense> <Sensed|Lost>`
//! events; teams (`FGenericTeamId`) and `DetectionByAffiliation`.
//!
//! Clean-room: from Unreal's public documentation (AI Perception, the
//! `UAISenseConfig_*` API reference and their defaults in the engine's
//! `BaseGame.ini`, `FGenericTeamId`), not its source. Documented: sight sees
//! pawns within `SightRadius`, keeps seeing them out to `LoseSightRadius`,
//! inside `PeripheralVisionAngleDegrees` either side of where the controller
//! looks, with a clear line of sight; `AutoSuccessRangeFromLastSeenLocation`
//! keeps a target seen, without a trace, while it is that near where it was
//! last seen; a stimulus is forgotten `MaxAge` seconds after it was last
//! sensed (0: never). Hearing senses a reported noise within `HearingRange`;
//! damage and touch sense the actor named in their reports. A sense detects
//! only the attitudes its affiliation filter allows; by default a team is
//! friendly to itself and hostile to every other.
//!
//! Observed in UE 5.8.4 (`conformance/unreal/probes/ai_sight.ues`,
//! `ai_sight_many.ues`, `ai_sight_slicing.ues`, `ai_teams.ues`,
//! `ai_damage_sense.ues`), where the documentation is silent: sight looks from
//! the pawn's eyes (64 cm up) along the control rotation, measures distance
//! and angle in 3D to the target's location, and pawns do not block it; it
//! makes at most six traces a frame for all listeners together, in an order
//! fitted to the recording (see [`MAX_TRACES_PER_TICK`]); a lost stimulus
//! keeps the last seen location; stimuli age in 0.3 s steps; a heard noise
//! stays sensed until `MaxAge` forgets it (`Lost`), and is heard one frame
//! after it is reported, damage and touch in the frame they are reported;
//! `loudness` scales `HearingRange`. NoTeam is a team like any other to the
//! attitude solver, and a pawn without a team of its own is neutral to sight
//! and of NoTeam to hearing and touch.

use unrealrs_core::{Rotator, Vector};

use crate::ai::{AIControllerComponent, BASE_EYE_HEIGHT};
use crate::gameplay::CharacterMovementComponent;
use crate::world::{ActorId, Component, TickGroup, World};

/// A sense (`UAISense_Sight`, `UAISense_Hearing`, `UAISense_Damage`, `UAISense_Touch`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sense {
    Sight,
    Hearing,
    Damage,
    Touch,
}

impl Sense {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Sense::Sight => "Sight",
            Sense::Hearing => "Hearing",
            Sense::Damage => "Damage",
            Sense::Touch => "Touch",
        }
    }
}

/// A team (`FGenericTeamId`): AI controllers have one (`team <Pawn> <id>`),
/// and so do pawns whose class has one of its own ([`TeamAgentComponent`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TeamId(pub u8);

impl TeamId {
    /// `FGenericTeamId::NoTeam`.
    pub const NO_TEAM: TeamId = TeamId(255);
}

impl Default for TeamId {
    fn default() -> Self {
        Self::NO_TEAM
    }
}

/// How a listener regards a target (`ETeamAttitude`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attitude {
    Friendly,
    Neutral,
    Hostile,
}

/// The default attitude between two teams (`FGenericTeamId`'s default
/// solver, as documented): the same team is friendly, any other hostile.
/// NoTeam is a team like the others here (UE 5.8.4, `ai_teams.ues`: a
/// listener on team 1 hears a noise from a pawn without a team as an
/// enemy's).
pub fn team_attitude(a: TeamId, b: TeamId) -> Attitude {
    if a == b {
        Attitude::Friendly
    } else {
        Attitude::Hostile
    }
}

/// A pawn class with a team of its own (`IGenericTeamAgentInterface` on the
/// pawn; `spawn Pawn ... team=<id>`). Sight and touch judge a target by the
/// team of the target actor itself: a pawn without one is neutral to every
/// listener, whatever its controller's team (UE 5.8.4, `ai_teams.ues`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TeamAgentComponent {
    pub team: TeamId,
}

impl Component for TeamAgentComponent {
    fn type_name(&self) -> &'static str {
        "TeamAgentComponent"
    }
}

/// Which attitudes a sense detects (`FAISenseAffiliationFilter`). The
/// scene script and the recorder detect all three unless told otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Affiliation {
    pub enemies: bool,
    pub neutrals: bool,
    pub friendlies: bool,
}

impl Default for Affiliation {
    fn default() -> Self {
        Self {
            enemies: true,
            neutrals: true,
            friendlies: true,
        }
    }
}

impl Affiliation {
    /// Whether a target of this attitude is detected.
    pub fn detects(self, attitude: Attitude) -> bool {
        match attitude {
            Attitude::Friendly => self.friendlies,
            Attitude::Neutral => self.neutrals,
            Attitude::Hostile => self.enemies,
        }
    }
}

/// A listener's team: its AI controller's (`GetGenericTeamId`).
pub fn listener_team(world: &World, listener: ActorId) -> TeamId {
    world
        .component::<AIControllerComponent>(listener)
        .map_or(TeamId::NO_TEAM, |c| c.team)
}

/// The team an actor has itself, if its class has one ([`TeamAgentComponent`]).
pub fn actor_team(world: &World, actor: ActorId) -> Option<TeamId> {
    world.component::<TeamAgentComponent>(actor).map(|t| t.team)
}

/// How `listener` regards `target` for sight and touch: by the target
/// actor's own team, neutral if it has none.
pub fn attitude_towards(world: &World, listener: ActorId, target: ActorId) -> Attitude {
    actor_team(world, target).map_or(Attitude::Neutral, |team| {
        team_attitude(listener_team(world, listener), team)
    })
}

/// `UAISenseConfig_Sight`, with `BaseGame.ini`'s defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SightConfig {
    /// cm (`SightRadius`).
    pub sight_radius: f64,
    /// cm (`LoseSightRadius`).
    pub lose_sight_radius: f64,
    /// Degrees either side of the view direction (`PeripheralVisionAngleDegrees`).
    pub peripheral_vision_angle: f64,
    /// cm; negative: off (`AutoSuccessRangeFromLastSeenLocation`).
    pub auto_success_range: f64,
    /// s; 0: never forgotten (`MaxAge`).
    pub max_age: f64,
    /// `DetectionByAffiliation`.
    pub affiliation: Affiliation,
}

impl Default for SightConfig {
    fn default() -> Self {
        Self {
            sight_radius: 3000.0,
            lose_sight_radius: 3500.0,
            peripheral_vision_angle: 90.0,
            auto_success_range: -1.0,
            max_age: 0.0,
            affiliation: Affiliation::default(),
        }
    }
}

/// `UAISenseConfig_Hearing`, with `BaseGame.ini`'s defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HearingConfig {
    /// cm (`HearingRange`).
    pub hearing_range: f64,
    /// s; 0: never forgotten (`MaxAge`).
    pub max_age: f64,
    /// `DetectionByAffiliation`.
    pub affiliation: Affiliation,
}

impl Default for HearingConfig {
    fn default() -> Self {
        Self {
            hearing_range: 768.0,
            max_age: 0.0,
            affiliation: Affiliation::default(),
        }
    }
}

/// `UAISenseConfig_Damage`: senses the instigators of damage events
/// reported to its pawn ([`report_damage_event`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DamageConfig {
    /// s; 0: never forgotten (`MaxAge`).
    pub max_age: f64,
}

/// `UAISenseConfig_Touch`: senses actors reported touching its pawn
/// ([`report_touch_event`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TouchConfig {
    /// s; 0: never forgotten (`MaxAge`).
    pub max_age: f64,
    /// `DetectionByAffiliation`.
    pub affiliation: Affiliation,
}

/// A damage or touch event waiting for its listener's next update.
#[derive(Clone, Debug, PartialEq)]
struct SenseEvent {
    sense: Sense,
    other: ActorId,
    location: Vector,
    strength: f64,
    tag: String,
}

/// A noise reported to hearing (`ReportNoiseEvent`).
#[derive(Clone, Debug, PartialEq)]
pub struct NoiseEvent {
    pub location: Vector,
    pub loudness: f64,
    pub instigator: Option<ActorId>,
    /// cm; 0: no limit (`MaxRange`).
    pub max_range: f64,
    pub tag: String,
}

/// What a listener knows of one target by one sense (`FAIStimulus`).
#[derive(Clone, Debug, PartialEq)]
pub struct Stimulus {
    pub target: ActorId,
    pub sense: Sense,
    /// Sensed now (`WasSuccessfullySensed`).
    pub sensed: bool,
    /// Where the target was last sensed (`StimulusLocation`).
    pub location: Vector,
    /// s since last sensed (`GetAge`).
    pub age: f64,
    pub strength: f64,
    pub tag: String,
}

/// `UAIPerceptionComponent` on an AI pawn (its controller's, in Unreal).
#[derive(Default)]
pub struct AIPerceptionComponent {
    pub sight: Option<SightConfig>,
    pub hearing: Option<HearingConfig>,
    pub damage: Option<DamageConfig>,
    pub touch: Option<TouchConfig>,
    /// Damage and touch events reported since the last update.
    events: Vec<SenseEvent>,
    known: Vec<Stimulus>,
    /// Noises reported since the last update, and those to be heard in this one.
    noises: Vec<NoiseEvent>,
    heard: Vec<NoiseEvent>,
    /// Time not yet aged in steps of `AGING_STEP`.
    aging: f64,
    /// Sight's queries, one per target it may detect.
    sight_queries: Vec<SightQuery>,
    /// The frame the sight update last ran in, for every listener at once.
    sight_frame: Option<u64>,
}

/// Stimuli age in steps of this many seconds (UE 5.8.4 reports ages of
/// 0.3 s multiples, and forgets a stimulus on the step that takes it to
/// `MaxAge`: observed in `ai_sight.ues`).
pub const AGING_STEP: f64 = 0.3;

impl AIPerceptionComponent {
    /// Every stimulus known, sensed now or not yet forgotten
    /// (`GetActorsPerception`).
    pub fn stimuli(&self) -> &[Stimulus] {
        &self.known
    }

    /// The actors a sense perceives now (`GetCurrentlyPerceivedActors`).
    pub fn perceived(&self, sense: Sense) -> Vec<ActorId> {
        self.known
            .iter()
            .filter(|s| s.sense == sense && s.sensed)
            .map(|s| s.target)
            .collect()
    }

    /// The actors a sense has perceived and not forgotten (`GetKnownPerceivedActors`).
    pub fn known_actors(&self, sense: Sense) -> Vec<ActorId> {
        self.known
            .iter()
            .filter(|s| s.sense == sense)
            .map(|s| s.target)
            .collect()
    }

    fn stimulus(&mut self, target: ActorId, sense: Sense) -> Option<&mut Stimulus> {
        self.known
            .iter_mut()
            .find(|s| s.target == target && s.sense == sense)
    }

    /// Records a sensing (or losing) of `new.target`; returns the
    /// `TargetPerceptionUpdated` event to log and the stimulus to report, if it
    /// changed anything.
    fn update(
        &mut self,
        world: &World,
        owner: ActorId,
        new: Stimulus,
    ) -> Option<(String, Stimulus)> {
        let (target, sense, sensed) = (new.target, new.sense, new.sensed);
        let changed = match self.stimulus(target, sense) {
            Some(s) => {
                let changed = s.sensed != sensed;
                if sensed {
                    *s = new;
                } else {
                    s.sensed = false;
                }
                // Hearing, damage and touch report every event sensed;
                // sight only changes.
                (changed || (sensed && sense != Sense::Sight)).then(|| s.clone())
            }
            None if sensed => {
                self.known.push(new.clone());
                Some(new)
            }
            None => None,
        };
        changed.map(|stimulus| {
            let event = format!(
                "TargetPerceptionUpdated {} {} {} {}",
                world.actor_name(owner),
                world.actor_name(target),
                sense.name(),
                if sensed { "Sensed" } else { "Lost" }
            );
            (event, stimulus)
        })
    }

    /// [`Self::update`], logging the event and telling the pawn.
    fn update_and_log(&mut self, world: &mut World, owner: ActorId, new: Stimulus) {
        if let Some(update) = self.update(world, owner, new) {
            report(world, owner, update);
        }
    }
}

/// Logs a `TargetPerceptionUpdated` event and calls the pawn's
/// OnTargetPerceptionUpdated handler (the controller's, in Unreal): game code
/// reacts to what is sensed there.
fn report(world: &mut World, owner: ActorId, (event, stimulus): (String, Stimulus)) {
    world.log(event);
    world.with_behavior(owner, |b, w| {
        b.target_perception_updated(owner, &stimulus, w)
    });
}

/// A fresh stimulus.
fn stimulus(target: ActorId, sense: Sense, sensed: bool, location: Vector) -> Stimulus {
    Stimulus {
        target,
        sense,
        sensed,
        location,
        age: 0.0,
        strength: 1.0,
        tag: String::new(),
    }
}

/// Where a listener looks from and toward: its pawn's eyes and its
/// controller's control rotation (`GetActorEyesViewPoint`).
fn view_point(world: &World, owner: ActorId) -> (Vector, Rotator) {
    let at = world.location(owner) + Vector::new(0.0, 0.0, BASE_EYE_HEIGHT);
    let rotation = match world.component::<CharacterMovementComponent>(owner) {
        Some(cmc) if world.component::<AIControllerComponent>(owner).is_some() => {
            cmc.control_rotation
        }
        _ => world.world_transform(owner).rotation.rotator(),
    };
    (at, rotation)
}

fn forward(r: Rotator) -> Vector {
    let (p, y) = (r.pitch.to_radians(), r.yaw.to_radians());
    Vector::new(p.cos() * y.cos(), p.cos() * y.sin(), p.sin())
}

/// Whether nothing blocks sight between two points. Characters do not:
/// the sight trace runs on the Visibility channel, which the stock Pawn
/// collision profile ignores (UE 5.8.4, `ai_sight_slicing.ues`: a guard sees
/// a target straight behind another).
fn clear_line_of_sight(world: &World, from: Vector, to: Vector) -> bool {
    let pawns: Vec<ActorId> = world
        .actor_ids()
        .into_iter()
        .filter(|&id| world.component::<CharacterMovementComponent>(id).is_some())
        .collect();
    world.line_trace(from, to, &pawns).is_none()
}

/// `UAISense_Hearing::ReportNoiseEvent`: every listener with hearing that is in
/// range hears it on its next update.
pub fn report_noise_event(world: &mut World, noise: NoiseEvent) {
    for id in world.actor_ids() {
        if let Some(p) = world.component_mut::<AIPerceptionComponent>(id) {
            if p.hearing.is_some() {
                p.noises.push(noise.clone());
            }
        }
    }
}

/// `UAISense_Damage::ReportDamageEvent`: the damaged actor's damage sense
/// senses the instigator at `event_location` with `amount` as its strength,
/// in its update this frame (UE 5.8.4, `ai_damage_sense.ues`). Applying
/// damage does not report it.
pub fn report_damage_event(
    world: &mut World,
    damaged: ActorId,
    instigator: ActorId,
    amount: f64,
    event_location: Vector,
    tag: &str,
) {
    if let Some(p) = world.component_mut::<AIPerceptionComponent>(damaged) {
        if p.damage.is_some() {
            p.events.push(SenseEvent {
                sense: Sense::Damage,
                other: instigator,
                location: event_location,
                strength: amount,
                tag: tag.to_string(),
            });
        }
    }
}

/// `UAISense_Touch::ReportTouchEvent`: the receiver's touch sense senses
/// `other` at `location`, in its update this frame, if its affiliation
/// filter lets it (UE 5.8.4, `ai_damage_sense.ues`, `ai_teams.ues`).
pub fn report_touch_event(world: &mut World, receiver: ActorId, other: ActorId, location: Vector) {
    if let Some(p) = world.component_mut::<AIPerceptionComponent>(receiver) {
        if p.touch.is_some() {
            p.events.push(SenseEvent {
                sense: Sense::Touch,
                other,
                location,
                strength: 1.0,
                tag: String::new(),
            });
        }
    }
}

/// How hearing and touch regard the actor behind an event: by its own team,
/// NoTeam if its class has none, through the default solver (UE 5.8.4,
/// `ai_teams.ues`: a pawn without a team is an enemy to a listener on a team
/// and a friend to one on none, whatever its controller's team).
fn event_attitude(world: &World, listener: ActorId, other: ActorId) -> Attitude {
    team_attitude(
        listener_team(world, listener),
        actor_team(world, other).unwrap_or(TeamId::NO_TEAM),
    )
}

/// Sight traces Unreal makes in one frame, for all listeners together
/// (`UAISense_Sight::MaxTracesPerTick`, logged by the recorder: 6).
pub const MAX_TRACES_PER_TICK: usize = 6;
/// A sight query's importance closer than this, in cm
/// (`HighImportanceQueryDistanceThreshold`, 300).
pub const HIGH_IMPORTANCE_DISTANCE: f64 = 300.0;
/// A sight query's importance up close (`MaxQueryImportance`, 60).
pub const MAX_QUERY_IMPORTANCE: f64 = 60.0;
/// A sight query's importance at the sight radius (`SightLimitQueryImportance`, 10).
pub const SIGHT_LIMIT_QUERY_IMPORTANCE: f64 = 10.0;

/// One listener's sight query of one target: how long it has waited and how
/// much it matters.
#[derive(Clone, Debug, PartialEq)]
struct SightQuery {
    target: ActorId,
    /// Frames since it was last processed.
    age: f64,
    importance: f64,
    /// Whether it saw its target when last processed.
    seen: bool,
}

/// A query's importance: `MAX_QUERY_IMPORTANCE` within
/// `HIGH_IMPORTANCE_DISTANCE`, falling linearly in the squared distance to
/// `SIGHT_LIMIT_QUERY_IMPORTANCE` at the radius (the lose-sight radius while
/// its target is seen). Fitted to UE 5.8.4's trace schedule in
/// `ai_sight_slicing.ues`, as is everything about the time-slicing.
fn query_importance(distance_sq: f64, radius: f64) -> f64 {
    if distance_sq <= HIGH_IMPORTANCE_DISTANCE * HIGH_IMPORTANCE_DISTANCE {
        return MAX_QUERY_IMPORTANCE;
    }
    let fall = (MAX_QUERY_IMPORTANCE - SIGHT_LIMIT_QUERY_IMPORTANCE) * distance_sq
        / (radius * radius).max(1.0);
    (MAX_QUERY_IMPORTANCE - fall).max(0.0)
}

impl AIPerceptionComponent {
    /// Brings the sight queries in line with the pawns there are now: one per
    /// pawn the affiliation filter lets sight detect, new ones at the end.
    fn sync_sight_queries(&mut self, owner: ActorId, world: &World, config: SightConfig) {
        let eye = view_point(world, owner).0;
        let detectable = |id: ActorId| {
            id != owner
                && world.component::<CharacterMovementComponent>(id).is_some()
                && config
                    .affiliation
                    .detects(attitude_towards(world, owner, id))
        };
        self.sight_queries.retain(|q| detectable(q.target));
        for id in world.actor_ids() {
            if detectable(id) && !self.sight_queries.iter().any(|q| q.target == id) {
                let distance_sq = (world.location(id) - eye).size_squared();
                self.sight_queries.push(SightQuery {
                    target: id,
                    age: 0.0,
                    importance: query_importance(distance_sq, config.sight_radius),
                    seen: false,
                });
            }
        }
    }

    /// Processes one sight query: whether the target is seen now, and
    /// whether that took a trace. Updates the stimulus and the query.
    fn process_sight_query(
        &mut self,
        owner: ActorId,
        world: &World,
        config: SightConfig,
        index: usize,
    ) -> (bool, Option<(String, Stimulus)>) {
        let (eye, view) = view_point(world, owner);
        let look = forward(view);
        let cos_limit = config.peripheral_vision_angle.to_radians().cos();
        let target = self.sight_queries[index].target;
        let at = world.location(target);
        let known = self
            .known
            .iter()
            .find(|s| s.target == target && s.sense == Sense::Sight)
            .cloned();
        let seen_now = known.as_ref().is_some_and(|s| s.sensed);
        let to = at - eye;
        let distance = to.size();
        let radius = if seen_now {
            config.lose_sight_radius
        } else {
            config.sight_radius
        };
        // The importance for the wait to come, from what was known before
        // this look (fitted: a target first seen keeps its unseen importance
        // until it is looked at again).
        let query = &mut self.sight_queries[index];
        query.importance = query_importance(
            distance * distance,
            if query.seen {
                config.lose_sight_radius
            } else {
                config.sight_radius
            },
        );
        query.age = 0.0;
        let auto = seen_now
            && config.auto_success_range > 0.0
            && known
                .as_ref()
                .is_some_and(|s| Vector::dist(s.location, at) <= config.auto_success_range);
        let in_view =
            distance <= radius && (distance == 0.0 || to.dot(look) / distance >= cos_limit);
        let traced = !auto && in_view;
        let visible = auto || (in_view && clear_line_of_sight(world, eye, at));
        query.seen = visible;
        let event = if visible {
            let location = if auto {
                known.map_or(at, |s| s.location)
            } else {
                at
            };
            self.update(world, owner, stimulus(target, Sense::Sight, true, location))
        } else if seen_now {
            self.update(world, owner, stimulus(target, Sense::Sight, false, at))
        } else {
            None
        };
        (traced, event)
    }

    fn update_hearing(&mut self, owner: ActorId, world: &mut World, config: HearingConfig) {
        let at = world.location(owner);
        // A noise is heard in the update after the one following its report
        // (observed: reported before frame 31's tick, heard in frame 32).
        let heard = std::mem::replace(&mut self.heard, std::mem::take(&mut self.noises));
        for noise in heard {
            let Some(instigator) = noise
                .instigator
                .filter(|&i| world.is_valid(i) && i != owner)
            else {
                continue;
            };
            if !config
                .affiliation
                .detects(event_attitude(world, owner, instigator))
            {
                continue;
            }
            let distance = Vector::dist(at, noise.location);
            let in_range = distance <= config.hearing_range * noise.loudness
                && (noise.max_range <= 0.0 || distance <= noise.max_range);
            if in_range {
                let heard = Stimulus {
                    strength: noise.loudness,
                    tag: noise.tag.clone(),
                    ..stimulus(instigator, Sense::Hearing, true, noise.location)
                };
                self.update_and_log(world, owner, heard);
            }
        }
    }

    /// Damage and touch events reported since the last update.
    fn update_events(&mut self, owner: ActorId, world: &mut World) {
        for event in std::mem::take(&mut self.events) {
            if !world.is_valid(event.other) {
                continue;
            }
            let detected = match event.sense {
                Sense::Touch => self.touch.is_some_and(|c| {
                    c.affiliation
                        .detects(event_attitude(world, owner, event.other))
                }),
                _ => self.damage.is_some(),
            };
            if detected {
                let sensed = Stimulus {
                    strength: event.strength,
                    tag: event.tag,
                    ..stimulus(event.other, event.sense, true, event.location)
                };
                self.update_and_log(world, owner, sensed);
            }
        }
    }

    /// Ages the stimuli in steps of `AGING_STEP` and forgets those reaching
    /// their sense's `MaxAge`. Sight ages only what it no longer sees, and
    /// forgets it silently; a stimulus of the other senses stays sensed until
    /// it is forgotten, which is reported as `Lost` (observed in
    /// `ai_sight.ues` and `ai_damage_sense.ues`).
    fn age(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        self.aging += dt;
        let max_age = |sense: Sense| match sense {
            Sense::Sight => self.sight.map_or(0.0, |c| c.max_age),
            Sense::Hearing => self.hearing.map_or(0.0, |c| c.max_age),
            Sense::Damage => self.damage.map_or(0.0, |c| c.max_age),
            Sense::Touch => self.touch.map_or(0.0, |c| c.max_age),
        };
        let limits = [Sense::Sight, Sense::Hearing, Sense::Damage, Sense::Touch].map(max_age);
        while self.aging >= AGING_STEP - 1e-9 {
            self.aging -= AGING_STEP;
            let mut lost = Vec::new();
            self.known.retain_mut(|s| {
                if s.sensed && s.sense == Sense::Sight {
                    return true;
                }
                s.age += AGING_STEP;
                let max = limits[s.sense as usize];
                let keep = max <= 0.0 || s.age < max - 1e-9;
                if !keep && s.sensed {
                    lost.push(Stimulus {
                        sensed: false,
                        ..s.clone()
                    });
                }
                keep
            });
            for stimulus in lost {
                world.log(format!(
                    "TargetPerceptionUpdated {} {} {} Lost",
                    world.actor_name(owner),
                    world.actor_name(stimulus.target),
                    stimulus.sense.name()
                ));
                world.with_behavior(owner, |b, w| {
                    b.target_perception_updated(owner, &stimulus, w)
                });
            }
        }
    }
}

/// The sight update of every listener in the world for this frame (the
/// perception system's `UAISense_Sight` update): run by the first listener
/// with sight to tick, with its own component in `me` (taken out of the
/// world while it ticks).
///
/// Observed in UE 5.8.4 (`ai_sight_many.ues`, `ai_sight_slicing.ues`) and
/// fitted: every query ages a frame per update; they are taken in order of
/// age plus importance, highest first (ties in listener, then target, order),
/// and each taken one is looked at and its age starts again; the update
/// stops once `MAX_TRACES_PER_TICK` line-of-sight traces have been made.
/// Queries whose target is out of range or outside the view cone, or kept
/// seen by auto-success, need no trace and cost nothing.
fn update_sight_system(me: &mut AIPerceptionComponent, owner: ActorId, world: &mut World) {
    let frame = world.frame();
    let listeners: Vec<ActorId> = world
        .actor_ids()
        .into_iter()
        .filter(|&id| {
            id == owner
                || world
                    .component::<AIPerceptionComponent>(id)
                    .is_some_and(|p| p.sight.is_some())
        })
        .collect();
    if listeners.iter().any(|&id| {
        world
            .component::<AIPerceptionComponent>(id)
            .is_some_and(|p| p.sight_frame == Some(frame))
    }) {
        return;
    }
    // (listener, query index, score), every query aged a frame.
    let mut ranked = Vec::new();
    for &id in &listeners {
        let mut queries = |p: &mut AIPerceptionComponent, world: &World| {
            let Some(config) = p.sight else {
                return;
            };
            p.sight_frame = Some(frame);
            p.sync_sight_queries(id, world, config);
            for (i, q) in p.sight_queries.iter_mut().enumerate() {
                q.age += 1.0;
                ranked.push((id, i, q.age + q.importance));
            }
        };
        if id == owner {
            queries(me, world);
        } else {
            world.with_component(id, |p: &mut AIPerceptionComponent, w| queries(p, w));
        }
    }
    // Stable: equal scores keep listener and query order.
    ranked.sort_by(|a, b| b.2.total_cmp(&a.2));
    let mut traces = 0;
    for (id, index, _) in ranked {
        if traces >= MAX_TRACES_PER_TICK {
            break;
        }
        let look = |p: &mut AIPerceptionComponent, world: &World| {
            p.sight
                .map(|config| p.process_sight_query(id, world, config, index))
        };
        let result = if id == owner {
            look(me, world)
        } else {
            world
                .with_component(id, |p: &mut AIPerceptionComponent, w| look(p, w))
                .flatten()
        };
        if let Some((traced, update)) = result {
            traces += usize::from(traced);
            if let Some(update) = update {
                report(world, id, update);
            }
        }
    }
}

impl Component for AIPerceptionComponent {
    fn type_name(&self) -> &'static str {
        "AIPerceptionComponent"
    }
    fn tick_group(&self) -> TickGroup {
        TickGroup::PostUpdateWork
    }
    fn tick(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        // What has been destroyed is forgotten, without an event (a choice of
        // this runtime: no recording destroys a perceived actor yet). Without
        // this a destroyed target stayed "sensed" for ever.
        self.known.retain(|s| world.is_valid(s.target));
        self.age(owner, world, dt);
        if self.sight.is_some() {
            update_sight_system(self, owner, world);
        }
        if let Some(config) = self.hearing {
            self.update_hearing(owner, world, config);
        }
        self.update_events(owner, world);
    }
}
