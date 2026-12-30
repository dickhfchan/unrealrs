//! Player input in the style of Unreal's Enhanced Input, as its public
//! documentation describes it: input actions with a value type, mapping
//! contexts from keys to actions with modifiers and triggers, contexts added to
//! a player with a priority, and the trigger events (`ETriggerEvent`) a
//! player controller's bindings react to.
//!
//! What is documented and followed here:
//! - An action's value type is digital (bool), Axis1D, Axis2D or Axis3D.
//! - Several keys mapped to one action are combined by the action's
//!   accumulation behaviour: the highest absolute value (the default) or
//!   their sum (`Cumulative`, "so W and S cancel each other out").
//! - Modifiers: `Negate`, `Swizzle Input Axis Values` (YXZ by default),
//!   `Scalar` and `Dead Zone` (radial, lower 0.2, upper 1).
//! - Triggers: none (the action triggers while its value is non-zero),
//!   `Down`, `Pressed`, `Released`, `Hold` (`HoldTimeThreshold`, repeating),
//!   `Hold And Release` and `Tap` (`TapReleaseTimeThreshold`, 0.2 s), with an
//!   actuation threshold of 0.5. Several explicit triggers on one mapping:
//!   any one triggering triggers it.
//! - Trigger events from the change of trigger state between frames: None to
//!   Ongoing is Started; None to Triggered is Started and Triggered; Ongoing
//!   or Triggered to Triggered is Triggered; Ongoing to Ongoing is Ongoing;
//!   Ongoing to None is Canceled; Triggered to None is Completed.
//! - Contexts are processed by priority, highest first; a key mapped in a
//!   higher-priority context is consumed there and ignored by lower ones.
//!
//! Choices of this runtime (not documented): the highest absolute value is
//! taken per axis, so W and D give a diagonal; a hold's time counts the frame
//! the key went down; mouse keys (`MouseX`, `MouseY`, `Mouse2D`,
//! `MouseWheelAxis`) carry the movement since the last frame and fall back to
//! zero after one frame, other keys keep their value until released.

use std::collections::BTreeMap;

use unrealrs_core::{num, Rotator, Transform, Vector};

use crate::framework::PlayerController;
use crate::gameplay::CharacterMovementComponent;
use crate::world::{ActorId, World};

/// `EInputActionValueType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputValueType {
    Bool,
    Axis1D,
    Axis2D,
    Axis3D,
}

impl InputValueType {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "bool" | "digital" => Self::Bool,
            "axis1d" | "float" => Self::Axis1D,
            "axis2d" | "vector2d" => Self::Axis2D,
            "axis3d" | "vector" => Self::Axis3D,
            _ => return None,
        })
    }
}

/// `EInputActionAccumulationBehavior`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accumulation {
    TakeHighestAbsoluteValue,
    Cumulative,
}

/// `UInputAction`.
#[derive(Clone, Debug)]
pub struct InputAction {
    pub name: String,
    pub value_type: InputValueType,
    pub accumulation: Accumulation,
}

/// `UInputModifier`s.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InputModifier {
    /// Negates the chosen axes (`UInputModifierNegate`).
    Negate { x: bool, y: bool, z: bool },
    /// Swaps X and Y (`UInputModifierSwizzleAxis`, order YXZ).
    SwizzleYXZ,
    /// Swaps X and Z (order ZYX).
    SwizzleZYX,
    /// Multiplies each axis (`UInputModifierScalar`).
    Scalar(Vector),
    /// Radial dead zone (`UInputModifierDeadZone`): magnitudes below `lower`
    /// read 0, above `upper` 1, and in between are rescaled.
    DeadZone { lower: f64, upper: f64 },
}

impl InputModifier {
    fn apply(self, v: Vector) -> Vector {
        match self {
            Self::Negate { x, y, z } => Vector::new(
                if x { -v.x } else { v.x },
                if y { -v.y } else { v.y },
                if z { -v.z } else { v.z },
            ),
            Self::SwizzleYXZ => Vector::new(v.y, v.x, v.z),
            Self::SwizzleZYX => Vector::new(v.z, v.y, v.x),
            Self::Scalar(s) => v * s,
            Self::DeadZone { lower, upper } => {
                let size = v.size();
                if size <= lower || size == 0.0 {
                    Vector::ZERO
                } else {
                    let scaled = ((size - lower) / (upper - lower).max(1e-9)).min(1.0);
                    v * (scaled / size)
                }
            }
        }
    }
}

/// The kinds of `UInputTrigger` modelled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TriggerKind {
    /// Triggers every frame the input is actuated (`UInputTriggerDown`).
    Down,
    /// Triggers once, the frame the input is actuated (`UInputTriggerPressed`).
    Pressed,
    /// Ongoing while actuated; triggers once when let go (`UInputTriggerReleased`).
    Released,
    /// Ongoing while actuated for less than the threshold (seconds), then
    /// triggers every frame (`UInputTriggerHold`).
    Hold(f64),
    /// Ongoing while actuated; triggers when let go after at least the
    /// threshold (`UInputTriggerHoldAndRelease`).
    HoldAndRelease(f64),
    /// Ongoing while actuated; triggers when let go within the threshold
    /// (`UInputTriggerTap`).
    Tap(f64),
}

/// A trigger and its actuation threshold (default 0.5).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InputTrigger {
    pub kind: TriggerKind,
    pub actuation_threshold: f64,
}

impl InputTrigger {
    pub fn new(kind: TriggerKind) -> Self {
        Self {
            kind,
            actuation_threshold: 0.5,
        }
    }
}

/// `ETriggerState`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TriggerState {
    None,
    Ongoing,
    Triggered,
}

