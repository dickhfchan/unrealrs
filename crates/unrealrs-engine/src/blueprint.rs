//! Blueprint script: game logic written as text, the way a Blueprint class's
//! event graph and functions are written as nodes in Unreal.
//!
//! A scene defines a class with a block, and actors of it run its events:
//!
//! ```text
//! class Pickup : Actor
//!   defaults radius=25 tag=color:ffd040
//!   var Points = 1
//!   var SpinRate = 90.0
//!   event Tick(DeltaSeconds)
//!     let r = GetActorRotation(self)
//!     SetActorRotation(self, Rotator(r.Pitch, r.Yaw + SpinRate * DeltaSeconds, r.Roll))
//!   end
//!   event ActorBeginOverlap(Other)
//!     if Other == GetPlayerPawn(0)
//!       PrintString("Collected " + GetObjectName(self))
//!       DestroyActor(self)
//!     end
//!   end
//! end
//! ```
//!
//! - `class <Name> [: <Parent>]` (parent `Actor` by default; a built-in class
//!   such as `Pawn` or `Info`, or another script class, whose variables,
//!   defaults, events and functions it inherits and may override).
//! - `defaults <key=value ...>`: what a `spawn` line would give, applied to
//!   every actor of the class before the spawn line's own (shapes,
//!   `collision=`, `vel=`, `gravity=`, `tag=`, `lifespan=`, properties).
//! - `var <Name> = <expression>`: a variable, a property of the actor
//!   (settable from a spawn line as `Name=value`, shown in `inspect`); its
//!   type is its default's.
//! - `event <Name>(<params>)` ... `end`: `BeginPlay`, `Tick(DeltaSeconds)`,
//!   `EndPlay(Reason)`, `ActorBeginOverlap(Other)`, `ActorEndOverlap(Other)`,
//!   `Hit(Other, Location, Normal)`, `AnyDamage(Damage, InstigatedBy,
//!   DamageCauser)`. As in Unreal, the built-in class's own logic runs first.
//! - `function <Name>(<params>)` ... `end`: called as `Name(...)`, or on
//!   another actor as `actor.Name(...)`, and by timers.
//!
//! Statements: `let x = e`, `x = e` (a local, else a variable), `x += e` (and
//! `-=`, `*=`, `/=`), `actor.Var = e`, `v.X = e` on a vector or rotator,
//! `if` / `elif` / `else` / `end`, `while e ... end`, `for x in e ... end`,
//! `return [e]`, `break`, `continue`, and a call on its own. Expressions:
//! numbers (`1` is an integer, `1.0` a float, as Blueprint's int and float),
//! `"strings"`, `true`, `false`, `None`, `self`, `[a, b]`, arithmetic,
//! comparisons, `and`, `or`, `not`, `a.Field` (`X`/`Y`/`Z`, `Pitch`/`Yaw`/`Roll`,
//! another actor's variable), `a[i]`, and calls. `+` with a string on either
//! side appends. `#` starts a comment.
//!
//! The functions are Blueprint's, by their node names (see [`call_builtin`]).
//! A run-time error stops the event and is logged as `ScriptError
//! <Class>.<Event>: <message>`; so is an event that runs more than
//! [`STEP_LIMIT`] steps.

use std::sync::Arc;

use unrealrs_core::{Rotator, Transform, Value, Vector};

use crate::{
    ActorId, Behavior, CharacterMovementComponent, EndPlayReason, Hit, ProjectileMovementComponent,
    RigidBodyComponent, World,
};

/// The most statements and calls one event or function call may run.
pub const STEP_LIMIT: u64 = 1_000_000;

/// A script value: Blueprint's pin types.
#[derive(Clone, Debug, PartialEq)]
pub enum BpValue {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Vector(Vector),
    Rotator(Rotator),
    Actor(ActorId),
    Array(Vec<BpValue>),
    /// A trace's `FHitResult`; read with its field names (`Hit.ImpactPoint`).
    Hit(Box<BpHit>),
    /// A user-defined struct (`crate::bp_types`); read and set by field.
    Struct(Box<BpStruct>),
    /// A map (`TMap`): keys and values in the order added, keys unique.
    Map(Vec<(BpValue, BpValue)>),
    /// A user-defined enum's value: its enum's name and the value's.
    Enum(Box<(String, String)>),
}

/// A struct value: its struct's name, and each field's name and value.
#[derive(Clone, Debug, PartialEq)]
pub struct BpStruct {
    pub name: String,
    pub fields: Vec<(String, BpValue)>,
}

impl BpStruct {
    pub fn field(&self, name: &str) -> Option<&BpValue> {
        self.fields
            .iter()
            .find(|(f, _)| f.eq_ignore_ascii_case(name))
            .map(|(_, v)| v)
    }
}

/// `FHitResult`, as a trace node returns it.
#[derive(Clone, Debug, PartialEq)]
pub struct BpHit {
    /// `bBlockingHit`: false for a touch in a multi trace.
    pub blocking: bool,
    pub start_penetrating: bool,
    pub time: f64,
    pub distance: f64,
    /// Where the trace point or the swept sphere's centre was.
    pub location: Vector,
    /// Where the shapes touched.
    pub impact_point: Vector,
    pub normal: Vector,
    /// The surface's own normal: a mesh triangle's face normal.
    pub impact_normal: Vector,
    pub trace_start: Vector,
    pub trace_end: Vector,
    pub actor: ActorId,
    /// `FaceIndex`: the mesh triangle hit, or -1.
    pub face_index: i64,
}

impl BpHit {
    fn new(hit: &Hit, blocking: bool, start: Vector, end: Vector, radius: f64) -> Self {
        Self {
            blocking,
            start_penetrating: hit.start_penetrating,
            time: hit.time,
            distance: hit.distance,
            location: hit.location,
            impact_point: hit.location - hit.normal * radius,
            normal: hit.normal,
            impact_normal: hit.face.map_or(hit.normal, |f| f.normal),
            trace_start: start,
            trace_end: end,
            actor: hit.actor,
            face_index: hit.face.map_or(-1, |f| f.index as i64),
        }
    }

    fn field(&self, field: &str) -> Option<BpValue> {
        Some(match field {
            "bblockinghit" | "blockinghit" => BpValue::Bool(self.blocking),
            "bstartpenetrating" | "startpenetrating" => BpValue::Bool(self.start_penetrating),
            "time" => BpValue::Float(self.time),
            "distance" => BpValue::Float(self.distance),
            "location" => BpValue::Vector(self.location),
            "impactpoint" => BpValue::Vector(self.impact_point),
            "normal" => BpValue::Vector(self.normal),
            "impactnormal" => BpValue::Vector(self.impact_normal),
            "tracestart" => BpValue::Vector(self.trace_start),
            "traceend" => BpValue::Vector(self.trace_end),
            "hitactor" | "actor" => BpValue::Actor(self.actor),
            "faceindex" => BpValue::Int(self.face_index),
            _ => return None,
        })
    }
}

