//! Gameplay damage: `UGameplayStatics::ApplyDamage`, `ApplyPointDamage`,
//! `ApplyRadialDamage` and `ApplyRadialDamageWithFalloff`, `AActor::TakeDamage`
//! with its `OnTakeAnyDamage`, `OnTakePointDamage` and `OnTakeRadialDamage`
//! events, `UDamageType` and the impulses damage gives simulated bodies and
//! characters.
//!
//! Clean-room: from Unreal's public documentation of those functions and of
//! `UDamageType` and `FRadialDamageParams`, and from behaviour recorded in UE
//! 5.8.4 (`conformance/unreal/probes/damage_*.ues`), not from Unreal's source.
//! What the recordings show, and this follows, is listed on each function.

use unrealrs_core::Vector;

use crate::collision::{CollisionResponse, Solid};
use crate::gameplay::{CharacterMovementComponent, ObjectType};
use crate::physics::RigidBodyComponent;
use crate::world::{ActorId, World};

/// `UDamageType`: what kind of damage it is and how it pushes what it hurts.
/// The defaults are the stock class's (UE 5.8.4 logs them).
#[derive(Clone, Debug, PartialEq)]
pub struct DamageType {
    /// Caused by the world, such as falling into lava (`bCausedByWorld`).
    /// Carried with the damage; it changes nothing here.
    pub caused_by_world: bool,
    /// A character's impulse is a change of velocity, not of momentum
    /// (`bScaleMomentumByMass`).
    pub scale_momentum_by_mass: bool,
    /// Radial impulses on simulated bodies change velocity, mass aside
    /// (`bRadialDamageVelChange`).
    pub radial_damage_vel_change: bool,
    /// The impulse given to what is damaged (`DamageImpulse`), kg cm/s.
    pub damage_impulse: f64,
    /// The impulse for destructible meshes (`DestructibleImpulse`); there are
    /// none here, so it is carried only.
    pub destructible_impulse: f64,
    /// `DestructibleDamageSpreadScale`, carried only.
    pub destructible_damage_spread_scale: f64,
    /// `DamageFalloff`, the radial falloff exponent the type suggests; the
    /// damage functions take their own.
    pub damage_falloff: f64,
}

impl Default for DamageType {
    fn default() -> Self {
        Self {
            caused_by_world: false,
            scale_momentum_by_mass: true,
            radial_damage_vel_change: false,
            damage_impulse: 800.0,
            destructible_impulse: 800.0,
            destructible_damage_spread_scale: 1.0,
            damage_falloff: 1.0,
        }
    }
}

impl DamageType {
    /// Sets a property by its Unreal name. Returns `Ok(false)` if there is no
    /// such property.
    pub fn set_property(&mut self, name: &str, value: &str) -> Result<bool, String> {
        let flag = || match value {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(format!("{name}: expected true or false, got '{value}'")),
        };
        let number = || {
            value
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or_else(|| format!("{name}: expected a number, got '{value}'"))
        };
        match name {
            "bCausedByWorld" => self.caused_by_world = flag()?,
            "bScaleMomentumByMass" => self.scale_momentum_by_mass = flag()?,
            "bRadialDamageVelChange" => self.radial_damage_vel_change = flag()?,
            "DamageImpulse" => self.damage_impulse = number()?,
            "DestructibleImpulse" => self.destructible_impulse = number()?,
            "DestructibleDamageSpreadScale" => self.destructible_damage_spread_scale = number()?,
            "DamageFalloff" => self.damage_falloff = number()?,
            _ => return Ok(false),
        }
        Ok(true)
    }
}

/// `FRadialDamageParams`: full damage within `inner_radius`, falling off to
/// `minimum_damage` at `outer_radius`, and none beyond.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RadialDamageParams {
    pub base_damage: f64,
    pub minimum_damage: f64,
    pub inner_radius: f64,
    pub outer_radius: f64,
    pub damage_falloff: f64,
}

impl RadialDamageParams {
    /// `GetMaxRadius`: how far the damage reaches.
    pub fn max_radius(&self) -> f64 {
        self.inner_radius.max(self.outer_radius)
    }

