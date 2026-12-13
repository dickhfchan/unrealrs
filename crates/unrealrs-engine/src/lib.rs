//! A headless gameplay runtime modelled on Unreal Engine's documented
//! gameplay framework: World, Actors, Components, tick groups, timers,
//! collision shapes with overlap and hit events, traces, scene save/load,
//! and the GameMode / PlayerStart / Pawn / Controller flow.
//!
//! Clean-room: written from Unreal's public documentation, not its source.

mod collision;
mod gameplay;
mod physics;
pub mod script;
mod world;

pub use collision::{CollisionResponse, Shape};
pub use gameplay::{
    CharacterMovementComponent, GameModeBase, PhysicsVolume, PlayerController,
    ProjectileMovementComponent, RotatingMovementComponent, ShapeComponent,
};
pub use physics::RigidBodyComponent;
pub use unrealrs_core::{PropertyType, Value};
pub use world::{
    Actor, ActorId, Behavior, Component, EndPlayReason, Event, Hit, TickGroup, TimerHandle, World,
    WorldSettings,
};