impl BpValue {
    pub(crate) fn type_name(&self) -> &'static str {
        match self {
            BpValue::Struct(_) => "struct",
            BpValue::Map(_) => "map",
            BpValue::Enum(_) => "enum",
            BpValue::None => "None",
            BpValue::Bool(_) => "bool",
            BpValue::Int(_) => "int",
            BpValue::Float(_) => "float",
            BpValue::Str(_) => "string",
            BpValue::Vector(_) => "vector",
            BpValue::Rotator(_) => "rotator",
            BpValue::Actor(_) => "actor",
            BpValue::Array(_) => "array",
            BpValue::Hit(_) => "hit result",
        }
    }

    fn truthy(&self) -> Result<bool, String> {
        match self {
            BpValue::Bool(b) => Ok(*b),
            other => Err(format!("expected a bool, got {}", other.type_name())),
        }
    }

    fn number(&self) -> Result<f64, String> {
        match self {
            BpValue::Int(i) => Ok(*i as f64),
            BpValue::Float(f) => Ok(*f),
            other => Err(format!("expected a number, got {}", other.type_name())),
        }
    }

    fn int(&self) -> Result<i64, String> {
        match self {
            BpValue::Int(i) => Ok(*i),
            other => Err(format!("expected an int, got {}", other.type_name())),
        }
    }

    fn vector(&self) -> Result<Vector, String> {
        match self {
            BpValue::Vector(v) => Ok(*v),
            other => Err(format!("expected a vector, got {}", other.type_name())),
        }
    }

    fn rotator(&self) -> Result<Rotator, String> {
        match self {
            BpValue::Rotator(r) => Ok(*r),
            other => Err(format!("expected a rotator, got {}", other.type_name())),
        }
    }

    fn string(&self) -> Result<&str, String> {
        match self {
            BpValue::Str(s) => Ok(s),
            other => Err(format!("expected a string, got {}", other.type_name())),
        }
    }

    /// The text `+` appends and `ToString` gives.
    fn to_text(&self, world: Option<&World>) -> String {
        match self {
            BpValue::None => "None".into(),
            BpValue::Bool(b) => if *b { "true" } else { "false" }.into(),
            BpValue::Int(i) => i.to_string(),
            BpValue::Float(f) => float_text(*f),
            BpValue::Str(s) => s.clone(),
            // As UE 5.8.4's vector and rotator to string: three and six decimals.
            BpValue::Vector(v) => format!("X={:.3} Y={:.3} Z={:.3}", v.x, v.y, v.z),
            BpValue::Rotator(r) => format!("P={:.6} Y={:.6} R={:.6}", r.pitch, r.yaw, r.roll),
            BpValue::Actor(id) => world.map_or_else(|| "actor".into(), |w| w.actor_name(*id)),
            BpValue::Array(items) => format!(
                "[{}]",
                items
                    .iter()
                    .map(|v| v.to_text(world))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            BpValue::Hit(h) => format!(
                "Hit {} at {}",
                world.map_or_else(|| "actor".into(), |w| w.actor_name(h.actor)),
                BpValue::Vector(h.impact_point).to_text(world)
            ),
            // As a struct's export text: (Name="Sword",Count=2).
            BpValue::Struct(s) => format!(
                "({})",
                s.fields
                    .iter()
                    .map(|(f, v)| match v {
                        BpValue::Str(t) => format!("{f}=\"{t}\""),
                        v => format!("{f}={}", v.to_text(world)),
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            BpValue::Map(items) => format!(
                "{{{}}}",
                items
                    .iter()
                    .map(|(k, v)| format!("{}: {}", k.to_text(world), v.to_text(world)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            BpValue::Enum(e) => e.1.clone(),
        }
    }

    /// As a reflected property (rotators as pitch, yaw, roll; actors by name).
    fn to_property(&self, world: Option<&World>) -> Option<Value> {
        Some(match self {
            BpValue::Bool(b) => Value::Bool(*b),
            BpValue::Int(i) => Value::Int(*i),
            BpValue::Float(f) => Value::Float(*f),
            BpValue::Str(s) => Value::Str(s.clone()),
            BpValue::Vector(v) => Value::Vector(*v),
            BpValue::Rotator(r) => Value::Vector(Vector::new(r.pitch, r.yaw, r.roll)),
            BpValue::Actor(_) => Value::Str(self.to_text(world)),
            BpValue::Enum(e) => Value::Str(e.1.clone()),
            BpValue::None
            | BpValue::Array(_)
            | BpValue::Hit(_)
            | BpValue::Struct(_)
            | BpValue::Map(_) => return None,
        })
    }

    /// An RPC argument as a Blueprint value: an actor's name is that actor.
    fn from_net(value: &Value, world: &World) -> BpValue {
        match value {
            Value::Bool(b) => BpValue::Bool(*b),
            Value::Int(i) => BpValue::Int(*i),
            Value::Float(f) => BpValue::Float(*f),
            Value::Vector(v) => BpValue::Vector(*v),
            Value::Str(s) => match world.find_actor(s) {
                Some(id) => BpValue::Actor(id),
                None => BpValue::Str(s.clone()),
            },
        }
    }

    /// A property value given as the type of `like` (a variable's current value).
    fn from_property(value: &Value, like: &BpValue) -> Option<BpValue> {
        Some(match (like, value) {
            (BpValue::Bool(_), Value::Bool(b)) => BpValue::Bool(*b),
            (BpValue::Int(_), Value::Int(i)) => BpValue::Int(*i),
            (BpValue::Float(_), v) => BpValue::Float(v.as_f64()?),
            (BpValue::Str(_), Value::Str(s)) => BpValue::Str(s.clone()),
            (BpValue::Str(_), v) => BpValue::Str(match v {
                Value::Int(i) => i.to_string(),
                Value::Float(f) => float_text(*f),
                Value::Bool(b) => b.to_string(),
                _ => return None,
            }),
            (BpValue::Vector(_), Value::Vector(v)) => BpValue::Vector(*v),
            (BpValue::Rotator(_), Value::Vector(v)) => {
                BpValue::Rotator(Rotator::new(v.x, v.y, v.z))
            }
            (BpValue::Enum(e), Value::Str(s)) => BpValue::Enum(Box::new((e.0.clone(), s.clone()))),
            _ => return None,
        })
    }
}

/// A float as text, as Blueprint's float to string gives it in UE 5.8.4: six
/// decimals, trailing zeros dropped down to one (`0.333333`, `90.0`, `0.0`
/// for 1e-7); a zero, -0 too, is `0.0`, but -1e-7 is `-0.0`.
fn float_text(f: f64) -> String {
    if !f.is_finite() {
        return format!("{f}");
    }
    if f == 0.0 {
        return "0.0".into();
    }
    let mut s = format!("{f:.6}");
    while s.ends_with('0') && !s.ends_with(".0") {
        s.pop();
    }
    s
}

/// An integer as Blueprint keeps one: 32 bits, wrapping.
fn wrap32(i: i64) -> i64 {
    i64::from(i as i32)
}

/// A float to a Blueprint integer (floor, round, truncate): through 64 bits,
/// then wrapped to 32, as UE 5.8.4 gives 1410065408 for `FFloor(1e10)`.
fn float_to_int(f: f64) -> BpValue {
    BpValue::Int(wrap32(f as i64))
}

// ---------------------------------------------------------------------------
// The class definition.

/// A Blueprint script class, as `class ... end` defines it.
#[derive(Clone, Debug)]
pub struct ScriptClass {
    pub name: String,
    /// The class it derives from, as given.
    pub parent: String,
    /// `defaults` pairs, the parent's first.
    pub defaults: Vec<(String, String)>,
    /// Components it declares (`component <Name> key=value ...`), each its
    /// name and pairs, the parent's first: added at spawn, after the spawn
    /// line's own, before its `ConstructionScript` and BeginPlay.
    pub components: Vec<(String, Vec<(String, String)>)>,
    /// Variables and their defaults, the parent's first.
    vars: Vec<(String, BpValue)>,
    /// Events and functions by name; a class's own replace its parent's.
    routines: Vec<Routine>,
    /// Event dispatchers declared (`dispatcher OnOpened(Who)`), the parent's first.
    dispatchers: Vec<String>,
    /// Interfaces it implements (`implements Interactable`), the parent's first.
    interfaces: Vec<String>,
    /// Variables that replicate (`var X = 0 replicated[=condition] [repnotify]`).
    replicated: Vec<crate::net::RepProperty>,
}

#[derive(Clone, Debug)]
struct Routine {
    name: String,
    event: bool,
    params: Vec<String>,
    body: Vec<Stmt>,
    /// For a custom event that is an RPC (`event ServerFire() server
    /// reliable`): where it runs, and whether it is reliable.
    rpc: Option<RpcSpec>,
}

/// Splits a `var` line's value from its trailing `replicated[=condition]`
/// and `repnotify[=always]` words: the value, and the property if it replicates.
fn replication_words(
    name: &str,
    expr: &str,
) -> Result<(String, Option<crate::net::RepProperty>), String> {
    use crate::net::{RepCondition, RepProperty};
    let mut expr = expr.trim().to_string();
    let (mut condition, mut notify, mut always) = (None, false, false);
    while let Some((head, word)) = expr.rsplit_once(char::is_whitespace) {
        let (key, value) = word.split_once('=').unwrap_or((word, ""));
        match key {
            "replicated" => {
                condition = Some(match value {
                    "" => RepCondition::None,
                    "initial" => RepCondition::InitialOnly,
                    "owner" => RepCondition::OwnerOnly,
                    "skipowner" => RepCondition::SkipOwner,
                    "simulated" => RepCondition::SimulatedOnly,
                    "autonomous" => RepCondition::AutonomousOnly,
                    "initialorowner" => RepCondition::InitialOrOwner,
                    _ => {
                        return Err(format!(
                            "replicated= is initial, owner, skipowner, simulated, autonomous \
                             or initialorowner, got '{value}'"
                        ))
                    }
                });
            }
            "repnotify" => {
                notify = true;
                always = match value {
                    "" => false,
                    "always" => true,
                    _ => return Err(format!("repnotify= is always, got '{value}'")),
                };
            }
            _ => break,
        }
        expr = head.trim_end().to_string();
    }
    if notify && condition.is_none() {
        return Err(format!("var {name}: repnotify needs replicated"));
    }
    Ok((
        expr,
        condition.map(|c| {
            let p = RepProperty::new(static_name(name)).condition(c);
            match (notify, always) {
                (true, true) => p.notify_always(),
                (true, false) => p.notify(),
                _ => p,
            }
        }),
    ))
}

/// Where an RPC event runs, and whether it is reliable.
type RpcSpec = (crate::net::RpcKind, bool);

/// Splits an `event` line's signature from its trailing RPC words
/// (`server|client|multicast [reliable|unreliable]`).
fn rpc_words(text: &str) -> Result<(&str, Option<RpcSpec>), String> {
    use crate::net::RpcKind;
    let text = text.trim();
    let split = match text.rfind(')') {
        Some(i) => i + 1,
        None => text.find(char::is_whitespace).unwrap_or(text.len()),
    };
    let (sig, words) = text.split_at(split);
    let (mut kind, mut reliable) = (None, false);
    for w in words.split_whitespace() {
        match w {
            "server" => kind = Some(RpcKind::Server),
            "client" => kind = Some(RpcKind::Client),
            "multicast" | "netmulticast" => kind = Some(RpcKind::NetMulticast),
            "reliable" => reliable = true,
            "unreliable" => reliable = false,
            _ => {
                return Err(format!(
                    "expected server, client, multicast, reliable or unreliable after the \
                     signature, got '{w}'"
                ))
            }
        }
    }
    if reliable && kind.is_none() {
        return Err("reliable needs server, client or multicast".into());
    }
    Ok((sig, kind.map(|k| (k, reliable))))
}

impl ScriptClass {
    /// Parses a `class` block: its header line and the lines up to (without)
    /// its closing `end`. `parent` is the parent's definition, if the parent is
    /// a script class.
    pub fn parse(
        header: &str,
        lines: &[String],
        parent_script: impl Fn(&str) -> Option<Arc<ScriptClass>>,
    ) -> Result<ScriptClass, String> {
        Self::parse_with_types(
            header,
            lines,
            parent_script,
            &crate::bp_types::BpTypes::default(),
        )
    }

    /// [`ScriptClass::parse`], with the structs and enums variables' defaults
    /// may name.
    pub fn parse_with_types(
        header: &str,
        lines: &[String],
        parent_script: impl Fn(&str) -> Option<Arc<ScriptClass>>,
        types: &crate::bp_types::BpTypes,
    ) -> Result<ScriptClass, String> {
        let rest = header
            .trim()
            .strip_prefix("class")
            .ok_or("expected 'class <Name> [: <Parent>]'")?
            .trim();
        let (name, parent) = match rest.split_once(':') {
            Some((n, p)) => (n.trim(), p.trim()),
            None => (rest, "Actor"),
        };
        if !is_ident(name) || !is_ident(parent) {
            return Err(format!("bad class header 'class {rest}'"));
        }
        let mut class = match parent_script(parent) {
            Some(p) => ScriptClass {
                name: name.to_string(),
                parent: parent.to_string(),
                ..(*p).clone()
            },
            None => ScriptClass {
                name: name.to_string(),
                parent: parent.to_string(),
                defaults: Vec::new(),
                components: Vec::new(),
                vars: Vec::new(),
                routines: Vec::new(),
                dispatchers: Vec::new(),
                interfaces: Vec::new(),
                replicated: Vec::new(),
            },
        };
        let lines: Vec<(usize, String)> = lines
            .iter()
            .enumerate()
            .map(|(i, l)| (i + 2, strip_comment(l).trim().to_string()))
            .filter(|(_, l)| !l.is_empty())
            .collect();
        let mut at = 0;
        while at < lines.len() {
            let (number, line) = &lines[at];
            let fail = |e: String| format!("line {number} of class {name}: {e}");
            let (word, rest) = split_word(line);
            match word {
                "defaults" => {
                    for pair in rest.split_whitespace() {
                        let (k, v) = pair
                            .split_once('=')
                            .ok_or_else(|| fail(format!("'{pair}' is not key=value")))?;
                        class.defaults.push((k.to_string(), v.to_string()));
                    }
                    at += 1;
                }
                "component" => {
                    let (component, pairs) = split_word(rest);
                    if !is_ident(component) {
                        return Err(fail(format!("bad component name '{component}'")));
                    }
                    let mut list = Vec::new();
                    for pair in pairs.split_whitespace() {
                        let (k, v) = pair
                            .split_once('=')
                            .ok_or_else(|| fail(format!("'{pair}' is not key=value")))?;
                        list.push((k.to_string(), v.to_string()));
                    }
                    let kinds = list
                        .iter()
                        .filter(|(k, _)| {
                            matches!(
                                k.as_str(),
                                "radius" | "box" | "capsule" | "convex" | "tris" | "particles" | "skeleton"
                            )
                        })
                        .count();
                    if kinds != 1 {
                        return Err(fail(format!(
                            "component {component}: give one of radius=, box=, capsule=, convex=, \
                             tris=, particles= or skeleton="
                        )));
                    }
                    if class.components.iter().any(|(c, _)| c.eq_ignore_ascii_case(component)) {
                        return Err(fail(format!("component '{component}' is declared twice")));
                    }
                    class.components.push((component.to_string(), list));
                    at += 1;
                }
                "var" => {
                    let (var, expr) = rest
                        .split_once('=')
                        .ok_or_else(|| fail("expected 'var <Name> = <value>'".into()))?;
                    let var = var.trim();
                    if !is_ident(var) {
                        return Err(fail(format!("bad variable name '{var}'")));
                    }
                    let (expr, rep) = replication_words(var, expr).map_err(fail)?;
                    class.replicated.retain(|r| !r.name.eq_ignore_ascii_case(var));
                    class.replicated.extend(rep);
                    let expr = parse_expr(&expr).map_err(fail)?;
                    let value = eval_const(&expr, types).map_err(fail)?;
                    match class
                        .vars
                        .iter_mut()
                        .find(|v| v.0.eq_ignore_ascii_case(var))
                    {
                        Some(v) => v.1 = value,
                        None => class.vars.push((var.to_string(), value)),
                    }
                    at += 1;
                }
                "dispatcher" => {
                    let (dispatcher, _) = parse_signature(rest).map_err(fail)?;
                    if !class.dispatchers.iter().any(|d| d.eq_ignore_ascii_case(&dispatcher)) {
                        class.dispatchers.push(dispatcher);
                    }
                    at += 1;
                }
                "implements" => {
                    for interface in rest.split([',', ' ']).filter(|w| !w.is_empty()) {
                        if !is_ident(interface) {
                            return Err(fail(format!("bad interface name '{interface}'")));
                        }
                        if !class.interfaces.iter().any(|i| i.eq_ignore_ascii_case(interface)) {
                            class.interfaces.push(interface.to_string());
                        }
                    }
                    at += 1;
                }
                "event" | "function" => {
                    let (sig, rpc) = rpc_words(rest).map_err(fail)?;
                    if rpc.is_some() && word == "function" {
                        return Err(fail("only a custom event can be an RPC".into()));
                    }
                    let (routine_name, params) = parse_signature(sig).map_err(fail)?;
                    at += 1;
                    let (body, next) = parse_block(&lines, at, &["end"])
                        .map_err(|e| format!("class {name}, {word} {routine_name}: {e}"))?;
                    at = next + 1;
                    // Latent nodes are allowed only in events, and not in a
                    // loop, which would not wait for them (Unreal's Blueprint
                    // compiler refuses Delay in a function).
                    if let Some(why) = misplaced_delay(&body, word == "event", false) {
                        return Err(format!("class {name}, {word} {routine_name}: {why}"));
                    }
                    let routine = Routine {
                        name: routine_name,
                        event: word == "event",
                        params,
                        body,
                        rpc,
                    };
                    class
                        .routines
                        .retain(|r| !r.name.eq_ignore_ascii_case(&routine.name));
                    class.routines.push(routine);
                }
                _ => {
                    return Err(fail(format!(
                        "expected defaults, component, var, dispatcher, implements, event or function, got '{word}'"
                    )))
                }
            }
        }
        Ok(class)
    }

    fn routine(&self, name: &str) -> Option<&Routine> {
        self.routines
            .iter()
            .find(|r| r.name.eq_ignore_ascii_case(name))
    }
}

/// The `defaults` pairs of `class` and its script ancestors, for a spawn.
pub(crate) fn class_defaults(world: &World, class: &str) -> Vec<(String, String)> {
    world
        .script_class(class)
        .map_or_else(Vec::new, |c| c.defaults.clone())
}

/// Lines from a `class` block: whether `line` opens a nested block (+1),
/// closes one (-1) or neither, so a session knows where the class ends.
pub fn block_depth_change(line: &str) -> i32 {
    let line = strip_comment(line);
    let (word, _) = split_word(line.trim());
    match word {
        "class" | "event" | "function" | "if" | "while" | "for" => 1,
        "end" => -1,
        _ => 0,
    }
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn split_word(line: &str) -> (&str, &str) {
    match line.find(|c: char| c.is_whitespace() || c == '(') {
        Some(i) => (&line[..i], line[i..].trim()),
        None => (line, ""),
    }
}

/// The line up to a `#` outside a string.
fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '#' if !quoted => return &line[..i],
            _ => {}
        }
    }
    line
}

/// `Name(a, b)` or `Name` alone.
fn parse_signature(text: &str) -> Result<(String, Vec<String>), String> {
    let text = text.trim();
    let (name, params) = match text.split_once('(') {
        Some((n, rest)) => {
            let inner = rest
                .trim()
                .strip_suffix(')')
                .ok_or_else(|| format!("expected ')' in '{text}'"))?;
            let params: Vec<String> = inner
                .split(',')
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty())
                .collect();
            (n.trim(), params)
        }
        None => (text, Vec::new()),
    };
    if !is_ident(name) || params.iter().any(|p| !is_ident(p)) {
        return Err(format!("bad signature '{text}'"));
    }
    Ok((name.to_string(), params))
}

// ---------------------------------------------------------------------------
// Statements.

#[derive(Clone, Debug)]
enum Stmt {
    Let(String, Expr),
    Assign(Expr, Option<BinOp>, Expr),
    Expr(Expr),
    If(Vec<(Expr, Vec<Stmt>)>, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
    For(String, Expr, Vec<Stmt>),
    Return(Option<Expr>),
    Break,
    Continue,
    /// `Delay(seconds)` or, `retrigger`, `RetriggerableDelay(seconds)`: a
    /// latent node, numbered so a second call while it counts down is known.
    Delay {
        node: usize,
        seconds: Expr,
        retrigger: bool,
    },
}

/// Why a `Delay` in `body` is not allowed, if one is: in a function, or in
/// a loop.
fn misplaced_delay(body: &[Stmt], event: bool, in_loop: bool) -> Option<&'static str> {
    body.iter().find_map(|stmt| match stmt {
        Stmt::Delay { .. } if !event => Some("Delay is a latent node, allowed only in events"),
        Stmt::Delay { .. } if in_loop => Some(
            "Delay inside a loop: a loop does not wait for it (as in Unreal); use a timer, \
             or a Delay at the end of an event that calls itself",
        ),
        Stmt::If(arms, otherwise) => arms
            .iter()
            .map(|(_, b)| b)
            .chain(std::iter::once(otherwise))
            .find_map(|b| misplaced_delay(b, event, in_loop)),
        Stmt::While(_, b) | Stmt::For(_, _, b) => misplaced_delay(b, event, true),
        _ => None,
    })
}

/// Numbers each latent node as it is parsed.
static LATENT_NODES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Statements from `lines[at..]` up to one whose first word is in `until`:
/// the statements and that line's index.
fn parse_block(
    lines: &[(usize, String)],
    mut at: usize,
    until: &[&str],
) -> Result<(Vec<Stmt>, usize), String> {
    let mut out = Vec::new();
    while at < lines.len() {
        let (number, line) = &lines[at];
        let fail = |e: String| format!("line {number}: {e}");
        let (word, rest) = split_word(line);
        if until.contains(&word) {
            return Ok((out, at));
        }
        match word {
            "let" => {
                let (name, expr) = rest
                    .split_once('=')
                    .ok_or_else(|| fail("expected 'let <name> = <value>'".into()))?;
                let name = name.trim();
                if !is_ident(name) {
                    return Err(fail(format!("bad name '{name}'")));
                }
                out.push(Stmt::Let(name.to_string(), parse_expr(expr).map_err(fail)?));
                at += 1;
            }
            "if" => {
                let mut arms = Vec::new();
                let mut cond = parse_expr(rest).map_err(fail)?;
                let mut otherwise = Vec::new();
                at += 1;
                loop {
                    let (body, next) = parse_block(lines, at, &["elif", "else", "end"])?;
                    arms.push((cond, body));
                    let (n, l) = &lines[next];
                    let (w, r) = split_word(l);
                    match w {
                        "elif" => {
                            cond = parse_expr(r).map_err(|e| format!("line {n}: {e}"))?;
                            at = next + 1;
                        }
                        "else" => {
                            let (body, end) = parse_block(lines, next + 1, &["end"])?;
                            otherwise = body;
                            at = end + 1;
                            break;
                        }
                        _ => {
                            at = next + 1;
                            break;
                        }
                    }
                }
                out.push(Stmt::If(arms, otherwise));
            }
            "while" => {
                let cond = parse_expr(rest).map_err(fail)?;
                let (body, end) = parse_block(lines, at + 1, &["end"])?;
                out.push(Stmt::While(cond, body));
                at = end + 1;
            }
            "for" => {
                let (var, iter) = rest
                    .split_once(" in ")
                    .ok_or_else(|| fail("expected 'for <name> in <array>'".into()))?;
                let var = var.trim();
                if !is_ident(var) {
                    return Err(fail(format!("bad name '{var}'")));
                }
                let iter = parse_expr(iter).map_err(fail)?;
                let (body, end) = parse_block(lines, at + 1, &["end"])?;
                out.push(Stmt::For(var.to_string(), iter, body));
                at = end + 1;
            }
            "return" => {
                out.push(Stmt::Return(if rest.is_empty() {
                    None
                } else {
                    Some(parse_expr(rest).map_err(fail)?)
                }));
                at += 1;
            }
            "break" if rest.is_empty() => {
                out.push(Stmt::Break);
                at += 1;
            }
            "continue" if rest.is_empty() => {
                out.push(Stmt::Continue);
                at += 1;
            }
            "elif" | "else" | "end" | "event" | "function" | "var" | "defaults" => {
                return Err(fail(format!("unexpected '{word}'")));
            }
            _ => {
                out.push(parse_assign_or_expr(line).map_err(fail)?);
                at += 1;
            }
        }
    }
    Err(format!("missing '{}'", until.last().unwrap_or(&"end")))
}

fn parse_assign_or_expr(line: &str) -> Result<Stmt, String> {
    let tokens = lex(line)?;
    let mut depth = 0i32;
    for (i, t) in tokens.iter().enumerate() {
        match t {
            Tok::Open(_) => depth += 1,
            Tok::Close(_) => depth -= 1,
            Tok::Op(op) if depth == 0 => {
                let compound = match *op {
                    "=" => Some(None),
                    "+=" => Some(Some(BinOp::Add)),
                    "-=" => Some(Some(BinOp::Sub)),
                    "*=" => Some(Some(BinOp::Mul)),
                    "/=" => Some(Some(BinOp::Div)),
                    _ => None,
                };
                if let Some(op) = compound {
                    let target = Parser::new(&tokens[..i]).all()?;
                    match &target {
                        Expr::Name(_) | Expr::Field(..) | Expr::Index(..) => {}
                        _ => return Err("can only assign to a name, a field or an element".into()),
                    }
                    let value = Parser::new(&tokens[i + 1..]).all()?;
                    return Ok(Stmt::Assign(target, op, value));
                }
            }
            _ => {}
        }
    }
    let expr = Parser::new(&tokens).all()?;
    match expr {
        Expr::Call(name, mut args)
            if name.eq_ignore_ascii_case("delay")
                || name.eq_ignore_ascii_case("retriggerabledelay") =>
        {
            if args.len() != 1 {
                return Err(format!("{name} takes one argument, the seconds"));
            }
            Ok(Stmt::Delay {
                node: LATENT_NODES.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                seconds: args.remove(0),
                retrigger: name.eq_ignore_ascii_case("retriggerabledelay"),
            })
        }
        Expr::Call(..) | Expr::Method(..) => Ok(Stmt::Expr(expr)),
        _ => Err("a statement must be a call, an assignment or a keyword".into()),
    }
}

// ---------------------------------------------------------------------------
// Expressions.

#[derive(Clone, Copy, Debug, PartialEq)]
enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Clone, Debug)]
enum Expr {
    Lit(BpValue),
    Name(String),
    SelfRef,
    Array(Vec<Expr>),
    Field(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
    Method(Box<Expr>, String, Vec<Expr>),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Bin(BinOp, Box<Expr>, Box<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Int(i64),
    Float(f64),
    Str(String),
    Ident(String),
    Op(&'static str),
    Open(char),
    Close(char),
    Comma,
    Dot,
}

fn lex(text: &str) -> Result<Vec<Tok>, String> {
    const OPS: [&str; 18] = [
        "==", "!=", "<=", ">=", "+=", "-=", "*=", "/=", "+", "-", "*", "/", "%", "<", ">", "=",
        "!", "&",
    ];
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit()
            || (c == '.' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit()))
        {
            let start = i;
            let mut float = false;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                // `1.X` is not a number's dot: only a digit may follow it.
                if chars[i] == '.' {
                    if float || !chars.get(i + 1).is_some_and(|d| d.is_ascii_digit()) {
                        break;
                    }
                    float = true;
                }
                i += 1;
            }
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                let mut j = i + 1;
                if j < chars.len() && (chars[j] == '-' || chars[j] == '+') {
                    j += 1;
                }
                if j < chars.len() && chars[j].is_ascii_digit() {
                    float = true;
                    i = j;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let s: String = chars[start..i].iter().collect();
            out.push(if float {
                Tok::Float(s.parse().map_err(|_| format!("bad number '{s}'"))?)
            } else {
                Tok::Int(wrap32(s.parse().map_err(|_| format!("bad number '{s}'"))?))
            });
        } else if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            out.push(Tok::Ident(chars[start..i].iter().collect()));
        } else if c == '"' {
            let mut s = String::new();
            i += 1;
            loop {
                match chars.get(i) {
                    None => return Err("unterminated string".into()),
                    Some('"') => break,
                    Some('\\') => {
                        i += 1;
                        s.push(match chars.get(i) {
                            Some('n') => '\n',
                            Some('t') => '\t',
                            Some(&other) => other,
                            None => return Err("unterminated string".into()),
                        });
                    }
                    Some(&other) => s.push(other),
                }
                i += 1;
            }
            i += 1;
            out.push(Tok::Str(s));
        } else if "([".contains(c) {
            out.push(Tok::Open(c));
            i += 1;
        } else if ")]".contains(c) {
            out.push(Tok::Close(c));
            i += 1;
        } else if c == ',' {
            out.push(Tok::Comma);
            i += 1;
        } else if c == '.' {
            out.push(Tok::Dot);
            i += 1;
        } else {
            let rest: String = chars[i..chars.len().min(i + 2)].iter().collect();
            let op = OPS
                .iter()
                .find(|op| rest.starts_with(*op))
                .ok_or_else(|| format!("unexpected '{c}'"))?;
            if *op == "&" {
                return Err("unexpected '&' (use 'and')".into());
            }
            out.push(Tok::Op(op));
            i += op.len();
        }
    }
    Ok(out)
}

fn parse_expr(text: &str) -> Result<Expr, String> {
    let tokens = lex(text)?;
    Parser::new(&tokens).all()
}

struct Parser<'a> {
    tokens: &'a [Tok],
    at: usize,
}

impl<'a> Parser<'a> {
    fn new(tokens: &'a [Tok]) -> Self {
        Parser { tokens, at: 0 }
    }

