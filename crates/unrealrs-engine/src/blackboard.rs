//! Blackboards: `UBlackboardData` (an asset listing typed keys) and
//! `UBlackboardComponent` (one AI's values for them), with observers told when a
//! value changes.
//!
//! Clean-room: from Unreal's public documentation (the Blackboard and Behavior
//! Tree pages, the `UBlackboardComponent` API reference), not its source.
//! Documented and followed here: keys have one of a fixed set of types; a value
//! starts at its type's default (false, 0, an empty name or string, no object, and
//! an invalid vector or rotator, which reads as "not set"); `ClearValue` returns
//! it there; observers of a key are told whenever its value changes, and only
//! then (setting a key to the value it has notifies nobody).

use std::collections::BTreeMap;
use std::rc::Rc;

use unrealrs_core::{Rotator, Vector};

use crate::world::{ActorId, Component, World};

/// A key's type (`UBlackboardKeyType_*`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlackboardKeyType {
    Bool,
    Int,
    Float,
    Vector,
    Rotator,
    /// An actor (`UBlackboardKeyType_Object` with base class `Actor`).
    Object,
    Name,
    String,
    /// An enum, by its value names in order.
    Enum(Vec<String>),
}

impl BlackboardKeyType {
    /// Parses a type as the scene script writes it (`bool`, `int`, `float`,
    /// `vector`, `rotator`, `object` or `actor`, `name`, `string`, or
    /// `enum(A|B|C)`).
    pub fn parse(text: &str) -> Option<Self> {
        let lower = text.to_ascii_lowercase();
        Some(match lower.as_str() {
            "bool" => Self::Bool,
            "int" => Self::Int,
            "float" => Self::Float,
            "vector" => Self::Vector,
            "rotator" => Self::Rotator,
            "object" | "actor" => Self::Object,
            "name" => Self::Name,
            "string" => Self::String,
            _ => {
                let inner = lower.strip_prefix("enum(")?.strip_suffix(')')?;
                let start = text.len() - inner.len() - 1;
                let names: Vec<String> = text[start..text.len() - 1]
                    .split('|')
                    .map(str::to_string)
                    .collect();
                if names.iter().any(String::is_empty) {
                    return None;
                }
                Self::Enum(names)
            }
        })
    }

    /// The value a key of this type starts with and is cleared to.
    pub fn default_value(&self) -> BlackboardValue {
        match self {
            Self::Bool => BlackboardValue::Bool(false),
            Self::Int => BlackboardValue::Int(0),
            Self::Float => BlackboardValue::Float(0.0),
            Self::Vector => BlackboardValue::Vector(None),
            Self::Rotator => BlackboardValue::Rotator(None),
            Self::Object => BlackboardValue::Object(None),
            Self::Name => BlackboardValue::Name(String::new()),
            Self::String => BlackboardValue::String(String::new()),
            Self::Enum(_) => BlackboardValue::Enum(0),
        }
    }
}

/// A key's value. Vectors and rotators are `None` while not set.
#[derive(Clone, Debug, PartialEq)]
pub enum BlackboardValue {
    Bool(bool),
    Int(i32),
    Float(f64),
    Vector(Option<Vector>),
    Rotator(Option<Rotator>),
    Object(Option<ActorId>),
    Name(String),
    String(String),
    Enum(u8),
}

