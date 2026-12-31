//! Particle effects: a stand-in for Niagara systems (`UNiagaraFunctionLibrary::
//! SpawnSystemAtLocation`, `SpawnSystemAttached`). A system emits a burst
//! and then a steady rate of point particles, each flying from the emitter
//! in a cone, pulled by gravity, slowed by drag, and growing or shrinking
//! and changing colour over its life. They are only seen: nothing collides
//! with them, and they never change the game.
//!
//! A set of built-in systems ([`builtin_systems`]) is always there, and the
//! `particles` scene command defines more. Particles draw from their own
//! random stream, so an effect never changes gameplay's random numbers.

use std::collections::HashMap;

use unrealrs_core::{num, Rotator, Vector};

use crate::random::RandomStream;
use crate::world::ActorId;

/// A particle system's settings.
#[derive(Clone, Debug, PartialEq)]
pub struct SystemDef {
    pub name: String,
    /// Particles made at once, as the system starts.
    pub burst: u32,
    /// Particles made per second after the burst, for `duration` seconds
    /// (for ever if `looping`).
    pub rate: f64,
    pub duration: f64,
    pub looping: bool,
    /// Each particle lives a random time in this range, in seconds.
    pub life: (f64, f64),
    /// Each starts at a random speed in this range, in cm/s.
    pub speed: (f64, f64),
    /// The direction particles fly in, in the system's frame (+z is up).
    pub direction: Vector,
    /// Half the cone's angle in degrees: 180 sends them every way.
    pub spread: f64,
    /// How much of the world's gravity pulls them: 1 falls as anything
    /// does, negative rises like smoke.
    pub gravity: f64,
    /// Velocity lost per second, as a fraction (`velocity *= 1 - drag dt`).
    pub drag: f64,
    /// Diameter in cm at birth and at death.
    pub size: (f64, f64),
    /// `rrggbb` at birth and at death.
    pub color: ([u8; 3], [u8; 3]),
    /// Opacity at birth and at death.
    pub alpha: (f64, f64),
    /// Particles start this far from the centre at most, in cm.
    pub radius: f64,
}

impl SystemDef {
    pub fn new(name: &str) -> Self {
        SystemDef {
            name: name.to_string(),
            burst: 20,
            rate: 0.0,
            duration: 0.0,
            looping: false,
            life: (0.6, 1.0),
            speed: (200.0, 400.0),
            direction: Vector::new(0.0, 0.0, 1.0),
            spread: 180.0,
            gravity: 0.0,
            drag: 0.0,
            size: (12.0, 4.0),
            color: ([255, 255, 255], [255, 255, 255]),
            alpha: (1.0, 0.0),
            radius: 0.0,
        }
    }
}

/// The systems every world has.
pub fn builtin_systems() -> Vec<SystemDef> {
    let make = |name: &str, f: &dyn Fn(&mut SystemDef)| {
        let mut d = SystemDef::new(name);
        f(&mut d);
        d
    };
    vec![
        make("Explosion", &|d| {
            d.burst = 60;
            d.life = (0.4, 0.9);
            d.speed = (300.0, 900.0);
            d.drag = 2.5;
            d.size = (40.0, 10.0);
            d.color = ([255, 220, 120], [200, 60, 20]);
        }),
        make("Sparks", &|d| {
            d.burst = 30;
            d.life = (0.3, 0.7);
            d.speed = (300.0, 700.0);
            d.spread = 60.0;
            d.gravity = 1.0;
            d.size = (6.0, 2.0);
            d.color = ([255, 240, 160], [255, 120, 30]);
        }),
        make("Smoke", &|d| {
            d.burst = 0;
            d.rate = 20.0;
            d.looping = true;
            d.life = (1.5, 2.5);
            d.speed = (30.0, 80.0);
            d.spread = 25.0;
            d.gravity = -0.05;
            d.size = (30.0, 90.0);
            d.color = ([140, 140, 140], [90, 90, 90]);
            d.alpha = (0.6, 0.0);
            d.radius = 10.0;
        }),
        make("Fire", &|d| {
            d.burst = 0;
            d.rate = 40.0;
            d.looping = true;
            d.life = (0.4, 0.8);
            d.speed = (60.0, 160.0);
            d.spread = 20.0;
            d.size = (30.0, 6.0);
            d.color = ([255, 200, 80], [220, 40, 10]);
            d.radius = 15.0;
        }),
        make("Dust", &|d| {
            d.burst = 16;
            d.life = (0.5, 1.0);
            d.speed = (60.0, 160.0);
            d.spread = 80.0;
            d.drag = 2.0;
            d.size = (16.0, 36.0);
            d.color = ([170, 150, 120], [170, 150, 120]);
            d.alpha = (0.5, 0.0);
        }),
        make("Pickup", &|d| {
            d.burst = 24;
            d.life = (0.4, 0.7);
            d.speed = (150.0, 300.0);
            d.drag = 1.5;
            d.gravity = -0.1;
            d.size = (10.0, 2.0);
            d.color = ([140, 255, 200], [80, 160, 255]);
        }),
    ]
}

