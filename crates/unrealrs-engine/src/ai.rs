//! AI movement: `AAIController::MoveToLocation` / `MoveToActor` and the
//! `UPathFollowingComponent` that walks a character along the path, by
//! requesting velocities from its `CharacterMovementComponent`.
//!
//! Clean-room: from Unreal's public docs and behaviour recorded in UE 5.8.4
//! (`conformance/unreal/probes/nav_*.ues`), not from Unreal's source. What the
//! recordings show, and this follows:
//!
//! - A move is requested before a frame; the path is found at once. Each frame
//!   the controller first turns the pawn (yaw only, at once) toward its focal
//!   point as seen from where the pawn began the frame; the character moves with
//!   the velocity requested last frame; then path following checks the move and
//!   requests the next velocity. So nothing moves on the first frame.
//! - The requested velocity points at the current path point, at the character's
//!   top speed; on the last segment at `distance / dt` if that is less, so the
//!   character lands on the goal. The character steers and accelerates toward it
//!   (see `requested_move_velocity`).
//! - A path point is left behind once the character has passed it (along the
//!   segment toward it); the focal point is the segment's end pushed on 500 cm
//!   along the segment, or a goal actor itself on the last segment.
//! - The move succeeds when the character's centre is within the acceptance
//!   radius of the goal (of the path's end, for a location), horizontally (`-1` for 10 % of its radius; plus 110 % of
//!   its radius with stop-on-overlap), or when it bumps into a goal actor; on a partial path,
//!   also when it is that near the end of the path. Then the character stops dead.
//! - A move to an actor follows the actor on the last segment, and every 0.5 s
//!   finds a new path if the actor is more than 100 cm from the path's end.
//! - Every 0.5 s the character's location is sampled; when the last ten samples
//!   all lie within 10 cm of their centre, the move ends `Blocked`.
//!
//! Focus (`SetFocus`, `SetFocalPoint`, `ClearFocus`; documented: three
//! priorities, `Default` < `Move` < `Gameplay`, the highest one set wins, and
//! path following sets the `Move` one). Recorded in UE 5.8.4
//! (`conformance/unreal/probes/ai_focus.ues`):
//!
//! - The controller's control rotation points at the focal point, from the pawn's
//!   location at the start of the frame; at a focus actor where that actor is when
//!   the controller ticks (after its own move, if it moved first this frame), with
//!   pitch from the pawn's eyes (`BaseEyeHeight`, 64 cm) to the actor's location;
//!   at a focal point with no pitch.
//! - A pawn with `bUseControllerRotationYaw` (a character's default) takes the
//!   control rotation's yaw at once; without it, it keeps its own.
//! - With no focal point, the control rotation is the pawn's rotation
//!   (`bSetControlRotationFromPawnOrientation`).
//! - A gameplay focus outranks the move's: a moving pawn faces it, strafing or
//!   not (`bAllowStrafe` changed nothing seen), and turns back along its path when
//!   it is cleared.

use unrealrs_core::{Rotator, Vector};

use crate::collision::Shape;
use crate::gameplay::{CharacterMovementComponent, ShapeComponent};
use crate::nav::NavPath;
use crate::world::{ActorId, Component, TickGroup, World};

/// `UPathFollowingComponent`'s share of the agent radius used as the default
/// acceptance radius (UE 5.8.4 logs 3.4 cm for a 34 cm capsule).
const DEFAULT_ACCEPTANCE_PCT: f64 = 0.1;
/// `MinAgentRadiusPct`: the share of the agent's radius that stop-on-overlap
/// adds to the acceptance radius (UE 5.8.4 stops a 34 cm capsule within 40.8 cm
/// of the goal by default, 87.4 cm with an acceptance radius of 50:
/// `nav_open.ues`).
const MIN_AGENT_RADIUS_PCT: f64 = 1.1;
/// `MinAgentHalfHeightPct`: how far, in agent half-heights, the goal may be
/// above or below the agent's feet and still be reached.
const MIN_AGENT_HALF_HEIGHT_PCT: f64 = 1.05;
/// Block detection (`BlockDetectionDistance`, `Interval`, `SampleCount`).
const BLOCK_DISTANCE: f64 = 10.0;
const BLOCK_INTERVAL: f64 = 0.5;
const BLOCK_SAMPLES: usize = 10;
/// How far past a segment's end the controller looks while following it.
const FOCAL_DISTANCE: f64 = 500.0;
/// How often a move to an actor checks whether the actor has left the path's
/// end, and by how much it must have to find a new path.
const REPATH_INTERVAL: f64 = 0.5;
const REPATH_DISTANCE: f64 = 100.0;
/// Frames between a path being dropped because the navmesh under it was
/// rebuilt and a new one being found.
const REPATH_FRAMES: u32 = 2;
/// How near a path point (other than the last) the character must come to
/// leave it behind before passing it. UE 5.8.4 leaves a corner 1.64 cm away
/// (`nav_concave.ues`, B) and keeps one 1.77 cm away (`nav_regions.ues`, E).
const WAYPOINT_RADIUS: f64 = 1.7;

/// Where a move goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MoveGoal {
    Location(Vector),
    Actor(ActorId),
}