    /// `GetDamageScale`: the share of the damage range (base less minimum)
    /// done at `distance`: 1 within the inner radius, then
    /// `((outer - d) / (outer - inner))^falloff`, 0 beyond the outer radius.
    pub fn damage_scale(&self, distance: f64) -> f64 {
        let span = self.outer_radius - self.inner_radius;
        if distance <= self.inner_radius {
            1.0
        } else if distance > self.outer_radius || span <= 0.0 {
            0.0
        } else {
            ((self.outer_radius - distance) / span).powf(self.damage_falloff)
        }
    }

    /// The damage done at `distance`: the minimum plus the scaled range. Past
    /// the outer radius the scale is 0, so an actor whose shape reaches into
    /// the sphere while the point its trace meets lies beyond still takes the
    /// minimum (UE 5.8.4, `damage_radial.ues` `R310`: 20 at 310 cm with outer
    /// 300; `S310`, with no minimum, none).
    pub fn damage_at(&self, distance: f64) -> f64 {
        self.minimum_damage + (self.base_damage - self.minimum_damage) * self.damage_scale(distance)
    }
}

/// The hit passed with point and radial damage (`FHitResult`): the actor and
/// where it was hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DamageHit {
    pub actor: ActorId,
    /// Where the trace was at the hit (`Location`).
    pub location: Vector,
    /// The point on the surface (`ImpactPoint`).
    pub impact_point: Vector,
    /// The surface normal there (`ImpactNormal`).
    pub normal: Vector,
}

/// `FDamageEvent` and its point and radial kinds.
#[derive(Clone, Debug, PartialEq)]
pub enum DamageEvent {
    Generic,
    Point {
        hit: DamageHit,
        /// The direction the shot travelled (`ShotDirection`).
        shot_direction: Vector,
    },
    Radial {
        origin: Vector,
        params: RadialDamageParams,
        hit: DamageHit,
    },
}

/// A trace channel that can stop radial damage (`DamagePreventionChannel`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreventionChannel {
    Visibility,
    Camera,
    WorldStatic,
    WorldDynamic,
    Pawn,
    PhysicsBody,
}

impl PreventionChannel {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "visibility" => Self::Visibility,
            "camera" => Self::Camera,
            "worldstatic" => Self::WorldStatic,
            "worlddynamic" => Self::WorldDynamic,
            "pawn" => Self::Pawn,
            "physicsbody" => Self::PhysicsBody,
            _ => return None,
        })
    }

    /// Whether `actor`'s shapes block traces on this channel. Every blocking
    /// shape here is `BlockAll` except a character's capsule, whose `Pawn`
    /// profile lets visibility and camera traces through (UE 5.8.4,
    /// `damage_radial.ues` `Fpawn`, `Gpawn`).
    fn blocked_by(self, world: &World, actor: ActorId) -> bool {
        let character = world
            .component::<CharacterMovementComponent>(actor)
            .is_some();
        !(character && matches!(self, Self::Visibility | Self::Camera))
    }
}