/// A running system.
#[derive(Clone, Debug)]
pub struct Emitter {
    pub id: u32,
    pub def: std::rc::Rc<SystemDef>,
    pub location: Vector,
    pub rotation: Rotator,
    /// Follows this actor, `location` from it, if set.
    pub attached: Option<ActorId>,
    pub age: f64,
    /// Fractional particles owed by `rate`.
    owed: f64,
    /// Still making particles (`Deactivate` stops it; its particles live on).
    pub active: bool,
}

#[derive(Clone, Debug)]
pub struct Particle {
    pub location: Vector,
    pub velocity: Vector,
    pub age: f64,
    pub life: f64,
    pub def: std::rc::Rc<SystemDef>,
}

/// A world's particle systems.
#[derive(Clone, Debug)]
pub struct Particles {
    systems: HashMap<String, std::rc::Rc<SystemDef>>,
    pub emitters: Vec<Emitter>,
    pub particles: Vec<Particle>,
    next_id: u32,
    random: RandomStream,
}

impl Default for Particles {
    fn default() -> Self {
        let mut p = Particles {
            systems: HashMap::new(),
            emitters: Vec::new(),
            particles: Vec::new(),
            next_id: 1,
            random: RandomStream::new(0x5eed_f00d),
        };
        for d in builtin_systems() {
            p.define(d);
        }
        p
    }
}

impl Particles {
    /// The most particles alive at once: the oldest go first past it.
    pub const MAX: usize = 4000;

    pub fn define(&mut self, def: SystemDef) {
        self.systems
            .insert(def.name.to_ascii_lowercase(), std::rc::Rc::new(def));
    }

    pub fn system(&self, name: &str) -> Option<std::rc::Rc<SystemDef>> {
        self.systems.get(&name.to_ascii_lowercase()).cloned()
    }

    /// Starts `name` at `location` (from `attached`, if given). Returns the
    /// emitter's id.
    pub fn spawn(
        &mut self,
        name: &str,
        location: Vector,
        rotation: Rotator,
        attached: Option<ActorId>,
    ) -> Result<u32, String> {
        let def = self
            .system(name)
            .ok_or_else(|| format!("no particle system '{name}'"))?;
        let id = self.next_id;
        self.next_id += 1;
        self.emitters.push(Emitter {
            id,
            def,
            location,
            rotation,
            attached,
            age: 0.0,
            owed: 0.0,
            active: true,
        });
        Ok(id)
    }

    /// Stops an emitter making particles. Returns whether it was running.
    pub fn deactivate(&mut self, id: u32) -> bool {
        match self.emitters.iter_mut().find(|e| e.id == id && e.active) {
            Some(e) => {
                e.active = false;
                true
            }
            None => false,
        }
    }

    pub fn is_active(&self, id: u32) -> bool {
        self.emitters.iter().any(|e| e.id == id && e.active)
    }