/// `MoveToLocation` / `MoveToActor`'s parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MoveRequest {
    pub goal: MoveGoal,
    /// cm; negative for the default.
    pub acceptance_radius: f64,
    /// Add the agent's radius to the acceptance radius (`bStopOnOverlap`).
    pub stop_on_overlap: bool,
    /// Find a path over the navmesh; otherwise walk straight at the goal.
    pub use_pathfinding: bool,
    /// Move the goal onto the navmesh first (`bProjectDestinationToNavigation`).
    pub project_goal: bool,
    /// Accept a path that ends short of an unreachable goal (`bAllowPartialPath`).
    pub allow_partial: bool,
    /// The query filter (`FilterClass`), by its index in the world's
    /// navigation definitions; `None` for the default.
    pub filter: Option<usize>,
    /// `bCanStrafe` / `bAllowStrafe`. Kept for scripts: UE 5.8.4 moved and turned
    /// pawns the same with and without it (`ai_focus.ues`, `nav_open.ues`).
    pub allow_strafe: bool,
    /// Log `MoveRequest <Pawn> <result>` (a behaviour tree's `MoveTo` task
    /// does not: UE 5.8.4 reports only the controller's own requests, as seen
    /// in `ai_bt.ues`).
    pub log_request: bool,
}

impl MoveRequest {
    pub fn new(goal: MoveGoal) -> Self {
        Self {
            goal,
            acceptance_radius: -1.0,
            stop_on_overlap: true,
            use_pathfinding: true,
            project_goal: false,
            allow_partial: true,
            filter: None,
            allow_strafe: true,
            log_request: true,
        }
    }
}

/// `EAIFocusPriority`: a controller keeps one focus per priority, and looks at
/// the highest one set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FocusPriority {
    Default = 0,
    /// Set by path following while a move is under way.
    Move = 1,
    Gameplay = 2,
}

impl FocusPriority {
    /// `default`, `move` or `gameplay`.
    pub fn parse(text: &str) -> Option<Self> {
        match text.to_ascii_lowercase().as_str() {
            "default" => Some(Self::Default),
            "move" => Some(Self::Move),
            "gameplay" => Some(Self::Gameplay),
            _ => None,
        }
    }
}

/// What a controller focuses on: a point (`SetFocalPoint`) or an actor (`SetFocus`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FocusTarget {
    Point(Vector),
    Actor(ActorId),
}

/// `ACharacter`'s `BaseEyeHeight`: the controller looks from this far above the
/// pawn's location (UE 5.8.4 pitches toward a focus actor from 64 cm up:
/// `ai_focus.ues`).
pub const BASE_EYE_HEIGHT: f64 = 64.0;

/// `EPathFollowingRequestResult`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveRequestResult {
    Failed,
    AlreadyAtGoal,
    RequestSuccessful,
}

/// `EPathFollowingResult`, as a finished move reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveResult {
    Success,
    Blocked,
    Aborted,
    Invalid,
}

#[derive(Clone, Debug)]
struct ActiveMove {
    goal: MoveGoal,
    path: Vec<Vector>,
    partial: bool,
    /// The tiles the path crosses, and the navmesh generation it was found on.
    tiles: Vec<(i32, i32)>,
    generation: u64,
    /// Whether the path was found over the navmesh (not straight at the goal).
    uses_navmesh: bool,
    /// Frames until a path dropped after a rebuild is found again, and the
    /// velocity last requested, requested again meanwhile.
    repath_wait: Option<u32>,
    last_request: Option<Vector>,
    /// The path point being walked to.
    segment: usize,
    /// The acceptance radius, with the agent's radius if stopping on overlap.
    acceptance: f64,
    /// The acceptance radius at the end of a partial path.
    end_acceptance: f64,
    allow_partial: bool,
    filter: Option<usize>,
    samples: Vec<Vector>,
    since_sample: f64,
    since_observe: f64,
}

/// An AI controller possessing its pawn, with its path following: give the pawn
/// this component (`spawn ... ai=true`) and order it with [`move_to`].
#[derive(Default)]
pub struct AIControllerComponent {
    active: Option<ActiveMove>,
    /// The focus at each priority (`FocusPriority as usize`).
    focus: [Option<FocusTarget>; 3],
    /// Moves requested so far, and the last one to finish with its result, for
    /// behaviour tree tasks waiting on their move.
    pub(crate) move_count: u64,
    pub(crate) last_finished: Option<(u64, MoveResult)>,
    /// The path as last written to the frame log, so only changes are written.
    logged_path: Vec<Vector>,
    /// The controller's team (`SetGenericTeamId`; `team <Pawn> <id>`), which
    /// its perception judges others by. NoTeam by default.
    pub team: crate::perception::TeamId,
}

/// An AI controller possesses a character (`SpawnDefaultController`, what
/// `spawn ... ai=true` does): the pawn gets an [`AIControllerComponent`] after
/// its movement, whose move it follows up each frame, and its movement counts
/// as controlled. For game code spawning AI pawns at run time; fails without a
/// `CharacterMovementComponent` (give the pawn one, and a blocking shape, first).
pub fn possess(world: &mut World, pawn: ActorId) -> Result<(), String> {
    let name = world.actor_name(pawn);
    let movement = world
        .component_mut::<CharacterMovementComponent>(pawn)
        .ok_or_else(|| format!("'{name}' is not a character (no character movement)"))?;
    movement.controlled = true;
    if world.component::<AIControllerComponent>(pawn).is_none() {
        world.add_component(pawn, AIControllerComponent::default());
    }
    Ok(())
}

