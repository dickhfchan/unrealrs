//! AI perception: `UAIPerceptionComponent` with sight (`UAISenseConfig_Sight`)
//! and hearing (`UAISenseConfig_Hearing`, `UAISense_Hearing::ReportNoiseEvent`),
//! reporting `OnTargetPerceptionUpdated` as `TargetPerceptionUpdated <Listener>
//! <Target> <Sight|Hearing> <Sensed|Lost>` events.
//!
//! Clean-room: from Unreal's public documentation (AI Perception, the
//! `UAISenseConfig_Sight`/`_Hearing` API reference and their defaults in the
//! engine's `BaseGame.ini`), not its source. Documented: sight sees pawns
//! within `SightRadius`, keeps seeing them out to `LoseSightRadius`, inside
//! `PeripheralVisionAngleDegrees` either side of where the controller looks,
//! with a clear line of sight; `AutoSuccessRangeFromLastSeenLocation` keeps a
//! target seen, without a trace, while it is that near where it was last seen;
//! a stimulus is forgotten `MaxAge` seconds after it was last sensed (0: never).
//! Hearing senses a reported noise within `HearingRange`. Detection by
//! affiliation is simplified to "everything": unrealrs has no teams, and the
//! recorder sets Unreal's filter to detect enemies, neutrals and friendlies.
//!
//! What the documentation leaves open (where the listener looks from, which
//! frame a change is reported in, sight's query time-slicing) follows UE 5.8.4
//! (`conformance/unreal/probes/ai_sight.ues`), as noted at each rule.

use unrealrs_core::{Rotator, Vector};

use crate::ai::{AIControllerComponent, BASE_EYE_HEIGHT};
use crate::gameplay::CharacterMovementComponent;
use crate::world::{ActorId, Component, TickGroup, World};

/// A sense (`UAISense_Sight`, `UAISense_Hearing`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sense {
    Sight,
    Hearing,
}

impl Sense {
    fn name(self) -> &'static str {
        match self {
            Sense::Sight => "Sight",
            Sense::Hearing => "Hearing",
        }
    }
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
}

impl Default for SightConfig {
    fn default() -> Self {
        Self {
            sight_radius: 3000.0,
            lose_sight_radius: 3500.0,
            peripheral_vision_angle: 90.0,
            auto_success_range: -1.0,
            max_age: 0.0,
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
}

impl Default for HearingConfig {
    fn default() -> Self {
        Self {
            hearing_range: 768.0,
            max_age: 0.0,
        }
    }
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
    known: Vec<Stimulus>,
    noises: Vec<NoiseEvent>,
}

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

    /// Records a sensing (or losing) of `new.target`; logs the change.
    fn update(&mut self, world: &mut World, owner: ActorId, new: Stimulus) {
        let (target, sense, sensed) = (new.target, new.sense, new.sensed);
        let changed = match self.stimulus(target, sense) {
            Some(s) => {
                let changed = s.sensed != sensed;
                if sensed {
                    *s = new;
                } else {
                    s.sensed = false;
                }
                // Hearing reports every noise heard, sight only changes.
                changed || (sensed && sense == Sense::Hearing)
            }
            None if sensed => {
                self.known.push(new);
                true
            }
            None => false,
        };
        if changed {
            world.log(format!(
                "TargetPerceptionUpdated {} {} {} {}",
                world.actor_name(owner),
                world.actor_name(target),
                sense.name(),
                if sensed { "Sensed" } else { "Lost" }
            ));
        }
    }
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

impl AIPerceptionComponent {
    fn update_sight(&mut self, owner: ActorId, world: &mut World, config: SightConfig) {
        let (eye, view) = view_point(world, owner);
        let look = forward(view);
        let cos_limit = config.peripheral_vision_angle.to_radians().cos();
        let targets: Vec<ActorId> = world
            .actor_ids()
            .into_iter()
            .filter(|&id| {
                id != owner && world.component::<CharacterMovementComponent>(id).is_some()
            })
            .collect();
        for target in targets {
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
            let auto = seen_now
                && config.auto_success_range > 0.0
                && known
                    .as_ref()
                    .is_some_and(|s| Vector::dist(s.location, at) <= config.auto_success_range);
            let visible = auto
                || (distance <= radius
                    && (distance == 0.0 || to.dot(look) / distance >= cos_limit)
                    && world
                        .line_trace(eye, at, &[owner])
                        .is_none_or(|hit| hit.actor == target));
            if visible {
                let location = if auto {
                    known.map_or(at, |s| s.location)
                } else {
                    at
                };
                self.update(world, owner, stimulus(target, Sense::Sight, true, location));
            } else if seen_now {
                self.update(world, owner, stimulus(target, Sense::Sight, false, at));
            }
        }
    }

    fn update_hearing(&mut self, owner: ActorId, world: &mut World, config: HearingConfig) {
        let at = world.location(owner);
        for noise in std::mem::take(&mut self.noises) {
            let Some(instigator) = noise
                .instigator
                .filter(|&i| world.is_valid(i) && i != owner)
            else {
                continue;
            };
            let distance = Vector::dist(at, noise.location);
            let in_range = distance <= config.hearing_range * noise.loudness
                && (noise.max_range <= 0.0 || distance <= noise.max_range);
            if in_range {
                let heard = Stimulus {
                    strength: noise.loudness,
                    tag: noise.tag.clone(),
                    ..stimulus(instigator, Sense::Hearing, true, noise.location)
                };
                self.update(world, owner, heard);
            }
        }
    }

    /// Ages the stimuli not sensed now, and forgets those past their sense's
    /// `MaxAge`.
    fn age(&mut self, dt: f64) {
        let (sight_age, hearing_age) = (
            self.sight.map_or(0.0, |c| c.max_age),
            self.hearing.map_or(0.0, |c| c.max_age),
        );
        self.known.retain_mut(|s| {
            if s.sensed && s.sense == Sense::Sight {
                return true;
            }
            s.age += dt;
            let max = match s.sense {
                Sense::Sight => sight_age,
                Sense::Hearing => hearing_age,
            };
            max <= 0.0 || s.age < max - 1e-9
        });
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
        self.age(dt);
        if let Some(config) = self.sight {
            self.update_sight(owner, world, config);
        }
        if let Some(config) = self.hearing {
            self.update_hearing(owner, world, config);
        }
    }
}