/// `ETriggerEvent`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerEvent {
    Started,
    Ongoing,
    Triggered,
    Completed,
    Canceled,
}

impl TriggerEvent {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "started" => Self::Started,
            "ongoing" => Self::Ongoing,
            "triggered" => Self::Triggered,
            "completed" => Self::Completed,
            "canceled" | "cancelled" => Self::Canceled,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Started => "Started",
            Self::Ongoing => "Ongoing",
            Self::Triggered => "Triggered",
            Self::Completed => "Completed",
            Self::Canceled => "Canceled",
        }
    }

    /// The events a change of trigger state raises.
    pub fn from_transition(from: TriggerState, to: TriggerState) -> Vec<TriggerEvent> {
        use TriggerState as S;
        match (from, to) {
            (S::None, S::Ongoing) => vec![Self::Started],
            (S::None, S::Triggered) => vec![Self::Started, Self::Triggered],
            (S::Ongoing, S::Triggered) | (S::Triggered, S::Triggered) => vec![Self::Triggered],
            (S::Ongoing, S::Ongoing) => vec![Self::Ongoing],
            (S::Triggered, S::Ongoing) => vec![Self::Ongoing],
            (S::Ongoing, S::None) => vec![Self::Canceled],
            (S::Triggered, S::None) => vec![Self::Completed],
            (S::None, S::None) => Vec::new(),
        }
    }
}

/// One key mapped to an action in a context (`FEnhancedActionKeyMapping`).
#[derive(Clone, Debug)]
pub struct KeyMapping {
    pub key: String,
    pub action: String,
    pub modifiers: Vec<InputModifier>,
    pub triggers: Vec<InputTrigger>,
}

/// `UInputMappingContext`.
#[derive(Clone, Debug, Default)]
pub struct InputMappingContext {
    pub name: String,
    pub mappings: Vec<KeyMapping>,
}

/// The input actions and mapping contexts a world knows (Unreal's assets).
#[derive(Clone, Debug, Default)]
pub struct InputAssets {
    actions: BTreeMap<String, InputAction>,
    contexts: BTreeMap<String, InputMappingContext>,
}

impl InputAssets {
    /// Defines (or redefines) an action.
    pub fn define_action(&mut self, action: InputAction) {
        self.actions
            .insert(action.name.to_ascii_lowercase(), action);
    }
    pub fn action(&self, name: &str) -> Option<&InputAction> {
        self.actions.get(&name.to_ascii_lowercase())
    }
    /// Adds a mapping to a context, creating the context if need be
    /// (`UInputMappingContext::MapKey`).
    pub fn map_key(&mut self, context: &str, mapping: KeyMapping) {
        self.contexts
            .entry(context.to_ascii_lowercase())
            .or_insert_with(|| InputMappingContext {
                name: context.to_string(),
                mappings: Vec::new(),
            })
            .mappings
            .push(mapping);
    }
    pub fn context(&self, name: &str) -> Option<&InputMappingContext> {
        self.contexts.get(&name.to_ascii_lowercase())
    }
}

/// What a binding does to the controller or its pawn, as the UE templates'
/// character bindings do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PawnCommand {
    /// `AddMovementInput` along the control rotation's yaw: the value's Y
    /// forward, its X right (the templates' `IA_Move`).
    Move,
    /// `AddControllerYawInput(X)` and `AddControllerPitchInput(Y)`: X turns
    /// right 2.5 degrees a unit, Y turns down 2.5 degrees a unit (see
    /// `INPUT_YAW_SCALE`).
    Look,
    /// `ACharacter::Jump`: jumps from the ground while held.
    Jump,
    /// `ACharacter::StopJumping`.
    StopJumping,
    /// `ACharacter::Crouch`.
    Crouch,
    /// `ACharacter::UnCrouch`.
    UnCrouch,
}

impl PawnCommand {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "move" => Self::Move,
            "look" => Self::Look,
            "jump" => Self::Jump,
            "stopjumping" => Self::StopJumping,
            "crouch" => Self::Crouch,
            "uncrouch" => Self::UnCrouch,
            _ => return None,
        })
    }
}

/// `UEnhancedInputComponent::BindAction`: runs `command` on `event` of `action`.
#[derive(Clone, Debug)]
pub struct ActionBinding {
    pub action: String,
    pub event: TriggerEvent,
    pub command: PawnCommand,
}

/// An action's state on a player this frame (`FInputActionInstance`).
#[derive(Clone, Debug)]
pub struct ActionInstance {
    pub value: Vector,
    pub state: TriggerState,
    /// The events raised this frame.
    pub events: Vec<TriggerEvent>,
    /// Seconds it has been triggered in a row (`GetTriggeredTime`).
    pub triggered_time: f64,
    /// Seconds since it started (`GetElapsedTime`).
    pub elapsed_time: f64,
}

/// A key's held value (buttons read 1 in X).
#[derive(Clone, Debug)]
struct KeyState {
    /// The key's name as it was pressed (`EKeys`, such as `SpaceBar`).
    name: String,
    value: Vector,
    /// Mouse movement: back to zero after one frame.
    delta: bool,
}

/// Per-mapping trigger memory: whether it was actuated last frame and for how long.
#[derive(Clone, Copy, Debug, Default)]
struct MappingMemory {
    actuated: bool,
    held: f64,
}

/// A player's Enhanced Input state: the `UEnhancedInputLocalPlayerSubsystem`'s
/// contexts, the keys held, the actions' instances and the controller's
/// `UEnhancedInputComponent` bindings.
#[derive(Clone, Debug, Default)]
pub struct PlayerInput {
    /// Context names and priorities (`AddMappingContext`).
    pub contexts: Vec<(String, i32)>,
    pub bindings: Vec<ActionBinding>,
    keys: BTreeMap<String, KeyState>,
    /// The keys down when input was last processed, by name, for key events.
    keys_before: BTreeMap<String, String>,
    memory: BTreeMap<(String, usize), MappingMemory>,
    actions: BTreeMap<String, ActionInstance>,
}