impl BlackboardValue {
    /// Whether the value counts as set (the Blackboard decorator's `Is Set`):
    /// true, a valid vector or rotator, an object, a non-empty name or string,
    /// and any number or enum other than zero.
    pub fn is_set(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Int(i) => *i != 0,
            Self::Float(f) => *f != 0.0,
            Self::Vector(v) => v.is_some(),
            Self::Rotator(r) => r.is_some(),
            Self::Object(o) => o.is_some(),
            Self::Name(s) | Self::String(s) => !s.is_empty(),
            Self::Enum(e) => *e != 0,
        }
    }

    /// The value as a number, for arithmetic comparisons (bools and enums
    /// count as their integer value).
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Bool(b) => Some(f64::from(u8::from(*b))),
            Self::Int(i) => Some(f64::from(*i)),
            Self::Float(f) => Some(*f),
            Self::Enum(e) => Some(f64::from(*e)),
            _ => None,
        }
    }

    /// The value as text, for text comparisons.
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Name(s) | Self::String(s) => Some(s),
            _ => None,
        }
    }

    /// A location: a vector's, or an actor's.
    pub fn location(&self, world: &World) -> Option<Vector> {
        match self {
            Self::Vector(v) => *v,
            Self::Object(Some(id)) if world.is_valid(*id) => Some(world.location(*id)),
            _ => None,
        }
    }

    fn type_matches(&self, key: &BlackboardKeyType) -> bool {
        matches!(
            (self, key),
            (Self::Bool(_), BlackboardKeyType::Bool)
                | (Self::Int(_), BlackboardKeyType::Int)
                | (Self::Float(_), BlackboardKeyType::Float)
                | (Self::Vector(_), BlackboardKeyType::Vector)
                | (Self::Rotator(_), BlackboardKeyType::Rotator)
                | (Self::Object(_), BlackboardKeyType::Object)
                | (Self::Name(_), BlackboardKeyType::Name)
                | (Self::String(_), BlackboardKeyType::String)
                | (Self::Enum(_), BlackboardKeyType::Enum(_))
        )
    }

    /// Script text for the value (`none` when not set).
    pub fn describe(&self, world: &World) -> String {
        match self {
            Self::Bool(b) => b.to_string(),
            Self::Int(i) => i.to_string(),
            Self::Float(f) => format!("{f}"),
            Self::Vector(Some(v)) => format!("{},{},{}", v.x, v.y, v.z),
            Self::Rotator(Some(r)) => format!("{},{},{}", r.pitch, r.yaw, r.roll),
            Self::Object(Some(id)) => world.actor_name(*id),
            Self::Vector(None) | Self::Rotator(None) | Self::Object(None) => "none".into(),
            Self::Name(s) | Self::String(s) => s.clone(),
            Self::Enum(e) => e.to_string(),
        }
    }
}

/// `UBlackboardData`: the keys a blackboard has, in order, optionally after
/// those of a parent asset (`Parent`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlackboardData {
    pub name: String,
    pub keys: Vec<(String, BlackboardKeyType)>,
}

impl BlackboardData {
    /// An asset with `keys`, after its parent's (a key named again in the
    /// child is an error).
    pub fn new(
        name: &str,
        parent: Option<&BlackboardData>,
        keys: Vec<(String, BlackboardKeyType)>,
    ) -> Result<Self, String> {
        let mut all = parent.map(|p| p.keys.clone()).unwrap_or_default();
        for (key, kind) in keys {
            if all.iter().any(|(k, _)| k.eq_ignore_ascii_case(&key)) {
                return Err(format!("blackboard '{name}': key '{key}' given twice"));
            }
            all.push((key, kind));
        }
        Ok(Self {
            name: name.to_string(),
            keys: all,
        })
    }

    /// The index of a key (`GetKeyID`), case-insensitively.
    pub fn key_id(&self, key: &str) -> Option<usize> {
        self.keys
            .iter()
            .position(|(k, _)| k.eq_ignore_ascii_case(key))
    }

    /// Parses `Key:type Key:type ...` (see [`BlackboardKeyType::parse`]).
    pub fn parse_keys(words: &[&str]) -> Result<Vec<(String, BlackboardKeyType)>, String> {
        words
            .iter()
            .map(|w| {
                let (k, t) = w
                    .split_once(':')
                    .ok_or_else(|| format!("blackboard key '{w}': expected Name:type"))?;
                let t = BlackboardKeyType::parse(t)
                    .ok_or_else(|| format!("blackboard key '{k}': unknown type '{t}'"))?;
                Ok((k.to_string(), t))
            })
            .collect()
    }
}

/// An observer of one key: told the key's name and new value.
pub type BlackboardObserver = Box<dyn FnMut(&str, &BlackboardValue)>;

/// A handle to an observer, for [`BlackboardComponent::unregister_observer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ObserverHandle(u64);

/// `UBlackboardComponent`: one AI's values for a blackboard asset's keys.
#[derive(Default)]
pub struct BlackboardComponent {
    asset: Option<Rc<BlackboardData>>,
    values: Vec<BlackboardValue>,
    observers: BTreeMap<ObserverHandle, (usize, BlackboardObserver)>,
    next_observer: u64,
    /// Keys changed since the behaviour tree last looked (by key index).
    changes: Vec<usize>,
}

impl BlackboardComponent {
    /// A blackboard holding `asset`'s keys at their defaults (`InitializeBlackboard`).
    pub fn new(asset: Rc<BlackboardData>) -> Self {
        let values = asset.keys.iter().map(|(_, t)| t.default_value()).collect();
        Self {
            asset: Some(asset),
            values,
            ..Self::default()
        }
    }

    /// The asset the values are for.
    pub fn asset(&self) -> Option<&Rc<BlackboardData>> {
        self.asset.as_ref()
    }

    /// The index of a key.
    pub fn key_id(&self, key: &str) -> Option<usize> {
        self.asset.as_ref()?.key_id(key)
    }