    fn emit(&mut self, at: Vector, rotation: Rotator, def: &std::rc::Rc<SystemDef>, n: u32) {
        let axis = unit(rotation.quaternion().rotate_vector(def.direction));
        let axis = if axis == Vector::ZERO {
            Vector::new(0.0, 0.0, 1.0)
        } else {
            axis
        };
        // Two directions across the axis, to spread the cone around it.
        let side = if axis.z.abs() < 0.9 {
            unit(Vector::new(0.0, 0.0, 1.0).cross(axis))
        } else {
            unit(Vector::new(1.0, 0.0, 0.0).cross(axis))
        };
        let other = axis.cross(side);
        let cos_max = def.spread.clamp(0.0, 180.0).to_radians().cos();
        for _ in 0..n {
            // Uniform over the cone's cap.
            let cos = 1.0 - self.random.fraction() * (1.0 - cos_max);
            let sin = (1.0 - cos * cos).max(0.0).sqrt();
            let turn = self.random.fraction() * std::f64::consts::TAU;
            let dir = axis * cos + side * (sin * turn.cos()) + other * (sin * turn.sin());
            let speed = self.random.range(def.speed.0, def.speed.1);
            let offset = if def.radius > 0.0 {
                dir * (def.radius * self.random.fraction())
            } else {
                Vector::ZERO
            };
            let life = self.random.range(def.life.0, def.life.1).max(0.01);
            self.particles.push(Particle {
                location: at + offset,
                velocity: dir * speed,
                age: 0.0,
                life,
                def: def.clone(),
            });
        }
    }

    /// Ages the particles and lets the emitters make more. `attached` has,
    /// for each emitter in order, where its actor is and how it is turned:
    /// `None` for one not attached or whose actor is gone.
    pub fn tick(&mut self, dt: f64, gravity: f64, attached: &[Option<(Vector, Rotator)>]) {
        for p in &mut self.particles {
            p.age += dt;
            p.velocity.z += gravity * p.def.gravity * dt;
            p.velocity = p.velocity * (1.0 - p.def.drag * dt).max(0.0);
            p.location = p.location + p.velocity * dt;
        }
        self.particles.retain(|p| p.age < p.life);
        let mut emitters = std::mem::take(&mut self.emitters);
        for (i, e) in emitters.iter_mut().enumerate() {
            if !e.active {
                continue;
            }
            let (at, rotation) = match (e.attached, attached.get(i).copied().flatten()) {
                (Some(_), Some((loc, rot))) => {
                    (loc + rot.quaternion().rotate_vector(e.location), rot)
                }
                (Some(_), None) => {
                    // Its actor is gone: so is the attached system.
                    e.active = false;
                    continue;
                }
                (None, _) => (e.location, e.rotation),
            };
            let def = e.def.clone();
            if e.age == 0.0 && def.burst > 0 {
                self.emit(at, rotation, &def, def.burst);
            }
            e.age += dt;
            if def.rate > 0.0 && (def.looping || e.age <= def.duration + 1e-9) {
                e.owed += def.rate * dt;
                let n = e.owed.floor();
                e.owed -= n;
                self.emit(at, rotation, &def, n as u32);
            }
            if !def.looping && e.age > def.duration + 1e-9 {
                e.active = false;
            }
        }
        // A stopped emitter goes once it has nothing left to show.
        emitters.retain(|e| e.active);
        self.emitters = emitters;
        if self.particles.len() > Self::MAX {
            let extra = self.particles.len() - Self::MAX;
            self.particles.drain(..extra);
        }
    }

    /// The live particles for a viewer: `[[x,y,z,size,"rrggbb",alpha],...]`.
    pub fn json(&self) -> String {
        let items: Vec<String> = self
            .particles
            .iter()
            .map(|p| {
                let f = (p.age / p.life).clamp(0.0, 1.0);
                let lerp = |a: f64, b: f64| a + (b - a) * f;
                let (c0, c1) = p.def.color;
                let rgb: String = (0..3)
                    .map(|i| {
                        let c = lerp(f64::from(c0[i]), f64::from(c1[i])).round() as u8;
                        format!("{c:02x}")
                    })
                    .collect();
                let r = |v: f64| (v * 10.0).round() / 10.0;
                format!(
                    "[{},{},{},{},\"{rgb}\",{}]",
                    num(r(p.location.x)),
                    num(r(p.location.y)),
                    num(r(p.location.z)),
                    num(r(lerp(p.def.size.0, p.def.size.1).max(0.0))),
                    num(
                        (lerp(p.def.alpha.0, p.def.alpha.1).clamp(0.0, 1.0) * 100.0).round()
                            / 100.0
                    )
                )
            })
            .collect();
        format!("[{}]", items.join(","))
    }
}