/// Whether `key` (an `EKeys` name) carries mouse movement.
pub fn is_delta_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "mousex" | "mousey" | "mouse2d" | "mousewheelaxis"
    )
}

impl PlayerInput {
    /// A key goes down, or an axis takes a value (`InputKey`). Mouse keys add up
    /// until the next frame reads them.
    pub fn press(&mut self, key: &str, value: Vector) {
        let k = key.to_ascii_lowercase();
        let delta = is_delta_key(&k);
        let entry = self.keys.entry(k).or_insert(KeyState {
            name: key.to_string(),
            value: Vector::ZERO,
            delta,
        });
        entry.value = if delta { entry.value + value } else { value };
    }

    /// A key comes up.
    pub fn release(&mut self, key: &str) {
        self.keys.remove(&key.to_ascii_lowercase());
    }

    /// Lets go of every key.
    pub fn release_all(&mut self) {
        self.keys.clear();
    }

    /// The keys that went down (`true`) or came up since the last call, by
    /// name, for Blueprint key events (`Pressed`, `Released`). Mouse movement
    /// is left out.
    pub fn key_changes(&mut self) -> Vec<(String, bool)> {
        let now: BTreeMap<String, String> = self
            .keys
            .iter()
            .filter(|(_, k)| !k.delta)
            .map(|(id, k)| (id.clone(), k.name.clone()))
            .collect();
        let mut changes: Vec<(String, bool)> = self
            .keys_before
            .iter()
            .filter(|(id, _)| !now.contains_key(*id))
            .map(|(_, name)| (name.clone(), false))
            .collect();
        changes.extend(
            now.iter()
                .filter(|(id, _)| !self.keys_before.contains_key(*id))
                .map(|(_, name)| (name.clone(), true)),
        );
        self.keys_before = now;
        changes
    }

    /// Whether the key is down.
    pub fn is_down(&self, key: &str) -> bool {
        self.keys.contains_key(&key.to_ascii_lowercase())
    }

    /// `AddMappingContext`: replaces the priority if it is already added.
    pub fn add_context(&mut self, name: &str, priority: i32) {
        self.contexts.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
        self.contexts.push((name.to_string(), priority));
    }

    /// `RemoveMappingContext`.
    pub fn remove_context(&mut self, name: &str) {
        self.contexts.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
    }

    /// The action's instance this frame, if it has been evaluated.
    pub fn action(&self, name: &str) -> Option<&ActionInstance> {
        self.actions.get(&name.to_ascii_lowercase())
    }

    /// The action's value this frame (`GetActionValue`); zero if unknown.
    pub fn action_value(&self, name: &str) -> Vector {
        self.action(name).map_or(Vector::ZERO, |a| a.value)
    }

    /// Whether the action raised `event` this frame.
    pub fn fired(&self, name: &str, event: TriggerEvent) -> bool {
        self.action(name).is_some_and(|a| a.events.contains(&event))
    }