    /// A key's type.
    pub fn key_type(&self, key: &str) -> Option<&BlackboardKeyType> {
        let asset = self.asset.as_ref()?;
        Some(&asset.keys[asset.key_id(key)?].1)
    }

    /// A key's value (`GetValueAs*`).
    pub fn value(&self, key: &str) -> Option<&BlackboardValue> {
        self.values.get(self.key_id(key)?)
    }

    /// A key's value by index.
    pub fn value_by_id(&self, id: usize) -> Option<&BlackboardValue> {
        self.values.get(id)
    }

    /// Sets a key (`SetValueAs*`), telling its observers if the value changed.
    /// Fails if there is no such key or the value is of another type.
    pub fn set_value(&mut self, key: &str, value: BlackboardValue) -> Result<(), String> {
        let id = self
            .key_id(key)
            .ok_or_else(|| format!("blackboard has no key '{key}'"))?;
        let asset = self.asset.as_ref().ok_or("no blackboard asset")?;
        let kind = &asset.keys[id].1;
        if !value.type_matches(kind) {
            return Err(format!("blackboard key '{key}' is {kind:?}, not {value:?}"));
        }
        if let (BlackboardValue::Enum(e), BlackboardKeyType::Enum(names)) = (&value, kind) {
            if usize::from(*e) >= names.len() {
                return Err(format!("blackboard key '{key}': no enum value {e}"));
            }
        }
        if self.values[id] == value {
            return Ok(());
        }
        self.values[id] = value;
        self.notify(id);
        Ok(())
    }

    /// Returns a key to its type's default (`ClearValue`), telling its
    /// observers if that changed it.
    pub fn clear_value(&mut self, key: &str) -> Result<(), String> {
        let id = self
            .key_id(key)
            .ok_or_else(|| format!("blackboard has no key '{key}'"))?;
        let default = self.asset.as_ref().ok_or("no blackboard asset")?.keys[id]
            .1
            .default_value();
        if self.values[id] != default {
            self.values[id] = default;
            self.notify(id);
        }
        Ok(())
    }

    /// Parses script text as a value for `key`: `true`/`false`, a number,
    /// `x,y,z`, an actor's name, an enum value's name or index, or text;
    /// `none` clears a vector, rotator or object.
    pub fn parse_value(
        &self,
        world: &World,
        key: &str,
        text: &str,
    ) -> Result<BlackboardValue, String> {
        let kind = self
            .key_type(key)
            .ok_or_else(|| format!("blackboard has no key '{key}'"))?;
        let bad = || format!("blackboard key '{key}': cannot read '{text}' as {kind:?}");
        let none = text.eq_ignore_ascii_case("none");
        Ok(match kind {
            BlackboardKeyType::Bool => match text {
                "true" => BlackboardValue::Bool(true),
                "false" => BlackboardValue::Bool(false),
                _ => return Err(bad()),
            },
            BlackboardKeyType::Int => BlackboardValue::Int(text.parse().map_err(|_| bad())?),
            BlackboardKeyType::Float => BlackboardValue::Float(text.parse().map_err(|_| bad())?),
            BlackboardKeyType::Vector if none => BlackboardValue::Vector(None),
            BlackboardKeyType::Vector => {
                BlackboardValue::Vector(Some(Vector::parse(text).ok_or_else(bad)?))
            }
            BlackboardKeyType::Rotator if none => BlackboardValue::Rotator(None),
            BlackboardKeyType::Rotator => {
                let v = Vector::parse(text).ok_or_else(bad)?;
                BlackboardValue::Rotator(Some(Rotator::new(v.x, v.y, v.z)))
            }
            BlackboardKeyType::Object if none => BlackboardValue::Object(None),
            BlackboardKeyType::Object => {
                BlackboardValue::Object(Some(world.find_actor(text).ok_or_else(bad)?))
            }
            BlackboardKeyType::Name => BlackboardValue::Name(text.to_string()),
            BlackboardKeyType::String => BlackboardValue::String(text.to_string()),
            BlackboardKeyType::Enum(names) => {
                let index = names
                    .iter()
                    .position(|n| n.eq_ignore_ascii_case(text))
                    .or_else(|| text.parse::<usize>().ok().filter(|&i| i < names.len()))
                    .ok_or_else(bad)?;
                BlackboardValue::Enum(u8::try_from(index).map_err(|_| bad())?)
            }
        })
    }

    /// Calls `observer` whenever `key` changes (`RegisterObserver`).
    pub fn register_observer(
        &mut self,
        key: &str,
        observer: BlackboardObserver,
    ) -> Result<ObserverHandle, String> {
        let id = self
            .key_id(key)
            .ok_or_else(|| format!("blackboard has no key '{key}'"))?;
        let handle = ObserverHandle(self.next_observer);
        self.next_observer += 1;
        self.observers.insert(handle, (id, observer));
        Ok(handle)
    }