/// `v` made one long, or zero if it has no length.
fn unit(v: Vector) -> Vector {
    let size = v.size();
    if size > 1e-12 {
        v * (1.0 / size)
    } else {
        Vector::ZERO
    }
}

fn pair(key: &str, v: &str) -> Result<(f64, f64), String> {
    let parse = |s: &str| {
        s.parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .ok_or_else(|| format!("{key}: expected a number or min..max, got '{v}'"))
    };
    match v.split_once("..") {
        Some((a, b)) => Ok((parse(a)?, parse(b)?)),
        None => {
            let n = parse(v)?;
            Ok((n, n))
        }
    }
}

fn colour(key: &str, v: &str) -> Result<[u8; 3], String> {
    let bad = || format!("{key}: expected rrggbb, got '{v}'");
    if v.len() != 6 || !v.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(bad());
    }
    let byte = |i: usize| u8::from_str_radix(&v[i..i + 2], 16).map_err(|_| bad());
    Ok([byte(0)?, byte(2)?, byte(4)?])
}

/// `particles <Name> [like=<System>] [burst=] [rate=] [duration=] [loop=]
/// [life=a..b] [speed=a..b] [dir=x,y,z] [spread=deg] [gravity=] [drag=]
/// [size=a..b] [color=rrggbb[..rrggbb]] [alpha=a..b] [radius=]`.
pub fn parse_system(
    particles: &Particles,
    name: &str,
    pairs: &[(&str, &str)],
) -> Result<SystemDef, String> {
    let mut d = SystemDef::new(name);
    if let Some((_, like)) = pairs.iter().find(|(k, _)| *k == "like") {
        d = (*particles
            .system(like)
            .ok_or_else(|| format!("no particle system '{like}'"))?)
        .clone();
        d.name = name.to_string();
    }
    for &(k, v) in pairs {
        let one = || pair(k, v).map(|(a, _)| a);
        match k {
            "like" => {}
            "burst" => {
                d.burst = v
                    .parse()
                    .map_err(|_| format!("burst: expected a whole number, got '{v}'"))?
            }
            "rate" => d.rate = one()?.max(0.0),
            "duration" => d.duration = one()?.max(0.0),
            "loop" => d.looping = v == "true",
            "life" => d.life = pair(k, v)?,
            "speed" => d.speed = pair(k, v)?,
            "dir" => {
                let n: Vec<f64> = v
                    .split(',')
                    .map(|s| s.parse::<f64>())
                    .collect::<Result<_, _>>()
                    .map_err(|_| format!("dir: expected x,y,z, got '{v}'"))?;
                let [x, y, z] = <[f64; 3]>::try_from(n)
                    .map_err(|_| format!("dir: expected x,y,z, got '{v}'"))?;
                d.direction = Vector::new(x, y, z);
            }
            "spread" => d.spread = one()?,
            "gravity" => d.gravity = one()?,
            "drag" => d.drag = one()?.max(0.0),
            "size" => d.size = pair(k, v)?,
            "color" | "colour" => {
                d.color = match v.split_once("..") {
                    Some((a, b)) => (colour(k, a)?, colour(k, b)?),
                    None => {
                        let c = colour(k, v)?;
                        (c, c)
                    }
                }
            }
            "alpha" => d.alpha = pair(k, v)?,
            "radius" => d.radius = one()?.max(0.0),
            _ => return Err(format!("unknown particles option '{k}'")),
        }
    }
    if d.burst > 10_000 || d.rate > 10_000.0 {
        return Err("particles: at most 10000 a burst or a second".into());
    }
    Ok(d)
}