    /// Evaluates every mapped action for a frame of `dt` seconds and returns
    /// the events raised, in action order: (action, event, value).
    pub fn evaluate(
        &mut self,
        assets: &InputAssets,
        dt: f64,
    ) -> Vec<(String, TriggerEvent, Vector)> {
        let mut contexts = self.contexts.clone();
        // Highest priority first; equal priorities in the order added.
        contexts.sort_by_key(|c| std::cmp::Reverse(c.1));
        let mut consumed: Vec<String> = Vec::new();
        // action -> (values, best state)
        let mut gathered: BTreeMap<String, (Vec<Vector>, TriggerState)> = BTreeMap::new();
        for (name, _) in &contexts {
            let Some(context) = assets.context(name) else {
                continue;
            };
            let mut keys_here = Vec::new();
            for (index, mapping) in context.mappings.iter().enumerate() {
                let key = mapping.key.to_ascii_lowercase();
                if consumed.contains(&key) {
                    continue;
                }
                keys_here.push(key.clone());
                let Some(action) = assets.action(&mapping.action) else {
                    continue;
                };
                let raw = self.keys.get(&key).map_or(Vector::ZERO, |k| k.value);
                let value = mapping.modifiers.iter().fold(raw, |v, m| m.apply(v));
                let value = shape_value(value, action.value_type);
                let memory = self
                    .memory
                    .entry((context.name.to_ascii_lowercase(), index))
                    .or_default();
                let state = mapping_state(&mapping.triggers, value, memory, dt);
                let entry = gathered
                    .entry(action.name.to_ascii_lowercase())
                    .or_insert((Vec::new(), TriggerState::None));
                entry.0.push(value);
                entry.1 = entry.1.max(state);
            }
            consumed.extend(keys_here);
        }
        let mut fired = Vec::new();
        // Every action known to this player: those mapped now and those mapped before.
        let mut names: Vec<String> = gathered.keys().cloned().collect();
        for name in self.actions.keys() {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
        names.sort();
        for name in names {
            let (values, state) = gathered
                .remove(&name)
                .unwrap_or((Vec::new(), TriggerState::None));
            let accumulation = assets
                .action(&name)
                .map_or(Accumulation::TakeHighestAbsoluteValue, |a| a.accumulation);
            let value = accumulate(&values, accumulation);
            let instance = self.actions.entry(name.clone()).or_insert(ActionInstance {
                value: Vector::ZERO,
                state: TriggerState::None,
                events: Vec::new(),
                triggered_time: 0.0,
                elapsed_time: 0.0,
            });
            let events = TriggerEvent::from_transition(instance.state, state);
            instance.elapsed_time = if state == TriggerState::None {
                0.0
            } else {
                instance.elapsed_time + dt
            };
            instance.triggered_time = if state == TriggerState::Triggered {
                instance.triggered_time + dt
            } else {
                0.0
            };
            instance.state = state;
            instance.value = value;
            instance.events = events.clone();
            let display = assets
                .action(&name)
                .map_or(name.clone(), |a| a.name.clone());
            for event in events {
                fired.push((display.clone(), event, value));
            }
        }
        // Mouse movement is read once.
        self.keys.retain(|_, k| !k.delta);
        fired
    }
}

/// The value as its action's type reads it.
fn shape_value(v: Vector, value_type: InputValueType) -> Vector {
    match value_type {
        InputValueType::Bool => {
            if v.size() > 0.0 {
                Vector::new(1.0, 0.0, 0.0)
            } else {
                Vector::ZERO
            }
        }
        InputValueType::Axis1D => Vector::new(v.x, 0.0, 0.0),
        InputValueType::Axis2D => Vector::new(v.x, v.y, 0.0),
        InputValueType::Axis3D => v,
    }
}

fn accumulate(values: &[Vector], accumulation: Accumulation) -> Vector {
    match accumulation {
        Accumulation::Cumulative => values.iter().fold(Vector::ZERO, |a, &b| a + b),
        Accumulation::TakeHighestAbsoluteValue => {
            let pick = |f: fn(&Vector) -> f64| {
                values.iter().map(f).fold(
                    0.0_f64,
                    |best, v| if v.abs() > best.abs() { v } else { best },
                )
            };
            Vector::new(pick(|v| v.x), pick(|v| v.y), pick(|v| v.z))
        }
    }
}

/// One mapping's trigger state this frame, updating its memory.
fn mapping_state(
    triggers: &[InputTrigger],
    value: Vector,
    memory: &mut MappingMemory,
    dt: f64,
) -> TriggerState {
    let magnitude = value.size();
    let was = memory.actuated;
    let held_before = memory.held;
    if triggers.is_empty() {
        // Implicitly triggered while the value is non-zero.
        let actuated = magnitude > 0.0;
        memory.actuated = actuated;
        memory.held = if actuated { held_before + dt } else { 0.0 };
        return if actuated {
            TriggerState::Triggered
        } else {
            TriggerState::None
        };
    }
    let mut best = TriggerState::None;
    let mut any_actuated = false;
    for trigger in triggers {
        let actuated = magnitude >= trigger.actuation_threshold;
        any_actuated |= actuated;
        let held = if actuated { held_before + dt } else { 0.0 };
        let state = match trigger.kind {
            TriggerKind::Down if actuated => TriggerState::Triggered,
            TriggerKind::Down => TriggerState::None,
            TriggerKind::Pressed if actuated && !was => TriggerState::Triggered,
            TriggerKind::Pressed => TriggerState::None,
            TriggerKind::Released if actuated => TriggerState::Ongoing,
            TriggerKind::Released if was => TriggerState::Triggered,
            TriggerKind::Released => TriggerState::None,
            TriggerKind::Hold(threshold) if actuated && held >= threshold => {
                TriggerState::Triggered
            }
            TriggerKind::Hold(_) if actuated => TriggerState::Ongoing,
            TriggerKind::Hold(_) => TriggerState::None,
            TriggerKind::HoldAndRelease(_) if actuated => TriggerState::Ongoing,
            TriggerKind::HoldAndRelease(threshold) if was && held_before >= threshold => {
                TriggerState::Triggered
            }
            TriggerKind::HoldAndRelease(_) => TriggerState::None,
            TriggerKind::Tap(threshold) if actuated && held < threshold => TriggerState::Ongoing,
            TriggerKind::Tap(_) if actuated => TriggerState::None,
            TriggerKind::Tap(threshold) if was && held_before < threshold => {
                TriggerState::Triggered
            }
            TriggerKind::Tap(_) => TriggerState::None,
        };
        best = best.max(state);
    }
    memory.actuated = any_actuated;
    memory.held = if any_actuated { held_before + dt } else { 0.0 };
    best
}

/// Degrees of yaw per unit of `AddControllerYawInput`, and of pitch per
/// unit of `AddControllerPitchInput` (observed in UE 5.8.4,
/// `input_look.ues`: look=2,1 turns the control rotation 5 degrees right and
/// 2.5 down a frame; the deprecated `InputYawScale` and `InputPitchScale`
/// defaults, still applied).
pub const INPUT_YAW_SCALE: f64 = 2.5;
pub const INPUT_PITCH_SCALE: f64 = -2.5;

/// `ViewPitchMin` and `ViewPitchMax` of `APlayerCameraManager` (documented defaults).
pub const VIEW_PITCH_LIMIT: f64 = 89.9;

/// The forward and right directions of a yaw, flat on the ground.
fn yaw_axes(yaw: f64) -> (Vector, Vector) {
    let (s, c) = yaw.to_radians().sin_cos();
    (Vector::new(c, s, 0.0), Vector::new(-s, c, 0.0))
}

/// Runs every player controller's input for one frame, before anything ticks
/// (`APlayerController::PlayerTick`: `ProcessPlayerInput`, then
/// `UpdateRotation`, which turns the pawn by `FaceRotation`).
pub(crate) fn process_players(world: &mut World, dt: f64) {
    for pc in world.actors_of_class("PlayerController") {
        let Some(mut controller) = world
            .behavior_mut::<PlayerController>(pc)
            .map(std::mem::take)
        else {
            continue;
        };
        let fired = controller.process_input(world, dt);
        let keys = controller.input.key_changes();
        // Who hears this player's input in Blueprint: the controller, its
        // pawn and any actor that called EnableInput with it.
        let mut listeners = vec![pc];
        listeners.extend(controller.pawn.filter(|&p| world.is_valid(p)));
        controller.input_enabled.retain(|&a| world.is_valid(a));
        for &a in &controller.input_enabled {
            if !listeners.contains(&a) {
                listeners.push(a);
            }
        }
        if let Some(slot) = world.behavior_mut::<PlayerController>(pc) {
            *slot = controller;
        }
        if fired.is_empty() && keys.is_empty() {
            continue;
        }
        for listener in listeners {
            crate::blueprint::input_events(world, listener, &keys, &fired);
        }
    }
}

impl PlayerController {
    /// Returns the action events raised this frame: (action, event, value).
    fn process_input(&mut self, world: &mut World, dt: f64) -> Vec<(String, TriggerEvent, Vector)> {
        let fired = self.input.evaluate(&world.input_assets, dt);
        let mut moves = Vector::ZERO;
        let mut look = (0.0, 0.0);
        for (action, event, value) in &fired {
            for binding in &self.input.bindings {
                if !binding.action.eq_ignore_ascii_case(action) || binding.event != *event {
                    continue;
                }
                match binding.command {
                    PawnCommand::Move => moves = moves + *value,
                    PawnCommand::Look => {
                        look.0 += value.x;
                        look.1 += value.y;
                    }
                    PawnCommand::Jump => self.jump_held = true,
                    PawnCommand::StopJumping => self.jump_held = false,
                    PawnCommand::Crouch => self.crouch = Some(true),
                    PawnCommand::UnCrouch => self.crouch = Some(false),
                }
            }
        }
        // Held script input (`input <Pawn> move= look=`).
        moves = moves + self.held_move;
        look.0 += self.held_look.x;
        look.1 += self.held_look.y;
        // Movement goes along the control yaw as it was before this frame's
        // look input turns it (UE 5.8.4, `input_look.ues` `LookMove`).
        let move_yaw = self.control_rotation.yaw;
        // AddYawInput / AddPitchInput, scaled by InputYawScale and
        // InputPitchScale (2.5 and -2.5 in UE 5.8.4, `input_look.ues`), then
        // the camera manager's pitch limits.
        let mut control = self.control_rotation;
        control.yaw = Rotator::normalize_axis(control.yaw + look.0 * INPUT_YAW_SCALE);
        control.pitch = (Rotator::normalize_axis(control.pitch) + look.1 * INPUT_PITCH_SCALE)
            .clamp(-VIEW_PITCH_LIMIT, VIEW_PITCH_LIMIT);
        self.control_rotation = control;
        self.blend_elapsed += dt;
        let Some(pawn) = self.pawn.filter(|&p| world.is_valid(p)) else {
            return fired;
        };
        let crouch = self.crouch.take();
        let jump = self.jump_held;
        let (forward, right) = yaw_axes(move_yaw);
        let world_move = forward * moves.y + right * moves.x;
        let mut face = None;
        if let Some(movement) = world.component_mut::<CharacterMovementComponent>(pawn) {
            movement.control_rotation = control;
            if world_move != Vector::ZERO {
                movement.add_movement_input(world_move, 1.0);
            }
            if jump {
                movement.jump_pressed = true;
            }
            if let Some(c) = crouch {
                movement.wants_to_crouch = c;
            }
            face = Some((
                movement.use_controller_rotation_pitch,
                movement.use_controller_rotation_yaw,
                movement.use_controller_rotation_roll,
            ));
        }
        // FaceRotation: the pawn takes the control rotation's axes its flags ask for.
        if let Some((pitch, yaw, roll)) = face {
            if pitch || yaw || roll {
                let t = world.world_transform(pawn);
                let now = t.rotation.rotator();
                let next = Rotator::new(
                    if pitch { control.pitch } else { now.pitch },
                    if yaw { control.yaw } else { now.yaw },
                    if roll { control.roll } else { now.roll },
                );
                let differs = (Rotator::normalize_axis(next.pitch - now.pitch)).abs() > 1e-9
                    || (Rotator::normalize_axis(next.yaw - now.yaw)).abs() > 1e-9
                    || (Rotator::normalize_axis(next.roll - now.roll)).abs() > 1e-9;
                if differs {
                    world.set_world_transform(pawn, Transform::new(next, t.translation, t.scale));
                }
            }
        }
        fired
    }
}

/// The player controller possessing `pawn`, or the controller itself if
/// `name` names one.
pub fn controller_for(world: &World, name: &str) -> Result<ActorId, String> {
    let id = world
        .find_actor(name)
        .ok_or_else(|| format!("no actor named '{name}'"))?;
    if world.behavior::<PlayerController>(id).is_some() {
        return Ok(id);
    }
    world
        .player_controller_of(id)
        .ok_or_else(|| format!("'{name}' has no player controller (spawn it with player=true)"))
}

fn flag(key: &str, value: &str) -> Result<bool, String> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("{key}: expected true or false, got '{value}'")),
    }
}