impl AIControllerComponent {
    /// The path being followed (empty when idle).
    pub fn path(&self) -> &[Vector] {
        match &self.active {
            Some(m) if m.repath_wait.is_none() => m.path.as_slice(),
            _ => &[],
        }
    }

    /// Whether a move is under way.
    pub fn is_moving(&self) -> bool {
        self.active.is_some()
    }

    /// The focus at a priority (`GetFocusActorForPriority` / `GetFocalPointForPriority`).
    pub fn focus(&self, priority: FocusPriority) -> Option<FocusTarget> {
        self.focus[priority as usize]
    }

    /// The focus looked at: the highest priority one set.
    pub fn current_focus(&self) -> Option<(FocusPriority, FocusTarget)> {
        [
            FocusPriority::Gameplay,
            FocusPriority::Move,
            FocusPriority::Default,
        ]
        .into_iter()
        .find_map(|p| self.focus[p as usize].map(|f| (p, f)))
    }
}

/// `SetFocus` / `SetFocalPoint`: the AI pawn's controller looks at `target`
/// whenever no higher priority focus is set.
pub fn set_focus(
    world: &mut World,
    pawn: ActorId,
    target: FocusTarget,
    priority: FocusPriority,
) -> Result<(), String> {
    let name = world.actor_name(pawn);
    let ai = world
        .component_mut::<AIControllerComponent>(pawn)
        .ok_or_else(|| format!("'{name}' has no AI controller (spawn it with ai=true)"))?;
    ai.focus[priority as usize] = Some(target);
    Ok(())
}

/// `ClearFocus`: forgets the focus at `priority`.
pub fn clear_focus(
    world: &mut World,
    pawn: ActorId,
    priority: FocusPriority,
) -> Result<(), String> {
    let name = world.actor_name(pawn);
    let ai = world
        .component_mut::<AIControllerComponent>(pawn)
        .ok_or_else(|| format!("'{name}' has no AI controller (spawn it with ai=true)"))?;
    ai.focus[priority as usize] = None;
    Ok(())
}

/// The velocity a walking character ends a frame with when path following
/// requests `requested` (`UCharacterMovementComponent::RequestDirectMove` with
/// acceleration, as UE 5.8.4 moves: `nav_box.ues`, `nav_open.ues`): friction
/// first turns the velocity toward the request, keeping its speed, then it changes
/// by at most `max_acceleration * dt` toward the request, and its speed is capped
/// at the requested speed.
pub fn requested_move_velocity(
    velocity: Vector,
    requested: Vector,
    max_acceleration: f64,
    ground_friction: f64,
    dt: f64,
) -> Vector {
    let v = Vector::new(velocity.x, velocity.y, 0.0);
    let want = Vector::new(requested.x, requested.y, 0.0);
    let speed_wanted = want.size();
    if speed_wanted <= 0.0 {
        return v;
    }
    let dir = want / speed_wanted;
    let turned = v - (v - dir * v.size()) * (ground_friction * dt).min(1.0);
    let change = want - turned;
    let step = max_acceleration * dt;
    let next = if change.size() <= step {
        want
    } else {
        turned + change / change.size() * step
    };
    let speed = next.size();
    if speed > speed_wanted {
        next * (speed_wanted / speed)
    } else {
        next
    }
}

/// The capsule (radius, half height) of the pawn's own shape, if it is one.
fn capsule(world: &World, id: ActorId) -> Option<(f64, f64)> {
    match world.component::<ShapeComponent>(id)?.shape {
        Shape::Capsule {
            radius,
            half_height,
        } => {
            let s = world.world_transform(id).scale;
            Some((radius * s.x.abs().min(s.y.abs()), half_height * s.z.abs()))
        }
        _ => None,
    }
}

/// `GetNavAgentLocation`: a capsule's foot, or else the actor's location.
fn nav_location(world: &World, id: ActorId) -> Vector {
    let at = world.location(id);
    match capsule(world, id) {
        Some((_, half)) => at - Vector::new(0.0, 0.0, half),
        None => at,
    }
}

fn flat_distance(a: Vector, b: Vector) -> f64 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
}

fn result_name(result: MoveResult) -> &'static str {
    match result {
        MoveResult::Success => "Success",
        MoveResult::Blocked => "Blocked",
        MoveResult::Aborted => "Aborted",
        MoveResult::Invalid => "Invalid",
    }
}

/// Where the goal is now: a location, or an actor's navigation location.
fn goal_location(world: &World, goal: MoveGoal) -> Option<Vector> {
    match goal {
        MoveGoal::Location(p) => Some(p),
        MoveGoal::Actor(id) => world.is_valid(id).then(|| nav_location(world, id)),
    }
}