/// Formats a damage amount as events list it: two decimals, trailing zeros
/// dropped, nudged by 1e-4 so a value on a rounding tie rounds as in the
/// recorder.
pub fn amount_text(v: f64) -> String {
    let text = format!("{:.2}", v + 1e-4);
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

fn point_text(p: Vector) -> String {
    let one = |v: f64| {
        let t = format!("{:.1}", v + 1e-4);
        if t == "-0.0" {
            "0.0".into()
        } else {
            t
        }
    };
    format!("{},{},{}", one(p.x), one(p.y), one(p.z))
}

fn name_or_none(world: &World, id: Option<ActorId>) -> String {
    id.filter(|&a| world.is_valid(a))
        .map_or_else(|| "None".to_string(), |a| world.actor_name(a))
}

/// `AActor::TakeDamage`: an actor that can be damaged (`can_be_damaged`)
/// takes `damage` and raises `OnTakePointDamage` or `OnTakeRadialDamage` for
/// those kinds, then `OnTakeAnyDamage`, all logged as events
/// (`"TakeAnyDamage <Actor> <damage> <Causer> <Instigator>"`, the point and
/// radial events adding where it was hit). Returns the damage taken.
///
/// The impulse (UE 5.8.4, `damage_*.ues`): a simulated body takes the damage
/// type's `DamageImpulse` from point damage along the shot at the hit point
/// (`AddImpulseAtLocation`), and from radial damage as a radial impulse from
/// the origin through its centre, falling off linearly to the outer radius
/// (`AddRadialImpulse`, a change of velocity with `bRadialDamageVelChange`).
/// Generic damage pushes nothing, and a stock character is never pushed by
/// damage, with or without a controller or `bScaleMomentumByMass`: games
/// push characters themselves, with `impulse` / `radialimpulse`
/// (`CharacterMovementComponent::add_impulse`).
pub fn take_damage(
    world: &mut World,
    target: ActorId,
    damage: f64,
    event: &DamageEvent,
    damage_type: &DamageType,
    instigator: Option<ActorId>,
    causer: Option<ActorId>,
) -> f64 {
    let Some(actor) = world.actor(target) else {
        return 0.0;
    };
    if !actor.can_be_damaged || damage == 0.0 {
        return 0.0;
    }
    let (name, causer_name, instigator_name) = (
        world.actor_name(target),
        name_or_none(world, causer),
        name_or_none(world, instigator),
    );
    let amount = amount_text(damage);
    match event {
        DamageEvent::Generic => {}
        DamageEvent::Point { hit, .. } => world.log(format!(
            "TakePointDamage {name} {amount} {causer_name} {instigator_name} {}",
            point_text(hit.location)
        )),
        DamageEvent::Radial { hit, .. } => world.log(format!(
            "TakeRadialDamage {name} {amount} {causer_name} {instigator_name} {}",
            point_text(hit.impact_point)
        )),
    }
    world.log(format!(
        "TakeAnyDamage {name} {amount} {causer_name} {instigator_name}"
    ));
    apply_momentum(world, target, event, damage_type);
    // The actor's own TakeDamage override / OnTakeAnyDamage handlers: game
    // code keeps its health there.
    world.with_behavior(target, |b, w| {
        b.take_damage(target, damage, event, instigator, causer, w)
    });
    damage
}

/// The push that comes with damage (see `take_damage`).
fn apply_momentum(world: &mut World, target: ActorId, event: &DamageEvent, ty: &DamageType) {
    match event {
        DamageEvent::Generic => {}
        DamageEvent::Point {
            hit,
            shot_direction,
        } => {
            if world.component::<RigidBodyComponent>(target).is_some() {
                crate::physics::add_impulse_at(
                    world,
                    target,
                    *shot_direction * ty.damage_impulse,
                    hit.location,
                );
            }
        }
        DamageEvent::Radial { origin, params, .. } => {
            if world.component::<RigidBodyComponent>(target).is_some() {
                add_radial_impulse(
                    world,
                    target,
                    *origin,
                    params.outer_radius,
                    ty.damage_impulse,
                    true,
                    ty.radial_damage_vel_change,
                );
            }
        }
    }
}

/// `AddRadialImpulse` on a simulated body: `strength` at the origin, falling
/// off linearly to nothing at `radius` (or not at all, not `linear`), away
/// from `origin` through the body's centre; with `vel_change` a change of
/// velocity whatever the mass (UE 5.8.4, `damage_radial.ues` `I*`, `J*`,
/// `K*`).
fn add_radial_impulse(
    world: &mut World,
    id: ActorId,
    origin: Vector,
    radius: f64,
    strength: f64,
    linear: bool,
    vel_change: bool,
) {
    let centre = world.location(id);
    let delta = centre - origin;
    let distance = delta.size();
    if distance > radius || distance <= 0.0 {
        return;
    }
    let mut size = if linear {
        strength * (1.0 - distance / radius)
    } else {
        strength
    };
    if vel_change {
        if let Some(rb) = world.component::<RigidBodyComponent>(id) {
            size *= rb.mass;
        }
    }
    crate::physics::add_impulse_at(world, id, delta / distance * size, centre);
}

/// `UGameplayStatics::ApplyDamage`: generic damage to `target`. Zero damage
/// does nothing (UE 5.8.4, `damage_point.ues`).
pub fn apply_damage(
    world: &mut World,
    target: ActorId,
    base_damage: f64,
    instigator: Option<ActorId>,
    causer: Option<ActorId>,
    damage_type: &DamageType,
) -> f64 {
    if base_damage == 0.0 {
        return 0.0;
    }
    take_damage(
        world,
        target,
        base_damage,
        &DamageEvent::Generic,
        damage_type,
        instigator,
        causer,
    )
}

/// `UGameplayStatics::ApplyPointDamage`: damage shot along `direction`, hitting
/// as `hit` describes.
#[allow(clippy::too_many_arguments)]
pub fn apply_point_damage(
    world: &mut World,
    target: ActorId,
    base_damage: f64,
    direction: Vector,
    hit: DamageHit,
    instigator: Option<ActorId>,
    causer: Option<ActorId>,
    damage_type: &DamageType,
) -> f64 {
    if base_damage == 0.0 {
        return 0.0;
    }
    let size = direction.size();
    let shot_direction = if size > 0.0 {
        direction / size
    } else {
        Vector::ZERO
    };
    take_damage(
        world,
        target,
        base_damage,
        &DamageEvent::Point {
            hit,
            shot_direction,
        },
        damage_type,
        instigator,
        causer,
    )
}

/// Where a shot from `from` toward `to` first meets `target`'s own shape:
/// the hit passed with point damage.
pub fn shot_hit(world: &World, target: ActorId, from: Vector, to: Vector) -> Option<DamageHit> {
    let ignore: Vec<ActorId> = world
        .actor_ids()
        .into_iter()
        .filter(|&a| a != target)
        .collect();
    let hit = world.line_trace(from, to, &ignore)?;
    Some(DamageHit {
        actor: target,
        location: hit.location,
        impact_point: hit.location,
        normal: hit.normal,
    })
}

/// The shape radial damage finds on `id`, if any: its first shape (the root
/// first) of a dynamic object type that is not ignored by everything and
/// overlaps the sphere of `reach` about `origin`, with its centre. Static
/// shapes (`object_type` unset or `WorldStatic`, as every `BlockAll` shape
/// here) are never found (UE 5.8.4, `damage_radial.ues`: boxes and simulated
/// bodies of the default profile take no radial damage; the same with
/// `object=worlddynamic` do, and so do overlap-only ones).
fn radial_target(world: &World, id: ActorId, origin: Vector, reach: f64) -> Option<Vector> {
    let character = world.component::<CharacterMovementComponent>(id).is_some();
    let probe = Solid::Round {
        a: origin,
        b: origin,
        radius: reach,
    };
    world.shapes(id).into_iter().find_map(|(shape, placed)| {
        let placed = placed?;
        let object = shape.object_type.unwrap_or(if character {
            ObjectType::Pawn
        } else {
            ObjectType::WorldStatic
        });
        if object == ObjectType::WorldStatic || shape.response == CollisionResponse::Ignore {
            return None;
        }
        let solid = Solid::new(&shape.shape, &placed);
        // Touching the sphere's surface exactly does not count (UE 5.8.4,
        // `damage_radial.ues` `E320`: a box face exactly at the radius).
        let inside = solid
            .penetration(&probe)
            .is_some_and(|(_, depth)| depth > 1e-9);
        inside.then_some(placed.translation)
    })
}

/// The radial damage functions' common part. Each actor found (see
/// `radial_target`), other than the causer and those ignored, is traced to
/// from the origin, to its shape's centre, on the prevention channel, past the
/// causer and the ignored actors (UE 5.8.4, `damage_radial.ues` `Ht1`,
/// `Ht2`). If something else blocks first, it is spared. If its own shape
/// blocks, it is hit where the trace meets it; if nothing does (an
/// overlap-only shape, or a character's capsule on the visibility channel),
/// at its centre. The damage follows from the distance to that point
/// (`RadialDamageParams::damage_at`); full damage is the base damage up to
/// the radius. An actor that cannot be damaged still blocks (`Hnd`).
#[allow(clippy::too_many_arguments)]
fn radial(
    world: &mut World,
    origin: Vector,
    params: RadialDamageParams,
    full_damage: bool,
    damage_type: &DamageType,
    ignore: &[ActorId],
    causer: Option<ActorId>,
    instigator: Option<ActorId>,
    prevention: PreventionChannel,
) -> bool {
    let reach = params.max_radius();
    let mut skip: Vec<ActorId> = ignore.to_vec();
    skip.extend(causer);
    skip.extend(
        world
            .actor_ids()
            .into_iter()
            .filter(|&a| !prevention.blocked_by(world, a)),
    );
    let mut victims = Vec::new();
    for id in world.actor_ids() {
        if ignore.contains(&id) || Some(id) == causer {
            continue;
        }
        let Some(centre) = radial_target(world, id, origin, reach) else {
            continue;
        };
        let point = match world.line_trace(origin, centre, &skip) {
            Some(hit) if hit.actor == id => hit.location,
            Some(_) => continue,
            None => centre,
        };
        victims.push((id, point));
    }
    let mut any = false;
    for (id, point) in victims {
        if !world.is_valid(id) {
            continue;
        }
        let distance = (point - origin).size();
        let damage = if full_damage {
            if distance <= params.outer_radius {
                params.base_damage
            } else {
                0.0
            }
        } else {
            params.damage_at(distance)
        };
        let normal = {
            let d = origin - point;
            if d.size() > 0.0 {
                d / d.size()
            } else {
                Vector::ZERO
            }
        };
        let hit = DamageHit {
            actor: id,
            location: point,
            impact_point: point,
            normal,
        };
        let event = DamageEvent::Radial {
            origin,
            params,
            hit,
        };
        if take_damage(world, id, damage, &event, damage_type, instigator, causer) != 0.0 {
            any = true;
        }
    }
    any
}

/// `UGameplayStatics::ApplyRadialDamage`: `base_damage` at the origin falling
/// off linearly to none at `radius`, or all of it with `full_damage`.
#[allow(clippy::too_many_arguments)]
pub fn apply_radial_damage(
    world: &mut World,
    base_damage: f64,
    origin: Vector,
    radius: f64,
    damage_type: &DamageType,
    ignore: &[ActorId],
    causer: Option<ActorId>,
    instigator: Option<ActorId>,
    full_damage: bool,
    prevention: PreventionChannel,
) -> bool {
    let params = RadialDamageParams {
        base_damage,
        minimum_damage: 0.0,
        inner_radius: 0.0,
        outer_radius: radius,
        damage_falloff: 1.0,
    };
    radial(
        world,
        origin,
        params,
        full_damage,
        damage_type,
        ignore,
        causer,
        instigator,
        prevention,
    )
}

/// `UGameplayStatics::ApplyRadialDamageWithFalloff`.
#[allow(clippy::too_many_arguments)]
pub fn apply_radial_damage_with_falloff(
    world: &mut World,
    params: RadialDamageParams,
    origin: Vector,
    damage_type: &DamageType,
    ignore: &[ActorId],
    causer: Option<ActorId>,
    instigator: Option<ActorId>,
    prevention: PreventionChannel,
) -> bool {
    radial(
        world,
        origin,
        params,
        false,
        damage_type,
        ignore,
        causer,
        instigator,
        prevention,
    )
}

/// Parses a vector `x,y,z`.
fn vec3(key: &str, value: &str) -> Result<Vector, String> {
    let parts: Vec<f64> = value
        .split(',')
        .map(|p| p.trim().parse::<f64>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("{key}: expected x,y,z, got '{value}'"))?;
    match parts.as_slice() {
        [x, y, z] if parts.iter().all(|n| n.is_finite()) => Ok(Vector::new(*x, *y, *z)),
        _ => Err(format!("{key}: expected x,y,z, got '{value}'")),
    }
}

fn number(key: &str, value: &str) -> Result<f64, String> {
    value
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or_else(|| format!("{key}: expected a number, got '{value}'"))
}

fn find(world: &World, name: &str) -> Result<ActorId, String> {
    world
        .find_actor(name)
        .ok_or_else(|| format!("no actor named '{name}'"))
}

/// The pawn named as `instigator=`: it must have a controller.
fn controlled(world: &World, name: &str) -> Result<ActorId, String> {
    let id = find(world, name)?;
    let has = world
        .component::<CharacterMovementComponent>(id)
        .is_some_and(|m| m.has_controller());
    if has {
        Ok(id)
    } else {
        Err(format!(
            "instigator: '{name}' has no controller (spawn it with ai=true or player=true)"
        ))
    }
}

/// The scene commands `damage`, `pointdamage` and `radialdamage` (see
/// `script::HELP`).
pub(crate) fn command(
    world: &mut World,
    command: &str,
    positional: &[&str],
    pairs: &[(&str, &str)],
) -> Result<(), String> {
    let radial = command == "radialdamage";
    let (target, base) = match (radial, positional) {
        (true, []) => (None, 0.0),
        (false, [target, amount]) => (Some(find(world, target)?), number(command, amount)?),
        _ if radial => return Err("radialdamage: takes only key=value arguments".into()),
        _ => return Err(format!("{command}: expected '{command} <Target> <amount>'")),
    };
    let mut damage_type = DamageType::default();
    let (mut causer, mut instigator) = (None, None);
    let (mut from, mut to, mut origin) = (None, None, None);
    let mut base = base;
    let (mut radius, mut full) = (None, false);
    let (mut inner, mut outer, mut falloff, mut min) = (None, None, None, None);
    let mut prevention = PreventionChannel::Visibility;
    let mut ignore = Vec::new();
    for &(k, v) in pairs {
        match (k, radial) {
            ("causer", _) => causer = Some(find(world, v)?),
            ("instigator", _) => instigator = Some(controlled(world, v)?),
            ("from", false) => from = Some(vec3(k, v)?),
            ("to", false) => to = Some(vec3(k, v)?),
            ("origin", true) => origin = Some(vec3(k, v)?),
            ("base", true) => base = number(k, v)?,
            ("radius", true) => radius = Some(number(k, v)?),
            ("full", true) => {
                full = match v {
                    "true" => true,
                    "false" => false,
                    _ => return Err(format!("full: expected true or false, got '{v}'")),
                }
            }
            ("inner", true) => inner = Some(number(k, v)?),
            ("outer", true) => outer = Some(number(k, v)?),
            ("falloff", true) => falloff = Some(number(k, v)?),
            ("min", true) => min = Some(number(k, v)?),
            ("prevent", true) => {
                prevention = PreventionChannel::parse(v)
                    .ok_or_else(|| format!("prevent: unknown channel '{v}'"))?
            }
            ("ignore", true) => {
                for name in v.split(',').filter(|n| !n.is_empty()) {
                    ignore.push(find(world, name)?);
                }
            }
            _ => {
                if !damage_type.set_property(k, v)? {
                    return Err(format!("{command}: unknown argument '{k}='"));
                }
            }
        }
    }
    match (command, target) {
        ("damage", Some(target)) => {
            apply_damage(world, target, base, instigator, causer, &damage_type);
        }
        ("pointdamage", Some(target)) => {
            let from = from.ok_or("pointdamage: needs from=x,y,z")?;
            let to = to.unwrap_or_else(|| world.location(target));
            let hit = shot_hit(world, target, from, to).ok_or_else(|| {
                format!(
                    "pointdamage: the shot misses '{}'",
                    world.actor_name(target)
                )
            })?;
            apply_point_damage(
                world,
                target,
                base,
                to - from,
                hit,
                instigator,
                causer,
                &damage_type,
            );
        }
        _ => {
            let origin = origin.ok_or("radialdamage: needs origin=x,y,z")?;
            let falloff_form = inner.is_some() || falloff.is_some() || min.is_some();
            match (radius, outer) {
                (Some(radius), None) if !falloff_form => {
                    apply_radial_damage(
                        world,
                        base,
                        origin,
                        radius,
                        &damage_type,
                        &ignore,
                        causer,
                        instigator,
                        full,
                        prevention,
                    );
                }
                (None, Some(outer)) if !full => {
                    let params = RadialDamageParams {
                        base_damage: base,
                        minimum_damage: min.unwrap_or(0.0),
                        inner_radius: inner.unwrap_or(0.0),
                        outer_radius: outer,
                        damage_falloff: falloff.unwrap_or(1.0),
                    };
                    apply_radial_damage_with_falloff(
                        world,
                        params,
                        origin,
                        &damage_type,
                        &ignore,
                        causer,
                        instigator,
                        prevention,
                    );
                }
                _ => {
                    return Err(
                        "radialdamage: give radius= [full=] or outer= [inner= falloff= \
                                min=]"
                            .into(),
                    )
                }
            }
        }
    }
    Ok(())
}

/// The scene commands `impulse <Actor> x,y,z [velchange=true]` and
/// `radialimpulse <Actor> origin=x,y,z radius= strength= [falloff=linear|constant]
/// [velchange=true]`: `AddImpulse` and `AddRadialImpulse` on a character's
/// movement or a simulated body.
pub(crate) fn impulse_command(
    world: &mut World,
    command: &str,
    positional: &[&str],
    pairs: &[(&str, &str)],
) -> Result<(), String> {
    let radial = command == "radialimpulse";
    let (target, impulse) = match (radial, positional) {
        (true, [target]) => (find(world, target)?, Vector::ZERO),
        (false, [target, impulse]) => (find(world, target)?, vec3(command, impulse)?),
        _ if radial => {
            return Err("radialimpulse: expected 'radialimpulse <Actor> origin=...'".into())
        }
        _ => return Err("impulse: expected 'impulse <Actor> x,y,z'".into()),
    };
    let (mut origin, mut radius, mut strength) = (None, 0.0, 0.0);
    let (mut linear, mut vel_change) = (true, false);
    let mut point = None;
    for &(k, v) in pairs {
        match (k, v, radial) {
            ("velchange", "true", _) => vel_change = true,
            ("velchange", "false", _) => vel_change = false,
            ("origin", _, true) => origin = Some(vec3(k, v)?),
            ("radius", _, true) => radius = number(k, v)?,
            ("strength", _, true) => strength = number(k, v)?,
            ("at", _, false) => point = Some(vec3(k, v)?),
            ("falloff", "linear", true) => linear = true,
            ("falloff", "constant", true) => linear = false,
            _ => return Err(format!("{command}: bad argument '{k}={v}'")),
        }
    }
    let at = world.location(target);
    if point.is_some() && vel_change {
        return Err("impulse: at= takes an impulse, not a velocity change".into());
    }
    if let Some(movement) = world.component_mut::<CharacterMovementComponent>(target) {
        if point.is_some() {
            return Err("impulse: at= is for simulated bodies".into());
        }
        match origin {
            Some(origin) if radial => {
                movement.add_radial_impulse(at, origin, radius, strength, linear, vel_change)
            }
            _ => movement.add_impulse(impulse, vel_change),
        }
        return Ok(());
    }
    if world.component::<RigidBodyComponent>(target).is_none() {
        return Err(format!(
            "{command}: '{}' is neither a character nor a simulated body",
            world.actor_name(target)
        ));
    }
    match origin {
        Some(origin) if radial => {
            add_radial_impulse(world, target, origin, radius, strength, linear, vel_change)
        }
        None if radial => return Err("radialimpulse: needs origin=x,y,z".into()),
        _ => {
            let scale = match world.component::<RigidBodyComponent>(target) {
                Some(rb) if vel_change => rb.mass,
                _ => 1.0,
            };
            crate::physics::add_impulse_at(world, target, impulse * scale, point.unwrap_or(at));
        }
    }
    Ok(())
}