fn number(key: &str, value: &str) -> Result<f64, String> {
    value
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or_else(|| format!("{key}: expected a number, got '{value}'"))
}

/// `x`, `x,y` or `x,y,z`, missing axes zero.
pub fn axes(key: &str, value: &str) -> Result<Vector, String> {
    let parts: Vec<f64> = value
        .split(',')
        .map(|p| number(key, p.trim()))
        .collect::<Result<_, _>>()?;
    match parts[..] {
        [x] => Ok(Vector::new(x, 0.0, 0.0)),
        [x, y] => Ok(Vector::new(x, y, 0.0)),
        [x, y, z] => Ok(Vector::new(x, y, z)),
        _ => Err(format!("{key}: expected x[,y[,z]], got '{value}'")),
    }
}

fn controller_mut(world: &mut World, pc: ActorId) -> &mut PlayerController {
    world
        .behavior_mut::<PlayerController>(pc)
        .expect("controller_for returns player controllers")
}

/// The default context the `play` server and `inputdefaults` install: WASD
/// moves, the arrow keys and the mouse look, space jumps and C crouches
/// while held. Its actions are `IA_Move` (Axis2D, cumulative, so opposite
/// keys cancel), `IA_Look` (Axis2D), `IA_Jump` and `IA_Crouch` (bool).
pub fn install_defaults(world: &mut World, pc: ActorId) {
    let assets = &mut world.input_assets;
    for (name, value_type, accumulation) in [
        ("IA_Move", InputValueType::Axis2D, Accumulation::Cumulative),
        ("IA_Look", InputValueType::Axis2D, Accumulation::Cumulative),
        (
            "IA_Jump",
            InputValueType::Bool,
            Accumulation::TakeHighestAbsoluteValue,
        ),
        (
            "IA_Crouch",
            InputValueType::Bool,
            Accumulation::TakeHighestAbsoluteValue,
        ),
    ] {
        assets.define_action(InputAction {
            name: name.to_string(),
            value_type,
            accumulation,
        });
    }
    if assets.context("IMC_Default").is_none() {
        let negate = InputModifier::Negate {
            x: true,
            y: true,
            z: true,
        };
        let map = |key: &str, action: &str, modifiers: Vec<InputModifier>| KeyMapping {
            key: key.to_string(),
            action: action.to_string(),
            modifiers,
            triggers: Vec::new(),
        };
        // Arrow keys turn 2 degrees a frame (0.8 * 2.5), the mouse 0.2 degrees
        // per unit; up (Y) is negated, as pitch input turns down.
        let turn = InputModifier::Scalar(Vector::new(0.8, 0.8, 0.8));
        let mouse = InputModifier::Scalar(Vector::new(0.08, 0.08, 0.08));
        let negate_y = InputModifier::Negate {
            x: false,
            y: true,
            z: false,
        };
        for mapping in [
            map("W", "IA_Move", vec![InputModifier::SwizzleYXZ]),
            map("S", "IA_Move", vec![InputModifier::SwizzleYXZ, negate]),
            map("D", "IA_Move", vec![]),
            map("A", "IA_Move", vec![negate]),
            map("Right", "IA_Look", vec![turn]),
            map("Left", "IA_Look", vec![negate, turn]),
            map(
                "Up",
                "IA_Look",
                vec![InputModifier::SwizzleYXZ, negate, turn],
            ),
            map("Down", "IA_Look", vec![InputModifier::SwizzleYXZ, turn]),
            map("Mouse2D", "IA_Look", vec![negate_y, mouse]),
            map("SpaceBar", "IA_Jump", vec![]),
            map("C", "IA_Crouch", vec![]),
        ] {
            assets.map_key("IMC_Default", mapping);
        }
    }
    let controller = controller_mut(world, pc);
    controller.input.add_context("IMC_Default", 0);
    controller.input.bindings.retain(|b| {
        !["IA_Move", "IA_Look", "IA_Jump", "IA_Crouch"]
            .iter()
            .any(|a| b.action.eq_ignore_ascii_case(a))
    });
    for (action, event, command) in [
        ("IA_Move", TriggerEvent::Triggered, PawnCommand::Move),
        ("IA_Look", TriggerEvent::Triggered, PawnCommand::Look),
        ("IA_Jump", TriggerEvent::Started, PawnCommand::Jump),
        ("IA_Jump", TriggerEvent::Completed, PawnCommand::StopJumping),
        ("IA_Crouch", TriggerEvent::Started, PawnCommand::Crouch),
        ("IA_Crouch", TriggerEvent::Completed, PawnCommand::UnCrouch),
    ] {
        controller.input.bindings.push(ActionBinding {
            action: action.to_string(),
            event,
            command,
        });
    }
}