    fn all(mut self) -> Result<Expr, String> {
        if self.tokens.is_empty() {
            return Err("expected an expression".into());
        }
        let e = self.or()?;
        match self.tokens.get(self.at) {
            None => Ok(e),
            Some(t) => Err(format!("unexpected {t:?}")),
        }
    }

    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.at)
    }

    fn word(&self, w: &str) -> bool {
        matches!(self.peek(), Some(Tok::Ident(s)) if s == w)
    }

    fn op(&self, o: &str) -> bool {
        matches!(self.peek(), Some(Tok::Op(s)) if *s == o)
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut e = self.and()?;
        while self.word("or") {
            self.at += 1;
            e = Expr::Bin(BinOp::Or, Box::new(e), Box::new(self.and()?));
        }
        Ok(e)
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut e = self.not()?;
        while self.word("and") {
            self.at += 1;
            e = Expr::Bin(BinOp::And, Box::new(e), Box::new(self.not()?));
        }
        Ok(e)
    }

    fn not(&mut self) -> Result<Expr, String> {
        if self.word("not") || self.op("!") {
            self.at += 1;
            return Ok(Expr::Not(Box::new(self.not()?)));
        }
        self.compare()
    }

    fn compare(&mut self) -> Result<Expr, String> {
        let e = self.sum()?;
        let op = match self.peek() {
            Some(Tok::Op("==")) => BinOp::Eq,
            Some(Tok::Op("!=")) => BinOp::Ne,
            Some(Tok::Op("<")) => BinOp::Lt,
            Some(Tok::Op("<=")) => BinOp::Le,
            Some(Tok::Op(">")) => BinOp::Gt,
            Some(Tok::Op(">=")) => BinOp::Ge,
            _ => return Ok(e),
        };
        self.at += 1;
        Ok(Expr::Bin(op, Box::new(e), Box::new(self.sum()?)))
    }

    fn sum(&mut self) -> Result<Expr, String> {
        let mut e = self.product()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op("+")) => BinOp::Add,
                Some(Tok::Op("-")) => BinOp::Sub,
                _ => return Ok(e),
            };
            self.at += 1;
            e = Expr::Bin(op, Box::new(e), Box::new(self.product()?));
        }
    }

    fn product(&mut self) -> Result<Expr, String> {
        let mut e = self.unary()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op("*")) => BinOp::Mul,
                Some(Tok::Op("/")) => BinOp::Div,
                Some(Tok::Op("%")) => BinOp::Rem,
                _ => return Ok(e),
            };
            self.at += 1;
            e = Expr::Bin(op, Box::new(e), Box::new(self.unary()?));
        }
    }

    fn unary(&mut self) -> Result<Expr, String> {
        if self.op("-") {
            self.at += 1;
            return Ok(Expr::Neg(Box::new(self.unary()?)));
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Result<Expr, String> {
        let mut e = self.primary()?;
        loop {
            match self.peek() {
                Some(Tok::Dot) => {
                    self.at += 1;
                    let Some(Tok::Ident(name)) = self.peek().cloned() else {
                        return Err("expected a name after '.'".into());
                    };
                    self.at += 1;
                    if matches!(self.peek(), Some(Tok::Open('('))) {
                        let args = self.args()?;
                        e = Expr::Method(Box::new(e), name, args);
                    } else {
                        e = Expr::Field(Box::new(e), name);
                    }
                }
                Some(Tok::Open('[')) => {
                    self.at += 1;
                    let index = self.or()?;
                    self.expect(Tok::Close(']'))?;
                    e = Expr::Index(Box::new(e), Box::new(index));
                }
                _ => return Ok(e),
            }
        }
    }

    fn expect(&mut self, t: Tok) -> Result<(), String> {
        if self.peek() == Some(&t) {
            self.at += 1;
            Ok(())
        } else {
            Err(format!("expected {t:?}"))
        }
    }

    /// `( a, b )`.
    fn args(&mut self) -> Result<Vec<Expr>, String> {
        self.expect(Tok::Open('('))?;
        let mut args = Vec::new();
        if matches!(self.peek(), Some(Tok::Close(')'))) {
            self.at += 1;
            return Ok(args);
        }
        loop {
            args.push(self.or()?);
            match self.peek() {
                Some(Tok::Comma) => self.at += 1,
                Some(Tok::Close(')')) => {
                    self.at += 1;
                    return Ok(args);
                }
                _ => return Err("expected ',' or ')'".into()),
            }
        }
    }

    fn primary(&mut self) -> Result<Expr, String> {
        let t = self.peek().cloned().ok_or("expected a value")?;
        self.at += 1;
        Ok(match t {
            Tok::Int(i) => Expr::Lit(BpValue::Int(i)),
            Tok::Float(f) => Expr::Lit(BpValue::Float(f)),
            Tok::Str(s) => Expr::Lit(BpValue::Str(s)),
            Tok::Ident(name) => match name.as_str() {
                "true" => Expr::Lit(BpValue::Bool(true)),
                "false" => Expr::Lit(BpValue::Bool(false)),
                "None" => Expr::Lit(BpValue::None),
                "self" => Expr::SelfRef,
                "and" | "or" | "not" => return Err(format!("unexpected '{name}'")),
                _ => {
                    if matches!(self.peek(), Some(Tok::Open('('))) {
                        let args = self.args()?;
                        Expr::Call(name, args)
                    } else {
                        Expr::Name(name)
                    }
                }
            },
            Tok::Open('(') => {
                let e = self.or()?;
                self.expect(Tok::Close(')'))?;
                e
            }
            Tok::Open('[') => {
                let mut items = Vec::new();
                if matches!(self.peek(), Some(Tok::Close(']'))) {
                    self.at += 1;
                } else {
                    loop {
                        items.push(self.or()?);
                        match self.peek() {
                            Some(Tok::Comma) => self.at += 1,
                            Some(Tok::Close(']')) => {
                                self.at += 1;
                                break;
                            }
                            _ => return Err("expected ',' or ']'".into()),
                        }
                    }
                }
                Expr::Array(items)
            }
            other => return Err(format!("unexpected {other:?}")),
        })
    }
}

/// A variable's default: an expression of literals and the pure functions
/// (`Vector`, `Rotator`, arithmetic), worked out when the class is defined.
fn eval_const(expr: &Expr, types: &crate::bp_types::BpTypes) -> Result<BpValue, String> {
    let eval = |e: &Expr| eval_const(e, types);
    match expr {
        Expr::Lit(v) => Ok(v.clone()),
        Expr::Array(items) => Ok(BpValue::Array(
            items.iter().map(eval).collect::<Result<_, _>>()?,
        )),
        Expr::Neg(e) => negate(eval(e)?),
        Expr::Not(e) => Ok(BpValue::Bool(!eval(e)?.truthy()?)),
        Expr::Bin(op, a, b) => binary(*op, eval(a)?, eval(b)?, None),
        // `EKind.Melee`.
        Expr::Field(base, value) => match base.as_ref() {
            Expr::Name(e) if types.enum_def(e).is_some() => {
                let def = types.enum_def(e).expect("checked");
                let i = def
                    .index(value)
                    .ok_or_else(|| format!("{} has no value '{value}'", def.name))?;
                Ok(types.enum_value(e, i).unwrap_or(BpValue::None))
            }
            _ => Err("a variable's default must be a constant".into()),
        },
        Expr::Call(name, args) => {
            let args: Vec<BpValue> = args.iter().map(eval).collect::<Result<_, _>>()?;
            let n = name.to_ascii_lowercase();
            if n == "makemap" || n == "map" {
                return Ok(BpValue::Map(Vec::new()));
            }
            if types.struct_def(name).is_some() {
                return types.make(name, args);
            }
            if let Some(s) = n
                .strip_prefix("make")
                .filter(|s| types.struct_def(s).is_some())
            {
                return types.make(s, args);
            }
            pure_builtin(name, &args)?
                .ok_or_else(|| format!("{name}: not allowed in a variable's default"))
        }
        _ => Err("a variable's default must be a constant".into()),
    }
}

fn negate(v: BpValue) -> Result<BpValue, String> {
    Ok(match v {
        BpValue::Int(i) => BpValue::Int(-i),
        BpValue::Float(f) => BpValue::Float(-f),
        BpValue::Vector(v) => BpValue::Vector(-v),
        other => return Err(format!("cannot negate {}", other.type_name())),
    })
}

fn binary(op: BinOp, a: BpValue, b: BpValue, world: Option<&World>) -> Result<BpValue, String> {
    use BpValue::{Bool, Float, Int, Str};
    if op == BinOp::Add && (matches!(a, Str(_)) || matches!(b, Str(_))) {
        return Ok(Str(a.to_text(world) + &b.to_text(world)));
    }
    match op {
        BinOp::Eq => return Ok(Bool(equal(&a, &b))),
        BinOp::Ne => return Ok(Bool(!equal(&a, &b))),
        BinOp::And => return Ok(Bool(a.truthy()? && b.truthy()?)),
        BinOp::Or => return Ok(Bool(a.truthy()? || b.truthy()?)),
        _ => {}
    }
    let mismatch = |a: &BpValue, b: &BpValue| {
        format!(
            "cannot apply {op:?} to {} and {}",
            a.type_name(),
            b.type_name()
        )
    };
    Ok(match (&a, &b) {
        // 32-bit and wrapping, as Blueprint's integers; dividing by zero
        // gives 0, as UE 5.8.4 does (it also warns).
        (Int(x), Int(y)) => match op {
            BinOp::Add => Int(wrap32(x.wrapping_add(*y))),
            BinOp::Sub => Int(wrap32(x.wrapping_sub(*y))),
            BinOp::Mul => Int(wrap32(x.wrapping_mul(*y))),
            BinOp::Div | BinOp::Rem if *y == 0 => Int(0),
            BinOp::Div => Int(wrap32(x.wrapping_div(*y))),
            BinOp::Rem => Int(wrap32(x.wrapping_rem(*y))),
            BinOp::Lt => Bool(x < y),
            BinOp::Le => Bool(x <= y),
            BinOp::Gt => Bool(x > y),
            BinOp::Ge => Bool(x >= y),
            _ => return Err(mismatch(&a, &b)),
        },
        (Int(_) | Float(_), Int(_) | Float(_)) => {
            let (x, y) = (a.number()?, b.number()?);
            match op {
                BinOp::Add => Float(x + y),
                BinOp::Sub => Float(x - y),
                BinOp::Mul => Float(x * y),
                // Dividing by zero gives 0 in UE 5.8.4.
                BinOp::Div | BinOp::Rem if y == 0.0 => Float(0.0),
                BinOp::Div => Float(x / y),
                BinOp::Rem => Float(x % y),
                BinOp::Lt => Bool(x < y),
                BinOp::Le => Bool(x <= y),
                BinOp::Gt => Bool(x > y),
                BinOp::Ge => Bool(x >= y),
                _ => return Err(mismatch(&a, &b)),
            }
        }
        (BpValue::Vector(x), BpValue::Vector(y)) => BpValue::Vector(match op {
            BinOp::Add => *x + *y,
            BinOp::Sub => *x - *y,
            BinOp::Mul => *x * *y,
            // Any zero component gives the zero vector in UE 5.8.4.
            BinOp::Div if y.x == 0.0 || y.y == 0.0 || y.z == 0.0 => Vector::ZERO,
            BinOp::Div => *x / *y,
            _ => return Err(mismatch(&a, &b)),
        }),
        (BpValue::Vector(x), Int(_) | Float(_)) => {
            let y = b.number()?;
            BpValue::Vector(match op {
                BinOp::Mul => *x * y,
                BinOp::Div if y == 0.0 => Vector::ZERO,
                BinOp::Div => *x / y,
                _ => return Err(mismatch(&a, &b)),
            })
        }
        (Int(_) | Float(_), BpValue::Vector(y)) if op == BinOp::Mul => {
            BpValue::Vector(*y * a.number()?)
        }
        (BpValue::Rotator(x), BpValue::Rotator(y)) => BpValue::Rotator(match op {
            BinOp::Add => Rotator::new(x.pitch + y.pitch, x.yaw + y.yaw, x.roll + y.roll),
            BinOp::Sub => Rotator::new(x.pitch - y.pitch, x.yaw - y.yaw, x.roll - y.roll),
            _ => return Err(mismatch(&a, &b)),
        }),
        (BpValue::Rotator(x), Int(_) | Float(_)) if op == BinOp::Mul => {
            let s = b.number()?;
            BpValue::Rotator(Rotator::new(x.pitch * s, x.yaw * s, x.roll * s))
        }
        (BpValue::Array(x), BpValue::Array(y)) if op == BinOp::Add => {
            BpValue::Array(x.iter().chain(y.iter()).cloned().collect())
        }
        _ => return Err(mismatch(&a, &b)),
    })
}

/// Whether a value can key a map: bools, ints, strings, enums and actors.
fn map_key_ok(key: &BpValue) -> Result<(), String> {
    match key {
        BpValue::Bool(_)
        | BpValue::Int(_)
        | BpValue::Str(_)
        | BpValue::Enum(_)
        | BpValue::Actor(_) => Ok(()),
        other => Err(format!("a map cannot be keyed by {}", other.type_name())),
    }
}

fn equal(a: &BpValue, b: &BpValue) -> bool {
    match (a, b) {
        (BpValue::Int(_) | BpValue::Float(_), BpValue::Int(_) | BpValue::Float(_)) => {
            a.number().ok() == b.number().ok()
        }
        (BpValue::Str(x), BpValue::Str(y)) => x.eq_ignore_ascii_case(y),
        // Blueprint's vector == has an error tolerance of 1e-4 per component.
        (BpValue::Vector(x), BpValue::Vector(y)) => {
            (x.x - y.x).abs() <= 1e-4 && (x.y - y.y).abs() <= 1e-4 && (x.z - y.z).abs() <= 1e-4
        }
        // And a rotator's, on each angle's difference wrapped to (-180, 180].
        (BpValue::Rotator(x), BpValue::Rotator(y)) => {
            Rotator::normalize_axis(x.pitch - y.pitch).abs() <= 1e-4
                && Rotator::normalize_axis(x.yaw - y.yaw).abs() <= 1e-4
                && Rotator::normalize_axis(x.roll - y.roll).abs() <= 1e-4
        }
        _ => a == b,
    }
}

// ---------------------------------------------------------------------------
// Running.

/// The behaviour of an actor of a script class: its variables, and the Rust
/// behaviour of its nearest built-in ancestor, which runs first.
pub struct ScriptBehavior {
    class: Arc<ScriptClass>,
    vars: Vec<(String, BpValue)>,
    native: Box<dyn Behavior>,
    /// The last finished AI move a `MoveCompleted` event was raised for.
    move_seen: Option<u64>,
    /// Events waiting in a `Delay`, in the order they began waiting.
    latent: Vec<Latent>,
}

/// An event paused by a `Delay`: where and with which locals it goes on.
#[derive(Clone, Debug)]
struct Latent {
    node: usize,
    routine: String,
    /// Seconds left.
    remaining: f64,
    scopes: Vec<Vec<(String, BpValue)>>,
    resume: Resume,
}

/// Where a paused event goes on: through the `if` arms it was inside
/// (statement index, arm index; the arm past the last is `else`), then at a
/// statement index in the innermost block.
#[derive(Clone, Debug, Default)]
struct Resume {
    arms: Vec<(usize, usize)>,
    at: usize,
}

impl ScriptBehavior {
    pub fn new(class: Arc<ScriptClass>, native: Box<dyn Behavior>) -> Self {
        let vars = class.vars.clone();
        ScriptBehavior {
            class,
            vars,
            native,
            move_seen: None,
            latent: Vec::new(),
        }
    }

    /// The class this actor runs.
    pub fn class(&self) -> &ScriptClass {
        &self.class
    }

    /// A variable's value.
    pub fn var(&self, name: &str) -> Option<&BpValue> {
        self.vars
            .iter()
            .find(|v| v.0.eq_ignore_ascii_case(name))
            .map(|v| &v.1)
    }

    /// Runs an event, if the class has it; errors are logged.
    pub(crate) fn event(&mut self, me: ActorId, world: &mut World, name: &str, args: Vec<BpValue>) {
        let class = self.class.clone();
        let Some(routine) = class.routine(name).filter(|r| r.event) else {
            return;
        };
        if let Err(e) = self.run(me, world, routine, args) {
            world.log(format!("ScriptError {}.{}: {e}", class.name, routine.name));
        }
    }

    /// Calls an event or function by name with `args`: its return value.
    pub fn call(
        &mut self,
        me: ActorId,
        world: &mut World,
        name: &str,
        args: Vec<BpValue>,
    ) -> Result<BpValue, String> {
        let class = self.class.clone();
        let routine = class
            .routine(name)
            .ok_or_else(|| format!("{} has no function '{name}'", class.name))?;
        if send_rpc(world, me, routine, &args)? {
            return Ok(BpValue::None);
        }
        self.run(me, world, routine, args)
    }

    fn run(
        &mut self,
        me: ActorId,
        world: &mut World,
        routine: &Routine,
        args: Vec<BpValue>,
    ) -> Result<BpValue, String> {
        if args.len() > routine.params.len() {
            return Err(format!(
                "{} takes {} arguments, got {}",
                routine.name,
                routine.params.len(),
                args.len()
            ));
        }
        let mut scope: Vec<(String, BpValue)> = routine.params.iter().cloned().zip(args).collect();
        // Parameters an event's caller does not give are None.
        for p in &routine.params[scope.len()..] {
            scope.push((p.clone(), BpValue::None));
        }
        let mut exec = Exec {
            world,
            me,
            class: &self.class,
            vars: &mut self.vars,
            scopes: vec![scope],
            steps: 0,
            latent: &mut self.latent,
            routine: &routine.name,
        };
        let flow = exec.block(&routine.body)?;
        Self::finish(routine, flow)
    }

    fn finish(routine: &Routine, flow: Flow) -> Result<BpValue, String> {
        match flow {
            Flow::Return(v) => Ok(v),
            Flow::Normal => Ok(BpValue::None),
            Flow::Break | Flow::Continue => Err("break or continue outside a loop".into()),
            Flow::Suspend if !routine.event => Err(format!(
                "Delay in function {}: latent nodes are only allowed in events",
                routine.name
            )),
            Flow::Suspend => Ok(BpValue::None),
        }
    }

    /// Counts down the events waiting in a `Delay` and runs on those whose
    /// time is up, in the order they began waiting. A `Delay` waits at least
    /// one frame, as `Delay(0)` does in Unreal.
    fn tick_latent(&mut self, me: ActorId, world: &mut World, dt: f64) {
        for l in &mut self.latent {
            l.remaining -= dt;
        }
        let mut due = Vec::new();
        self.latent.retain(|l| {
            if l.remaining <= 1e-9 {
                due.push(l.clone());
                false
            } else {
                true
            }
        });
        let class = self.class.clone();
        for l in due {
            if !world.is_valid(me) {
                return;
            }
            let Some(routine) = class.routine(&l.routine) else {
                continue;
            };
            let mut exec = Exec {
                world,
                me,
                class: &class,
                vars: &mut self.vars,
                scopes: l.scopes,
                steps: 0,
                latent: &mut self.latent,
                routine: &routine.name,
            };
            let result = exec
                .resume(&routine.body, &l.resume.arms, l.resume.at)
                .and_then(|flow| Self::finish(routine, flow));
            if let Err(e) = result {
                world.log(format!("ScriptError {}.{}: {e}", class.name, routine.name));
            }
        }
    }
}

enum Flow {
    Normal,
    Return(BpValue),
    Break,
    Continue,
    /// A `Delay` paused the event (the last of `Exec::latent`, whose `if`
    /// arms are filled in as the flow returns through them).
    Suspend,
}

struct Exec<'a> {
    world: &'a mut World,
    me: ActorId,
    class: &'a ScriptClass,
    vars: &'a mut Vec<(String, BpValue)>,
    /// Locals, innermost last.
    scopes: Vec<Vec<(String, BpValue)>>,
    steps: u64,
    /// The actor's paused events, where a `Delay` adds one.
    latent: &'a mut Vec<Latent>,
    /// The routine running.
    routine: &'a str,
}