/// Whether the pawn is within `radius` of `goal` horizontally, and near enough
/// in height.
fn within(world: &World, pawn: ActorId, goal: Vector, radius: f64) -> bool {
    let at = world.location(pawn);
    let feet = nav_location(world, pawn);
    let half = capsule(world, pawn).map_or(0.0, |(_, h)| h);
    flat_distance(at, goal) <= radius + 1e-6
        && (goal.z - feet.z).abs() <= half * MIN_AGENT_HALF_HEIGHT_PCT + 1e-6
}

/// Orders an AI pawn to move (`MoveToLocation` / `MoveToActor`): aborts any move
/// under way, finds a path, and logs `MoveRequest <Pawn> <result>` (and
/// `MoveCompleted` when the move ends at once).
pub fn move_to(
    world: &mut World,
    pawn: ActorId,
    request: MoveRequest,
) -> Result<MoveRequestResult, String> {
    if world.component::<AIControllerComponent>(pawn).is_none() {
        return Err(format!(
            "'{}' has no AI controller (spawn it with ai=true)",
            world.actor_name(pawn)
        ));
    }
    let name = world.actor_name(pawn);
    if world
        .component::<AIControllerComponent>(pawn)
        .is_some_and(AIControllerComponent::is_moving)
    {
        finish(world, pawn, MoveResult::Aborted, false);
    }
    if let Some(ai) = world.component_mut::<AIControllerComponent>(pawn) {
        ai.move_count += 1;
    }
    let radius = capsule(world, pawn).map_or(0.0, |(r, _)| r);
    let default_acceptance = radius * DEFAULT_ACCEPTANCE_PCT;
    let acceptance = if request.acceptance_radius < 0.0 {
        default_acceptance
    } else {
        request.acceptance_radius
    };
    let overlap = if request.stop_on_overlap {
        radius * MIN_AGENT_RADIUS_PCT
    } else {
        0.0
    };
    let (acceptance, end_acceptance) = (acceptance + overlap, default_acceptance + overlap);
    let log_request = request.log_request;
    let fail = |world: &mut World| {
        note_finished(world, pawn, MoveResult::Invalid);
        world.log(format!("MoveCompleted {name} Invalid"));
        if log_request {
            world.log(format!("MoveRequest {name} Failed"));
        }
        Ok(MoveRequestResult::Failed)
    };
    let Some(mut goal) = goal_location(world, request.goal) else {
        return fail(world);
    };
    let navmesh = world.navmesh();
    if request.project_goal {
        match navmesh.as_ref().and_then(|m| m.find_nearest(goal)) {
            Some((_, p)) => goal = p,
            None => return fail(world),
        }
    }
    let goal_spec = match request.goal {
        MoveGoal::Location(_) => MoveGoal::Location(goal),
        actor => actor,
    };
    if within(world, pawn, goal, acceptance) {
        note_finished(world, pawn, MoveResult::Success);
        world.log(format!("MoveCompleted {name} Success"));
        if log_request {
            world.log(format!("MoveRequest {name} AlreadyAtGoal"));
        }
        return Ok(MoveRequestResult::AlreadyAtGoal);
    }
    let from = nav_location(world, pawn);
    let path = if request.use_pathfinding {
        let costs = world.nav_costs(request.filter);
        match navmesh
            .as_ref()
            .and_then(|m| m.find_path_with(from, goal, request.allow_partial, &costs))
        {
            Some(path) => path,
            None => return fail(world),
        }
    } else {
        NavPath {
            points: vec![from, goal],
            partial: false,
            tiles: Vec::new(),
        }
    };
    let generation = world.navmesh_changes().0;
    let mv = ActiveMove {
        goal: goal_spec,
        partial: path.partial,
        path: path.points,
        tiles: path.tiles,
        generation,
        uses_navmesh: request.use_pathfinding,
        repath_wait: None,
        last_request: None,
        segment: 1,
        acceptance,
        end_acceptance,
        allow_partial: request.allow_partial,
        filter: request.filter,
        samples: Vec::new(),
        since_sample: 0.0,
        since_observe: 0.0,
    };
    let focus = focus_for(&mv);
    if let Some(ai) = world.component_mut::<AIControllerComponent>(pawn) {
        ai.active = Some(mv);
        ai.focus[FocusPriority::Move as usize] = Some(focus);
    }
    if log_request {
        world.log(format!("MoveRequest {name} RequestSuccessful"));
    }
    Ok(MoveRequestResult::RequestSuccessful)
}

/// The last move a pawn finished, as (its request number, `EPathFollowingResult`
/// name): a script's `MoveCompleted` event is raised from it.
pub fn last_move(world: &World, pawn: ActorId) -> Option<(u64, &'static str)> {
    let ai = world.component::<AIControllerComponent>(pawn)?;
    ai.last_finished.map(|(n, r)| (n, result_name(r)))
}

/// Whether a pawn's AI controller is following a path (`GetMoveStatus`).
pub fn is_moving(world: &World, pawn: ActorId) -> bool {
    world
        .component::<AIControllerComponent>(pawn)
        .is_some_and(AIControllerComponent::is_moving)
}

impl MoveRequestResult {
    /// `EPathFollowingRequestResult`'s name.
    pub fn name(self) -> &'static str {
        match self {
            MoveRequestResult::Failed => "Failed",
            MoveRequestResult::AlreadyAtGoal => "AlreadyAtGoal",
            MoveRequestResult::RequestSuccessful => "RequestSuccessful",
        }
    }
}

