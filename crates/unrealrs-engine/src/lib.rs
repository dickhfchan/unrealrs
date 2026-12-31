//! A headless gameplay runtime modelled on Unreal Engine's documented
//! gameplay framework: World, Actors, Components, tick groups, timers,
//! collision shapes with overlap and hit events, traces, scene save/load,
//! the GameMode / PlayerStart / Pawn / Controller flow, and navigation: a
//! navmesh built from static collision, and AI controllers that walk characters
//! along paths over it; player input (Enhanced Input style), cameras and
//! the player's view, a fixed-step clock for running in real time, the
//! replication model: a server world and client worlds in one process, the
//! Gameplay Ability System's attributes, effects and abilities, and headless
//! animation: montages, their notifies and root motion.
//!
//! Clean-room: written from Unreal's public documentation, not its source.

pub mod abilities;
pub mod ai;
pub mod anim;
pub mod blackboard;
pub mod blueprint;
pub mod bp_types;
pub mod bt;
pub mod camera;
mod collision;
mod constraints;
pub mod damage;
pub mod framework;
mod gameplay;
pub mod gas;
pub mod gas_script;
pub mod image;
pub mod input;
mod mass;
pub mod model;
pub mod nav;
pub mod nav_areas;
pub mod net;
pub mod particles;
pub mod perception;
mod physics;
pub mod presentation;
pub mod random;
pub mod realtime;
pub mod render;
pub mod script;
pub mod skeleton;
pub mod tags;
mod trimesh;
mod world;

pub use abilities::{
    AbilityContext, AbilityDef, AbilitySpecHandle, ActivationFailure, GameplayAbility,
    GameplayEventData, InstancingPolicy,
};
pub use ai::{
    AIControllerComponent, FocusPriority, FocusTarget, MoveGoal, MoveRequest, MoveRequestResult,
    MoveResult,
};
pub use anim::{
    AnimInstanceComponent, AnimLibrary, AnimMontage, AnimNotifyDef, AnimSequence, FinishVelocity,
    MontageSection, RootKey, RootMotionKind, RootMotionMode, RootMotionSource,
};
pub use camera::{CameraComponent, SpringArmComponent, ViewInfo};
pub use collision::{Channel, CollisionResponse, Shape};
pub use constraints::{ConstraintMotion, PhysicsConstraintComponent};
pub use damage::{DamageEvent, DamageHit, DamageType, PreventionChannel, RadialDamageParams};
pub use framework::{
    GameModeBase, GameModeRules, GameStateBase, MatchState, PlayerController, PlayerStart,
    PlayerState,
};
pub use gameplay::{
    CharacterMovementComponent, ObjectType, PhysicsVolume, ProjectileMovementComponent,
    RotatingMovementComponent, ShapeComponent,
};
pub use gas::{
    AbilitySystemComponent, ActiveEffectHandle, ApplyResult, AttributeSetDef, AttributeSetRules,
    DurationPolicy, GameplayEffectDef, ModOp,
};
pub use input::{
    InputAction, InputAssets, InputMappingContext, InputModifier, InputTrigger, InputValueType,
    KeyMapping, PawnCommand, PlayerInput, TriggerEvent, TriggerKind,
};
pub use nav::{NavMesh, NavMeshSettings, NavPath};
pub use nav_areas::{LinkDirection, NavArea, NavLinkDef, NavModifier, NavQueryFilter};
pub use net::{
    Dormancy, NetConditions, NetMode, NetRole, NetSession, NetSettings, RepCondition, RepProperty,
    ReplicatedActor, RpcDecl, RpcKind,
};
pub use physics::RigidBodyComponent;
pub use random::RandomStream;
pub use realtime::FixedStepClock;
pub use tags::{
    GameplayTag, GameplayTagContainer, GameplayTagQuery, GameplayTagQueryExpr, GameplayTagRegistry,
};
pub use trimesh::TriMesh;
pub use unrealrs_core::{PropertyType, Value};
pub use world::{
    Actor, ActorId, Behavior, Component, EndPlayReason, Event, Hit, MeshFace, TickGroup,
    TimerHandle, World, WorldSettings,
};