    /// Stops an observer (`UnregisterObserver`).
    pub fn unregister_observer(&mut self, handle: ObserverHandle) {
        self.observers.remove(&handle);
    }

    fn notify(&mut self, id: usize) {
        self.changes.push(id);
        let name = self
            .asset
            .as_ref()
            .map_or(String::new(), |a| a.keys[id].0.clone());
        let value = self.values[id].clone();
        for (key, observer) in self.observers.values_mut() {
            if *key == id {
                observer(&name, &value);
            }
        }
    }

    /// The keys changed since the last call, in the order they changed.
    pub(crate) fn take_changes(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.changes)
    }
}

impl Component for BlackboardComponent {
    fn type_name(&self) -> &'static str {
        "BlackboardComponent"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn asset() -> Rc<BlackboardData> {
        let keys = BlackboardData::parse_keys(&[
            "Alert:bool",
            "Count:int",
            "Speed:float",
            "Goal:vector",
            "Target:object",
            "Mode:name",
            "Note:string",
            "State:enum(Idle|Patrol|Chase)",
        ])
        .expect("keys");
        Rc::new(BlackboardData::new("BB", None, keys).expect("asset"))
    }

    #[test]
    fn values_start_at_their_defaults_and_clear_back() {
        let mut bb = BlackboardComponent::new(asset());
        assert_eq!(bb.value("Alert"), Some(&BlackboardValue::Bool(false)));
        assert_eq!(bb.value("goal"), Some(&BlackboardValue::Vector(None)));
        assert!(!bb.value("Target").expect("key").is_set());
        bb.set_value(
            "Goal",
            BlackboardValue::Vector(Some(Vector::new(1.0, 2.0, 3.0))),
        )
        .expect("set");
        assert!(bb.value("Goal").expect("key").is_set());
        bb.clear_value("Goal").expect("clear");
        assert_eq!(bb.value("Goal"), Some(&BlackboardValue::Vector(None)));
        assert!(bb.set_value("Count", BlackboardValue::Float(1.0)).is_err());
        assert!(bb.set_value("Missing", BlackboardValue::Int(1)).is_err());
        assert!(bb.set_value("State", BlackboardValue::Enum(3)).is_err());
    }

    #[test]
    fn observers_hear_only_changes() {
        let mut bb = BlackboardComponent::new(asset());
        let heard = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&heard);
        let handle = bb
            .register_observer(
                "Count",
                Box::new(move |k, v| log.borrow_mut().push(format!("{k}={v:?}"))),
            )
            .expect("observer");
        bb.set_value("Count", BlackboardValue::Int(2)).expect("set");
        bb.set_value("Count", BlackboardValue::Int(2))
            .expect("same");
        bb.set_value("Alert", BlackboardValue::Bool(true))
            .expect("other key");
        bb.clear_value("Count").expect("clear");
        bb.clear_value("Count").expect("clear again");
        bb.unregister_observer(handle);
        bb.set_value("Count", BlackboardValue::Int(5)).expect("set");
        assert_eq!(*heard.borrow(), vec!["Count=Int(2)", "Count=Int(0)"]);
        assert_eq!(bb.take_changes(), vec![1, 0, 1, 1]);
    }

    #[test]
    fn script_values_parse_by_key_type() {
        let mut world = World::new();
        let id = world
            .spawn("Actor", unrealrs_core::Transform::IDENTITY, Some("Thing"))
            .expect("spawn");
        let bb = BlackboardComponent::new(asset());
        let parse = |k: &str, t: &str| bb.parse_value(&world, k, t);
        assert_eq!(parse("State", "chase"), Ok(BlackboardValue::Enum(2)));
        assert_eq!(parse("State", "1"), Ok(BlackboardValue::Enum(1)));
        assert_eq!(
            parse("Target", "Thing"),
            Ok(BlackboardValue::Object(Some(id)))
        );
        assert_eq!(parse("Target", "none"), Ok(BlackboardValue::Object(None)));
        assert_eq!(parse("Speed", "2.5"), Ok(BlackboardValue::Float(2.5)));
        assert!(parse("Alert", "yes").is_err());
        let child = BlackboardData::new(
            "Child",
            Some(&asset()),
            vec![("Extra".into(), BlackboardKeyType::Int)],
        )
        .expect("child");
        assert_eq!(child.key_id("Extra"), Some(8));
        assert!(BlackboardData::new(
            "Bad",
            Some(&asset()),
            vec![("alert".into(), BlackboardKeyType::Int)]
        )
        .is_err());
    }
}