impl Exec<'_> {
    /// `f` of the script class of `id`: this actor's own, or another's.
    fn with_class<R>(&self, id: ActorId, f: impl Fn(&ScriptClass) -> R) -> Option<R> {
        if id == self.me {
            return Some(f(self.class));
        }
        self.world
            .behavior::<ScriptBehavior>(id)
            .map(|b| f(b.class()))
    }

    /// Calls `function` on `id`, this actor or another.
    fn call_actor(
        &mut self,
        id: ActorId,
        function: &str,
        args: Vec<BpValue>,
    ) -> Result<BpValue, String> {
        if id == self.me {
            let class = self.class;
            let routine = class
                .routine(function)
                .ok_or_else(|| format!("{} has no function '{function}'", class.name))?;
            return self.call_own(routine, args);
        }
        call_on(self.world, id, function, args)
    }

    /// The nodes that wire actors together: event dispatchers, interfaces
    /// and Cast. None if `name` is not one of them.
    fn wiring(&mut self, name: &str, a: Vec<BpValue>) -> Result<Option<BpValue>, String> {
        let n = name.to_ascii_lowercase();
        let actor = |i: usize| actor_arg(self.world, &a, i, name);
        Ok(Some(match n.as_str() {
            // BindEvent(source, "OnX", [target,] "Function"): the function
            // (on this actor, or target) runs when source calls OnX.
            "bindevent" | "unbindevent" => {
                let source = actor(0)?;
                let dispatcher = arg(&a, 1, name)?.string()?.to_string();
                let (target, function) = match (a.get(2), a.get(3)) {
                    (Some(BpValue::Actor(t)), Some(f)) => (*t, f.string()?.to_string()),
                    (Some(f), None) => (self.me, f.string()?.to_string()),
                    _ => return Err(format!("{name}(source, dispatcher, [target,] function)")),
                };
                if let Some(false) = self.with_class(source, |c| {
                    c.dispatchers
                        .iter()
                        .any(|d| d.eq_ignore_ascii_case(&dispatcher))
                }) {
                    return Err(format!(
                        "{}'s class has no dispatcher '{dispatcher}' (declare it with dispatcher {dispatcher}(...))",
                        self.world.actor_name(source)
                    ));
                }
                let key = dispatcher.to_ascii_lowercase();
                let same = |b: &crate::world::DispatchBinding| {
                    b.source == source
                        && b.dispatcher == key
                        && b.target == target
                        && b.function.eq_ignore_ascii_case(&function)
                };
                let bindings = &mut self.world.dispatch_bindings;
                let bound = bindings.iter().any(same);
                if n == "bindevent" && !bound {
                    bindings.push(crate::world::DispatchBinding {
                        source,
                        dispatcher: key,
                        target,
                        function,
                    });
                } else if n == "unbindevent" {
                    bindings.retain(|b| !same(b));
                }
                BpValue::None
            }
            "unbindallevents" => {
                let source = actor(0)?;
                let key = arg(&a, 1, name)?.string()?.to_ascii_lowercase();
                self.world
                    .dispatch_bindings
                    .retain(|b| !(b.source == source && b.dispatcher == key));
                BpValue::None
            }
            // CallDispatcher("OnX", args...) (Blueprint's Call OnX): every
            // function bound to this actor's OnX, in the order bound.
            "calldispatcher" | "broadcast" => {
                let dispatcher = arg(&a, 0, name)?.string()?.to_string();
                if !self
                    .class
                    .dispatchers
                    .iter()
                    .any(|d| d.eq_ignore_ascii_case(&dispatcher))
                {
                    return Err(format!(
                        "{} has no dispatcher '{dispatcher}' (declare it with dispatcher {dispatcher}(...))",
                        self.class.name
                    ));
                }
                let key = dispatcher.to_ascii_lowercase();
                let me = self.me;
                // Bindings to destroyed actors go.
                let world = &mut *self.world;
                let valid: Vec<bool> = world
                    .dispatch_bindings
                    .iter()
                    .map(|b| world.is_valid(b.source) && world.is_valid(b.target))
                    .collect();
                let mut keep = valid.into_iter();
                world
                    .dispatch_bindings
                    .retain(|_| keep.next().unwrap_or(false));
                let bound: Vec<(ActorId, String)> = self
                    .world
                    .dispatch_bindings
                    .iter()
                    .filter(|b| b.source == me && b.dispatcher == key)
                    .map(|b| (b.target, b.function.clone()))
                    .collect();
                for (target, function) in bound {
                    if self.world.is_valid(target) {
                        self.call_actor(target, &function, a[1..].to_vec())?;
                    }
                }
                BpValue::None
            }
            // Cast(actor, "Class"): the actor if it is one, else None.
            "cast" => match a.first() {
                Some(BpValue::Actor(id)) if self.world.is_valid(*id) => {
                    let class = arg(&a, 1, name)?.string()?.to_string();
                    if self.world.class_of_is_a(*id, &class) {
                        BpValue::Actor(*id)
                    } else {
                        BpValue::None
                    }
                }
                _ => BpValue::None,
            },
            "doesimplementinterface" => match a.first() {
                Some(BpValue::Actor(id)) if self.world.is_valid(*id) => {
                    let interface = arg(&a, 1, name)?.string()?.to_string();
                    BpValue::Bool(
                        self.with_class(*id, |c| {
                            c.interfaces
                                .iter()
                                .any(|i| i.eq_ignore_ascii_case(&interface))
                        })
                        .unwrap_or(false),
                    )
                }
                _ => BpValue::Bool(false),
            },
            // Message(actor, "Function", args...): an interface message. It
            // calls the function if the actor's class has it, and otherwise
            // does nothing and gives None, as Unreal's does.
            "message" => match a.first() {
                Some(BpValue::Actor(id)) if self.world.is_valid(*id) => {
                    let id = *id;
                    let function = arg(&a, 1, name)?.string()?.to_string();
                    if self
                        .with_class(id, |c| c.routine(&function).is_some())
                        .unwrap_or(false)
                    {
                        self.call_actor(id, &function, a[2..].to_vec())?
                    } else {
                        BpValue::None
                    }
                }
                _ => BpValue::None,
            },
            _ => return Ok(None),
        }))
    }

    const LOOP_DELAY: &'static str = "Delay inside a loop: a loop does not wait for it (as in \
         Unreal); use a timer, or Delay at the end of an event that calls itself";

    fn step(&mut self) -> Result<(), String> {
        self.steps += 1;
        if self.steps > STEP_LIMIT {
            return Err(format!("ran more than {STEP_LIMIT} steps"));
        }
        Ok(())
    }

    fn block(&mut self, body: &[Stmt]) -> Result<Flow, String> {
        self.scopes.push(Vec::new());
        let result = self.statements(body);
        self.scopes.pop();
        result
    }

    fn statements(&mut self, body: &[Stmt]) -> Result<Flow, String> {
        self.statements_from(body, 0)
    }

    /// Goes on with a paused event: into the `if` arms `arms` names, each
    /// with its block's locals already in `scopes`, at statement `at` of the
    /// innermost; then the statements after each `if`, outward. The
    /// outermost block's own scope is popped at the end, as `block` would.
    fn resume(
        &mut self,
        body: &[Stmt],
        arms: &[(usize, usize)],
        at: usize,
    ) -> Result<Flow, String> {
        let flow = self.resume_in(body, arms, at);
        self.scopes.pop();
        flow
    }

    fn resume_in(
        &mut self,
        body: &[Stmt],
        arms: &[(usize, usize)],
        at: usize,
    ) -> Result<Flow, String> {
        let Some(&(index, arm)) = arms.first() else {
            return self.statements_from(body, at);
        };
        let Some(Stmt::If(cases, otherwise)) = body.get(index) else {
            return Err("the script changed while an event waited in a Delay".into());
        };
        let inner = cases
            .get(arm)
            .map_or(otherwise.as_slice(), |c| c.1.as_slice());
        let flow = self.resume_in(inner, &arms[1..], at);
        self.scopes.pop();
        match flow? {
            Flow::Normal => self.statements_from(body, index + 1),
            Flow::Suspend => Ok(self.suspended_in(index, arm)),
            other => Ok(other),
        }
    }

    /// A `Delay` paused the event inside arm `arm` of the `if` at statement
    /// `index`: the paused event goes back in there.
    fn suspended_in(&mut self, index: usize, arm: usize) -> Flow {
        if let Some(l) = self.latent.last_mut() {
            l.resume.arms.insert(0, (index, arm));
        }
        Flow::Suspend
    }

    fn statements_from(&mut self, body: &[Stmt], start: usize) -> Result<Flow, String> {
        for (index, stmt) in body.iter().enumerate().skip(start) {
            self.step()?;
            match stmt {
                Stmt::Let(name, e) => {
                    let v = self.eval(e)?;
                    if let Some(scope) = self.scopes.last_mut() {
                        match scope.iter_mut().find(|l| l.0.eq_ignore_ascii_case(name)) {
                            Some(l) => l.1 = v,
                            None => scope.push((name.clone(), v)),
                        }
                    }
                }
                Stmt::Assign(target, op, e) => {
                    let mut v = self.eval(e)?;
                    if let Some(op) = op {
                        let old = self.eval(target)?;
                        v = binary(*op, old, v, Some(self.world))?;
                    }
                    self.assign(target, v)?;
                }
                Stmt::Expr(e) => {
                    self.eval(e)?;
                }
                Stmt::If(arms, otherwise) => {
                    let mut taken = arms.len();
                    for (i, (cond, _)) in arms.iter().enumerate() {
                        if self.eval(cond)?.truthy()? {
                            taken = i;
                            break;
                        }
                    }
                    let body = arms
                        .get(taken)
                        .map_or(otherwise.as_slice(), |a| a.1.as_slice());
                    match self.block(body)? {
                        Flow::Normal => {}
                        Flow::Suspend => return Ok(self.suspended_in(index, taken)),
                        flow => return Ok(flow),
                    }
                }
                Stmt::Delay {
                    node,
                    seconds,
                    retrigger,
                } => {
                    let seconds = self.eval(seconds)?.number()?;
                    let waiting = self.latent.iter().position(|l| l.node == *node);
                    match waiting {
                        // Delay: called again while it counts down, it is
                        // ignored, and this run of the event stops there.
                        Some(_) if !retrigger => return Ok(Flow::Return(BpValue::None)),
                        // RetriggerableDelay: the count starts again, and the
                        // event goes on from this run when it ends.
                        Some(i) => {
                            self.latent.remove(i);
                        }
                        None => {}
                    }
                    // The block scopes the event is inside are kept, with
                    // the locals as they are now; `resume` pops them.
                    self.latent.push(Latent {
                        node: *node,
                        routine: self.routine.to_string(),
                        remaining: seconds,
                        scopes: self.scopes.clone(),
                        resume: Resume {
                            arms: Vec::new(),
                            at: index + 1,
                        },
                    });
                    return Ok(Flow::Suspend);
                }
                Stmt::While(cond, body) => {
                    while self.eval(cond)?.truthy()? {
                        self.step()?;
                        match self.block(body)? {
                            Flow::Break => break,
                            Flow::Return(v) => return Ok(Flow::Return(v)),
                            Flow::Suspend => return Err(Self::LOOP_DELAY.into()),
                            Flow::Normal | Flow::Continue => {}
                        }
                    }
                }
                Stmt::For(var, iter, body) => {
                    let items = match self.eval(iter)? {
                        BpValue::Array(items) => items,
                        other => {
                            return Err(format!(
                                "for: expected an array, got {}",
                                other.type_name()
                            ))
                        }
                    };
                    for item in items {
                        self.step()?;
                        self.scopes.push(vec![(var.clone(), item)]);
                        let flow = self.statements(body);
                        self.scopes.pop();
                        match flow? {
                            Flow::Break => break,
                            Flow::Return(v) => return Ok(Flow::Return(v)),
                            Flow::Suspend => return Err(Self::LOOP_DELAY.into()),
                            Flow::Normal | Flow::Continue => {}
                        }
                    }
                }
                Stmt::Return(e) => {
                    let v = match e {
                        Some(e) => self.eval(e)?,
                        None => BpValue::None,
                    };
                    return Ok(Flow::Return(v));
                }
                Stmt::Break => return Ok(Flow::Break),
                Stmt::Continue => return Ok(Flow::Continue),
            }
        }
        Ok(Flow::Normal)
    }

    fn local(&mut self, name: &str) -> Option<&mut BpValue> {
        self.scopes
            .iter_mut()
            .rev()
            .find_map(|s| s.iter_mut().find(|l| l.0.eq_ignore_ascii_case(name)))
            .map(|l| &mut l.1)
    }

    fn own_var(&mut self, name: &str) -> Option<&mut BpValue> {
        self.vars
            .iter_mut()
            .find(|v| v.0.eq_ignore_ascii_case(name))
            .map(|v| &mut v.1)
    }

    fn assign(&mut self, target: &Expr, v: BpValue) -> Result<(), String> {
        match target {
            Expr::Name(name) => {
                if let Some(slot) = self.local(name) {
                    *slot = v;
                    return Ok(());
                }
                match self.own_var(name) {
                    Some(slot) => store(slot, v, name)?,
                    None => {
                        return Err(format!(
                            "unknown name '{name}' (declare it with let or var)"
                        ))
                    }
                }
                // Setting a RepNotify variable calls its OnRep_ here too, as
                // Blueprint's Set w/ Notify does.
                let class = self.class;
                if class
                    .replicated
                    .iter()
                    .any(|r| r.notify && r.name.eq_ignore_ascii_case(name))
                {
                    if let Some(routine) = class.routine(&format!("OnRep_{name}")) {
                        self.call_own(routine, Vec::new())?;
                    }
                }
                Ok(())
            }
            Expr::Field(base, field) => {
                let holder = self.eval(base)?;
                match holder {
                    BpValue::Actor(id) => self.set_actor_var(id, field, v),
                    BpValue::Struct(mut s) => {
                        let v = self.world.bp_types.check_field(&s.name, field, v)?;
                        match s
                            .fields
                            .iter_mut()
                            .find(|(f, _)| f.eq_ignore_ascii_case(field))
                        {
                            Some(slot) => slot.1 = v,
                            None => {
                                return Err(format!("struct {} has no field '{field}'", s.name))
                            }
                        }
                        self.assign(base, BpValue::Struct(s))
                    }
                    BpValue::Vector(mut vec) => {
                        let n = v.number()?;
                        match field.to_ascii_lowercase().as_str() {
                            "x" => vec.x = n,
                            "y" => vec.y = n,
                            "z" => vec.z = n,
                            _ => return Err(format!("a vector has no field '{field}'")),
                        }
                        self.assign(base, BpValue::Vector(vec))
                    }
                    BpValue::Rotator(mut r) => {
                        let n = v.number()?;
                        match field.to_ascii_lowercase().as_str() {
                            "pitch" => r.pitch = n,
                            "yaw" => r.yaw = n,
                            "roll" => r.roll = n,
                            _ => return Err(format!("a rotator has no field '{field}'")),
                        }
                        self.assign(base, BpValue::Rotator(r))
                    }
                    other => Err(format!("cannot set '{field}' on {}", other.type_name())),
                }
            }
            Expr::Index(base, index) => {
                let mut array = match self.eval(base)? {
                    BpValue::Array(items) => items,
                    BpValue::Map(mut items) => {
                        let key = self.eval(index)?;
                        map_key_ok(&key)?;
                        match items.iter_mut().find(|(k, _)| equal(k, &key)) {
                            Some(slot) => slot.1 = v,
                            None => items.push((key, v)),
                        }
                        return self.assign(base, BpValue::Map(items));
                    }
                    other => return Err(format!("cannot index {}", other.type_name())),
                };
                let i = self.eval(index)?.int()?;
                let len = array.len();
                let slot = usize::try_from(i)
                    .ok()
                    .and_then(|i| array.get_mut(i))
                    .ok_or_else(|| format!("index {i} out of range (length {len})"))?;
                *slot = v;
                self.assign(base, BpValue::Array(array))
            }
            _ => Err("cannot assign to that".into()),
        }
    }

    fn set_actor_var(&mut self, id: ActorId, name: &str, v: BpValue) -> Result<(), String> {
        if id == self.me {
            return match self.own_var(name) {
                Some(slot) => store(slot, v, name),
                None => Err(format!("{} has no variable '{name}'", self.class.name)),
            };
        }
        if !self.world.is_valid(id) {
            return Err(format!("cannot set '{name}' on a destroyed actor"));
        }
        if let Some(b) = self.world.behavior_mut::<ScriptBehavior>(id) {
            if let Some(slot) = b
                .vars
                .iter_mut()
                .find(|x| x.0.eq_ignore_ascii_case(name))
                .map(|x| &mut x.1)
            {
                return store(slot, v, name);
            }
        }
        let value = v
            .to_property(Some(self.world))
            .ok_or_else(|| format!("cannot set '{name}' to {}", v.type_name()))?;
        if self.world.set_property(id, name, &value)
            || self.world.set_component_property(id, name, &value)
        {
            Ok(())
        } else {
            Err(format!(
                "{} has no variable '{name}'",
                self.world.actor_name(id)
            ))
        }
    }

    fn get_actor_var(&mut self, id: ActorId, name: &str) -> Result<BpValue, String> {
        if id == self.me {
            return self
                .own_var(name)
                .cloned()
                .ok_or_else(|| format!("{} has no variable '{name}'", self.class.name));
        }
        if !self.world.is_valid(id) {
            return Err(format!("cannot read '{name}' of a destroyed actor"));
        }
        if let Some(v) = self
            .world
            .behavior::<ScriptBehavior>(id)
            .and_then(|b| b.var(name).cloned())
        {
            return Ok(v);
        }
        let props = self.world.properties(id);
        props
            .into_iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| match v {
                Value::Bool(b) => BpValue::Bool(b),
                Value::Int(i) => BpValue::Int(i),
                Value::Float(f) => BpValue::Float(f),
                Value::Str(s) => BpValue::Str(s),
                Value::Vector(v) => BpValue::Vector(v),
            })
            .ok_or_else(|| format!("{} has no variable '{name}'", self.world.actor_name(id)))
    }

    fn eval(&mut self, e: &Expr) -> Result<BpValue, String> {
        Ok(match e {
            Expr::Lit(v) => v.clone(),
            Expr::SelfRef => BpValue::Actor(self.me),
            Expr::Name(name) => {
                if let Some(v) = self.local(name) {
                    return Ok(v.clone());
                }
                match self.own_var(name) {
                    Some(v) => v.clone(),
                    None => return Err(format!("unknown name '{name}'")),
                }
            }
            Expr::Array(items) => BpValue::Array(
                items
                    .iter()
                    .map(|i| self.eval(i))
                    .collect::<Result<_, _>>()?,
            ),
            Expr::Field(base, field) => {
                // `EState.Walking`: an enum's value, where no variable has the name.
                if let Expr::Name(n) = base.as_ref() {
                    if self.local(n).is_none() && self.own_var(n).is_none() {
                        if let Some(def) = self.world.bp_types.enum_def(n) {
                            let i = def
                                .index(field)
                                .ok_or_else(|| format!("{} has no value '{field}'", def.name))?;
                            let name = def.name.clone();
                            return Ok(self
                                .world
                                .bp_types
                                .enum_value(&name, i)
                                .unwrap_or(BpValue::None));
                        }
                    }
                }
                let v = self.eval(base)?;
                let f = field.to_ascii_lowercase();
                match (&v, f.as_str()) {
                    (BpValue::Vector(v), "x") => BpValue::Float(v.x),
                    (BpValue::Vector(v), "y") => BpValue::Float(v.y),
                    (BpValue::Vector(v), "z") => BpValue::Float(v.z),
                    (BpValue::Rotator(r), "pitch") => BpValue::Float(r.pitch),
                    (BpValue::Rotator(r), "yaw") => BpValue::Float(r.yaw),
                    (BpValue::Rotator(r), "roll") => BpValue::Float(r.roll),
                    (BpValue::Actor(id), _) => self.get_actor_var(*id, field)?,
                    (BpValue::Hit(h), f) => h
                        .field(f)
                        .ok_or_else(|| format!("a hit result has no field '{field}'"))?,
                    (BpValue::Struct(s), _) => s
                        .field(field)
                        .cloned()
                        .ok_or_else(|| format!("struct {} has no field '{field}'", s.name))?,
                    _ => return Err(format!("{} has no field '{field}'", v.type_name())),
                }
            }
            Expr::Index(base, index) => {
                let array = self.eval(base)?;
                if let BpValue::Map(items) = &array {
                    let key = self.eval(index)?;
                    return items
                        .iter()
                        .find(|(k, _)| equal(k, &key))
                        .map(|(_, v)| v.clone())
                        .ok_or_else(|| {
                            format!("the map has no key {}", key.to_text(Some(self.world)))
                        });
                }
                let i = self.eval(index)?.int()?;
                match array {
                    BpValue::Array(items) => {
                        let len = items.len();
                        usize::try_from(i)
                            .ok()
                            .and_then(|i| items.into_iter().nth(i))
                            .ok_or_else(|| format!("index {i} out of range (length {len})"))?
                    }
                    other => return Err(format!("cannot index {}", other.type_name())),
                }
            }
            Expr::Neg(e) => negate(self.eval(e)?)?,
            Expr::Not(e) => BpValue::Bool(!self.eval(e)?.truthy()?),
            Expr::Bin(BinOp::And, a, b) => {
                BpValue::Bool(self.eval(a)?.truthy()? && self.eval(b)?.truthy()?)
            }
            Expr::Bin(BinOp::Or, a, b) => {
                BpValue::Bool(self.eval(a)?.truthy()? || self.eval(b)?.truthy()?)
            }
            Expr::Bin(op, a, b) => {
                let (a, b) = (self.eval(a)?, self.eval(b)?);
                binary(*op, a, b, Some(self.world))?
            }
            Expr::Call(name, args) => {
                self.step()?;
                let args: Vec<BpValue> = args
                    .iter()
                    .map(|a| self.eval(a))
                    .collect::<Result<_, _>>()?;
                let class = self.class;
                if let Some(routine) = class.routine(name) {
                    return self.call_own(routine, args);
                }
                if let Some(v) = self.wiring(name, args.clone())? {
                    return Ok(v);
                }
                call_builtin(self.world, self.me, name, args)?
            }
            Expr::Method(target, name, args) => {
                self.step()?;
                let target = self.eval(target)?;
                let args: Vec<BpValue> = args
                    .iter()
                    .map(|a| self.eval(a))
                    .collect::<Result<_, _>>()?;
                let BpValue::Actor(id) = target else {
                    return Err(format!("cannot call {name} on {}", target.type_name()));
                };
                if id == self.me {
                    let class = self.class;
                    let routine = class
                        .routine(name)
                        .ok_or_else(|| format!("{} has no function '{name}'", self.class.name))?;
                    return self.call_own(routine, args);
                }
                call_on(self.world, id, name, args)?
            }
        })
    }

    /// Calls one of this class's functions, on this actor.
    fn call_own(&mut self, routine: &Routine, args: Vec<BpValue>) -> Result<BpValue, String> {
        if send_rpc(self.world, self.me, routine, &args)? {
            return Ok(BpValue::None);
        }
        if args.len() > routine.params.len() {
            return Err(format!(
                "{} takes {} arguments, got {}",
                routine.name,
                routine.params.len(),
                args.len()
            ));
        }
        let mut scope: Vec<(String, BpValue)> = routine.params.iter().cloned().zip(args).collect();
        for p in &routine.params[scope.len()..] {
            scope.push((p.clone(), BpValue::None));
        }
        let saved = std::mem::replace(&mut self.scopes, vec![scope]);
        let result = self.block(&routine.body);
        self.scopes = saved;
        match result? {
            Flow::Return(v) => Ok(v),
            _ => Ok(BpValue::None),
        }
    }
}

/// Stores `v` in a variable, as its type: an int given to a float variable
/// becomes a float.
fn store(slot: &mut BpValue, v: BpValue, name: &str) -> Result<(), String> {
    let v = match (&*slot, v) {
        (BpValue::Float(_), BpValue::Int(i)) => BpValue::Float(i as f64),
        (BpValue::None, v) | (_, v @ BpValue::None) => v,
        (old, v) if std::mem::discriminant(old) == std::mem::discriminant(&v) => v,
        (old, v) => {
            return Err(format!(
                "'{name}' is {}, cannot set it to {}",
                old.type_name(),
                v.type_name()
            ))
        }
    };
    *slot = v;
    Ok(())
}

/// A player's input this frame, raised on a script actor that hears it (its
/// controller, its pawn, an actor that called `EnableInput`): `InputKey(Key,
/// Event)` for each key that went down (`Pressed`) or came up (`Released`),
/// as a Blueprint key event, then `InputAction(Action, Event, Value)` for each
/// Enhanced Input action event (`Started`, `Triggered`, `Ongoing`,
/// `Canceled`, `Completed`), as an EnhancedInputAction event, with the
/// action's value as a vector.
pub(crate) fn input_events(
    world: &mut World,
    id: ActorId,
    keys: &[(String, bool)],
    actions: &[(String, crate::input::TriggerEvent, Vector)],
) {
    for (key, down) in keys {
        let args = vec![
            BpValue::Str(key.clone()),
            BpValue::Str(if *down { "Pressed" } else { "Released" }.into()),
        ];
        if !world.is_valid(id) {
            return;
        }
        world.with_behavior_as::<ScriptBehavior, _>(id, |b, w| b.event(id, w, "InputKey", args));
    }
    for (action, event, value) in actions {
        let args = vec![
            BpValue::Str(action.clone()),
            BpValue::Str(event.name().into()),
            BpValue::Vector(*value),
        ];
        if !world.is_valid(id) {
            return;
        }
        world.with_behavior_as::<ScriptBehavior, _>(id, |b, w| b.event(id, w, "InputAction", args));
    }
}

/// A slot's name, checked to be a plain file name.
fn save_slot_name(slot: &str) -> Result<String, String> {
    if slot.is_empty()
        || slot.len() > 64
        || !slot
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!(
            "bad save slot name '{slot}' (letters, digits, _ and -)"
        ));
    }
    Ok(slot.to_string())
}

/// A value as a save slot holds it: `b:`, `i:`, `f:`, `s:`, `v:` or `r:`
/// then the value.
fn save_text(v: &BpValue) -> Result<String, String> {
    Ok(match v {
        BpValue::Bool(b) => format!("b:{b}"),
        BpValue::Int(i) => format!("i:{i}"),
        BpValue::Float(f) => format!("f:{f}"),
        BpValue::Str(s) => format!("s:{s}"),
        BpValue::Vector(v) => format!("v:{},{},{}", v.x, v.y, v.z),
        BpValue::Rotator(r) => format!("r:{},{},{}", r.pitch, r.yaw, r.roll),
        other => return Err(format!("a save game cannot hold a {}", other.type_name())),
    })
}

fn parse_save_text(text: &str) -> Result<BpValue, String> {
    let bad = || format!("bad saved value '{text}'");
    let (kind, rest) = text.split_once(':').ok_or_else(bad)?;
    let three = || -> Result<[f64; 3], String> {
        let n: Vec<f64> = rest
            .split(',')
            .map(|s| s.parse::<f64>())
            .collect::<Result<_, _>>()
            .map_err(|_| bad())?;
        <[f64; 3]>::try_from(n).map_err(|_| bad())
    };
    Ok(match kind {
        "b" => BpValue::Bool(rest == "true"),
        "i" => BpValue::Int(rest.parse().map_err(|_| bad())?),
        "f" => BpValue::Float(rest.parse().map_err(|_| bad())?),
        "s" => BpValue::Str(rest.to_string()),
        "v" => {
            let [x, y, z] = three()?;
            BpValue::Vector(Vector::new(x, y, z))
        }
        "r" => {
            let [p, y, r] = three()?;
            BpValue::Rotator(Rotator::new(p, y, r))
        }
        _ => return Err(bad()),
    })
}

/// A slot's values, read from its file the first time if the world has a
/// save folder. `None` if there is no such save.
fn load_slot(world: &mut World, slot: &str) -> Option<std::collections::BTreeMap<String, String>> {
    if let Some(values) = world.save_slots.get(slot) {
        return Some(values.clone());
    }
    let text =
        std::fs::read_to_string(world.save_dir.as_ref()?.join(format!("{slot}.sav"))).ok()?;
    let values: std::collections::BTreeMap<String, String> = text
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (unescape_save(k), unescape_save(v)))
        .collect();
    world.save_slots.insert(slot.to_string(), values.clone());
    Some(values)
}

/// Writes a slot to its file, if the world has a save folder.
fn write_slot(world: &World, slot: &str) -> Result<(), String> {
    let (Some(dir), Some(values)) = (&world.save_dir, world.save_slots.get(slot)) else {
        return Ok(());
    };
    let text: String = values
        .iter()
        .map(|(k, v)| format!("{}={}\n", escape_save(k), escape_save(v)))
        .collect();
    std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(dir.join(format!("{slot}.sav")), text))
        .map_err(|e| format!("SaveGameToSlot: cannot write slot '{slot}': {e}"))
}

fn escape_save(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('=', "\\e")
}