/// `StopMovement`: ends the move under way as `Aborted` and stops the pawn dead.
pub fn stop_movement(world: &mut World, pawn: ActorId) {
    if world
        .component::<AIControllerComponent>(pawn)
        .is_some_and(AIControllerComponent::is_moving)
    {
        finish(world, pawn, MoveResult::Aborted, true);
    }
}

/// Ends the move under way, logging `MoveCompleted <Pawn> <result>`; with `stop`
/// the character stops dead (`bStopMovementOnFinish`).
fn finish(world: &mut World, pawn: ActorId, result: MoveResult, stop: bool) {
    if let Some(ai) = world.component_mut::<AIControllerComponent>(pawn) {
        ai.active = None;
        ai.focus[FocusPriority::Move as usize] = None;
        ai.last_finished = Some((ai.move_count, result));
    }
    if stop {
        if let Some(cmc) = world.component_mut::<CharacterMovementComponent>(pawn) {
            cmc.velocity = Vector::ZERO;
            cmc.requested_velocity = None;
        }
    }
    world.log(format!(
        "MoveCompleted {} {}",
        world.actor_name(pawn),
        result_name(result)
    ));
}

/// Notes a move that ended as soon as it was requested.
fn note_finished(world: &mut World, pawn: ActorId, result: MoveResult) {
    if let Some(ai) = world.component_mut::<AIControllerComponent>(pawn) {
        ai.last_finished = Some((ai.move_count, result));
    }
}

/// The focal point while walking to the current path point.
fn focus_for(mv: &ActiveMove) -> FocusTarget {
    let last = mv.segment + 1 >= mv.path.len();
    if let (true, MoveGoal::Actor(id)) = (last, mv.goal) {
        return FocusTarget::Actor(id);
    }
    let end = mv.path[mv.segment];
    let start = mv.path[mv.segment - 1];
    let dir = Vector::new(end.x - start.x, end.y - start.y, 0.0);
    let len = dir.size();
    if len > 0.0 {
        FocusTarget::Point(end + dir * (FOCAL_DISTANCE / len))
    } else {
        FocusTarget::Point(end)
    }
}

/// Whether the pawn bumped into the goal actor this frame.
fn hit_goal(world: &World, pawn: ActorId, goal: ActorId) -> bool {
    let wanted = format!("Hit {} {}", world.actor_name(pawn), world.actor_name(goal));
    world
        .events
        .iter()
        .rev()
        .take_while(|e| e.frame == world.frame())
        .any(|e| e.message == wanted)
}

impl AIControllerComponent {
    /// The controller's part (`UpdateControlRotation`): point the control
    /// rotation at the focal point, from where the pawn began the frame, and turn
    /// the pawn to its yaw.
    fn face_focus(&self, owner: ActorId, world: &mut World) {
        let mut transform = world.world_transform(owner);
        let Some((priority, focus)) = self.current_focus() else {
            // No focal point: the control rotation follows the pawn.
            let r = transform.rotation.rotator();
            if let Some(cmc) = world.component_mut::<CharacterMovementComponent>(owner) {
                cmc.control_rotation = r;
            }
            return;
        };
        let from = world.frame_start_transform(owner).translation;
        let (target, pitched) = match focus {
            FocusTarget::Point(p) => (p, false),
            // The move's own focus on its goal actor: where the actor began the
            // frame (`nav_actor.ues`, `Chase`).
            FocusTarget::Actor(id) if world.is_valid(id) && priority == FocusPriority::Move => {
                (world.frame_start_transform(id).translation, true)
            }
            // Any other focus actor: where it is now (`ai_focus.ues`, `Watch`).
            FocusTarget::Actor(id) if world.is_valid(id) => (world.location(id), true),
            FocusTarget::Actor(_) => return,
        };
        let (dx, dy) = (target.x - from.x, target.y - from.y);
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        let yaw = dy.atan2(dx).to_degrees();
        let pitch = if pitched {
            let rise = target.z - (from.z + BASE_EYE_HEIGHT);
            rise.atan2((dx * dx + dy * dy).sqrt()).to_degrees()
        } else {
            0.0
        };
        let turn = match world.component_mut::<CharacterMovementComponent>(owner) {
            Some(cmc) => {
                cmc.control_rotation = Rotator::new(pitch, yaw, 0.0);
                cmc.use_controller_rotation_yaw
            }
            None => true,
        };
        if turn {
            let r = transform.rotation.rotator();
            transform.rotation = Rotator::new(r.pitch, yaw, r.roll).quaternion();
            world.set_world_transform(owner, transform);
        }
    }

