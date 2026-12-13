//! A headless gameplay runtime modelled on Unreal Engine's documented
//! gameplay framework: World, Actors, Components, tick groups, timers,
//! collision shapes with overlap and hit events, traces, scene save/load,
//! the GameMode / PlayerStart / Pawn / Controller flow, and navigation: a
//! navmesh built from static collision, and AI controllers that walk characters
//! along paths over it.
//!
//! Clean-room: written from Unreal's public documentation, not its source.

pub mod ai;
mod collision;
mod constraints;
pub mod damage;
mod gameplay;
mod mass;
pub mod nav;
mod physics;
pub mod script;
mod trimesh;
mod world;

pub use ai::{AIControllerComponent, MoveGoal, MoveRequest, MoveRequestResult, MoveResult};
pub use collision::{CollisionResponse, Shape};
pub use constraints::{ConstraintMotion, PhysicsConstraintComponent};
pub use damage::{DamageEvent, DamageHit, DamageType, PreventionChannel, RadialDamageParams};
pub use gameplay::{
    CharacterMovementComponent, GameModeBase, ObjectType, PhysicsVolume, PlayerController,
    ProjectileMovementComponent, RotatingMovementComponent, ShapeComponent,
};
pub use nav::{NavMesh, NavMeshSettings, NavPath};
pub use physics::RigidBodyComponent;
pub use trimesh::TriMesh;
pub use unrealrs_core::{PropertyType, Value};
pub use world::{
    Actor, ActorId, Behavior, Component, EndPlayReason, Event, Hit, MeshFace, TickGroup,
    TimerHandle, World, WorldSettings,
};