fn unescape_save(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('e') => out.push('='),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Clicks the button widget `name`: `WidgetClicked(Name)` on the actor
/// that made it. Errors if there is no such visible button.
pub fn click_widget(world: &mut World, name: &str) -> Result<(), String> {
    use crate::presentation::WidgetKind;
    let widget = world
        .presentation
        .widget(name)
        .ok_or_else(|| format!("no widget '{name}'"))?;
    if widget.kind != WidgetKind::Button {
        return Err(format!("widget '{name}' is not a button"));
    }
    if !widget.visible {
        return Err(format!("button '{name}' is hidden"));
    }
    let owner = widget.owner.filter(|&o| world.is_valid(o));
    world.log(format!("Clicked {name}"));
    if let Some(id) = owner {
        let args = vec![BpValue::Str(name.to_string())];
        world.with_behavior_as::<ScriptBehavior, _>(id, |b, w| {
            b.event(id, w, "WidgetClicked", args)
        });
    }
    Ok(())
}

/// Calls a script function on another actor.
/// Sends a call to an RPC event through the net driver, which runs it where
/// Unreal's routing says; true if it was sent. A standalone game runs it
/// here, at once (false).
fn send_rpc(
    world: &mut World,
    me: ActorId,
    routine: &Routine,
    args: &[BpValue],
) -> Result<bool, String> {
    if routine.rpc.is_none() || crate::net::net_mode(world) == crate::net::NetMode::Standalone {
        return Ok(false);
    }
    let values = args
        .iter()
        .map(|a| {
            a.to_property(Some(world))
                .ok_or_else(|| format!("{}: an RPC cannot take {}", routine.name, a.type_name()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let Some((kind, reliable)) = routine.rpc else {
        return Ok(false);
    };
    let decl = crate::net::RpcDecl {
        name: static_name(&routine.name),
        kind,
        reliable,
    };
    crate::net::call_declared_rpc(world, me, decl, values);
    Ok(true)
}

fn call_on(
    world: &mut World,
    id: ActorId,
    name: &str,
    args: Vec<BpValue>,
) -> Result<BpValue, String> {
    if !world.is_valid(id) {
        return Err(format!("cannot call {name} on a destroyed actor"));
    }
    let actor = world.actor_name(id);
    world
        .with_behavior_as::<ScriptBehavior, _>(id, |b, w| b.call(id, w, name, args))
        .unwrap_or_else(|| {
            Err(format!(
                "{actor} has no script function '{name}' (or is busy)"
            ))
        })
}

impl Behavior for ScriptBehavior {
    fn inner(&self) -> Option<&dyn Behavior> {
        Some(self.native.as_ref())
    }
    fn inner_mut(&mut self) -> Option<&mut dyn Behavior> {
        Some(self.native.as_mut())
    }
    fn construct(&mut self, me: ActorId, world: &mut World) {
        self.native.construct(me, world);
    }
    fn begin_play(&mut self, me: ActorId, world: &mut World) {
        self.native.begin_play(me, world);
        self.event(me, world, "BeginPlay", Vec::new());
    }
    fn tick(&mut self, me: ActorId, world: &mut World, dt: f64) {
        self.native.tick(me, world, dt);
        self.tick_latent(me, world, dt);
        // `MoveCompleted(Result)`: an AI move ended (the AI MoveTo node's
        // OnSuccess / OnFail, `OnMoveCompleted` of its controller).
        if let Some((n, result)) = crate::ai::last_move(world, me) {
            if self.move_seen != Some(n) {
                self.move_seen = Some(n);
                self.event(
                    me,
                    world,
                    "MoveCompleted",
                    vec![BpValue::Str(result.into())],
                );
            }
        }
        self.event(me, world, "Tick", vec![BpValue::Float(dt)]);
    }
    fn end_play(&mut self, me: ActorId, world: &mut World, reason: EndPlayReason) {
        self.native.end_play(me, world, reason);
        let reason = match reason {
            EndPlayReason::Destroyed => "Destroyed",
            EndPlayReason::Quit => "Quit",
        };
        self.event(me, world, "EndPlay", vec![BpValue::Str(reason.into())]);
    }
    fn begin_overlap(&mut self, me: ActorId, other: ActorId, world: &mut World) {
        self.native.begin_overlap(me, other, world);
        self.event(me, world, "ActorBeginOverlap", vec![BpValue::Actor(other)]);
    }
    fn end_overlap(&mut self, me: ActorId, other: ActorId, world: &mut World) {
        self.native.end_overlap(me, other, world);
        self.event(me, world, "ActorEndOverlap", vec![BpValue::Actor(other)]);
    }
    fn hit(&mut self, me: ActorId, hit: &Hit, world: &mut World) {
        self.native.hit(me, hit, world);
        self.event(
            me,
            world,
            "Hit",
            vec![
                BpValue::Actor(hit.actor),
                BpValue::Vector(hit.location),
                BpValue::Vector(hit.normal),
            ],
        );
    }
    fn target_perception_updated(
        &mut self,
        me: ActorId,
        stimulus: &crate::perception::Stimulus,
        world: &mut World,
    ) {
        self.native.target_perception_updated(me, stimulus, world);
        // TargetPerceptionUpdated(Actor, Sensed, Sense) (OnTargetPerceptionUpdated).
        self.event(
            me,
            world,
            "TargetPerceptionUpdated",
            vec![
                BpValue::Actor(stimulus.target),
                BpValue::Bool(stimulus.sensed),
                BpValue::Str(stimulus.sense.name().into()),
            ],
        );
    }
    fn take_damage(
        &mut self,
        me: ActorId,
        damage: f64,
        event: &crate::DamageEvent,
        instigator: Option<ActorId>,
        causer: Option<ActorId>,
        world: &mut World,
    ) {
        self.native
            .take_damage(me, damage, event, instigator, causer, world);
        let actor = |a: Option<ActorId>| a.map_or(BpValue::None, BpValue::Actor);
        self.event(
            me,
            world,
            "AnyDamage",
            vec![BpValue::Float(damage), actor(instigator), actor(causer)],
        );
    }
    fn properties(&self) -> Vec<(&'static str, Value)> {
        // Property names are static: the class's names live as long as it,
        // and classes are never dropped while actors of them remain, so the
        // names are leaked once per class definition and variable.
        let mut out = self.native.properties();
        for (name, v) in &self.vars {
            if let Some(value) = v.to_property(None) {
                out.push((static_name(name), value));
            }
        }
        out
    }
    fn set_property(&mut self, name: &str, value: &Value) -> bool {
        if let Some(slot) = self
            .vars
            .iter_mut()
            .find(|v| v.0.eq_ignore_ascii_case(name))
            .map(|v| &mut v.1)
        {
            return match BpValue::from_property(value, slot) {
                Some(v) => {
                    *slot = v;
                    true
                }
                None => false,
            };
        }
        self.native.set_property(name, value)
    }
    fn replicated_properties(&self) -> Vec<crate::net::RepProperty> {
        let mut out = self.native.replicated_properties();
        out.extend(self.class.replicated.iter().copied());
        out
    }
    fn on_rep(&mut self, me: ActorId, property: &str, old: &Value, world: &mut World) {
        self.native.on_rep(me, property, old, world);
        // A RepNotify variable's OnRep_<Name> function (or event).
        let handler = format!("OnRep_{property}");
        if self.class.routine(&handler).is_some() {
            if let Err(e) = self.call(me, world, &handler, Vec::new()) {
                world.log(format!("ScriptError {}.{handler}: {e}", self.class.name));
            }
        }
    }
    fn rpcs(&self) -> Vec<crate::net::RpcDecl> {
        let mut out = self.native.rpcs();
        for r in &self.class.routines {
            if let Some((kind, reliable)) = r.rpc {
                out.push(crate::net::RpcDecl {
                    name: static_name(&r.name),
                    kind,
                    reliable,
                });
            }
        }
        out
    }
    fn rpc(&mut self, me: ActorId, function: &str, args: &[Value], world: &mut World) {
        let class = self.class.clone();
        match class.routine(function).filter(|r| r.rpc.is_some()) {
            Some(routine) => {
                let args = args.iter().map(|v| BpValue::from_net(v, world)).collect();
                if let Err(e) = self.run(me, world, routine, args) {
                    world.log(format!("ScriptError {}.{}: {e}", class.name, routine.name));
                }
            }
            None => self.native.rpc(me, function, args, world),
        }
    }
}

/// A variable name as `&'static str`, interned so each name is leaked once.
fn static_name(name: &str) -> &'static str {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};
    static NAMES: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut names = NAMES
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(&n) = names.get(name) {
        return n;
    }
    let leaked: &'static str = Box::leak(name.to_string().into_boxed_str());
    names.insert(leaked);
    leaked
}

// ---------------------------------------------------------------------------
// Built-in functions.

fn arg(args: &[BpValue], i: usize, fname: &str) -> Result<BpValue, String> {
    args.get(i)
        .cloned()
        .ok_or_else(|| format!("{fname}: missing argument {}", i + 1))
}

fn want(args: &[BpValue], n: usize, fname: &str) -> Result<(), String> {
    if args.len() == n {
        Ok(())
    } else {
        Err(format!("{fname} takes {n} arguments, got {}", args.len()))
    }
}

/// Functions that need no world: math, vectors, rotators, strings and arrays.
/// `None` if `name` is not one.
/// `FindLookAtRotation`'s rotation along `d`: pitch and yaw from it, and a
/// roll of 0 unless `d` is within about 1e-4 of vertical. Then, as in UE 5.8.4,
/// the rotation is the one whose up axis comes from X rather than Z (fitted
/// to `probes/bp_library.ues`: straight up rolls 180, just off it -90 or 135
/// by its side, straight down 0).
fn look_at(d: Vector) -> Rotator {
    let size = d.size();
    if size == 0.0 {
        return Rotator::default();
    }
    let x = d / size;
    let yaw = x.y.atan2(x.x).to_degrees();
    let pitch = x.z.atan2((x.x * x.x + x.y * x.y).sqrt()).to_degrees();
    if x.z.abs() < 1.0 - 1e-4 {
        return Rotator::new(pitch, yaw, 0.0);
    }
    // The axes: up X, right = up x forward, up = forward x right; the roll
    // turns the plain (pitch, yaw) rotation's right axis onto them.
    let right = Vector::new(1.0, 0.0, 0.0).cross(x);
    let right = right / right.size();
    let up = x.cross(right);
    let plain_right = Vector::new(-yaw.to_radians().sin(), yaw.to_radians().cos(), 0.0);
    let roll = up
        .dot(plain_right)
        .atan2(right.dot(plain_right))
        .to_degrees();
    Rotator::new(pitch, yaw, roll)
}

fn pure_builtin(name: &str, a: &[BpValue]) -> Result<Option<BpValue>, String> {
    let f = |i: usize| -> Result<f64, String> { arg(a, i, name)?.number() };
    let v = |i: usize| -> Result<Vector, String> { arg(a, i, name)?.vector() };
    let n = name.to_ascii_lowercase();
    let out = match n.as_str() {
        "vector" | "makevector" => {
            want(a, 3, name)?;
            BpValue::Vector(Vector::new(f(0)?, f(1)?, f(2)?))
        }
        "rotator" | "makerotator" => {
            want(a, 3, name)?;
            BpValue::Rotator(Rotator::new(f(0)?, f(1)?, f(2)?))
        }
        "abs" => match arg(a, 0, name)? {
            // 32-bit: the most negative integer is its own absolute value.
            BpValue::Int(i) => BpValue::Int(i64::from((i as i32).wrapping_abs())),
            x => BpValue::Float(x.number()?.abs()),
        },
        "min" | "max" => {
            want(a, 2, name)?;
            match (&a[0], &a[1]) {
                (BpValue::Int(x), BpValue::Int(y)) => {
                    BpValue::Int(if n == "min" { *x.min(y) } else { *x.max(y) })
                }
                _ => {
                    let (x, y) = (f(0)?, f(1)?);
                    BpValue::Float(if n == "min" { x.min(y) } else { x.max(y) })
                }
            }
        }
        "clamp" => {
            want(a, 3, name)?;
            match (&a[0], &a[1], &a[2]) {
                // Below the minimum gives it, else at most the maximum (so
                // crossed bounds give the minimum), as UE 5.8.4.
                (BpValue::Int(x), BpValue::Int(lo), BpValue::Int(hi)) => {
                    BpValue::Int(if x < lo { *lo } else { *x.min(hi) })
                }
                _ => {
                    let (x, lo, hi) = (f(0)?, f(1)?, f(2)?);
                    BpValue::Float(if x < lo { lo } else { x.min(hi) })
                }
            }
        }
        "sqrt" => {
            // A negative number's root is 0 in UE 5.8.4.
            let x = f(0)?;
            BpValue::Float(if x > 0.0 { x.sqrt() } else { 0.0 })
        }
        "sin" => BpValue::Float(f(0)?.sin()),
        "cos" => BpValue::Float(f(0)?.cos()),
        "tan" => BpValue::Float(f(0)?.tan()),
        "atan2" => BpValue::Float(f(0)?.atan2(f(1)?)),
        "degsin" => BpValue::Float(f(0)?.to_radians().sin()),
        "degcos" => BpValue::Float(f(0)?.to_radians().cos()),
        "pi" => {
            want(a, 0, name)?;
            BpValue::Float(std::f64::consts::PI)
        }
        "floor" => float_to_int(f(0)?.floor()),
        "ceil" => float_to_int(f(0)?.ceil()),
        // Halves round up (-2.5 to -2), as UE 5.8.4.
        "round" => float_to_int((f(0)? + 0.5).floor()),
        "truncate" => float_to_int(f(0)?.trunc()),
        "tofloat" => BpValue::Float(f(0)?),
        "lerp" => {
            want(a, 3, name)?;
            let t = f(2)?;
            match (&a[0], &a[1]) {
                (BpValue::Vector(x), BpValue::Vector(y)) => BpValue::Vector(*x + (*y - *x) * t),
                _ => BpValue::Float(f(0)? + (f(1)? - f(0)?) * t),
            }
        }
        "vectorlength" | "vsize" => BpValue::Float(v(0)?.size()),
        "normal" | "getsafenormal" => {
            // Zero below a squared length of `tolerance` (default 1e-4).
            let x = v(0)?;
            let tolerance = a.get(1).map_or(Ok(1e-4), BpValue::number)?;
            let s2 = x.size_squared();
            BpValue::Vector(if s2 < tolerance || s2 == 0.0 {
                Vector::ZERO
            } else {
                x / s2.sqrt()
            })
        }
        "dot" => BpValue::Float(v(0)?.dot(v(1)?)),
        "cross" => BpValue::Vector(v(0)?.cross(v(1)?)),
        "distance" => BpValue::Float(Vector::dist(v(0)?, v(1)?)),
        "getforwardvector" => BpValue::Vector(arg(a, 0, name)?.rotator()?.vector()),
        "findlookatrotation" => BpValue::Rotator(look_at(v(1)? - v(0)?)),
        "tostring" => BpValue::Str(arg(a, 0, name)?.to_text(None)),
        "formatfloat" => {
            want(a, 2, name)?;
            let digits = usize::try_from(arg(a, 1, name)?.int()?).unwrap_or(0);
            BpValue::Str(format!("{:.*}", digits, f(0)?))
        }
        "length" => match arg(a, 0, name)? {
            BpValue::Array(items) => BpValue::Int(items.len() as i64),
            BpValue::Str(s) => BpValue::Int(s.chars().count() as i64),
            other => {
                return Err(format!(
                    "Length: expected an array, got {}",
                    other.type_name()
                ))
            }
        },
        "contains" => {
            match &a[0] {
                BpValue::Array(items) => {
                    want(a, 2, name)?;
                    BpValue::Bool(items.iter().any(|x| equal(x, &a[1])))
                }
                // Contains(text, part[, bUseCase]): ignoring case unless asked.
                BpValue::Str(s) => {
                    let part = arg(a, 1, name)?;
                    let part = part.string()?;
                    let use_case = a.get(2).map_or(Ok(false), BpValue::truthy)?;
                    BpValue::Bool(if use_case {
                        s.contains(part)
                    } else {
                        s.to_lowercase().contains(&part.to_lowercase())
                    })
                }
                other => {
                    return Err(format!(
                        "Contains: expected an array, got {}",
                        other.type_name()
                    ))
                }
            }
        }
        "add" => {
            want(a, 2, name)?;
            let mut items = match &a[0] {
                BpValue::Array(items) => items.clone(),
                other => return Err(format!("Add: expected an array, got {}", other.type_name())),
            };
            items.push(a[1].clone());
            BpValue::Array(items)
        }
        _ => return Ok(None),
    };
    Ok(Some(out))
}

/// The nodes that only read where an actor is: they still work on one being
/// destroyed, as in its own EndPlay.
const READS_PLACE: &[&str] = &[
    "getactorlocation",
    "getactorrotation",
    "getactortransform",
    "getactorforwardvector",
    "getdisplayname",
    "getobjectname",
];

fn actor_arg(world: &World, args: &[BpValue], i: usize, fname: &str) -> Result<ActorId, String> {
    match arg(args, i, fname)? {
        BpValue::Actor(id) if world.is_valid(id) => Ok(id),
        BpValue::Actor(id)
            if world.is_being_destroyed(id)
                && READS_PLACE.contains(&fname.to_ascii_lowercase().as_str()) =>
        {
            Ok(id)
        }
        BpValue::Actor(_) => Err(format!("{fname}: the actor was destroyed")),
        other => Err(format!(
            "{fname}: expected an actor, got {}",
            other.type_name()
        )),
    }
}

/// The actors a trace's `ActorsToIgnore` names: one actor, an array of
/// them, or none.
fn ignored_actors(value: Option<&BpValue>) -> Vec<ActorId> {
    match value {
        Some(BpValue::Actor(id)) => vec![*id],
        Some(BpValue::Array(items)) => items
            .iter()
            .filter_map(|v| match v {
                BpValue::Actor(id) => Some(*id),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn actor_value(id: Option<ActorId>) -> BpValue {
    id.map_or(BpValue::None, BpValue::Actor)
}

/// Blueprint's functions by their node names, called with `args`.
///
/// Math (pure): `Vector`/`MakeVector`, `Rotator`/`MakeRotator`, `Abs`,
/// `Min`, `Max`, `Clamp`, `Sqrt`, `Sin`/`Cos`/`Tan` (radians), `DegSin`,
/// `DegCos`, `Atan2`, `Pi`, `Floor`, `Ceil`, `Round`, `Truncate`, `ToFloat`,
/// `Lerp`, `VectorLength`/`VSize`, `Normal`/`GetSafeNormal`, `Dot`, `Cross`,
/// `Distance`, `GetForwardVector(rotator)`, `FindLookAtRotation(from, to)`,
/// `ToString`, `FormatFloat(x, digits)`, `Length`, `Contains`, `Add(array, x)`.
///
/// Actors: `GetActorLocation`, `SetActorLocation`, `GetActorRotation`,
/// `SetActorRotation`, `AddActorWorldOffset`, `AddActorWorldRotation`,
/// `GetActorForwardVector`, `GetVelocity`, `SetVelocity` (a projectile's,
/// character's or body's), `AddImpulse(actor, impulse, bVelChange)` (a
/// character's movement), `LaunchCharacter(actor, velocity, bXYOverride,
/// bZOverride)`, `DestroyActor`, `SpawnActor(class, location[, rotation])`,
/// `SetLifeSpan`, `ActorHasTag`, `AddTag`, `RemoveTag`, `GetObjectName`,
/// `GetDisplayName`, `GetClassName`, `IsA(actor, class)`, `IsValid`,
/// `ApplyDamage(target, damage[, instigator, causer])`.
///
/// The world: `GetPlayerPawn(index)`, `GetPlayerController(index)`,
/// `GetActorOfClass`, `GetAllActorsOfClass`, `GetAllActorsWithTag`,
/// `GetGameTimeInSeconds`, `RandomFloat`, `RandomFloatInRange`,
/// `RandomIntegerInRange`, `PrintString` (to the log), `SetHUDText`,
/// `PlaySound2D(sound[, volume, pitch])`, `PlaySoundAtLocation(sound,
/// location[, volume, pitch])`, `SetWidgetText(widget, text[, anchor])`,
/// `SetWidgetPercent(widget, percent[, anchor])` (a progress bar),
/// `SetWidgetColor(widget, "rrggbb")`, `SetWidgetVisibility(widget, visible)`,
/// `RemoveWidget(widget)` (see `crate::presentation`),
/// `SetTimerByFunctionName(name, time, looping)` (on this actor),
/// `ClearTimerByFunctionName(name)`.
/// The nodes for maps, enums, data tables, more of arrays, interpolation,
/// and actors' scale, visibility, collision and attachment.
fn data_builtin(world: &mut World, name: &str, a: &[BpValue]) -> Result<Option<BpValue>, String> {
    let n = name.to_ascii_lowercase();
    let map = |i: usize| -> Result<Vec<(BpValue, BpValue)>, String> {
        match arg(a, i, name)? {
            BpValue::Map(items) => Ok(items.clone()),
            other => Err(format!("{name}: expected a map, got {}", other.type_name())),
        }
    };
    let array = |i: usize| -> Result<Vec<BpValue>, String> {
        match arg(a, i, name)? {
            BpValue::Array(items) => Ok(items.clone()),
            other => Err(format!(
                "{name}: expected an array, got {}",
                other.type_name()
            )),
        }
    };
    let f = |i: usize| -> Result<f64, String> { arg(a, i, name)?.number() };
    let actor = |world: &World, i: usize| actor_arg(world, a, i, name);
    let out = match n.as_str() {
        // Maps.
        "makemap" | "map" => BpValue::Map(Vec::new()),
        "map_add" => {
            let mut items = map(0)?;
            let key = arg(a, 1, name)?.clone();
            map_key_ok(&key)?;
            let value = arg(a, 2, name)?.clone();
            match items.iter_mut().find(|(k, _)| equal(k, &key)) {
                Some(slot) => slot.1 = value,
                None => items.push((key, value)),
            }
            BpValue::Map(items)
        }
        "map_remove" => {
            let mut items = map(0)?;
            let key = &arg(a, 1, name)?;
            items.retain(|(k, _)| !equal(k, key));
            BpValue::Map(items)
        }
        "map_find" => {
            let key = &arg(a, 1, name)?;
            map(0)?
                .into_iter()
                .find(|(k, _)| equal(k, key))
                .map(|(_, v)| v)
                .unwrap_or_else(|| a.get(2).cloned().unwrap_or(BpValue::None))
        }
        "map_contains" => {
            let key = &arg(a, 1, name)?;
            BpValue::Bool(map(0)?.iter().any(|(k, _)| equal(k, key)))
        }
        "map_keys" => BpValue::Array(map(0)?.into_iter().map(|(k, _)| k).collect()),
        "map_values" => BpValue::Array(map(0)?.into_iter().map(|(_, v)| v).collect()),
        "map_length" => BpValue::Int(map(0)?.len() as i64),
        "map_clear" => BpValue::Map(Vec::new()),
        "length" if matches!(a.first(), Some(BpValue::Map(_))) => {
            BpValue::Int(map(0)?.len() as i64)
        }
        // Enums: by index, and every value of one in order.
        "enumtoint" | "getenumindex" => match arg(a, 0, name)? {
            BpValue::Enum(e) => {
                let def = world
                    .bp_types
                    .enum_def(&e.0)
                    .ok_or_else(|| format!("{name}: no enum '{}'", e.0))?;
                BpValue::Int(def.index(&e.1).unwrap_or(0) as i64)
            }
            other => {
                return Err(format!(
                    "{name}: expected an enum, got {}",
                    other.type_name()
                ))
            }
        },
        "inttoenum" | "getenumvalues" => {
            let enum_name = arg(a, 0, name)?.string()?.to_string();
            let count = world
                .bp_types
                .enum_def(&enum_name)
                .ok_or_else(|| format!("{name}: no enum '{enum_name}'"))?
                .values
                .len();
            if n == "getenumvalues" {
                BpValue::Array(
                    (0..count)
                        .filter_map(|i| world.bp_types.enum_value(&enum_name, i))
                        .collect(),
                )
            } else {
                let i = arg(a, 1, name)?.int()?;
                usize::try_from(i)
                    .ok()
                    .and_then(|i| world.bp_types.enum_value(&enum_name, i))
                    .ok_or_else(|| format!("{name}: {enum_name} has no value {i}"))?
            }
        }
        // Data tables.
        "getdatatablerow" | "doesdatatablerowexist" | "getdatatablerownames" => {
            let table = arg(a, 0, name)?.string()?.to_string();
            let t = world
                .bp_types
                .table(&table)
                .ok_or_else(|| format!("{name}: no data table '{table}'"))?;
            match n.as_str() {
                "getdatatablerownames" => BpValue::Array(
                    t.rows
                        .iter()
                        .map(|(r, _)| BpValue::Str(r.clone()))
                        .collect(),
                ),
                _ => {
                    let row = arg(a, 1, name)?.string()?.to_string();
                    let row = row.as_str();
                    let found = t.rows.iter().find(|(r, _)| r.eq_ignore_ascii_case(row));
                    if n == "doesdatatablerowexist" {
                        BpValue::Bool(found.is_some())
                    } else {
                        found.map_or(BpValue::None, |(_, v)| v.clone())
                    }
                }
            }
        }
        // More of arrays.
        "addunique" => {
            let mut items = array(0)?;
            let item = &arg(a, 1, name)?;
            if !items.iter().any(|x| equal(x, item)) {
                items.push(item.clone());
            }
            BpValue::Array(items)
        }
        "find" => {
            let item = &arg(a, 1, name)?;
            BpValue::Int(
                array(0)?
                    .iter()
                    .position(|x| equal(x, item))
                    .map_or(-1, |i| i as i64),
            )
        }
        "remove" | "removeitem" => {
            let item = &arg(a, 1, name)?;
            let mut items = array(0)?;
            items.retain(|x| !equal(x, item));
            BpValue::Array(items)
        }
        "removeindex" | "insert" => {
            let mut items = array(0)?;
            let len = items.len();
            let at = if n == "insert" { 2 } else { 1 };
            let i = usize::try_from(arg(a, at, name)?.int()?)
                .ok()
                .filter(|&i| if n == "insert" { i <= len } else { i < len })
                .ok_or_else(|| format!("{name}: index out of range (length {len})"))?;
            if n == "insert" {
                items.insert(i, arg(a, 1, name)?.clone());
            } else {
                items.remove(i);
            }
            BpValue::Array(items)
        }
        "clear" => BpValue::Array(Vec::new()),
        "isempty" => BpValue::Bool(match arg(a, 0, name)? {
            BpValue::Array(items) => items.is_empty(),
            BpValue::Map(items) => items.is_empty(),
            BpValue::Str(s) => s.is_empty(),
            other => {
                return Err(format!(
                    "{name}: expected an array, got {}",
                    other.type_name()
                ))
            }
        }),
        "lastindex" => BpValue::Int(array(0)?.len() as i64 - 1),
        // Interpolation, as the Kismet maths library documents it: InterpTo
        // moves a fraction `delta * speed` of the way (all of it with no
        // speed), InterpConstantTo at most `speed * delta`.
        "finterpto" => {
            let (cur, target, dt, speed) = (f(0)?, f(1)?, f(2)?, f(3)?);
            let dist = target - cur;
            BpValue::Float(if speed <= 0.0 || dist * dist < 1e-8 {
                target
            } else {
                cur + dist * (dt * speed).clamp(0.0, 1.0)
            })
        }
        "finterpconstantto" => {
            let (cur, target, dt, speed) = (f(0)?, f(1)?, f(2)?, f(3)?);
            let dist = target - cur;
            BpValue::Float(if dist * dist < 1e-8 {
                target
            } else {
                let step = speed * dt;
                cur + dist.clamp(-step, step)
            })
        }
        "vinterpto" | "vinterpconstantto" => {
            let (cur, target) = (arg(a, 0, name)?.vector()?, arg(a, 1, name)?.vector()?);
            let (dt, speed) = (f(2)?, f(3)?);
            let dist = target - cur;
            BpValue::Vector(if n == "vinterpto" {
                if speed <= 0.0 || dist.size_squared() < 1e-8 {
                    target
                } else {
                    cur + dist * (dt * speed).clamp(0.0, 1.0)
                }
            } else {
                let size = dist.size();
                let step = speed * dt;
                if size <= step {
                    target
                } else if step > 0.0 {
                    cur + dist * (step / size)
                } else {
                    cur
                }
            })
        }
        "rinterpto" => {
            let (cur, target) = (arg(a, 0, name)?.rotator()?, arg(a, 1, name)?.rotator()?);
            let (dt, speed) = (f(2)?, f(3)?);
            let d = Rotator::new(
                Rotator::normalize_axis(target.pitch - cur.pitch),
                Rotator::normalize_axis(target.yaw - cur.yaw),
                Rotator::normalize_axis(target.roll - cur.roll),
            );
            let tiny = d.pitch.abs() < 1e-4 && d.yaw.abs() < 1e-4 && d.roll.abs() < 1e-4;
            BpValue::Rotator(if speed <= 0.0 || tiny {
                target
            } else {
                let k = (dt * speed).clamp(0.0, 1.0);
                Rotator::new(
                    cur.pitch + d.pitch * k,
                    cur.yaw + d.yaw * k,
                    cur.roll + d.roll * k,
                )
            })
        }
        "getworlddeltaseconds" => BpValue::Float(world.delta_seconds),
        // Actors: scale, visibility, collision and attachment.
        "setactorscale3d" => {
            let id = actor(world, 0)?;
            let scale = arg(a, 1, name)?.vector()?;
            if let Some(actor) = world.actor_mut(id) {
                actor.relative.scale = scale;
            }
            BpValue::None
        }
        "getactorscale3d" => BpValue::Vector(world.world_transform(actor(world, 0)?).scale),
        "setactorhiddeningame" => {
            let id = actor(world, 0)?;
            let hidden = arg(a, 1, name)?.truthy()?;
            if let Some(actor) = world.actor_mut(id) {
                actor.hidden = hidden;
            }
            BpValue::None
        }
        "ishidden" => BpValue::Bool(world.actor(actor(world, 0)?).is_some_and(|x| x.hidden)),
        "setactorenablecollision" => {
            let id = actor(world, 0)?;
            let enable = arg(a, 1, name)?.truthy()?;
            world.set_collision_enabled(id, enable);
            BpValue::None
        }
        "getactorenablecollision" => BpValue::Bool(world.collision_enabled(actor(world, 0)?)),
        "attachactortoactor" | "attachtoactor" => {
            let (child, parent) = (actor(world, 0)?, actor(world, 1)?);
            BpValue::Bool(world.attach(child, parent))
        }
        "detachfromactor" => {
            world.detach(actor(world, 0)?);
            BpValue::None
        }
        "getattachparentactor" => {
            let id = actor(world, 0)?;
            world
                .actor(id)
                .and_then(|x| x.parent)
                .filter(|&p| world.is_valid(p))
                .map_or(BpValue::None, BpValue::Actor)
        }
        _ => return Ok(None),
    };
    Ok(Some(out))
}

pub fn call_builtin(
    world: &mut World,
    me: ActorId,
    name: &str,
    a: Vec<BpValue>,
) -> Result<BpValue, String> {
    let n = name.to_ascii_lowercase();
    // ToString names an actor (and a hit's actor) where the world is known.
    if n == "tostring" {
        return Ok(BpValue::Str(arg(&a, 0, name)?.to_text(Some(world))));
    }
    // A struct's name makes one (`Make<Struct>`), its values in field order.
    if world.bp_types.struct_def(name).is_some() {
        return world.bp_types.make(name, a);
    }
    if let Some(n) = n.strip_prefix("make") {
        if world.bp_types.struct_def(n).is_some() {
            return world.bp_types.make(n, a);
        }
    }
    if let Some(v) = data_builtin(world, name, &a)? {
        return Ok(v);
    }
    if let Some(v) = pure_builtin(name, &a)? {
        return Ok(v);
    }
    let actor = |world: &World, i: usize| actor_arg(world, &a, i, name);
    Ok(match n.as_str() {
        "isvalid" => {
            BpValue::Bool(matches!(arg(&a, 0, name)?, BpValue::Actor(id) if world.is_valid(id)))
        }
        "getactorlocation" => BpValue::Vector(world.location(actor(world, 0)?)),
        "setactorlocation" => {
            let id = actor(world, 0)?;
            world.set_location(id, arg(&a, 1, name)?.vector()?);
            BpValue::Bool(true)
        }
        "addactorworldoffset" => {
            let id = actor(world, 0)?;
            let at = world.location(id);
            world.set_location(id, at + arg(&a, 1, name)?.vector()?);
            BpValue::None
        }
        "getcontrolrotation" | "getbaseaimrotation" => {
            // A controller's control rotation, or the one controlling a pawn
            // (APawn::GetControlRotation); a pawn with no controller gives its
            // own rotation, as GetBaseAimRotation does.
            let id = actor(world, 0)?;
            let own = |w: &World| BpValue::Rotator(w.world_transform(id).rotation.rotator());
            if let Some(pc) = world.behavior::<crate::PlayerController>(id) {
                BpValue::Rotator(pc.control_rotation)
            } else if let Some(pc) = world
                .actors_of_class("PlayerController")
                .into_iter()
                .filter_map(|c| world.behavior::<crate::PlayerController>(c))
                .find(|c| c.pawn == Some(id))
            {
                BpValue::Rotator(pc.control_rotation)
            } else if let Some(m) = world.component::<CharacterMovementComponent>(id) {
                if m.control_rotation == unrealrs_core::Rotator::default() {
                    own(world)
                } else {
                    BpValue::Rotator(m.control_rotation)
                }
            } else {
                own(world)
            }
        }
        "getactorrotation" => {
            BpValue::Rotator(world.world_transform(actor(world, 0)?).rotation.rotator())
        }
        "setactorrotation" | "addactorworldrotation" => {
            let id = actor(world, 0)?;
            let r = arg(&a, 1, name)?.rotator()?;
            let t = world.world_transform(id);
            let rotation = if n == "setactorrotation" {
                r.quaternion()
            } else {
                r.quaternion() * t.rotation
            };
            world.set_world_transform(
                id,
                Transform {
                    rotation,
                    translation: t.translation,
                    scale: t.scale,
                },
            );
            BpValue::Bool(true)
        }
        "getactorforwardvector" => BpValue::Vector(
            world
                .world_transform(actor(world, 0)?)
                .rotation
                .rotator()
                .vector(),
        ),
        "getvelocity" => {
            let id = actor(world, 0)?;
            BpValue::Vector(velocity_of(world, id))
        }
        "setvelocity" => {
            let id = actor(world, 0)?;
            let v = arg(&a, 1, name)?.vector()?;
            if let Some(m) = world.component_mut::<ProjectileMovementComponent>(id) {
                m.velocity = v;
            } else if let Some(m) = world.component_mut::<CharacterMovementComponent>(id) {
                m.velocity = v;
            } else if let Some(b) = world.component_mut::<RigidBodyComponent>(id) {
                b.velocity = v;
            } else {
                return Err(format!(
                    "SetVelocity: {} has no movement",
                    world.actor_name(id)
                ));
            }
            BpValue::None
        }
        "addimpulse" => {
            let id = actor(world, 0)?;
            let impulse = arg(&a, 1, name)?.vector()?;
            let change = a.get(2).map_or(Ok(false), BpValue::truthy)?;
            if let Some(m) = world.component_mut::<CharacterMovementComponent>(id) {
                m.add_impulse(impulse, change);
            } else if let Some(rb) = world.component::<crate::physics::RigidBodyComponent>(id) {
                // A simulated body's AddImpulse, at its centre: with
                // velocity change, the impulse is that change times its mass.
                let scale = if change { rb.mass } else { 1.0 };
                let at = world.location(id);
                crate::physics::add_impulse_at(world, id, impulse * scale, at);
            } else {
                return Err(format!(
                    "AddImpulse: {} is neither a character nor a simulated body",
                    world.actor_name(id)
                ));
            }
            BpValue::None
        }
        "launchcharacter" => {
            let id = actor(world, 0)?;
            let launch = arg(&a, 1, name)?.vector()?;
            let xy = a.get(2).map_or(Ok(false), BpValue::truthy)?;
            let z = a.get(3).map_or(Ok(false), BpValue::truthy)?;
            let m = world
                .component_mut::<CharacterMovementComponent>(id)
                .ok_or_else(|| "LaunchCharacter: not a character".to_string())?;
            let mut v = m.velocity;
            v.x = if xy { launch.x } else { v.x + launch.x };
            v.y = if xy { launch.y } else { v.y + launch.y };
            v.z = if z { launch.z } else { v.z + launch.z };
            m.add_impulse(v - m.velocity, true);
            BpValue::None
        }
        // AI: the pawn needs ai=true and the world a navmesh to path over.
        "aimoveto"
        | "movetolocation"
        | "movetoactor"
        | "simplemovetolocation"
        | "simplemovetoactor" => {
            use crate::ai::{MoveGoal, MoveRequest};
            let pawn = actor(world, 0)?;
            // AIMoveTo(Pawn, Destination, TargetActor, Acceptance, StopOnOverlap);
            // the others (Pawn, Goal[, Acceptance]).
            let (goal, rest) = match (n.as_str(), arg(&a, 1, name)?) {
                (_, BpValue::Actor(id)) => (MoveGoal::Actor(id), 2),
                ("aimoveto", v) => match a.get(2) {
                    Some(BpValue::Actor(id)) if world.is_valid(*id) => (MoveGoal::Actor(*id), 3),
                    _ => (MoveGoal::Location(v.vector()?), 3),
                },
                (_, v) => (MoveGoal::Location(v.vector()?), 2),
            };
            let mut request = MoveRequest::new(goal);
            request.log_request = false;
            if !n.starts_with("simple") {
                if let Some(r) = a.get(rest) {
                    request.acceptance_radius = r.number()?;
                }
                if let Some(o) = a.get(rest + 1) {
                    request.stop_on_overlap = o.truthy()?;
                }
            }
            BpValue::Str(crate::ai::move_to(world, pawn, request)?.name().into())
        }
        // The `RestartLevel` console command: the level starts again, once
        // this frame is done.
        "restartlevel" => {
            world.restart_requested = true;
            BpValue::None
        }
        // Skeletal meshes: PlayAnimation, and bones as sockets.
        "playanimation" => {
            let id = actor(world, 0)?;
            let clip = arg(&a, 1, name)?.string()?.to_string();
            if world.skeletal.clip(&clip).is_none() {
                return Err(format!("{name}: no bone clip '{clip}'"));
            }
            world
                .component_mut::<crate::skeleton::SkeletalMeshComponent>(id)
                .ok_or_else(|| format!("{name}: the actor has no skeletal mesh"))?
                .play(&clip);
            BpValue::None
        }
        "getsocketlocation" | "getsocketrotation" | "getbonelocation" => {
            let id = actor(world, 0)?;
            let bone = arg(&a, 1, name)?.string()?.to_string();
            let t = world
                .component::<crate::skeleton::SkeletalMeshComponent>(id)
                .ok_or_else(|| format!("{name}: the actor has no skeletal mesh"))?
                .bone_transform(&bone)
                .ok_or_else(|| format!("{name}: no bone '{bone}'"))?;
            if n == "getsocketrotation" {
                BpValue::Rotator(t.rotation.rotator())
            } else {
                BpValue::Vector(t.translation)
            }
        }
        // Particle effects (Niagara's SpawnSystemAtLocation and
        // SpawnSystemAttached; Cascade's SpawnEmitterAtLocation). Each returns
        // the effect's id, for DeactivateSystem and IsSystemActive.
        "spawnsystematlocation" | "spawnemitteratlocation" => {
            let system = arg(&a, 0, name)?.string()?.to_string();
            let at = arg(&a, 1, name)?.vector()?;
            let rotation = match a.get(2) {
                Some(v) => v.rotator()?,
                None => Rotator::ZERO,
            };
            let id = world
                .particles
                .spawn(&system, at, rotation, None)
                .map_err(|e| format!("{name}: {e}"))?;
            BpValue::Int(i64::from(id))
        }
        "spawnsystemattached" | "spawnemitterattached" => {
            let system = arg(&a, 0, name)?.string()?.to_string();
            let to = actor(world, 1)?;
            let offset = match a.get(2) {
                Some(v) => v.vector()?,
                None => Vector::ZERO,
            };
            let id = world
                .particles
                .spawn(&system, offset, Rotator::ZERO, Some(to))
                .map_err(|e| format!("{name}: {e}"))?;
            BpValue::Int(i64::from(id))
        }
        "deactivatesystem" => {
            let id = u32::try_from(arg(&a, 0, name)?.int()?).unwrap_or(0);
            BpValue::Bool(world.particles.deactivate(id))
        }
        "issystemactive" => {
            let id = u32::try_from(arg(&a, 0, name)?.int()?).unwrap_or(0);
            BpValue::Bool(world.particles.is_active(id))
        }
        // OpenLevel("Name"): the scene's `level Name` block is built in a new
        // world once this frame is done.
        "openlevel" => {
            world.open_level_requested = Some(arg(&a, 0, name)?.string()?.to_string());
            BpValue::None
        }
        "getgametimeseconds" | "gettimeseconds" => BpValue::Float(world.time_seconds()),
        "getcurrentlevelname" => BpValue::Str(world.current_level.clone().unwrap_or_default()),
        // Save games: a slot holds values by name and outlives the level.
        "savegametoslot" => {
            // SaveGameToSlot("Slot", "Key", value, "Key2", value2, ...)
            let slot = save_slot_name(arg(&a, 0, name)?.string()?)?;
            if a.len() % 2 != 1 {
                return Err(format!("{name}: give the slot, then key, value pairs"));
            }
            let mut values = load_slot(world, &slot).unwrap_or_default();
            for pair in a[1..].chunks(2) {
                values.insert(pair[0].string()?.to_string(), save_text(&pair[1])?);
            }
            world.save_slots.insert(slot.clone(), values);
            write_slot(world, &slot)?;
            BpValue::Bool(true)
        }
        "loadgamefromslot" => {
            // LoadGameFromSlot("Slot", "Key"[, default])
            let slot = save_slot_name(arg(&a, 0, name)?.string()?)?;
            let key = arg(&a, 1, name)?.string()?.to_string();
            match load_slot(world, &slot).and_then(|v| v.get(&key).cloned()) {
                Some(text) => parse_save_text(&text)?,
                None => a.get(2).cloned().unwrap_or(BpValue::None),
            }
        }
        "doessavegameexist" => {
            let slot = save_slot_name(arg(&a, 0, name)?.string()?)?;
            BpValue::Bool(load_slot(world, &slot).is_some())
        }
        "deletegameinslot" => {
            let slot = save_slot_name(arg(&a, 0, name)?.string()?)?;
            let existed = load_slot(world, &slot).is_some();
            world.save_slots.remove(&slot);
            if let Some(dir) = &world.save_dir {
                let _ = std::fs::remove_file(dir.join(format!("{slot}.sav")));
            }
            BpValue::Bool(existed)
        }
        "stopmovement" => {
            crate::ai::stop_movement(world, actor(world, 0)?);
            BpValue::None
        }
        "getmovestatus" => {
            let moving = crate::ai::is_moving(world, actor(world, 0)?);
            BpValue::Str(if moving { "Moving" } else { "Idle" }.into())
        }
        // FindPathToLocationSynchronously(start, end): the path's points, empty
        // if there is none.
        "findpathtolocationsynchronously" | "findpath" => {
            let (from, to) = (arg(&a, 0, name)?.vector()?, arg(&a, 1, name)?.vector()?);
            let path = world.navmesh().and_then(|m| m.find_path(from, to, true));
            BpValue::Array(
                path.map(|p| p.points.into_iter().map(BpValue::Vector).collect())
                    .unwrap_or_default(),
            )
        }
        "destroyactor" => {
            let id = actor(world, 0)?;
            world.destroy(id);
            BpValue::None
        }
        "spawnactor" | "spawnactorfromclass" => {
            let class = arg(&a, 0, name)?;
            let class = class.string()?;
            let at = arg(&a, 1, name)?.vector()?;
            let rotation = match a.get(2) {
                Some(r) => r.rotator()?,
                None => Rotator::default(),
            };
            let defaults = class_defaults(world, class);
            // Placed where asked from the start: the class's own loc and rot
            // give way. Rust prints f64s so they read back exactly.
            let loc = format!("{},{},{}", at.x, at.y, at.z);
            let rot = format!("{},{},{}", rotation.pitch, rotation.yaw, rotation.roll);
            let mut pairs: Vec<(&str, &str)> = vec![("loc", &loc), ("rot", &rot)];
            pairs.extend(
                defaults
                    .iter()
                    .filter(|(k, _)| !matches!(k.as_str(), "loc" | "rot"))
                    .map(|(k, v)| (k.as_str(), v.as_str())),
            );
            // Files are read when the class is defined; its models are in the world's cache.
            let no_files =
                |_: &str| Err("SpawnActor: a class's defaults cannot read files".to_string());
            let id = crate::script::spawn_actor(world, class, None, &pairs, &no_files)?;
            BpValue::Actor(id)
        }
        "setlifespan" => {
            let id = actor(world, 0)?;
            let s = arg(&a, 1, name)?.number()?;
            if let Some(actor) = world.actor_mut(id) {
                actor.life_span = s;
            }
            BpValue::None
        }
        "actorhastag" => {
            let id = actor(world, 0)?;
            let tag = arg(&a, 1, name)?;
            let tag = tag.string()?;
            BpValue::Bool(
                world
                    .actor(id)
                    .is_some_and(|x| x.tags.iter().any(|t| t.eq_ignore_ascii_case(tag))),
            )
        }
        "addtag" | "removetag" => {
            let id = actor(world, 0)?;
            let tag = arg(&a, 1, name)?.string()?.to_string();
            if let Some(x) = world.actor_mut(id) {
                x.tags.retain(|t| !t.eq_ignore_ascii_case(&tag));
                if n == "addtag" {
                    x.tags.push(tag);
                }
            }
            BpValue::None
        }
        "getobjectname" | "getdisplayname" => BpValue::Str(world.actor_name(actor(world, 0)?)),
        "getclassname" => {
            let id = actor(world, 0)?;
            BpValue::Str(world.actor(id).map(|x| x.class.clone()).unwrap_or_default())
        }
        "isa" => {
            let id = actor(world, 0)?;
            BpValue::Bool(world.class_of_is_a(id, arg(&a, 1, name)?.string()?))
        }
        "applydamage" => {
            let id = actor(world, 0)?;
            let damage = arg(&a, 1, name)?.number()?;
            let opt = |i: usize| match a.get(i) {
                Some(BpValue::Actor(x)) => Some(*x),
                _ => None,
            };
            let (instigator, causer) = (opt(2), opt(3).or(Some(me)));
            BpValue::Float(crate::damage::apply_damage(
                world,
                id,
                damage,
                instigator,
                causer,
                &crate::damage::DamageType::default(),
            ))
        }
        "getplayerpawn" | "getplayercontroller" => {
            let index = match a.first() {
                Some(v) => usize::try_from(v.int()?).unwrap_or(usize::MAX),
                None => 0,
            };
            let pc = world.player_controllers().get(index).copied();
            if n == "getplayercontroller" {
                actor_value(pc)
            } else {
                actor_value(pc.and_then(|pc| {
                    world
                        .behavior::<crate::PlayerController>(pc)?
                        .pawn
                        .filter(|&p| world.is_valid(p))
                }))
            }
        }
        // IsInputKeyDown(PlayerController, Key): Key an EKeys name (W, R,
        // SpaceBar, LeftMouseButton, ...).
        // SetMovementMode(character, "Flying" | "Walking" | "Falling"):
        // walking, it falls first and lands where there is a floor.
        "setmovementmode" => {
            let id = actor(world, 0)?;
            let mode = arg(&a, 1, name)?.string()?.to_ascii_lowercase();
            let mode = mode.trim_start_matches("move_").to_string();
            let mut movement = world
                .component_mut::<CharacterMovementComponent>(id)
                .map(std::mem::take)
                .ok_or_else(|| {
                    format!(
                        "SetMovementMode: {} is not a character",
                        world.actor_name(id)
                    )
                })?;
            let result = match mode.as_str() {
                "flying" => {
                    movement.set_flying(id, world, true);
                    Ok(())
                }
                "walking" | "falling" => {
                    movement.set_flying(id, world, false);
                    movement.falling = true;
                    Ok(())
                }
                other => Err(format!(
                    "SetMovementMode: '{other}' is not Flying, Walking or Falling"
                )),
            };
            if let Some(slot) = world.component_mut::<CharacterMovementComponent>(id) {
                *slot = movement;
            }
            result?;
            BpValue::None
        }
        "getmovementmode" => {
            let id = actor(world, 0)?;
            let m = world
                .component::<CharacterMovementComponent>(id)
                .ok_or_else(|| {
                    format!(
                        "GetMovementMode: {} is not a character",
                        world.actor_name(id)
                    )
                })?;
            BpValue::Str(
                if m.flying {
                    "Flying"
                } else if m.swimming {
                    "Swimming"
                } else if m.falling {
                    "Falling"
                } else {
                    "Walking"
                }
                .into(),
            )
        }
        "enableinput" | "disableinput" => {
            // EnableInput(target, PlayerController) / DisableInput.
            let target = actor(world, 0)?;
            let pc = actor(world, 1)?;
            let enable = n == "enableinput";
            let pc = world
                .behavior_mut::<crate::PlayerController>(pc)
                .ok_or_else(|| {
                    format!(
                        "{}: the second argument is not a player controller",
                        if enable {
                            "EnableInput"
                        } else {
                            "DisableInput"
                        }
                    )
                })?;
            pc.input_enabled.retain(|&a| a != target);
            if enable {
                pc.input_enabled.push(target);
            }
            BpValue::None
        }
        "isinputkeydown" => {
            let pc = actor(world, 0)?;
            let key = arg(&a, 1, name)?;
            let key = key.string()?;
            let pc = world
                .behavior::<crate::PlayerController>(pc)
                .ok_or_else(|| {
                    format!(
                        "IsInputKeyDown: {} is not a player controller",
                        world.actor_name(pc)
                    )
                })?;
            BpValue::Bool(pc.input.is_down(key))
        }
        // Behaviour trees and blackboards (AIController's RunBehaviorTree,
        // the blackboard's SetValueAs* and GetValueAs*).
        "runbehaviortree" => {
            let id = actor(world, 0)?;
            let tree_name = arg(&a, 1, name)?.string()?.to_string();
            let tree = world
                .ai
                .tree(&tree_name)
                .ok_or_else(|| format!("{name}: no tree '{tree_name}'"))?;
            crate::bt::run_behavior_tree(world, id, tree, 1)?;
            BpValue::Bool(true)
        }
        "stopbehaviortree" => {
            let id = actor(world, 0)?;
            crate::bt::stop_behavior_tree(world, id);
            BpValue::None
        }
        "setblackboardvalue" | "getblackboardvalue" | "clearblackboardvalue" => {
            use crate::blackboard::{BlackboardComponent, BlackboardKeyType, BlackboardValue};
            let id = actor(world, 0)?;
            let key = arg(&a, 1, name)?.string()?.to_string();
            let bb = world.component::<BlackboardComponent>(id).ok_or_else(|| {
                format!(
                    "{name}: {} has no blackboard (RunBehaviorTree gives one)",
                    world.actor_name(id)
                )
            })?;
            let kind = bb
                .key_type(&key)
                .cloned()
                .ok_or_else(|| format!("{name}: the blackboard has no key '{key}'"))?;
            match n.as_str() {
                "getblackboardvalue" => match bb.value(&key) {
                    Some(BlackboardValue::Bool(b)) => BpValue::Bool(*b),
                    Some(BlackboardValue::Int(i)) => BpValue::Int(i64::from(*i)),
                    Some(BlackboardValue::Float(f)) => BpValue::Float(*f),
                    Some(BlackboardValue::Vector(v)) => v.map_or(BpValue::None, BpValue::Vector),
                    Some(BlackboardValue::Rotator(r)) => r.map_or(BpValue::None, BpValue::Rotator),
                    Some(BlackboardValue::Object(o)) => actor_value(*o),
                    Some(BlackboardValue::Name(s) | BlackboardValue::String(s)) => {
                        BpValue::Str(s.clone())
                    }
                    Some(BlackboardValue::Enum(e)) => match &kind {
                        BlackboardKeyType::Enum(names) => names
                            .get(usize::from(*e))
                            .map_or(BpValue::Int(i64::from(*e)), |n| BpValue::Str(n.clone())),
                        _ => BpValue::Int(i64::from(*e)),
                    },
                    None => BpValue::None,
                },
                "clearblackboardvalue" => {
                    if let Some(bb) = world.component_mut::<BlackboardComponent>(id) {
                        bb.clear_value(&key)?;
                    }
                    BpValue::None
                }
                _ => {
                    let v = arg(&a, 2, name)?;
                    let value = match (&kind, &v) {
                        (BlackboardKeyType::Bool, BpValue::Bool(b)) => BlackboardValue::Bool(*b),
                        (BlackboardKeyType::Int, _) => BlackboardValue::Int(
                            i32::try_from(v.int()?).map_err(|_| format!("{name}: too large"))?,
                        ),
                        (BlackboardKeyType::Float, _) => BlackboardValue::Float(v.number()?),
                        (BlackboardKeyType::Vector, BpValue::None) => BlackboardValue::Vector(None),
                        (BlackboardKeyType::Vector, _) => {
                            BlackboardValue::Vector(Some(v.vector()?))
                        }
                        (BlackboardKeyType::Rotator, BpValue::None) => {
                            BlackboardValue::Rotator(None)
                        }
                        (BlackboardKeyType::Rotator, _) => {
                            BlackboardValue::Rotator(Some(v.rotator()?))
                        }
                        (BlackboardKeyType::Object, BpValue::Actor(o)) => {
                            BlackboardValue::Object(Some(*o))
                        }
                        (BlackboardKeyType::Object, BpValue::None) => BlackboardValue::Object(None),
                        (BlackboardKeyType::Name, _) => BlackboardValue::Name(v.string()?.into()),
                        (BlackboardKeyType::String, _) => {
                            BlackboardValue::String(v.string()?.into())
                        }
                        (BlackboardKeyType::Enum(names), BpValue::Str(s)) => BlackboardValue::Enum(
                            names
                                .iter()
                                .position(|n| n.eq_ignore_ascii_case(s))
                                .and_then(|i| u8::try_from(i).ok())
                                .ok_or_else(|| {
                                    format!("{name}: '{s}' is not a value of '{key}'")
                                })?,
                        ),
                        (BlackboardKeyType::Enum(_), _) => BlackboardValue::Enum(
                            u8::try_from(v.int()?)
                                .map_err(|_| format!("{name}: bad enum value"))?,
                        ),
                        (k, v) => {
                            return Err(format!(
                                "{name}: key '{key}' is {k:?}, not {}",
                                v.type_name()
                            ))
                        }
                    };
                    if let Some(bb) = world.component_mut::<BlackboardComponent>(id) {
                        bb.set_value(&key, value)?;
                    }
                    BpValue::None
                }
            }
        }
        // The gameplay ability system and gameplay tags.
        "applygameplayeffect" => {
            let target = actor(world, 0)?;
            let effect = arg(&a, 1, name)?.string()?.to_string();
            let def = world
                .gas_effects
                .get(&effect.to_ascii_lowercase())
                .cloned()
                .ok_or_else(|| format!("{name}: no effect '{effect}'"))?;
            let source = match a.get(2) {
                Some(BpValue::Actor(s)) => Some(*s),
                _ => Some(me),
            };
            let result = crate::gas::apply_effect(world, target, &def, source);
            BpValue::Bool(!matches!(
                result,
                crate::gas::ApplyResult::NoAbilitySystem
                    | crate::gas::ApplyResult::RequirementsNotMet
                    | crate::gas::ApplyResult::Immune
            ))
        }
        "grantability" => {
            let id = actor(world, 0)?;
            let ability = arg(&a, 1, name)?.string()?.to_string();
            let def = world
                .gas_abilities
                .get(&ability.to_ascii_lowercase())
                .cloned()
                .ok_or_else(|| format!("{name}: no ability '{ability}'"))?;
            if crate::gas::ability_system(world, id).is_none() {
                return Err(format!(
                    "{name}: {} has no ability system (gas init)",
                    world.actor_name(id)
                ));
            }
            crate::abilities::give_ability(world, id, def);
            BpValue::None
        }
        "tryactivateability" => {
            let id = actor(world, 0)?;
            let ability = arg(&a, 1, name)?.string()?.to_string();
            match crate::abilities::find_ability(world, id, &ability) {
                Some(handle) => {
                    BpValue::Bool(crate::abilities::try_activate(world, id, handle).is_ok())
                }
                None => BpValue::Bool(false),
            }
        }
        "tryactivateabilitybytag" => {
            let id = actor(world, 0)?;
            let tags = crate::tags::parse_tag_list(
                arg(&a, 1, name)?.string()?,
                &world.gameplay_tag_registry,
            )?;
            BpValue::Bool(crate::abilities::try_activate_by_tag(world, id, &tags) > 0)
        }
        "getattribute" | "getattributebase" => {
            let id = actor(world, 0)?;
            let attribute = arg(&a, 1, name)?.string()?.to_string();
            let value = crate::gas::ability_system(world, id)
                .and_then(|asc| asc.attribute(&attribute))
                .ok_or_else(|| {
                    format!(
                        "{name}: {} has no attribute '{attribute}'",
                        world.actor_name(id)
                    )
                })?;
            BpValue::Float(if n == "getattribute" {
                value.current
            } else {
                value.base
            })
        }
        "addgameplaytag" | "removegameplaytag" => {
            let id = actor(world, 0)?;
            let tag =
                crate::tags::request(arg(&a, 1, name)?.string()?, &world.gameplay_tag_registry)?;
            if crate::gas::ability_system(world, id).is_none() {
                return Err(format!(
                    "{name}: {} has no ability system (gas init)",
                    world.actor_name(id)
                ));
            }
            crate::gas::add_loose_tag(world, id, tag, n == "addgameplaytag");
            BpValue::None
        }
        "hasmatchinggameplaytag" => {
            let id = actor(world, 0)?;
            let tag =
                crate::tags::request(arg(&a, 1, name)?.string()?, &world.gameplay_tag_registry)?;
            BpValue::Bool(
                crate::gas::ability_system(world, id).is_some_and(|asc| asc.has_matching_tag(&tag)),
            )
        }
        "sendgameplayevent" => {
            let target = actor(world, 0)?;
            let tag =
                crate::tags::request(arg(&a, 1, name)?.string()?, &world.gameplay_tag_registry)?;
            let magnitude = match a.get(2) {
                Some(v) => v.number()?,
                None => 0.0,
            };
            let event = crate::abilities::GameplayEventData {
                tag,
                instigator: Some(me),
                target: Some(target),
                magnitude,
            };
            BpValue::Int(crate::abilities::send_gameplay_event(world, target, event) as i64)
        }
        // Collision channels, on every shape of the actor.
        "setcollisionresponsetochannel"
        | "setcollisionresponsetoallchannels"
        | "setcollisionobjecttype" => {
            let id = actor(world, 0)?;
            let text = arg(&a, 1, name)?.string()?.to_string();
            let response = |t: &str| {
                crate::CollisionResponse::parse(t.trim_start_matches("ECR_"))
                    .ok_or_else(|| format!("{name}: '{t}' is not Ignore, Overlap or Block"))
            };
            let count = match n.as_str() {
                "setcollisionresponsetochannel" => {
                    let channel = crate::collision::Channel::parse(&text)
                        .ok_or_else(|| format!("{name}: unknown channel '{text}'"))?;
                    let r = response(arg(&a, 2, name)?.string()?)?;
                    world.for_each_shape_mut(id, |s| {
                        s.channel_responses.retain(|(c, _)| *c != channel);
                        s.channel_responses.push((channel, r));
                    })
                }
                "setcollisionresponsetoallchannels" => {
                    let r = response(&text)?;
                    world.for_each_shape_mut(id, |s| {
                        s.response = r;
                        s.channel_responses.clear();
                    })
                }
                _ => {
                    let object = crate::gameplay::ObjectType::parse(text.trim_start_matches("ECC_"))
                        .ok_or_else(|| format!("{name}: '{text}' is not WorldStatic, WorldDynamic, PhysicsBody or Pawn"))?;
                    world.for_each_shape_mut(id, |s| s.object_type = Some(object))
                }
            };
            if count == 0 {
                return Err(format!(
                    "{name}: {} has no collision shape",
                    world.actor_name(id)
                ));
            }
            BpValue::None
        }
        "getcollisionresponsetochannel" => {
            let id = actor(world, 0)?;
            let text = arg(&a, 1, name)?.string()?.to_string();
            let channel = crate::collision::Channel::parse(&text)
                .ok_or_else(|| format!("{name}: unknown channel '{text}'"))?;
            let shape = world
                .component::<crate::gameplay::ShapeComponent>(id)
                .ok_or_else(|| {
                    format!("{name}: {} has no collision shape", world.actor_name(id))
                })?;
            let r = shape
                .channel_responses
                .iter()
                .find(|(c, _)| *c == channel)
                .map_or(shape.response, |(_, r)| *r);
            BpValue::Str(r.name().into())
        }
        // Traces and overlaps (UKismetSystemLibrary): they ignore the
        // calling actor, as the nodes' bIgnoreSelf does by default, and any
        // actor or array of actors given last.
        "linetracebychannel"
        | "spheretracebychannel"
        | "multilinetracebychannel"
        | "multispheretracebychannel" => {
            let sphere = n.contains("sphere");
            let start = arg(&a, 0, name)?.vector()?;
            let end = arg(&a, 1, name)?.vector()?;
            let radius = if sphere {
                arg(&a, 2, name)?.number()?
            } else {
                0.0
            };
            let fixed = if sphere { 3 } else { 2 };
            let mut ignore = ignored_actors(
                a[fixed.min(a.len())..]
                    .iter()
                    .find(|v| !matches!(v, BpValue::Str(_))),
            );
            ignore.push(me);
            // An optional trace channel, by name ("Visibility", the default, or "Camera", ...).
            let channel = match a[fixed.min(a.len())..].iter().find_map(|v| match v {
                BpValue::Str(c) => Some(c.clone()),
                _ => None,
            }) {
                Some(c) => crate::collision::Channel::parse(&c)
                    .ok_or_else(|| format!("{name}: unknown channel '{c}'"))?,
                None => crate::collision::Channel::Visibility,
            };
            let query = crate::collision::Querier::Trace(channel);
            if n.starts_with("multi") {
                BpValue::Array(
                    world
                        .sweep_sphere_multi_by(start, end, radius, &ignore, &query)
                        .iter()
                        .map(|(hit, blocking)| {
                            BpValue::Hit(Box::new(BpHit::new(hit, *blocking, start, end, radius)))
                        })
                        .collect(),
                )
            } else {
                world
                    .sweep_sphere_by(start, end, radius, &ignore, &query)
                    .map_or(BpValue::None, |hit| {
                        BpValue::Hit(Box::new(BpHit::new(&hit, true, start, end, radius)))
                    })
            }
        }
        "sphereoverlapactors" => {
            let center = arg(&a, 0, name)?.vector()?;
            let radius = arg(&a, 1, name)?.number()?;
            let class = match a.get(2) {
                Some(BpValue::Str(c)) if !c.is_empty() => Some(c.clone()),
                _ => None,
            };
            let mut ignore = ignored_actors(a.get(3));
            ignore.push(me);
            let of_class = class.map(|c| world.actors_of_class(&c));
            BpValue::Array(
                world
                    .sphere_overlap_actors(center, radius, &ignore)
                    .into_iter()
                    .filter(|id| of_class.as_ref().is_none_or(|ids| ids.contains(id)))
                    .map(BpValue::Actor)
                    .collect(),
            )
        }
        "getactorofclass" => {
            let class = arg(&a, 0, name)?;
            actor_value(world.actors_of_class(class.string()?).first().copied())
        }
        "getallactorsofclass" => {
            let class = arg(&a, 0, name)?;
            BpValue::Array(
                world
                    .actors_of_class(class.string()?)
                    .into_iter()
                    .map(BpValue::Actor)
                    .collect(),
            )
        }
        "getallactorswithtag" => {
            let tag = arg(&a, 0, name)?;
            let tag = tag.string()?;
            BpValue::Array(
                world
                    .actor_ids()
                    .into_iter()
                    .filter(|&id| {
                        world
                            .actor(id)
                            .is_some_and(|x| x.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)))
                    })
                    .map(BpValue::Actor)
                    .collect(),
            )
        }
        "getgametimeinseconds" => BpValue::Float(world.time_seconds()),
        "randomfloat" => BpValue::Float(world.random.fraction()),
        "randomfloatinrange" => {
            want(&a, 2, name)?;
            let (lo, hi) = (a[0].number()?, a[1].number()?);
            BpValue::Float(world.random.range(lo, hi))
        }
        "randomintegerinrange" => {
            want(&a, 2, name)?;
            let (lo, hi) = (a[0].int()?, a[1].int()?);
            if hi < lo {
                BpValue::Int(lo)
            } else {
                let span = u32::try_from(hi - lo + 1)
                    .map_err(|_| "RandomIntegerInRange: range too wide")?;
                BpValue::Int(lo + i64::from(world.random.below(span)))
            }
        }
        "playsound2d" | "playsoundatlocation" => {
            let at = n == "playsoundatlocation";
            let sound = arg(&a, 0, name)?.string()?.to_string();
            let location = if at {
                Some(arg(&a, 1, name)?.vector()?)
            } else {
                None
            };
            let first = usize::from(at) + 1;
            let volume = a.get(first).map_or(Ok(1.0), BpValue::number)?;
            let pitch = a.get(first + 1).map_or(Ok(1.0), BpValue::number)?;
            let frame = world.frame();
            world
                .presentation
                .play(frame, &sound, location, volume, pitch)
                .map_err(|e| format!("{name}: {e}"))?;
            BpValue::None
        }
        // Networking: roles and net mode (Switch Has Authority is
        // `if HasAuthority(self)`).
        "hasauthority" | "getlocalrole" | "getremoterole" | "islocallycontrolled" | "getowner" => {
            use crate::net::{self, NetMode, NetRole};
            let id = match a.first() {
                Some(_) => actor_arg(world, &a, 0, name)?,
                None => me,
            };
            match n.as_str() {
                "hasauthority" => BpValue::Bool(net::has_authority(world, id)),
                "getlocalrole" => BpValue::Str(net::role(world, id).name().to_string()),
                "getremoterole" => BpValue::Str(net::remote_role(world, id).name().to_string()),
                "getowner" => actor_value(net::owner(world, id)),
                _ => BpValue::Bool(match net::net_mode(world) {
                    NetMode::Client => net::role(world, id) == NetRole::AutonomousProxy,
                    NetMode::DedicatedServer => false,
                    NetMode::Standalone => crate::framework::controller_of(world, id)
                        .is_some_and(|c| world.player_controllers().contains(&c)),
                }),
            }
        }
        "setowner" => {
            let id = actor_arg(world, &a, 0, name)?;
            let owner = match a.get(1) {
                Some(BpValue::None) | None => None,
                Some(_) => Some(actor_arg(world, &a, 1, name)?),
            };
            crate::net::set_owner(world, id, owner);
            BpValue::None
        }
        "getnetmode" | "isserver" | "isdedicatedserver" | "isstandalone" => {
            use crate::net::NetMode;
            let mode = crate::net::net_mode(world);
            match n.as_str() {
                "getnetmode" => BpValue::Str(mode.name().to_string()),
                // IsServer is true for a standalone game too, as Unreal's is.
                "isserver" => BpValue::Bool(mode != NetMode::Client),
                "isdedicatedserver" => BpValue::Bool(mode == NetMode::DedicatedServer),
                _ => BpValue::Bool(mode == NetMode::Standalone),
            }
        }
        // Sounds that can be stopped (an audio component): an id for
        // StopSound, FadeOutSound and IsSoundPlaying.
        "spawnsound2d" | "spawnsoundatlocation" => {
            let at = n == "spawnsoundatlocation";
            let sound = arg(&a, 0, name)?.string()?.to_string();
            let location = if at {
                Some(arg(&a, 1, name)?.vector()?)
            } else {
                None
            };
            let first = usize::from(at) + 1;
            let volume = a.get(first).map_or(Ok(1.0), BpValue::number)?;
            let pitch = a.get(first + 1).map_or(Ok(1.0), BpValue::number)?;
            let id = world
                .presentation
                .spawn(&sound, location, volume, pitch)
                .map_err(|e| format!("{name}: {e}"))?;
            BpValue::Int(i64::from(id))
        }
        "stopsound" | "fadeoutsound" | "issoundplaying" => {
            let id = u32::try_from(arg(&a, 0, name)?.int()?).unwrap_or(0);
            BpValue::Bool(match n.as_str() {
                "stopsound" => world.presentation.stop(id),
                "fadeoutsound" => {
                    let seconds = arg(&a, 1, name)?.number()?;
                    world.presentation.fade_out(id, seconds)
                }
                _ => world.presentation.is_playing(id),
            })
        }
        // Images and panels: SetWidgetImage(name, image[, anchor]),
        // SetWidgetPanel(name, "row"|"column"[, anchor]),
        // SetWidgetParent(name, panel|""), SetWidgetSize(name, w, h).
        "setwidgetimage" | "setwidgetpanel" => {
            use crate::presentation::{Anchor, WidgetKind};
            let widget = arg(&a, 0, name)?.string()?.to_string();
            let value = arg(&a, 1, name)?.string()?.to_string();
            let anchor = match a.get(2) {
                Some(v) => Some(Anchor::parse(v.string()?).map_err(|e| format!("{name}: {e}"))?),
                None => None,
            };
            let kind = if n == "setwidgetimage" {
                if !world.presentation.knows_image(&value) {
                    return Err(format!("{name}: no image '{value}' (define it with image)"));
                }
                WidgetKind::Image
            } else {
                WidgetKind::Panel
            };
            let w = world.presentation.widget_mut(&widget, kind, anchor);
            if w.kind != kind {
                return Err(format!("{name}: widget '{widget}' is a {}", w.kind.name()));
            }
            if kind == WidgetKind::Image {
                w.image = Some(value);
            } else {
                w.row = match value.to_ascii_lowercase().as_str() {
                    "row" | "horizontal" => true,
                    "column" | "vertical" => false,
                    _ => return Err(format!("{name}: \"row\" or \"column\", got '{value}'")),
                };
            }
            BpValue::None
        }
        "setwidgetparent" => {
            let widget = arg(&a, 0, name)?.string()?.to_string();
            let panel = arg(&a, 1, name)?.string()?.to_string();
            let panel = (!panel.is_empty()).then_some(panel);
            world
                .presentation
                .set_parent(&widget, panel.as_deref())
                .map_err(|e| format!("{name}: {e}"))?;
            BpValue::None
        }
        "setwidgetsize" => {
            let widget = arg(&a, 0, name)?.string()?.to_string();
            let (x, y) = (arg(&a, 1, name)?.number()?, arg(&a, 2, name)?.number()?);
            let w = world
                .presentation
                .widgets
                .iter_mut()
                .find(|w| w.name == widget)
                .ok_or_else(|| format!("{name}: no widget '{widget}'"))?;
            w.size = Some((x.max(0.0), y.max(0.0)));
            BpValue::None
        }
        // SetWidgetButton(name, text[, anchor]): a button; clicked, this
        // actor's WidgetClicked(Name) runs.
        "setwidgetbutton" => {
            use crate::presentation::{Anchor, WidgetKind};
            let widget = arg(&a, 0, name)?.string()?.to_string();
            let text = arg(&a, 1, name)?.to_text(Some(world));
            let anchor = match a.get(2) {
                Some(v) => Some(Anchor::parse(v.string()?).map_err(|e| format!("{name}: {e}"))?),
                None => None,
            };
            let w = world
                .presentation
                .widget_mut(&widget, WidgetKind::Button, anchor);
            if w.kind != WidgetKind::Button {
                return Err(format!("{name}: widget '{widget}' is not a button"));
            }
            w.text = text;
            w.owner = Some(me);
            BpValue::None
        }
        // SetShowMouseCursor([pc,] show): a menu wants the cursor.
        "setshowmousecursor" => {
            let show = a
                .iter()
                .rev()
                .find_map(|v| match v {
                    BpValue::Bool(b) => Some(*b),
                    _ => None,
                })
                .ok_or_else(|| format!("{name}: expected true or false"))?;
            world.presentation.show_cursor = show;
            BpValue::None
        }
        "setwidgettext" | "setwidgetpercent" => {
            use crate::presentation::{Anchor, WidgetKind};
            let widget = arg(&a, 0, name)?.string()?.to_string();
            let anchor = match a.get(2) {
                Some(v) => Some(Anchor::parse(v.string()?).map_err(|e| format!("{name}: {e}"))?),
                None => None,
            };
            if n == "setwidgettext" {
                let text = arg(&a, 1, name)?.to_text(Some(world));
                world
                    .presentation
                    .widget_mut(&widget, WidgetKind::Text, anchor)
                    .text = text;
            } else {
                let percent = arg(&a, 1, name)?.number()?.clamp(0.0, 1.0);
                world
                    .presentation
                    .widget_mut(&widget, WidgetKind::Bar, anchor)
                    .percent = percent;
            }
            BpValue::None
        }
        "setwidgetcolor" | "setwidgetvisibility" | "removewidget" => {
            let widget = arg(&a, 0, name)?.string()?.to_string();
            if n == "removewidget" {
                return Ok(BpValue::Bool(world.presentation.remove_widget(&widget)));
            }
            let value = arg(&a, 1, name)?;
            let colour = if n == "setwidgetcolor" {
                Some(
                    crate::script::hex_colour(value.string()?)
                        .map_err(|e| format!("{name}: {e}"))?,
                )
            } else {
                None
            };
            let w = world
                .presentation
                .widgets
                .iter_mut()
                .find(|w| w.name == widget)
                .ok_or_else(|| format!("{name}: no widget '{widget}'"))?;
            match colour {
                Some(c) => w.color = Some(c),
                None => w.visible = value.truthy()?,
            }
            BpValue::None
        }
        "printstring" => {
            let text = arg(&a, 0, name)?.to_text(Some(world));
            world.log(text);
            BpValue::None
        }
        "sethudtext" => {
            world.hud = arg(&a, 0, name)?.to_text(Some(world));
            BpValue::None
        }
        "settimerbyfunctionname" => {
            let function = arg(&a, 0, name)?.string()?.to_string();
            let time = arg(&a, 1, name)?.number()?;
            let looping = a.get(2).map_or(Ok(false), BpValue::truthy)?;
            clear_named_timer(world, me, &function);
            let f = function.clone();
            let handle = world.set_timer(Some(me), time, looping, move |w| {
                if let Err(e) = call_on(w, me, &f, Vec::new()) {
                    w.log(format!("ScriptError timer {f}: {e}"));
                }
            });
            world
                .named_timers
                .push((me, function.to_ascii_lowercase(), handle));
            BpValue::None
        }
        "cleartimerbyfunctionname" => {
            let function = arg(&a, 0, name)?.string()?.to_string();
            clear_named_timer(world, me, &function);
            BpValue::None
        }
        _ => return Err(format!("unknown function '{name}'")),
    })
}

fn clear_named_timer(world: &mut World, me: ActorId, function: &str) {
    let key = function.to_ascii_lowercase();
    let mut cleared = Vec::new();
    world.named_timers.retain(|(id, f, h)| {
        let hit = *id == me && *f == key;
        if hit {
            cleared.push(*h);
        }
        !hit
    });
    for h in cleared {
        world.clear_timer(h);
    }
}

fn velocity_of(world: &World, id: ActorId) -> Vector {
    if let Some(m) = world.component::<ProjectileMovementComponent>(id) {
        m.velocity
    } else if let Some(m) = world.component::<CharacterMovementComponent>(id) {
        m.velocity
    } else if let Some(b) = world.component::<RigidBodyComponent>(id) {
        b.velocity
    } else {
        Vector::ZERO
    }
}

// ---------------------------------------------------------------------------
// Conformance: Blueprint library functions by their Unreal names.

/// A number as the conformance recorder writes one: up to six decimals, no
/// trailing zeros, `-0` as `0`.
fn num6(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf" } else { "-inf" }.into();
    }
    let mut s = format!("{f:.6}");
    while s.contains('.') && (s.ends_with('0') || s.ends_with('.')) {
        s.pop();
    }
    if s == "-0" {
        "0".into()
    } else {
        s
    }
}

/// A value as `bpcall` reports it (as the recorder does).
fn call_result(v: &BpValue) -> String {
    match v {
        BpValue::Float(f) => num6(*f),
        BpValue::Int(i) => i.to_string(),
        BpValue::Bool(b) => b.to_string(),
        BpValue::Str(s) => s.clone(),
        BpValue::Vector(v) => format!("(X={},Y={},Z={})", num6(v.x), num6(v.y), num6(v.z)),
        BpValue::Rotator(r) => {
            format!("(P={},Y={},R={})", num6(r.pitch), num6(r.yaw), num6(r.roll))
        }
        other => other.to_text(None),
    }
}

/// How a library function is done in this script language.
enum Via {
    /// An operator on the first two arguments.
    Op(BinOp),
    /// A script built-in, given the first `n` arguments.
    Builtin(&'static str, usize),
    /// The text `+` appends (and `ToString` gives).
    Text,
}

/// `bpcall <Library>.<Function> <arg> ...`: a Blueprint library function,
/// named as Unreal names it, done as the script language does it. Returns
/// the `BPCall <Function> <args> = <result>` event the conformance recorder
/// writes for the real function. Arguments: numbers, `true`/`false`,
/// `x,y,z` for a vector, `pitch,yaw,roll` for a rotator, strings as written
/// (quotes stripped, `~` for a space).
pub(crate) fn library_call(target: &str, tokens: &[&str]) -> Result<String, String> {
    use BinOp::{Add, Div, Eq, Mul, Rem, Sub};
    let function = target
        .split_once('.')
        .map(|(_, f)| f)
        .ok_or("bpcall: expected <Library>.<Function>")?;
    // Parameter types: d double, i int, b bool, s string, v vector, r rotator.
    let (params, via) = match function {
        "Add_IntInt" => ("ii", Via::Op(Add)),
        "Subtract_IntInt" => ("ii", Via::Op(Sub)),
        "Multiply_IntInt" => ("ii", Via::Op(Mul)),
        "Divide_IntInt" => ("ii", Via::Op(Div)),
        "Percent_IntInt" => ("ii", Via::Op(Rem)),
        "Add_DoubleDouble" => ("dd", Via::Op(Add)),
        "Subtract_DoubleDouble" => ("dd", Via::Op(Sub)),
        "Multiply_DoubleDouble" => ("dd", Via::Op(Mul)),
        "Divide_DoubleDouble" => ("dd", Via::Op(Div)),
        "Percent_FloatFloat" => ("dd", Via::Op(Rem)),
        "Add_VectorVector" => ("vv", Via::Op(Add)),
        "Subtract_VectorVector" => ("vv", Via::Op(Sub)),
        "Divide_VectorVector" => ("vv", Via::Op(Div)),
        "Multiply_VectorFloat" => ("vd", Via::Op(Mul)),
        "Divide_VectorFloat" => ("vd", Via::Op(Div)),
        "EqualEqual_VectorVector" => ("vvd", Via::Op(Eq)),
        "EqualEqual_RotatorRotator" => ("rrd", Via::Op(Eq)),
        "Abs" => ("d", Via::Builtin("Abs", 1)),
        "Abs_Int" => ("i", Via::Builtin("Abs", 1)),
        "Min" => ("ii", Via::Builtin("Min", 2)),
        "Max" => ("ii", Via::Builtin("Max", 2)),
        "FMin" => ("dd", Via::Builtin("Min", 2)),
        "FMax" => ("dd", Via::Builtin("Max", 2)),
        "Clamp" => ("iii", Via::Builtin("Clamp", 3)),
        "FClamp" => ("ddd", Via::Builtin("Clamp", 3)),
        "Sqrt" => ("d", Via::Builtin("Sqrt", 1)),
        "Sin" => ("d", Via::Builtin("Sin", 1)),
        "Cos" => ("d", Via::Builtin("Cos", 1)),
        "Tan" => ("d", Via::Builtin("Tan", 1)),
        "DegSin" => ("d", Via::Builtin("DegSin", 1)),
        "DegCos" => ("d", Via::Builtin("DegCos", 1)),
        "FFloor" => ("d", Via::Builtin("Floor", 1)),
        "FCeil" => ("d", Via::Builtin("Ceil", 1)),
        "Round" => ("d", Via::Builtin("Round", 1)),
        "FTrunc" => ("d", Via::Builtin("Truncate", 1)),
        "Lerp" => ("ddd", Via::Builtin("Lerp", 3)),
        "VLerp" => ("vvd", Via::Builtin("Lerp", 3)),
        "VSize" => ("v", Via::Builtin("VectorLength", 1)),
        "Normal" => ("vd", Via::Builtin("Normal", 2)),
        "Dot_VectorVector" => ("vv", Via::Builtin("Dot", 2)),
        "Cross_VectorVector" => ("vv", Via::Builtin("Cross", 2)),
        "Vector_Distance" => ("vv", Via::Builtin("Distance", 2)),
        "GetForwardVector" => ("r", Via::Builtin("GetForwardVector", 1)),
        "FindLookAtRotation" => ("vv", Via::Builtin("FindLookAtRotation", 2)),
        "Conv_IntToDouble" => ("i", Via::Builtin("ToFloat", 1)),
        "Len" => ("s", Via::Builtin("Length", 1)),
        "Contains" => ("ssbb", Via::Builtin("Contains", 3)),
        "Concat_StrStr" => ("ss", Via::Op(Add)),
        "Conv_DoubleToString" => ("d", Via::Text),
        "Conv_IntToString" => ("i", Via::Text),
        "Conv_BoolToString" => ("b", Via::Text),
        "Conv_VectorToString" => ("v", Via::Text),
        "Conv_RotatorToString" => ("r", Via::Text),
        _ => return Err(format!("bpcall: no script equivalent of {function}")),
    };
    if tokens.len() != params.len() {
        return Err(format!(
            "bpcall: {function} takes {} arguments, got {}",
            params.len(),
            tokens.len()
        ));
    }
    let triple = |t: &str| -> Result<Vector, String> {
        Vector::parse(t).ok_or_else(|| format!("bpcall: expected x,y,z, got '{t}'"))
    };
    let mut args = Vec::new();
    for (kind, token) in params.chars().zip(tokens) {
        let bad = || format!("bpcall: bad argument '{token}'");
        args.push(match kind {
            'd' => BpValue::Float(token.parse().map_err(|_| bad())?),
            'i' => BpValue::Int(token.parse().map_err(|_| bad())?),
            'b' => BpValue::Bool(*token == "true"),
            's' => {
                let t = token
                    .strip_prefix('"')
                    .and_then(|t| t.strip_suffix('"'))
                    .unwrap_or(token);
                BpValue::Str(t.replace('~', " "))
            }
            'v' => BpValue::Vector(triple(token)?),
            _ => {
                let v = triple(token)?;
                BpValue::Rotator(Rotator::new(v.x, v.y, v.z))
            }
        });
    }
    let result = match via {
        Via::Op(op) => binary(op, args[0].clone(), args[1].clone(), None),
        Via::Builtin(name, n) => {
            args.truncate(n);
            pure_builtin(name, &args).and_then(|v| v.ok_or_else(|| format!("no built-in {name}")))
        }
        Via::Text => Ok(BpValue::Str(args[0].to_text(None))),
    };
    let result = match result {
        Ok(v) => call_result(&v),
        Err(e) => format!("error {e}"),
    };
    Ok(format!("BPCall {function} {} = {result}", tokens.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expressions_follow_blueprint_types() {
        let types = crate::bp_types::BpTypes::default();
        let e = |s: &str| eval_const(&parse_expr(s).unwrap(), &types).unwrap();
        assert_eq!(e("7 / 2"), BpValue::Int(3));
        assert_eq!(e("7.0 / 2"), BpValue::Float(3.5));
        assert_eq!(e("1 + 2 * 3 - 4"), BpValue::Int(3));
        assert_eq!(e("\"a\" + 1 + 2.5"), BpValue::Str("a12.5".into()));
        assert_eq!(e("not (1 < 2) or 2 >= 2"), BpValue::Bool(true));
        assert_eq!(
            e("Vector(1, 2, 3) * 2 + Vector(0, 0, 1)"),
            BpValue::Vector(Vector::new(2.0, 4.0, 7.0))
        );
        assert_eq!(e("ToString(90.0)"), BpValue::Str("90.0".into()));
        assert_eq!(e("FormatFloat(3.14159, 1)"), BpValue::Str("3.1".into()));
        assert_eq!(e("Length([1, 2, 3])"), BpValue::Int(3));
    }

    #[test]
    fn a_class_parses_its_blocks_and_inherits_its_parents() {
        let lines: Vec<String> = [
            "  defaults radius=25",
            "  var Points = 1",
            "  function Double(x)",
            "    if x > 10",
            "      return x",
            "    elif x < 0",
            "      return 0",
            "    else",
            "      return x * 2",
            "    end",
            "  end",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let base = Arc::new(ScriptClass::parse("class Base : Actor", &lines, |_| None).unwrap());
        assert_eq!(base.vars, vec![("Points".to_string(), BpValue::Int(1))]);
        let child_lines = vec![
            "  var Points = 5".to_string(),
            "  var Extra = 1.5".to_string(),
        ];
        let b = base.clone();
        let child =
            ScriptClass::parse("class Child : Base", &child_lines, move |_| Some(b.clone()))
                .unwrap();
        assert_eq!(child.vars[0].1, BpValue::Int(5));
        assert_eq!(child.vars.len(), 2);
        assert!(child.routine("double").is_some());
        assert_eq!(
            child.defaults,
            vec![("radius".to_string(), "25".to_string())]
        );
        let bad = vec!["  event Tick(".to_string()];
        assert!(ScriptClass::parse("class X", &bad, |_| None).is_err());
    }
}