    /// The path following's part, after the character has moved: check for the
    /// goal, for passed path points and for being blocked, then request the next
    /// velocity.
    fn follow(&mut self, owner: ActorId, world: &mut World, dt: f64) -> Option<MoveResult> {
        let mv = self.active.as_mut()?;
        let at = world.location(owner);
        if let MoveGoal::Actor(id) = mv.goal {
            if !world.is_valid(id) {
                return Some(MoveResult::Aborted);
            }
            if hit_goal(world, owner, id) {
                return Some(MoveResult::Success);
            }
            // Find a new path when the actor has moved away from the path's end.
            mv.since_observe += dt;
            if mv.since_observe >= REPATH_INTERVAL - 1e-9 {
                mv.since_observe = 0.0;
                let goal = nav_location(world, id);
                let end = mv.path[mv.path.len() - 1];
                // UE 5.8.4 finds a new path for an actor that has gone exactly
                // 100 cm in the half second (to within its float rounding):
                // `nav_actor.ues`, `Runner` at 200 cm/s.
                if flat_distance(goal, end) > REPATH_DISTANCE - 1e-3 {
                    let from = nav_location(world, owner);
                    let costs = world.nav_costs(mv.filter);
                    if let Some(path) = world
                        .navmesh()
                        .and_then(|m| m.find_path_with(from, goal, mv.allow_partial, &costs))
                    {
                        mv.path = path.points;
                        mv.partial = path.partial;
                        mv.tiles = path.tiles;
                        mv.segment = 1;
                    }
                }
            }
        }
        // A path over tiles the navmesh has rebuilt is dropped, and found again
        // from where the pawn is two frames later; meanwhile it goes on as it
        // was going (UE 5.8.4: `nav_rebuild.ues`).
        let (generation, rebuilt) = world.navmesh_changes();
        if generation != mv.generation {
            mv.generation = generation;
            if mv.uses_navmesh && mv.tiles.iter().any(|t| rebuilt.contains(t)) {
                mv.repath_wait = Some(REPATH_FRAMES);
            }
        }
        if let Some(wait) = mv.repath_wait {
            if wait > 0 {
                mv.repath_wait = Some(wait - 1);
                let again = mv.last_request;
                if let Some(cmc) = world.component_mut::<CharacterMovementComponent>(owner) {
                    cmc.requested_velocity = again;
                }
                return None;
            }
            mv.repath_wait = None;
            let from = nav_location(world, owner);
            let goal = goal_location(world, mv.goal)?;
            let costs = world.nav_costs(mv.filter);
            if let Some(path) = world
                .navmesh()
                .and_then(|m| m.find_path_with(from, goal, mv.allow_partial, &costs))
            {
                mv.path = path.points;
                mv.partial = path.partial;
                mv.tiles = path.tiles;
                mv.segment = 1;
            }
        }
        // Block detection.
        mv.since_sample += dt;
        if mv.samples.is_empty() || mv.since_sample >= BLOCK_INTERVAL - 1e-9 {
            mv.since_sample = 0.0;
            mv.samples.push(at);
            if mv.samples.len() > BLOCK_SAMPLES {
                mv.samples.remove(0);
            }
            if mv.samples.len() == BLOCK_SAMPLES {
                let centre =
                    mv.samples.iter().fold(Vector::ZERO, |a, &p| a + p) / BLOCK_SAMPLES as f64;
                let spread = mv
                    .samples
                    .iter()
                    .map(|&p| Vector::dist(p, centre))
                    .fold(0.0, f64::max);
                if spread < BLOCK_DISTANCE {
                    return Some(MoveResult::Blocked);
                }
            }
        }
        // Leave behind the path points already passed.
        let last = mv.path.len() - 1;
        while mv.segment < last {
            let (from, to) = (mv.path[mv.segment - 1], mv.path[mv.segment]);
            let dir = Vector::new(to.x - from.x, to.y - from.y, 0.0);
            let ahead = Vector::new(to.x - at.x, to.y - at.y, 0.0);
            if ahead.dot(dir) > 0.0 && ahead.size() > WAYPOINT_RADIUS {
                break;
            }
            mv.segment += 1;
        }
        if mv.segment == last {
            // A location is reached at the path's end, which is the goal moved
            // onto the mesh (UE 5.8.4 stops short of a goal just off the mesh:
            // `nav_bounds.ues`); an actor where it is, or at the end of a
            // partial path to it.
            let end = mv.path[last];
            let reached = match mv.goal {
                MoveGoal::Location(_) => within(world, owner, end, mv.acceptance),
                MoveGoal::Actor(_) => {
                    let goal = goal_location(world, mv.goal)?;
                    within(world, owner, goal, mv.acceptance)
                        || (mv.partial && within(world, owner, end, mv.end_acceptance))
                }
            };
            if reached {
                return Some(MoveResult::Success);
            }
        }
        // Request the next velocity.
        let target = match (mv.segment == last, mv.goal) {
            (true, MoveGoal::Actor(id)) => world.location(id),
            _ => mv.path[mv.segment],
        };
        let towards = Vector::new(target.x - at.x, target.y - at.y, 0.0);
        let distance = towards.size();
        let focus = focus_for(mv);
        self.focus[FocusPriority::Move as usize] = Some(focus);
        let cmc = world.component_mut::<CharacterMovementComponent>(owner)?;
        let top = if cmc.is_crouched() {
            cmc.max_walk_speed_crouched
        } else {
            cmc.max_walk_speed
        };
        let speed = if mv.segment == last && dt > 0.0 {
            top.min(distance / dt)
        } else {
            top
        };
        cmc.requested_velocity = (distance > 1e-9).then(|| towards / distance * speed);
        mv.last_request = cmc.requested_velocity;
        None
    }
}