fn trigger_arg(value: &str, threshold: Option<f64>) -> Result<TriggerKind, String> {
    Ok(match value.to_ascii_lowercase().as_str() {
        "down" => TriggerKind::Down,
        "pressed" => TriggerKind::Pressed,
        "released" => TriggerKind::Released,
        "hold" => TriggerKind::Hold(threshold.unwrap_or(1.0)),
        "holdandrelease" | "holdrelease" => TriggerKind::HoldAndRelease(threshold.unwrap_or(1.0)),
        "tap" => TriggerKind::Tap(threshold.unwrap_or(0.2)),
        _ => {
            return Err(format!(
            "trigger: expected down, pressed, released, hold, holdandrelease or tap, got '{value}'"
        ))
        }
    })
}

/// The input scene commands (see `script::HELP`): `inputaction`, `inputmap`,
/// `inputcontext`, `inputbind`, `inputdefaults`, `press`, `release`.
pub(crate) fn command(
    world: &mut World,
    command: &str,
    positional: &[&str],
    pairs: &[(&str, &str)],
) -> Result<Vec<String>, String> {
    match (command, positional) {
        ("inputaction", [name]) => {
            let mut action = InputAction {
                name: name.to_string(),
                value_type: InputValueType::Bool,
                accumulation: Accumulation::TakeHighestAbsoluteValue,
            };
            for &(k, v) in pairs {
                match k {
                    "type" => {
                        action.value_type = InputValueType::parse(v).ok_or_else(|| {
                            format!("type: expected bool, axis1d, axis2d or axis3d, got '{v}'")
                        })?
                    }
                    "accumulate" => {
                        action.accumulation = match v {
                            "highest" => Accumulation::TakeHighestAbsoluteValue,
                            "cumulative" => Accumulation::Cumulative,
                            _ => {
                                return Err(format!(
                                    "accumulate: expected highest or cumulative, got '{v}'"
                                ))
                            }
                        }
                    }
                    _ => return Err(format!("unknown inputaction option '{k}'")),
                }
            }
            world.input_assets.define_action(action);
        }
        ("inputmap", [context, key, action]) => {
            if world.input_assets.action(action).is_none() {
                return Err(format!(
                    "no input action '{action}' (define it with inputaction)"
                ));
            }
            let mut modifiers = Vec::new();
            let mut kinds = Vec::new();
            let mut threshold = None;
            let mut actuation = 0.5;
            for &(k, v) in pairs {
                match k {
                    "negate" => {
                        let axes = match v {
                            "true" | "xyz" => (true, true, true),
                            "x" => (true, false, false),
                            "y" => (false, true, false),
                            "z" => (false, false, true),
                            "xy" => (true, true, false),
                            "false" => continue,
                            _ => {
                                return Err(format!(
                                    "negate: expected true, x, y, z or xy, got '{v}'"
                                ))
                            }
                        };
                        modifiers.push(InputModifier::Negate {
                            x: axes.0,
                            y: axes.1,
                            z: axes.2,
                        });
                    }
                    "swizzle" => modifiers.push(match v {
                        "yxz" | "true" => InputModifier::SwizzleYXZ,
                        "zyx" => InputModifier::SwizzleZYX,
                        _ => return Err(format!("swizzle: expected yxz or zyx, got '{v}'")),
                    }),
                    "scale" => {
                        let s = axes(k, v)?;
                        let s = if v.contains(',') {
                            s
                        } else {
                            Vector::new(s.x, s.x, s.x)
                        };
                        modifiers.push(InputModifier::Scalar(s));
                    }
                    "deadzone" => {
                        let d = axes(k, v)?;
                        modifiers.push(InputModifier::DeadZone {
                            lower: d.x,
                            upper: if v.contains(',') { d.y } else { 1.0 },
                        });
                    }
                    "trigger" => kinds.push(v),
                    "threshold" => threshold = Some(number(k, v)?),
                    "actuation" => actuation = number(k, v)?,
                    _ => return Err(format!("unknown inputmap option '{k}'")),
                }
            }
            let triggers = kinds
                .into_iter()
                .map(|kind| {
                    Ok(InputTrigger {
                        kind: trigger_arg(kind, threshold)?,
                        actuation_threshold: actuation,
                    })
                })
                .collect::<Result<Vec<_>, String>>()?;
            world.input_assets.map_key(
                context,
                KeyMapping {
                    key: key.to_string(),
                    action: action.to_string(),
                    modifiers,
                    triggers,
                },
            );
        }
        ("inputcontext", [player, context]) => {
            let pc = controller_for(world, player)?;
            let mut priority = 0;
            let mut remove = false;
            for &(k, v) in pairs {
                match k {
                    "priority" => priority = number(k, v)? as i32,
                    "remove" => remove = flag(k, v)?,
                    _ => return Err(format!("unknown inputcontext option '{k}'")),
                }
            }
            if !remove && world.input_assets.context(context).is_none() {
                return Err(format!(
                    "no mapping context '{context}' (map keys with inputmap)"
                ));
            }
            let input = &mut controller_mut(world, pc).input;
            if remove {
                input.remove_context(context);
            } else {
                input.add_context(context, priority);
            }
        }
        ("inputbind", [player, action, what]) => {
            let pc = controller_for(world, player)?;
            let command = PawnCommand::parse(what).ok_or_else(|| {
                format!("inputbind: expected move, look, jump, stopjumping, crouch or uncrouch, got '{what}'")
            })?;
            let mut event = TriggerEvent::Triggered;
            for &(k, v) in pairs {
                match k {
                    "on" => {
                        event = TriggerEvent::parse(v).ok_or_else(|| {
                            format!("on: expected started, ongoing, triggered, completed or canceled, got '{v}'")
                        })?
                    }
                    _ => return Err(format!("unknown inputbind option '{k}'")),
                }
            }
            controller_mut(world, pc)
                .input
                .bindings
                .push(ActionBinding {
                    action: action.to_string(),
                    event,
                    command,
                });
        }
        ("inputdefaults", [player]) => {
            if let Some((k, _)) = pairs.first() {
                return Err(format!("unexpected argument '{k}='"));
            }
            let pc = controller_for(world, player)?;
            install_defaults(world, pc);
        }
        ("press", [player, key]) => {
            let pc = controller_for(world, player)?;
            let mut value = Vector::new(1.0, 0.0, 0.0);
            for &(k, v) in pairs {
                match k {
                    "value" => value = axes(k, v)?,
                    _ => return Err(format!("unknown press option '{k}'")),
                }
            }
            controller_mut(world, pc).input.press(key, value);
        }
        ("release", [player, key]) => {
            if let Some((k, _)) = pairs.first() {
                return Err(format!("unexpected argument '{k}='"));
            }
            let pc = controller_for(world, player)?;
            controller_mut(world, pc).input.release(key);
        }
        ("actions", [player]) => {
            let pc = controller_for(world, player)?;
            let assets = world.input_assets.clone();
            let input = &controller_mut(world, pc).input;
            return Ok(input
                .actions
                .values()
                .map(|a| {
                    let events: Vec<&str> = a.events.iter().map(|e| e.name()).collect();
                    format!(
                        "{:?} value={},{},{} events={}",
                        a.state,
                        num(a.value.x),
                        num(a.value.y),
                        num(a.value.z),
                        events.join(",")
                    )
                })
                .zip(input.actions.keys())
                .map(|(text, name)| {
                    let name = assets.action(name).map_or(name.as_str(), |a| &a.name);
                    format!("{name}: {text}")
                })
                .collect());
        }
        _ => return Err(format!("bad {command} command")),
    }
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assets() -> InputAssets {
        let mut a = InputAssets::default();
        a.define_action(InputAction {
            name: "Fire".into(),
            value_type: InputValueType::Bool,
            accumulation: Accumulation::TakeHighestAbsoluteValue,
        });
        a
    }

    fn run(trigger: TriggerKind, held: &[bool]) -> Vec<Vec<TriggerEvent>> {
        let mut a = assets();
        a.map_key(
            "C",
            KeyMapping {
                key: "F".into(),
                action: "Fire".into(),
                modifiers: vec![],
                triggers: vec![InputTrigger::new(trigger)],
            },
        );
        let mut p = PlayerInput::default();
        p.add_context("C", 0);
        held.iter()
            .map(|&down| {
                if down {
                    p.press("F", Vector::new(1.0, 0.0, 0.0));
                } else {
                    p.release("F");
                }
                p.evaluate(&a, 0.1);
                p.action("Fire").map_or(vec![], |i| i.events.clone())
            })
            .collect()
    }

    use TriggerEvent::*;

    #[test]
    fn pressed_triggers_once_then_completes() {
        let e = run(TriggerKind::Pressed, &[true, true, false]);
        assert_eq!(e, vec![vec![Started, Triggered], vec![Completed], vec![]]);
    }

    #[test]
    fn released_is_ongoing_then_triggers_on_release() {
        let e = run(TriggerKind::Released, &[true, true, false, false]);
        assert_eq!(
            e,
            vec![
                vec![Started],
                vec![Ongoing],
                vec![Triggered],
                vec![Completed]
            ]
        );
    }

    #[test]
    fn hold_triggers_after_threshold_and_cancels_if_let_go_early() {
        let e = run(TriggerKind::Hold(0.25), &[true, true, true, true, false]);
        assert_eq!(
            e,
            vec![
                vec![Started],
                vec![Ongoing],
                vec![Triggered],
                vec![Triggered],
                vec![Completed]
            ]
        );
        let e = run(TriggerKind::Hold(0.25), &[true, false]);
        assert_eq!(e, vec![vec![Started], vec![Canceled]]);
    }

    #[test]
    fn tap_triggers_only_when_let_go_quickly() {
        let e = run(TriggerKind::Tap(0.2), &[true, false, false]);
        assert_eq!(e, vec![vec![Started], vec![Triggered], vec![Completed]]);
        let e = run(TriggerKind::Tap(0.25), &[true, true, true, false]);
        assert_eq!(
            e,
            vec![vec![Started], vec![Ongoing], vec![Canceled], vec![]]
        );
    }

    #[test]
    fn cumulative_cancels_and_highest_keeps_diagonals() {
        let values = [Vector::new(0.0, 1.0, 0.0), Vector::new(0.0, -1.0, 0.0)];
        assert_eq!(accumulate(&values, Accumulation::Cumulative), Vector::ZERO);
        let values = [Vector::new(0.0, 1.0, 0.0), Vector::new(1.0, 0.0, 0.0)];
        assert_eq!(
            accumulate(&values, Accumulation::TakeHighestAbsoluteValue),
            Vector::new(1.0, 1.0, 0.0)
        );
    }

    #[test]
    fn higher_priority_context_consumes_its_keys() {
        let mut a = assets();
        a.define_action(InputAction {
            name: "Alt".into(),
            value_type: InputValueType::Bool,
            accumulation: Accumulation::TakeHighestAbsoluteValue,
        });
        let map = |action: &str| KeyMapping {
            key: "F".into(),
            action: action.into(),
            modifiers: vec![],
            triggers: vec![],
        };
        a.map_key("Low", map("Fire"));
        a.map_key("High", map("Alt"));
        let mut p = PlayerInput::default();
        p.add_context("Low", 0);
        p.add_context("High", 5);
        p.press("F", Vector::new(1.0, 0.0, 0.0));
        p.evaluate(&a, 0.1);
        assert_eq!(p.action("Alt").unwrap().state, TriggerState::Triggered);
        assert!(p
            .action("Fire")
            .is_none_or(|f| f.state == TriggerState::None));
    }

    #[test]
    fn mouse_movement_is_read_once() {
        let mut a = InputAssets::default();
        a.define_action(InputAction {
            name: "Look".into(),
            value_type: InputValueType::Axis2D,
            accumulation: Accumulation::TakeHighestAbsoluteValue,
        });
        a.map_key(
            "C",
            KeyMapping {
                key: "Mouse2D".into(),
                action: "Look".into(),
                modifiers: vec![],
                triggers: vec![],
            },
        );
        let mut p = PlayerInput::default();
        p.add_context("C", 0);
        p.press("Mouse2D", Vector::new(3.0, 1.0, 0.0));
        p.press("Mouse2D", Vector::new(2.0, 0.0, 0.0));
        p.evaluate(&a, 0.1);
        assert_eq!(p.action_value("Look"), Vector::new(5.0, 1.0, 0.0));
        p.evaluate(&a, 0.1);
        assert_eq!(p.action_value("Look"), Vector::ZERO);
    }
}