impl Component for AIControllerComponent {
    fn type_name(&self) -> &'static str {
        "AIController"
    }
    fn tick_group(&self) -> TickGroup {
        // After the pawn's character movement, which it is added after.
        TickGroup::PrePhysics
    }
    fn tick(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        self.face_focus(owner, world);
        if let Some(result) = self.follow(owner, world, dt) {
            // `finish` works on the component in the world, which is checked out
            // while it ticks: end the move here.
            self.active = None;
            self.focus[FocusPriority::Move as usize] = None;
            self.last_finished = Some((self.move_count, result));
            if let Some(cmc) = world.component_mut::<CharacterMovementComponent>(owner) {
                cmc.velocity = Vector::ZERO;
                cmc.requested_velocity = None;
            }
            world.log(format!(
                "MoveCompleted {} {}",
                world.actor_name(owner),
                result_name(result)
            ));
        }
    }
}

/// The AI pawns whose path has changed since the last call, with the new path
/// (empty when the move ended), in actor order: the frame log's `"paths"`.
pub(crate) fn take_path_changes(world: &mut World) -> Vec<(String, Vec<Vector>)> {
    let mut changes = Vec::new();
    for id in world.actor_ids() {
        let name = world.actor_name(id);
        let Some(ai) = world.component_mut::<AIControllerComponent>(id) else {
            continue;
        };
        let path = ai.path().to_vec();
        if path != ai.logged_path {
            ai.logged_path = path.clone();
            changes.push((name, path));
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::Session;

    const DT: f64 = 1.0 / 60.0;

    const FLOOR: &str = "\
        spawn Actor Floor loc=0,0,-10 box=2000,2000,10 collision=block\n\
        navmesh min=-2000,-2000,-100 max=2000,2000,600 AgentRadius=34 AgentHeight=176\n";

    /// Runs a scene and returns its printed events and the session.
    fn play(scene: &str) -> (Vec<String>, Session) {
        let mut session = Session::new(World::new);
        session.frame_log = Some(Vec::new());
        let (out, error) = session.run_script(&format!("{FLOOR}{scene}"));
        assert_eq!(error, None, "{out:?}");
        (out, session)
    }

    fn location(session: &Session, name: &str) -> Vector {
        let id = session.world.find_actor(name).expect("actor");
        session.world.location(id)
    }

    #[test]
    fn a_move_walks_round_a_wall_and_stops_within_the_acceptance_radius() {
        let (out, session) = play(
            "spawn Actor Wall loc=0,0,100 box=20,400,100 collision=block\n\
             spawn Pawn Bot loc=-300,0,90.15 capsule=34,88 collision=block walk=0,0 ai=true\n\
             moveto Bot 300,0,0\n\
             run 240\n",
        );
        assert!(
            out.iter()
                .any(|l| l.ends_with("MoveRequest Bot RequestSuccessful")),
            "{out:?}"
        );
        assert!(
            out.iter().any(|l| l.ends_with("MoveCompleted Bot Success")),
            "{out:?}"
        );
        let at = location(&session, "Bot");
        // Default acceptance: 3.4 + 1.1 x 34 cm.
        assert!(
            flat_distance(at, Vector::new(300.0, 0.0, 0.0)) <= 40.8 + 1e-6,
            "{at:?}"
        );
        // The first frame's path goes round the wall's end.
        let log = session.frame_log.as_ref().expect("log");
        assert!(
            log[0].contains("\"paths\":{\"Bot\":[[-300,0,10],"),
            "{}",
            log[0]
        );
        assert!(!out.iter().any(|l| l.contains("Hit Bot Wall")), "{out:?}");
    }

    #[test]
    fn a_path_over_rebuilt_tiles_is_found_again() {
        // The wall goes: the path straightens. A gate moves in: it bends round
        // (UE 5.8.4: `nav_rebuild.ues`).
        let (_, session) = play(
            "spawn Actor Wall loc=0,-750,100 box=20,650,100 collision=block\n\
             spawn Actor Gate loc=0,5000,100 box=20,400,100 collision=block\n\
             spawn Pawn A loc=-600,-600,90.15 capsule=34,88 collision=block walk=0,0 ai=true\n\
             spawn Pawn B loc=-1500,800,90.15 capsule=34,88 collision=block walk=0,0 ai=true\n\
             moveto A 600,-600,0\n\
             moveto B 1500,800,0\n\
             run 10\n\
             destroy Wall\n\
             run 10\n\
             move Gate 0,-4200,0\n\
             run 12\n",
        );
        let log = session.frame_log.as_ref().expect("log");
        let paths = |frame: usize| {
            log[frame - 1]
                .split("\"paths\":")
                .nth(1)
                .map(str::to_owned)
                .unwrap_or_default()
        };
        assert!(
            paths(1).contains("\"A\":[[-600,-600,10],[-76,-76,10]"),
            "{}",
            paths(1)
        );
        assert!(
            paths(1).contains("\"B\":[[-1500,800,10],[1500,800,10]]"),
            "{}",
            paths(1)
        );
        // The change is seen in the next frame (11) and the rebuilt tiles used
        // six frames later (17), when the path is dropped; it is found again,
        // from where the pawn is, two frames after that (19).
        assert!(!paths(16).contains("\"A\""), "{}", paths(16));
        assert!(paths(17).contains("\"A\":[]"), "{}", paths(17));
        assert!(!paths(18).contains("\"A\""), "{}", paths(18));
        assert!(paths(19).contains("\"A\":[["), "{}", paths(19));
        assert!(paths(19).contains(",[600,-600,10]]"), "{}", paths(19));
        assert_eq!(paths(19).matches("],[").count(), 1, "{}", paths(19));
        assert!(paths(27).contains("\"B\":[]"), "{}", paths(27));
        assert!(paths(29).contains("\"B\":[["), "{}", paths(29));
        assert!(paths(29).contains("[0,361,10]"), "{}", paths(29));
    }

    #[test]
    fn nothing_moves_on_the_first_frame_and_the_pawn_faces_its_way_at_once() {
        let (_, session) = play(
            "spawn Pawn Bot loc=0,0,90.15 capsule=34,88 collision=block walk=0,0 ai=true\n\
             moveto Bot 0,800,0\n\
             run 1\n",
        );
        let id = session.world.find_actor("Bot").expect("bot");
        assert_eq!(location(&session, "Bot"), Vector::new(0.0, 0.0, 90.15));
        let yaw = session.world.world_transform(id).rotation.rotator().yaw;
        assert!((yaw - 90.0).abs() < 1e-6, "{yaw}");
    }

    #[test]
    fn stopping_aborts_and_unreachable_or_already_reached_goals_end_at_once() {
        let (out, session) = play(
            "spawn Actor Isle loc=600,0,100 box=150,150,100 collision=block\n\
             spawn Pawn Bot loc=-600,0,90.15 capsule=34,88 collision=block walk=0,0 ai=true\n\
             spawn Pawn Here loc=-600,600,90.15 capsule=34,88 collision=block walk=0,0 ai=true\n\
             spawn Pawn Lost loc=-600,-600,90.15 capsule=34,88 collision=block walk=0,0 ai=true\n\
             moveto Lost 600,0,200 partial=false\n\
             moveto Here -590,600,0\n\
             moveto Bot 600,0,200\n\
             run 30\n\
             stopmove Bot\n",
        );
        for line in [
            "MoveCompleted Lost Invalid",
            "MoveRequest Lost Failed",
            "MoveCompleted Here Success",
            "MoveRequest Here AlreadyAtGoal",
            "MoveCompleted Bot Aborted",
        ] {
            assert!(out.iter().any(|l| l.ends_with(line)), "{line}: {out:?}");
        }
        let id = session.world.find_actor("Bot").expect("bot");
        let cmc = session
            .world
            .component::<CharacterMovementComponent>(id)
            .expect("cmc");
        assert_eq!(cmc.velocity, Vector::ZERO);
        assert!(location(&session, "Bot").x > -600.0);
    }

    #[test]
    fn moving_orders_need_an_ai_pawn() {
        let mut session = Session::new(World::new);
        let (_, error) = session.run_script(
            "spawn Pawn P loc=0,0,90.15 capsule=34,88 collision=block walk=0,0\nmoveto P 1,2,3\n",
        );
        assert!(error.is_some_and(|e| e.contains("ai=true")));
        let (_, error) = Session::new(World::new).run_script("spawn Actor A ai=true\n");
        assert!(error.is_some_and(|e| e.contains("walk=")));
    }

    #[test]
    fn a_requested_move_accelerates_steers_and_lands_on_the_goal() {
        // From rest: max acceleration along the request (UE 5.8.4: 34.13 cm/s
        // after the first frame at 2048 cm/s2).
        let v =
            requested_move_velocity(Vector::ZERO, Vector::new(600.0, 0.0, 0.0), 2048.0, 8.0, DT);
        assert!((v.x - 2048.0 / 60.0).abs() < 1e-9 && v.y == 0.0);
        // At full speed, a small turn is made at once.
        let turned = Vector::new(600.0 * 0.03_f64.cos(), 600.0 * 0.03_f64.sin(), 0.0);
        let v = requested_move_velocity(Vector::new(600.0, 0.0, 0.0), turned, 2048.0, 8.0, DT);
        assert!(v.equals(turned, 1e-9));
        // A sharp one: friction turns 2/15 of the way, then acceleration
        // (`nav_box.ues` `C`, frame 81: 595.386, -20.207).
        let from = Vector::new(595.4, -74.156, 0.0);
        let want = Vector::new(
            7.1294_f64.to_radians().cos(),
            7.1294_f64.to_radians().sin(),
            0.0,
        ) * 600.0;
        let v = requested_move_velocity(from, want, 2048.0, 8.0, DT);
        assert!(
            (v.x - 595.386).abs() < 0.01 && (v.y + 20.207).abs() < 0.01,
            "{v:?}"
        );
        // A slower request is met at once (the last frame before the goal).
        let v = requested_move_velocity(
            Vector::new(600.0, 0.0, 0.0),
            Vector::new(177.6, 0.0, 0.0),
            2048.0,
            8.0,
            DT,
        );
        assert!((v.x - 177.6).abs() < 1e-9);
    }
}
