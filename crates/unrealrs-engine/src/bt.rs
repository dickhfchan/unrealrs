//! Behaviour trees: `UBehaviorTree` assets (composites, decorators, services and
//! tasks) and `UBehaviorTreeComponent`, which runs one on an AI pawn against its
//! blackboard.
//!
//! Clean-room: from Unreal's public documentation (Behavior Tree Overview,
//! Behavior Tree Node Reference: Composites, Decorators, Services, Tasks; the
//! Blackboard page; the `UBTService`/`UBTTaskNode` API reference), not its source.
//! What the documentation says and this follows:
//!
//! - Trees are event driven: they are not evaluated again every frame. The
//!   active branch's services tick at their interval, its task ticks, and
//!   decorators with observer aborts watch the blackboard keys they test.
//! - A Selector runs its children left to right until one succeeds (and then
//!   succeeds); a Sequence until one fails (and then fails). A child whose
//!   decorators do not pass is skipped by a selector and fails a sequence.
//! - A Simple Parallel runs a main task and, beside it, a background branch,
//!   started again whenever it finishes; when the main task ends the
//!   background branch is aborted (finish mode Immediate) or allowed to finish
//!   its current run (Delayed), and the parallel ends with the main task.
//! - Observer aborts: `self` aborts the decorated node's branch when the
//!   condition stops holding; `lower` aborts whatever runs to the right of the
//!   node under the same composite when the condition starts holding, so the
//!   node runs instead; `both` does both. With notify-on-value-change a change
//!   of the key restarts the decorated branch even if the result is the same.
//! - Cooldown locks its node for a time after the node finishes; Loop runs its
//!   node again a number of times (or forever, up to a timeout) while it
//!   succeeds; Time Limit fails its node once it has run that long; Force
//!   Success makes its node succeed; Is At Location tests the pawn's distance
//!   to a blackboard location or actor.
//! - A service ticks every `Interval` ± `RandomDeviation` seconds while its
//!   node is active; the deviation is drawn from a seeded generator here, so
//!   runs repeat exactly (`runtree ... seed=`).
//! - Tasks finish at once or later ("latent"): Move To (the AI move, finishing
//!   with its result and following a changed blackboard goal), Wait (± random
//!   deviation), Wait Blackboard Time, Rotate To Face BB Entry (a gameplay
//!   focus until the pawn faces it within `Precision`), Run Behavior (another
//!   tree as a subtree), Set Key Value, Finish With Result, and tasks written
//!   in Rust ([`BTTask`]), which may finish later from their `tick` or from
//!   [`finish_latent_task`].
//! - When the root finishes the tree starts again from the root.
//!
//! Where the documentation is silent, the timing follows UE 5.8.4
//! (`conformance/unreal/probes/ai_bt.ues`, matched frame for frame), as noted
//! at each rule: one task is executed per tick, the search going on in the
//! tick after a task finishes; a wait of T ends ⌈T / dt⌉ ticks after it
//! starts; a finished root leaves no task active for a tick; a subtree and a
//! parallel's background branch start on the tick after; a blackboard change
//! aborts on the tick after it is seen; time limits and services count the
//! tick their node was entered in, and a service keeps its timer while it is
//! not relevant.

use std::collections::HashMap;
use std::rc::Rc;

use unrealrs_core::Vector;

use crate::ai::{self, AIControllerComponent, FocusPriority, FocusTarget, MoveGoal, MoveRequest};
use crate::blackboard::{BlackboardComponent, BlackboardData, BlackboardValue};
use crate::world::{ActorId, Component, TickGroup, World};

/// What a task or node ended with (`EBTNodeResult`), or that it goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeResult {
    Succeeded,
    Failed,
    InProgress,
}

impl NodeResult {
    fn finished(self) -> Option<bool> {
        match self {
            NodeResult::Succeeded => Some(true),
            NodeResult::Failed => Some(false),
            NodeResult::InProgress => None,
        }
    }
}

/// `EBTFlowAbortMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AbortMode {
    None,
    /// `Self`: abort the node's own branch when the condition stops holding.
    SelfOnly,
    LowerPriority,
    Both,
}

impl AbortMode {
    fn aborts_self(self) -> bool {
        matches!(self, AbortMode::SelfOnly | AbortMode::Both)
    }
    fn aborts_lower(self) -> bool {
        matches!(self, AbortMode::LowerPriority | AbortMode::Both)
    }
}

/// An arithmetic test of a number key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compare {
    Equal,
    NotEqual,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

/// A text test of a name or string key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextTest {
    Equal,
    NotEqual,
    Contains,
    NotContains,
}

/// What the Blackboard decorator asks of its key.
#[derive(Clone, Debug, PartialEq)]
pub enum KeyQuery {
    IsSet,
    IsNotSet,
    Number(Compare, f64),
    Text(TextTest, String),
}

/// A decorator's kind and settings.
#[derive(Clone, Debug, PartialEq)]
pub enum DecoratorKind {
    /// `BTDecorator_Blackboard`; with `on_value_change` (`NotifyObserver` =
    /// `OnValueChange`) any change of the key counts, not just of the result.
    Blackboard {
        key: String,
        query: KeyQuery,
        on_value_change: bool,
    },
    /// `BTDecorator_Cooldown` (`CoolDownTime`, s).
    Cooldown(f64),
    /// `BTDecorator_Loop`: `NumLoops`, or forever (`bInfiniteLoop`) up to
    /// `InfiniteLoopTimeoutTime` (s; 0 or less: no timeout).
    Loop { count: Option<u32>, timeout: f64 },
    /// `BTDecorator_TimeLimit` (s).
    TimeLimit(f64),
    /// `BTDecorator_ForceSuccess`.
    ForceSuccess,
    /// `BTDecorator_IsAtLocation`: within `radius` cm of a blackboard location or actor.
    IsAtLocation { key: String, radius: f64 },
    /// `BTDecorator_CompareBBEntries`: whether two keys hold the same value
    /// (`equal`, Is Equal To) or not (Is Not Equal To). Keys of different
    /// types never hold the same value.
    CompareKeys { a: String, b: String, equal: bool },
}

impl DecoratorKind {
    /// The blackboard keys an observer abort on this decorator watches.
    fn observed_keys(&self) -> Vec<&str> {
        match self {
            DecoratorKind::Blackboard { key, .. } => vec![key.as_str()],
            DecoratorKind::CompareKeys { a, b, .. } => vec![a.as_str(), b.as_str()],
            _ => Vec::new(),
        }
    }
}

/// A decorator on a node.
#[derive(Clone, Debug, PartialEq)]
pub struct Decorator {
    pub kind: DecoratorKind,
    pub abort: AbortMode,
    /// `bInverseCondition`.
    pub inverse: bool,
}

/// What a task or service written in Rust can reach: the world, its pawn and
/// the pawn's blackboard.
pub struct BTContext<'a> {
    pub world: &'a mut World,
    pub pawn: ActorId,
}

impl BTContext<'_> {
    /// The pawn's blackboard.
    pub fn blackboard(&mut self) -> Option<&mut BlackboardComponent> {
        self.world.component_mut::<BlackboardComponent>(self.pawn)
    }

    /// A blackboard value, cloned.
    pub fn value(&self, key: &str) -> Option<BlackboardValue> {
        self.world
            .component::<BlackboardComponent>(self.pawn)?
            .value(key)
            .cloned()
    }

    /// Logs an event in the world's event log.
    pub fn log(&mut self, message: impl Into<String>) {
        self.world.log(message);
    }
}

/// A task written in Rust (`UBTTaskNode`).
pub trait BTTask {
    /// `ExecuteTask`: finish at once, or return `InProgress` and finish later.
    fn execute(&mut self, cx: &mut BTContext) -> NodeResult;
    /// `TickTask`, each frame while in progress.
    fn tick(&mut self, _cx: &mut BTContext, _dt: f64) -> NodeResult {
        NodeResult::InProgress
    }
    /// `AbortTask`: the branch is being aborted.
    fn abort(&mut self, _cx: &mut BTContext) {}
}

/// A service written in Rust (`UBTService`).
pub trait BTService {
    /// `TickNode`, every interval while active; `elapsed` is the time since
    /// the last tick (or since it became active).
    fn tick(&mut self, cx: &mut BTContext, elapsed: f64);
    /// `OnBecomeRelevant`.
    fn become_relevant(&mut self, _cx: &mut BTContext) {}
    /// `OnCeaseRelevant`.
    fn cease_relevant(&mut self, _cx: &mut BTContext) {}
}

/// Makes a fresh instance of a Rust task for each run.
pub type TaskFactory = fn() -> Box<dyn BTTask>;
/// Makes a fresh instance of a Rust service each time it becomes active.
pub type ServiceFactory = fn() -> Box<dyn BTService>;

/// A service's kind.
#[derive(Clone, Debug)]
pub enum ServiceKind {
    /// `BTService_DefaultFocus`: focus on a blackboard actor or location at
    /// `Default` priority while active.
    DefaultFocus {
        key: String,
    },
    /// Logs `ServiceTick <Pawn> <Name>` each tick (the recorder's logging service).
    Log,
    Custom(String, ServiceFactory),
}

/// A service on a node.
#[derive(Clone, Debug)]
pub struct Service {
    pub name: String,
    pub kind: ServiceKind,
    /// s (`Interval`, default 0.5).
    pub interval: f64,
    /// s (`RandomDeviation`, default 0.1).
    pub deviation: f64,
    /// Tick as soon as the node becomes active (`bCallTickOnSearchStart`).
    pub call_on_search_start: bool,
}

/// A task's kind.
#[derive(Clone, Debug)]
pub enum TaskKind {
    /// `BTTask_MoveTo` to a blackboard location or actor.
    MoveTo {
        key: String,
        acceptance: f64,
        allow_strafe: bool,
        allow_partial: bool,
        /// Move again when the key changes (`bObserveBlackboardValue`).
        observe: bool,
    },
    /// `BTTask_Wait` (s).
    Wait {
        time: f64,
        deviation: f64,
    },
    /// `BTTask_WaitBlackboardTime`: a float key's seconds.
    WaitBlackboardTime {
        key: String,
    },
    /// `BTTask_RotateToFaceBBEntry` (`Precision`, degrees).
    RotateToFace {
        key: String,
        precision: f64,
    },
    /// `BTTask_SetKeyValue`: sets a key from script text.
    SetValue {
        key: String,
        value: String,
    },
    /// `BTTask_FinishWithResult`.
    Finish(bool),
    /// Logs `BTLog <Pawn> <Name>` and succeeds (the recorder's logging task).
    Log,
    Custom(String, TaskFactory),
}

/// A node's kind.
#[derive(Clone, Debug)]
pub enum NodeKind {
    Selector,
    Sequence,
    /// `BTComposite_SimpleParallel`; `delayed` is finish mode Delayed.
    Parallel {
        delayed: bool,
    },
    /// `BTTask_RunBehavior`: another tree, run as this node's only child.
    Subtree(String),
    Task(TaskKind),
}

/// One node of a tree.
#[derive(Clone, Debug)]
pub struct BTNode {
    /// `NodeName`: given with `name=`, else the kind and the node's place in
    /// its tree's definition (`Wait3`).
    pub name: String,
    pub kind: NodeKind,
    pub children: Vec<usize>,
    pub decorators: Vec<Decorator>,
    pub services: Vec<Service>,
}

/// `UBehaviorTree`: its nodes, the root first.
#[derive(Clone, Debug)]
pub struct BehaviorTree {
    pub name: String,
    pub blackboard: Option<Rc<BlackboardData>>,
    pub nodes: Vec<BTNode>,
}

/// Named blackboards, trees, and Rust tasks and services, for parsing trees.
#[derive(Default)]
pub struct AILibrary {
    pub blackboards: HashMap<String, Rc<BlackboardData>>,
    pub trees: HashMap<String, Rc<BehaviorTree>>,
    pub tasks: HashMap<String, TaskFactory>,
    pub services: HashMap<String, ServiceFactory>,
}

impl AILibrary {
    /// A blackboard asset by name.
    pub fn blackboard(&self, name: &str) -> Option<Rc<BlackboardData>> {
        self.blackboards.get(&name.to_ascii_lowercase()).cloned()
    }
    /// A tree by name.
    pub fn tree(&self, name: &str) -> Option<Rc<BehaviorTree>> {
        self.trees.get(&name.to_ascii_lowercase()).cloned()
    }
    /// Adds a blackboard asset.
    pub fn add_blackboard(&mut self, data: BlackboardData) {
        self.blackboards
            .insert(data.name.to_ascii_lowercase(), Rc::new(data));
    }
    /// Adds a tree.
    pub fn add_tree(&mut self, tree: BehaviorTree) {
        self.trees
            .insert(tree.name.to_ascii_lowercase(), Rc::new(tree));
    }
    /// Registers a Rust task for `task <name>` in trees.
    pub fn register_task(&mut self, name: &str, factory: TaskFactory) {
        self.tasks.insert(name.to_ascii_lowercase(), factory);
    }
    /// Registers a Rust service for `+service <name>` in trees.
    pub fn register_service(&mut self, name: &str, factory: ServiceFactory) {
        self.services.insert(name.to_ascii_lowercase(), factory);
    }
}

// ---- the text format ------------------------------------------------------

/// The tree text format's reference, as a literal for `concat!`.
#[macro_export]
macro_rules! tree_help {
    () => {
        "      (one node a line, children indented under their composite, then `end`)
      selector | sequence | parallel [finish=immediate|delayed]
      moveto <Key> [acceptance=<cm>] [strafe=] [partial=] [observe=true|false]
      wait <s> [deviation=<s>]      waitbb <Key>      rotate <Key> [precision=<deg>]
      run <Tree>      set <Key> <value>      finish succeeded|failed
      log             task <RustTask>
      any node: [name=<Label>]
      @<decorator> on the line before a node, at its indent:
        @blackboard <Key> isset|notset|==|!=|<|<=|>|>=|contains|notcontains [value]
            [abort=none|self|lower|both] [notify=result|value] [inverse=true]
        @cooldown <s> [abort=..]   @loop <n>|forever [timeout=<s>]   @timelimit <s>
        @forcesuccess              @atlocation <Key> [radius=<cm>] [inverse=true]
        @compare <KeyA> ==|!= <KeyB> [abort=..] [inverse=true]   Compare BBEntries
      +<service> likewise, [interval=<s>] [deviation=<s>] [onstart=true] [name=]:
        +focus <Key>     +log     +service <RustService>
"
    };
}

/// The tree text format's reference.
pub const TREE_HELP: &str = tree_help!();

fn kind_label(kind: &NodeKind) -> String {
    match kind {
        NodeKind::Selector => "Selector".into(),
        NodeKind::Sequence => "Sequence".into(),
        NodeKind::Parallel { .. } => "Parallel".into(),
        NodeKind::Subtree(_) => "RunBehavior".into(),
        NodeKind::Task(t) => match t {
            TaskKind::MoveTo { .. } => "MoveTo".into(),
            TaskKind::Wait { .. } => "Wait".into(),
            TaskKind::WaitBlackboardTime { .. } => "WaitBlackboardTime".into(),
            TaskKind::RotateToFace { .. } => "RotateToFaceBBEntry".into(),
            TaskKind::SetValue { .. } => "SetValue".into(),
            TaskKind::Finish(_) => "FinishWithResult".into(),
            TaskKind::Log => "Log".into(),
            TaskKind::Custom(name, _) => name.clone(),
        },
    }
}

struct Words<'a> {
    positional: Vec<&'a str>,
    pairs: Vec<(&'a str, &'a str)>,
}

fn words(text: &str) -> Words<'_> {
    let mut w = Words {
        positional: Vec::new(),
        pairs: Vec::new(),
    };
    for word in text.split_whitespace() {
        // Comparison operators contain '=' but are positional.
        match word.split_once('=') {
            Some((k, v)) if !k.is_empty() && !v.is_empty() && !k.contains(['<', '>', '!']) => {
                w.pairs.push((k, v));
            }
            _ => w.positional.push(word),
        }
    }
    w
}

fn num(key: &str, value: &str) -> Result<f64, String> {
    value
        .parse::<f64>()
        .ok()
        .filter(|f| f.is_finite())
        .ok_or_else(|| format!("{key}: expected a number, got '{value}'"))
}

fn boolean(key: &str, value: &str) -> Result<bool, String> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("{key}: expected true or false, got '{value}'")),
    }
}

fn abort_mode(value: &str) -> Result<AbortMode, String> {
    Ok(match value {
        "none" => AbortMode::None,
        "self" => AbortMode::SelfOnly,
        "lower" | "lowerpriority" => AbortMode::LowerPriority,
        "both" => AbortMode::Both,
        _ => {
            return Err(format!(
                "abort: expected none, self, lower or both, got '{value}'"
            ))
        }
    })
}

fn parse_decorator(text: &str) -> Result<Decorator, String> {
    let w = words(text);
    let (kind_word, rest) = w
        .positional
        .split_first()
        .ok_or("decorator: missing kind")?;
    let mut abort = AbortMode::None;
    let mut inverse = false;
    let mut on_value_change = false;
    let mut radius = 0.0;
    let mut timeout = 0.0;
    for &(k, v) in &w.pairs {
        match k {
            "abort" => abort = abort_mode(v)?,
            "inverse" => inverse = boolean(k, v)?,
            "notify" => {
                on_value_change = match v {
                    "result" => false,
                    "value" => true,
                    _ => return Err(format!("notify: expected result or value, got '{v}'")),
                }
            }
            "radius" => radius = num(k, v)?,
            "timeout" => timeout = num(k, v)?,
            _ => return Err(format!("decorator: unknown option '{k}'")),
        }
    }
    let one = |what: &str| -> Result<&str, String> {
        match rest {
            [x] => Ok(x),
            _ => Err(format!("@{kind_word}: expected {what}")),
        }
    };
    let kind = match kind_word.to_ascii_lowercase().as_str() {
        "blackboard" => {
            let (key, op, value) = match rest {
                [key, op] => (*key, *op, None),
                [key, op, value] => (*key, *op, Some(*value)),
                _ => return Err("@blackboard: expected <Key> <test> [value]".into()),
            };
            let number = |c| -> Result<KeyQuery, String> {
                Ok(KeyQuery::Number(
                    c,
                    num(
                        "@blackboard",
                        value.ok_or("@blackboard: test needs a value")?,
                    )?,
                ))
            };
            let query = match op {
                "isset" => KeyQuery::IsSet,
                "notset" => KeyQuery::IsNotSet,
                "==" => match value.map(|v| v.parse::<f64>()) {
                    Some(Ok(_)) => number(Compare::Equal)?,
                    _ => KeyQuery::Text(TextTest::Equal, value.unwrap_or("").to_string()),
                },
                "!=" => match value.map(|v| v.parse::<f64>()) {
                    Some(Ok(_)) => number(Compare::NotEqual)?,
                    _ => KeyQuery::Text(TextTest::NotEqual, value.unwrap_or("").to_string()),
                },
                "<" => number(Compare::Less)?,
                "<=" => number(Compare::LessOrEqual)?,
                ">" => number(Compare::Greater)?,
                ">=" => number(Compare::GreaterOrEqual)?,
                "contains" => KeyQuery::Text(TextTest::Contains, value.unwrap_or("").into()),
                "notcontains" => KeyQuery::Text(TextTest::NotContains, value.unwrap_or("").into()),
                _ => return Err(format!("@blackboard: unknown test '{op}'")),
            };
            DecoratorKind::Blackboard {
                key: key.to_string(),
                query,
                on_value_change,
            }
        }
        "cooldown" => DecoratorKind::Cooldown(num("@cooldown", one("a time")?)?),
        "loop" => {
            let n = one("a count or forever")?;
            let count = if n == "forever" {
                None
            } else {
                Some(
                    n.parse::<u32>()
                        .map_err(|_| format!("@loop: expected a count, got '{n}'"))?,
                )
            };
            DecoratorKind::Loop { count, timeout }
        }
        "timelimit" => DecoratorKind::TimeLimit(num("@timelimit", one("a time")?)?),
        "forcesuccess" if rest.is_empty() => DecoratorKind::ForceSuccess,
        "compare" => match rest {
            [a, op @ ("==" | "!="), b] => DecoratorKind::CompareKeys {
                a: a.to_string(),
                b: b.to_string(),
                equal: *op == "==",
            },
            _ => return Err("@compare: expected <KeyA> ==|!= <KeyB>".into()),
        },
        "atlocation" => DecoratorKind::IsAtLocation {
            key: one("a key")?.to_string(),
            radius,
        },
        _ => return Err(format!("unknown decorator '@{kind_word}'")),
    };
    Ok(Decorator {
        kind,
        abort,
        inverse,
    })
}

fn parse_service(text: &str, lib: &AILibrary) -> Result<Service, String> {
    let w = words(text);
    let (kind_word, rest) = w.positional.split_first().ok_or("service: missing kind")?;
    let mut service = Service {
        name: String::new(),
        kind: ServiceKind::Log,
        interval: 0.5,
        deviation: 0.1,
        call_on_search_start: false,
    };
    for &(k, v) in &w.pairs {
        match k {
            "interval" => service.interval = num(k, v)?,
            "deviation" => service.deviation = num(k, v)?,
            "onstart" => service.call_on_search_start = boolean(k, v)?,
            "name" => service.name = v.to_string(),
            _ => return Err(format!("service: unknown option '{k}'")),
        }
    }
    if service.interval <= 0.0 || service.deviation < 0.0 {
        return Err("service: interval must be positive and deviation not negative".into());
    }
    let (kind, label) = match (kind_word.to_ascii_lowercase().as_str(), rest) {
        ("focus", [key]) => (
            ServiceKind::DefaultFocus {
                key: key.to_string(),
            },
            "DefaultFocus".to_string(),
        ),
        ("log", []) => (ServiceKind::Log, "Log".to_string()),
        ("service", [name]) => {
            let factory = lib
                .services
                .get(&name.to_ascii_lowercase())
                .ok_or_else(|| format!("no Rust service '{name}' is registered"))?;
            (
                ServiceKind::Custom(name.to_string(), *factory),
                name.to_string(),
            )
        }
        _ => return Err(format!("bad service '+{text}'")),
    };
    service.kind = kind;
    if service.name.is_empty() {
        service.name = label;
    }
    Ok(service)
}

fn parse_node(text: &str, lib: &AILibrary) -> Result<(NodeKind, Option<String>), String> {
    let w = words(text);
    let (kind_word, rest) = w.positional.split_first().ok_or("missing node")?;
    let mut name = None;
    let mut acceptance = -1.0;
    let mut strafe = false;
    let mut partial = true;
    let mut observe = true;
    let mut deviation = 0.0;
    let mut precision = 10.0;
    let mut delayed = false;
    for &(k, v) in &w.pairs {
        match k {
            "name" => name = Some(v.to_string()),
            "acceptance" => acceptance = num(k, v)?,
            "strafe" => strafe = boolean(k, v)?,
            "partial" => partial = boolean(k, v)?,
            "observe" => observe = boolean(k, v)?,
            "deviation" => deviation = num(k, v)?,
            "precision" => precision = num(k, v)?,
            "finish" => {
                delayed = match v {
                    "immediate" => false,
                    "delayed" => true,
                    _ => return Err(format!("finish: expected immediate or delayed, got '{v}'")),
                }
            }
            _ => return Err(format!("{kind_word}: unknown option '{k}'")),
        }
    }
    let task = |t| Ok(NodeKind::Task(t));
    let kind: Result<NodeKind, String> = match (kind_word.to_ascii_lowercase().as_str(), rest) {
        ("selector", []) => Ok(NodeKind::Selector),
        ("sequence", []) => Ok(NodeKind::Sequence),
        ("parallel", []) => Ok(NodeKind::Parallel { delayed }),
        ("moveto", [key]) => task(TaskKind::MoveTo {
            key: key.to_string(),
            acceptance,
            allow_strafe: strafe,
            allow_partial: partial,
            observe,
        }),
        ("wait", [time]) => task(TaskKind::Wait {
            time: num("wait", time)?,
            deviation,
        }),
        ("waitbb", [key]) => task(TaskKind::WaitBlackboardTime {
            key: key.to_string(),
        }),
        ("rotate", [key]) => task(TaskKind::RotateToFace {
            key: key.to_string(),
            precision,
        }),
        ("run", [tree]) => {
            if lib.tree(tree).is_none() {
                return Err(format!("run: no tree '{tree}' (define it first)"));
            }
            Ok(NodeKind::Subtree(tree.to_string()))
        }
        ("set", [key, value]) => task(TaskKind::SetValue {
            key: key.to_string(),
            value: value.to_string(),
        }),
        ("finish", [r]) => match *r {
            "succeeded" => task(TaskKind::Finish(true)),
            "failed" => task(TaskKind::Finish(false)),
            _ => Err(format!("finish: expected succeeded or failed, got '{r}'")),
        },
        ("log", []) => task(TaskKind::Log),
        ("task", [custom]) => {
            let factory = lib
                .tasks
                .get(&custom.to_ascii_lowercase())
                .ok_or_else(|| format!("no Rust task '{custom}' is registered"))?;
            task(TaskKind::Custom(custom.to_string(), *factory))
        }
        _ => Err(format!("bad node '{text}'")),
    };
    Ok((kind?, name))
}

impl BehaviorTree {
    /// Parses a tree in the text format ([`TREE_HELP`]): `lines` are those
    /// between `tree <Name>` and `end`. Subtrees (`run <Tree>`), blackboards
    /// and Rust nodes are looked up in `lib`.
    pub fn parse(
        name: &str,
        blackboard: Option<Rc<BlackboardData>>,
        lines: &[String],
        lib: &AILibrary,
    ) -> Result<Self, String> {
        let mut nodes: Vec<BTNode> = Vec::new();
        // The open nodes: (indent, node index).
        let mut open: Vec<(usize, usize)> = Vec::new();
        let mut pending: Option<(usize, Vec<Decorator>, Vec<Service>)> = None;
        for (n, raw) in lines.iter().enumerate() {
            let at = |e: String| format!("tree '{name}' line {}: {e}", n + 1);
            let text = raw.split('#').next().unwrap_or("");
            if text.trim().is_empty() {
                continue;
            }
            let indent = text
                .chars()
                .take_while(|c| c.is_whitespace())
                .map(|c| if c == '\t' { 4 } else { 1 })
                .sum::<usize>();
            let body = text.trim();
            if let Some((i, _, _)) = &pending {
                if *i != indent {
                    return Err(at(
                        "a decorator or service must be followed by its node, at the same indent"
                            .into(),
                    ));
                }
            }
            if let Some(d) = body.strip_prefix('@') {
                let d = parse_decorator(d).map_err(at)?;
                pending
                    .get_or_insert((indent, Vec::new(), Vec::new()))
                    .1
                    .push(d);
                continue;
            }
            if let Some(s) = body.strip_prefix('+') {
                let s = parse_service(s, lib).map_err(at)?;
                pending
                    .get_or_insert((indent, Vec::new(), Vec::new()))
                    .2
                    .push(s);
                continue;
            }
            let (kind, label) = parse_node(body, lib).map_err(at)?;
            while open.last().is_some_and(|&(i, _)| i >= indent) {
                open.pop();
            }
            let index = nodes.len();
            match open.last() {
                Some(&(_, parent)) => {
                    let p = &nodes[parent];
                    let full = match p.kind {
                        NodeKind::Selector | NodeKind::Sequence => false,
                        NodeKind::Parallel { .. } => p.children.len() >= 2,
                        _ => true,
                    };
                    if full {
                        return Err(at(format!(
                            "'{}' cannot have {} child",
                            p.name,
                            if p.children.is_empty() {
                                "a"
                            } else {
                                "another"
                            }
                        )));
                    }
                    if matches!(p.kind, NodeKind::Parallel { .. })
                        && p.children.is_empty()
                        && !matches!(kind, NodeKind::Task(_))
                    {
                        return Err(at(
                            "a parallel's first child (its main task) must be a task".into(),
                        ));
                    }
                    nodes[parent].children.push(index);
                }
                None if index > 0 => return Err(at("a tree has one root".into())),
                None => {
                    if matches!(kind, NodeKind::Task(_)) {
                        return Err(at("the root must be a composite".into()));
                    }
                }
            }
            let (decorators, services) = pending
                .take()
                .map_or((Vec::new(), Vec::new()), |(_, d, s)| (d, s));
            if index == 0 && !decorators.is_empty() {
                return Err(at("the root cannot have decorators".into()));
            }
            let name = label.unwrap_or_else(|| format!("{}{index}", kind_label(&kind)));
            nodes.push(BTNode {
                name,
                kind,
                children: Vec::new(),
                decorators,
                services,
            });
            open.push((indent, index));
        }
        if pending.is_some() {
            return Err(format!("tree '{name}': a decorator or service has no node"));
        }
        if nodes.is_empty() {
            return Err(format!("tree '{name}' has no nodes"));
        }
        for node in &nodes {
            let composite = matches!(
                node.kind,
                NodeKind::Selector | NodeKind::Sequence | NodeKind::Parallel { .. }
            );
            if composite && node.children.is_empty() {
                return Err(format!("tree '{name}': '{}' has no children", node.name));
            }
        }
        let mut tree = BehaviorTree {
            name: name.to_string(),
            blackboard,
            nodes,
        };
        tree.inline_subtrees(lib)?;
        Ok(tree)
    }

    /// Copies each `run <Tree>`'s tree in as the node's child.
    fn inline_subtrees(&mut self, lib: &AILibrary) -> Result<(), String> {
        for index in 0..self.nodes.len() {
            let NodeKind::Subtree(other) = &self.nodes[index].kind else {
                continue;
            };
            if !self.nodes[index].children.is_empty() {
                continue;
            }
            let sub = lib
                .tree(other)
                .ok_or_else(|| format!("no tree '{other}'"))?;
            let base = self.nodes.len();
            for node in &sub.nodes {
                let mut copy = node.clone();
                for c in &mut copy.children {
                    *c += base;
                }
                self.nodes.push(copy);
            }
            self.nodes[index].children.push(base);
        }
        Ok(())
    }

    /// The root node's index.
    pub const ROOT: usize = 0;
}

// ---- running a tree -------------------------------------------------------

enum TaskRun {
    Wait(f64),
    Move { id: u64, goal: BlackboardValue },
    Rotate,
    Custom(Box<dyn BTTask>),
}

struct ServiceRun {
    since: f64,
    custom: Option<Box<dyn BTService>>,
}

struct Frame {
    node: usize,
    /// The child running, for composites.
    child: usize,
    /// When the tick that entered it began (time limits count from there).
    entered: f64,
    /// The tick in which a task was executed (it is first ticked on the next).
    executed_at: u64,
    loops: u32,
    first_entered: f64,
    services: Vec<ServiceRun>,
    task: Option<TaskRun>,
    background: Option<Box<Flow>>,
    main_result: Option<bool>,
}

/// One line of execution: the main tree, or a parallel's background branch.
struct Flow {
    root: usize,
    main: bool,
    stack: Vec<Frame>,
    /// Start again when finished (the tree's root; a background branch until
    /// its parallel's main task ends).
    looping: bool,
    done: Option<bool>,
    /// What the flow does next, and from which tick: a search goes on in the
    /// tick after a task finishes (UE 5.8.4 runs one task per tick, as seen
    /// in `ai_bt.ues`).
    pending: Option<(u64, Step)>,
}

impl Flow {
    fn new(root: usize, main: bool, from: u64) -> Self {
        Self {
            root,
            main,
            stack: Vec::new(),
            looping: true,
            done: None,
            pending: Some((from, Step::Restart)),
        }
    }
}

enum Step {
    Restart,
    Enter { node: usize, loops: u32, first: f64 },
    Pick(usize),
    Done(bool),
}

/// The most steps one search may take, against loops of instant nodes.
const MAX_STEPS: usize = 10_000;

struct Exec<'a> {
    tree: &'a BehaviorTree,
    world: &'a mut World,
    pawn: ActorId,
    /// The tick's number, its end time and its length.
    tick: u64,
    time: f64,
    dt: f64,
    rng: &'a mut u64,
    cooldowns: &'a mut HashMap<(usize, usize), f64>,
    /// Time to each service's next tick, by (node, service), kept while it is
    /// not relevant (`bRestartTimerOnEachActivation` false).
    service_left: &'a mut HashMap<(usize, usize), f64>,
    /// The task last executed (`GetActiveNode`).
    last_task: &'a mut Option<usize>,
}

/// A uniform number in `[-1, 1)` from an xorshift64* generator.
fn signed_unit(state: &mut u64) -> f64 {
    let mut x = *state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    *state = x;
    let r = x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11;
    (r as f64 / (1u64 << 53) as f64) * 2.0 - 1.0
}

fn compare(c: Compare, a: f64, b: f64) -> bool {
    match c {
        Compare::Equal => a == b,
        Compare::NotEqual => a != b,
        Compare::Less => a < b,
        Compare::LessOrEqual => a <= b,
        Compare::Greater => a > b,
        Compare::GreaterOrEqual => a >= b,
    }
}

impl Exec<'_> {
    fn cx(&mut self) -> BTContext<'_> {
        BTContext {
            world: self.world,
            pawn: self.pawn,
        }
    }

    fn value(&self, key: &str) -> Option<BlackboardValue> {
        self.world
            .component::<BlackboardComponent>(self.pawn)?
            .value(key)
            .cloned()
    }

    fn random(&mut self, deviation: f64) -> f64 {
        if deviation > 0.0 {
            signed_unit(self.rng) * deviation
        } else {
            0.0
        }
    }

    fn decorator_ok(&self, node: usize, index: usize) -> bool {
        let d = &self.tree.nodes[node].decorators[index];
        let raw = match &d.kind {
            DecoratorKind::Blackboard { key, query, .. } => {
                let Some(v) = self.value(key) else {
                    return false;
                };
                match query {
                    KeyQuery::IsSet => v.is_set(),
                    KeyQuery::IsNotSet => !v.is_set(),
                    KeyQuery::Number(c, x) => v.as_number().is_some_and(|n| compare(*c, n, *x)),
                    KeyQuery::Text(t, s) => v.as_text().is_some_and(|text| match t {
                        TextTest::Equal => text == s,
                        TextTest::NotEqual => text != s,
                        TextTest::Contains => text.contains(s.as_str()),
                        TextTest::NotContains => !text.contains(s.as_str()),
                    }),
                }
            }
            DecoratorKind::Cooldown(_) => self
                .cooldowns
                .get(&(node, index))
                .is_none_or(|&until| self.time >= until - 1e-9),
            DecoratorKind::IsAtLocation { key, radius } => {
                match self.value(key).and_then(|v| v.location(self.world)) {
                    Some(goal) => Vector::dist(self.world.location(self.pawn), goal) <= *radius,
                    None => false,
                }
            }
            DecoratorKind::CompareKeys { a, b, equal } => {
                let same = match (self.value(a), self.value(b)) {
                    (Some(x), Some(y)) => x == y,
                    _ => false,
                };
                same == *equal
            }
            DecoratorKind::Loop { .. }
            | DecoratorKind::TimeLimit(_)
            | DecoratorKind::ForceSuccess => return true,
        };
        raw != d.inverse
    }

    /// Whether all of a node's decorators let it run.
    fn condition(&self, node: usize) -> bool {
        (0..self.tree.nodes[node].decorators.len()).all(|i| self.decorator_ok(node, i))
    }

    fn log_name(&self, node: usize) -> String {
        self.tree.nodes[node].name.clone()
    }

    /// The child to run next under the top frame, from `start`.
    fn pick(&mut self, flow: &mut Flow, start: usize) -> Step {
        let Some(top) = flow.stack.last() else {
            return Step::Done(false);
        };
        let node = &self.tree.nodes[top.node];
        let sequence = !matches!(node.kind, NodeKind::Selector);
        for i in start..node.children.len() {
            let child = node.children[i];
            if self.condition(child) {
                if let Some(top) = flow.stack.last_mut() {
                    top.child = i;
                }
                return Step::Enter {
                    node: child,
                    loops: 0,
                    first: self.time,
                };
            }
            if sequence {
                return Step::Done(false);
            }
        }
        // A selector none of whose children succeeded fails; a sequence all of
        // whose children succeeded succeeds.
        Step::Done(sequence)
    }

    fn start_services(&mut self, node: usize) -> Vec<ServiceRun> {
        let services = self.tree.nodes[node].services.clone();
        let mut runs = Vec::new();
        for (i, s) in services.into_iter().enumerate() {
            let mut custom = match s.kind {
                ServiceKind::Custom(_, factory) => Some(factory()),
                _ => None,
            };
            if let Some(c) = custom.as_mut() {
                c.become_relevant(&mut self.cx());
            }
            // The tick a service becomes relevant in counts toward its interval
            // (fitted to `ai_bt.ues`: an interval of 16.2 frames first ticks
            // 16 frames after the search, and a timer kept from before is
            // finished one frame early).
            let left = match self.service_left.get(&(node, i)) {
                Some(&left) => left,
                None => s.interval + self.random(s.deviation),
            };
            self.service_left.insert((node, i), left - self.dt);
            let mut run = ServiceRun { since: 0.0, custom };
            if s.call_on_search_start {
                self.tick_service(&s, &mut run);
            }
            runs.push(run);
        }
        runs
    }

    fn tick_service(&mut self, s: &Service, run: &mut ServiceRun) {
        let elapsed = run.since;
        run.since = 0.0;
        match &s.kind {
            ServiceKind::DefaultFocus { key } => {
                let target = match self.value(key) {
                    Some(BlackboardValue::Object(Some(id))) => Some(FocusTarget::Actor(id)),
                    Some(BlackboardValue::Vector(Some(p))) => Some(FocusTarget::Point(p)),
                    _ => None,
                };
                let _ = match target {
                    Some(t) => ai::set_focus(self.world, self.pawn, t, FocusPriority::Default),
                    None => ai::clear_focus(self.world, self.pawn, FocusPriority::Default),
                };
            }
            ServiceKind::Log => {
                let pawn = self.world.actor_name(self.pawn);
                self.world.log(format!("ServiceTick {pawn} {}", s.name));
            }
            ServiceKind::Custom(..) => {
                if let Some(c) = run.custom.as_mut() {
                    c.tick(
                        &mut BTContext {
                            world: self.world,
                            pawn: self.pawn,
                        },
                        elapsed,
                    );
                }
            }
        }
    }

    /// A node stops being active: its cooldowns start and its services stop.
    fn deactivate(&mut self, frame: &mut Frame) {
        let node = &self.tree.nodes[frame.node];
        for (i, d) in node.decorators.iter().enumerate() {
            if let DecoratorKind::Cooldown(t) = d.kind {
                self.cooldowns.insert((frame.node, i), self.time + t);
            }
        }
        for (s, run) in node.services.iter().zip(frame.services.iter_mut()) {
            if let ServiceKind::DefaultFocus { .. } = s.kind {
                let _ = ai::clear_focus(self.world, self.pawn, FocusPriority::Default);
            }
            if let Some(c) = run.custom.as_mut() {
                c.cease_relevant(&mut BTContext {
                    world: self.world,
                    pawn: self.pawn,
                });
            }
        }
    }

    fn abort_task(&mut self, task: TaskRun) {
        match task {
            TaskRun::Move { .. } => ai::stop_movement(self.world, self.pawn),
            TaskRun::Rotate => {
                let _ = ai::clear_focus(self.world, self.pawn, FocusPriority::Gameplay);
            }
            TaskRun::Custom(mut t) => t.abort(&mut self.cx()),
            TaskRun::Wait(_) => {}
        }
    }

    /// Aborts every frame deeper than `depth`, deepest first.
    fn abort_to(&mut self, flow: &mut Flow, depth: usize) {
        while flow.stack.len() > depth {
            let Some(mut frame) = flow.stack.pop() else {
                break;
            };
            if let Some(task) = frame.task.take() {
                self.abort_task(task);
            }
            if let Some(mut bg) = frame.background.take() {
                self.abort_to(&mut bg, 0);
            }
            self.deactivate(&mut frame);
        }
    }

    /// Runs a task's `ExecuteTask`: its result, and what it keeps while in progress.
    fn execute(&mut self, node: usize) -> (NodeResult, Option<TaskRun>) {
        let NodeKind::Task(kind) = self.tree.nodes[node].kind.clone() else {
            return (NodeResult::Failed, None);
        };
        match kind {
            TaskKind::Wait { time, deviation } => {
                let t = time + self.random(deviation);
                if t <= 0.0 {
                    (NodeResult::Succeeded, None)
                } else {
                    (NodeResult::InProgress, Some(TaskRun::Wait(t)))
                }
            }
            TaskKind::WaitBlackboardTime { key } => match self.value(&key) {
                Some(BlackboardValue::Float(t)) if t > 0.0 => {
                    (NodeResult::InProgress, Some(TaskRun::Wait(t)))
                }
                Some(BlackboardValue::Float(_)) => (NodeResult::Succeeded, None),
                _ => (NodeResult::Failed, None),
            },
            TaskKind::MoveTo {
                key,
                acceptance,
                allow_strafe,
                allow_partial,
                ..
            } => {
                let Some(goal) = self.value(&key) else {
                    return (NodeResult::Failed, None);
                };
                match self.request_move(&goal, acceptance, allow_strafe, allow_partial) {
                    Some(Ok(id)) => (NodeResult::InProgress, Some(TaskRun::Move { id, goal })),
                    Some(Err(done)) => (done, None),
                    None => (NodeResult::Failed, None),
                }
            }
            TaskKind::RotateToFace { key, precision } => {
                let target = match self.value(&key) {
                    Some(BlackboardValue::Object(Some(id))) if self.world.is_valid(id) => {
                        FocusTarget::Actor(id)
                    }
                    Some(BlackboardValue::Vector(Some(p))) => FocusTarget::Point(p),
                    _ => return (NodeResult::Failed, None),
                };
                if self.facing(target, precision) {
                    return (NodeResult::Succeeded, None);
                }
                let _ = ai::set_focus(self.world, self.pawn, target, FocusPriority::Gameplay);
                (NodeResult::InProgress, Some(TaskRun::Rotate))
            }
            TaskKind::SetValue { key, value } => {
                let pawn = self.pawn;
                let parsed = self
                    .world
                    .component::<BlackboardComponent>(pawn)
                    .map(|bb| bb.parse_value(self.world, &key, &value));
                let ok = match (
                    parsed,
                    self.world.component_mut::<BlackboardComponent>(pawn),
                ) {
                    (Some(Ok(v)), Some(bb)) => bb.set_value(&key, v).is_ok(),
                    _ => false,
                };
                let r = if ok {
                    NodeResult::Succeeded
                } else {
                    NodeResult::Failed
                };
                (r, None)
            }
            TaskKind::Finish(ok) => {
                let r = if ok {
                    NodeResult::Succeeded
                } else {
                    NodeResult::Failed
                };
                (r, None)
            }
            TaskKind::Log => {
                let pawn = self.world.actor_name(self.pawn);
                let name = self.log_name(node);
                self.world.log(format!("BTLog {pawn} {name}"));
                (NodeResult::Succeeded, None)
            }
            TaskKind::Custom(_, factory) => {
                let mut task = factory();
                match task.execute(&mut self.cx()) {
                    NodeResult::InProgress => (NodeResult::InProgress, Some(TaskRun::Custom(task))),
                    done => (done, None),
                }
            }
        }
    }

    /// Orders the move: `Ok(move id)` while it goes on, `Err(result)` when it
    /// ended at once, `None` for a goal that is not a location or actor.
    fn request_move(
        &mut self,
        goal: &BlackboardValue,
        acceptance: f64,
        allow_strafe: bool,
        allow_partial: bool,
    ) -> Option<Result<u64, NodeResult>> {
        let goal = match goal {
            BlackboardValue::Vector(Some(p)) => MoveGoal::Location(*p),
            BlackboardValue::Object(Some(id)) if self.world.is_valid(*id) => MoveGoal::Actor(*id),
            _ => return None,
        };
        let mut request = MoveRequest::new(goal);
        request.acceptance_radius = acceptance;
        request.allow_strafe = allow_strafe;
        request.allow_partial = allow_partial;
        request.log_request = false;
        Some(match ai::move_to(self.world, self.pawn, request) {
            Ok(ai::MoveRequestResult::RequestSuccessful) => Ok(self
                .world
                .component::<AIControllerComponent>(self.pawn)
                .map_or(0, |a| a.move_count)),
            Ok(ai::MoveRequestResult::AlreadyAtGoal) => Err(NodeResult::Succeeded),
            _ => Err(NodeResult::Failed),
        })
    }

    /// Whether the pawn faces `target` to within `precision` degrees.
    fn facing(&self, target: FocusTarget, precision: f64) -> bool {
        let at = self.world.location(self.pawn);
        let goal = match target {
            FocusTarget::Point(p) => p,
            FocusTarget::Actor(id) => self.world.location(id),
        };
        let (dx, dy) = (goal.x - at.x, goal.y - at.y);
        if dx == 0.0 && dy == 0.0 {
            return true;
        }
        let yaw = self.world.world_transform(self.pawn).rotation.rotator().yaw;
        let want = dy.atan2(dx).to_degrees();
        let off = (want - yaw + 180.0).rem_euclid(360.0) - 180.0;
        off.abs() <= precision
    }

    /// Runs the tree from `step` until a task is in progress or the flow ends.
    fn run(&mut self, flow: &mut Flow, mut step: Step) {
        for _ in 0..MAX_STEPS {
            step = match step {
                Step::Restart => {
                    let root = flow.root;
                    if root != BehaviorTree::ROOT && !self.condition(root) {
                        flow.done = Some(false);
                        return;
                    }
                    Step::Enter {
                        node: root,
                        loops: 0,
                        first: self.time,
                    }
                }
                Step::Pick(start) => self.pick(flow, start),
                Step::Enter { node, loops, first } => {
                    let services = self.start_services(node);
                    flow.stack.push(Frame {
                        node,
                        child: 0,
                        entered: self.time - self.dt,
                        executed_at: self.tick,
                        loops,
                        first_entered: first,
                        services,
                        task: None,
                        background: None,
                        main_result: None,
                    });
                    match &self.tree.nodes[node].kind {
                        NodeKind::Selector | NodeKind::Sequence => self.pick(flow, 0),
                        // `RunBehavior` starts its tree, which is searched on
                        // the next tick (observed).
                        NodeKind::Subtree(_) => {
                            flow.pending = Some((self.tick + 1, Step::Pick(0)));
                            return;
                        }
                        NodeKind::Parallel { .. } => self.enter_parallel(flow, node),
                        NodeKind::Task(_) => {
                            *self.last_task = Some(node);
                            let (result, run) = self.execute(node);
                            match result.finished() {
                                // A task that finishes at once still ends the
                                // search; the next one starts on the next tick.
                                Some(r) => {
                                    flow.pending = Some((self.tick + 1, Step::Done(r)));
                                }
                                None => {
                                    if let Some(top) = flow.stack.last_mut() {
                                        top.task = run;
                                    }
                                }
                            }
                            return;
                        }
                    }
                }
                Step::Done(result) => match self.done(flow, result) {
                    Some(next) => next,
                    None => return,
                },
            };
        }
        let pawn = self.world.actor_name(self.pawn);
        self.world.log(format!(
            "BehaviorTree {pawn}: more than {MAX_STEPS} steps in one search, stopped"
        ));
        self.abort_to(flow, 0);
        flow.looping = false;
        flow.done = Some(false);
        flow.pending = None;
    }

    fn enter_parallel(&mut self, flow: &mut Flow, node: usize) -> Step {
        let children = self.tree.nodes[node].children.clone();
        let main = children[0];
        if !self.condition(main) {
            return Step::Done(false);
        }
        if let Some(&background) = children.get(1) {
            // The background branch starts on the next tick (observed).
            let bg = Box::new(Flow::new(background, false, self.tick + 1));
            if let Some(top) = flow.stack.last_mut() {
                top.background = Some(bg);
            }
        }
        if let Some(top) = flow.stack.last_mut() {
            top.child = 0;
        }
        Step::Enter {
            node: main,
            loops: 0,
            first: self.time,
        }
    }

    /// The top frame finished with `result`: what comes next, or `None` when
    /// the flow waits (a parallel finishing later) or has ended.
    fn done(&mut self, flow: &mut Flow, mut result: bool) -> Option<Step> {
        let mut frame = flow.stack.pop()?;
        if let Some(task) = frame.task.take() {
            self.abort_task(task);
        }
        if let Some(mut bg) = frame.background.take() {
            self.abort_to(&mut bg, 0);
        }
        self.deactivate(&mut frame);
        let node = &self.tree.nodes[frame.node];
        for d in &node.decorators {
            match d.kind {
                DecoratorKind::Loop { count, timeout } if result => {
                    let loops = frame.loops + 1;
                    let more = count.is_none_or(|n| loops < n);
                    let timed_out = count.is_none()
                        && timeout > 0.0
                        && self.time - frame.first_entered >= timeout - 1e-9;
                    if more && !timed_out {
                        return Some(Step::Enter {
                            node: frame.node,
                            loops,
                            first: frame.first_entered,
                        });
                    }
                }
                DecoratorKind::ForceSuccess => result = true,
                _ => {}
            }
        }
        let Some(parent) = flow.stack.last_mut() else {
            // The tree's root finished: no task is active, and it starts again
            // on the next tick (observed); a background branch starts again
            // at once.
            if !flow.looping {
                flow.done = Some(result);
                return None;
            }
            if flow.main {
                *self.last_task = None;
                flow.pending = Some((self.tick + 1, Step::Restart));
                return None;
            }
            return Some(Step::Restart);
        };
        let next = parent.child + 1;
        match self.tree.nodes[parent.node].kind {
            NodeKind::Selector if result => Some(Step::Done(true)),
            NodeKind::Sequence if !result => Some(Step::Done(false)),
            NodeKind::Selector | NodeKind::Sequence => Some(self.pick(flow, next)),
            NodeKind::Subtree(_) => Some(Step::Done(result)),
            NodeKind::Parallel { delayed } => {
                let bg_running = parent
                    .background
                    .as_ref()
                    .is_some_and(|bg| bg.done.is_none() && !bg.stack.is_empty());
                if delayed && bg_running {
                    parent.main_result = Some(result);
                    if let Some(bg) = parent.background.as_mut() {
                        bg.looping = false;
                    }
                    None
                } else {
                    Some(Step::Done(result))
                }
            }
            NodeKind::Task(_) => Some(Step::Done(result)),
        }
    }

    /// Observer aborts for the keys that changed: the first abort found, from
    /// the root down, is carried out. Returns whether one was.
    fn observe(&mut self, flow: &mut Flow, changed: &[usize]) -> bool {
        let key_changed = |exec: &Exec, key: &str| {
            exec.world
                .component::<BlackboardComponent>(exec.pawn)
                .and_then(|bb| bb.key_id(key))
                .is_some_and(|id| changed.contains(&id))
        };
        for depth in 0..flow.stack.len() {
            let frame_node = flow.stack[depth].node;
            // Lower priority: an earlier sibling of the running child whose
            // condition now holds takes over.
            if depth + 1 < flow.stack.len()
                && matches!(
                    self.tree.nodes[frame_node].kind,
                    NodeKind::Selector | NodeKind::Sequence
                )
            {
                let running = flow.stack[depth].child;
                for i in 0..running {
                    let sibling = self.tree.nodes[frame_node].children[i];
                    let watched = self.tree.nodes[sibling].decorators.iter().any(|d| {
                        d.abort.aborts_lower()
                            && d.kind.observed_keys().iter().any(|k| key_changed(self, k))
                    });
                    if watched && self.condition(sibling) {
                        flow.pending = None;
                        self.abort_to(flow, depth + 1);
                        let step = self.pick(flow, i);
                        self.run(flow, step);
                        return true;
                    }
                }
            }
            // Self: the running node's own condition fails, or its key changed
            // with notify-on-value-change.
            if depth == 0 {
                continue;
            }
            let decorators = &self.tree.nodes[frame_node].decorators;
            let mut fails = false;
            let mut restarts = false;
            for (i, d) in decorators.iter().enumerate() {
                if !d.abort.aborts_self()
                    || !d.kind.observed_keys().iter().any(|k| key_changed(self, k))
                {
                    continue;
                }
                let on_value_change = matches!(
                    d.kind,
                    DecoratorKind::Blackboard {
                        on_value_change: true,
                        ..
                    }
                );
                if !self.decorator_ok(frame_node, i) {
                    fails = true;
                } else if on_value_change {
                    restarts = true;
                }
            }
            if fails {
                flow.pending = None;
                self.abort_to(flow, depth + 1);
                if let Some(step) = self.done(flow, false) {
                    self.run(flow, step);
                }
                return true;
            }
            if restarts {
                flow.pending = None;
                self.abort_to(flow, depth);
                let index = flow.stack[depth - 1].child;
                let step = self.pick(flow, index);
                self.run(flow, step);
                return true;
            }
        }
        // Background branches of parallels on the path.
        for depth in 0..flow.stack.len() {
            if let Some(mut bg) = flow.stack[depth].background.take() {
                let hit = self.observe(&mut bg, changed);
                flow.stack[depth].background = Some(bg);
                if hit {
                    return true;
                }
            }
        }
        false
    }

    /// Time limits that ran out: the node fails.
    fn time_limits(&mut self, flow: &mut Flow) {
        for depth in 1..flow.stack.len() {
            let frame = &flow.stack[depth];
            let expired = self.tree.nodes[frame.node].decorators.iter().any(
                |d| matches!(d.kind, DecoratorKind::TimeLimit(t) if self.time - frame.entered >= t - 1e-9),
                // (From the start of the tick it was entered in: fitted to
                // `ai_bt.ues`, where 18.6 frames end 18 frames later.)
            );
            if expired {
                flow.pending = None;
                self.abort_to(flow, depth + 1);
                if let Some(step) = self.done(flow, false) {
                    self.run(flow, step);
                }
                return;
            }
        }
    }

    fn tick_services(&mut self, flow: &mut Flow, dt: f64) {
        for depth in 0..flow.stack.len() {
            let node = flow.stack[depth].node;
            let services = self.tree.nodes[node].services.clone();
            for (i, s) in services.iter().enumerate() {
                let left = self.service_left.entry((node, i)).or_insert(s.interval);
                *left -= dt;
                if let Some(run) = flow.stack[depth].services.get_mut(i) {
                    run.since += dt;
                }
                if *left > 1e-9 {
                    continue;
                }
                let Some(mut run) = flow.stack[depth].services.get_mut(i).map(|r| {
                    std::mem::replace(
                        r,
                        ServiceRun {
                            since: 0.0,
                            custom: None,
                        },
                    )
                }) else {
                    continue;
                };
                self.tick_service(s, &mut run);
                let next = s.interval + self.random(s.deviation);
                self.service_left.insert((node, i), next);
                if let Some(slot) = flow.stack[depth].services.get_mut(i) {
                    *slot = run;
                }
            }
            if let Some(mut bg) = flow.stack[depth].background.take() {
                self.tick_services(&mut bg, dt);
                flow.stack[depth].background = Some(bg);
            }
        }
    }

    /// Carries out what is pending and due, in the flow and then in its
    /// background branches.
    fn advance(&mut self, flow: &mut Flow) {
        if flow
            .pending
            .as_ref()
            .is_some_and(|&(at, _)| at <= self.tick)
        {
            if let Some((_, step)) = flow.pending.take() {
                self.run(flow, step);
            }
        }
        for depth in 0..flow.stack.len() {
            let Some(mut bg) = flow.stack.get_mut(depth).and_then(|f| f.background.take()) else {
                continue;
            };
            self.advance(&mut bg);
            if let Some(frame) = flow.stack.get_mut(depth) {
                frame.background = Some(bg);
            }
        }
    }

    /// Ticks the running task, and the background branches' tasks; what
    /// finishes is carried on with on the next tick.
    fn tick_tasks(&mut self, flow: &mut Flow, dt: f64, finish: &mut Option<bool>) {
        let mut parallel_done = None;
        for depth in 0..flow.stack.len() {
            let Some(mut bg) = flow.stack[depth].background.take() else {
                continue;
            };
            self.tick_tasks(&mut bg, dt, &mut None);
            let bg_finished = bg.done.is_some() || (bg.stack.is_empty() && !bg.looping);
            flow.stack[depth].background = Some(bg);
            if bg_finished && depth + 1 == flow.stack.len() && flow.pending.is_none() {
                parallel_done = flow.stack[depth].main_result;
            }
        }
        // A delayed parallel whose background branch has now finished ends
        // in this same tick (UE 5.8.4, `ai_bt_aborts.ues`: the node after it
        // runs in the tick the background's last task is done with).
        if let Some(r) = parallel_done {
            self.run(flow, Step::Done(r));
            return;
        }
        let Some(top) = flow.stack.last_mut() else {
            return;
        };
        if top.executed_at == self.tick {
            return;
        }
        let node = top.node;
        let Some(task) = top.task.take() else {
            return;
        };
        let (result, keep) = self.tick_task(node, task, dt, finish.take());
        match result.finished() {
            Some(r) => flow.pending = Some((self.tick + 1, Step::Done(r))),
            None => {
                if let Some(top) = flow.stack.last_mut() {
                    top.task = keep;
                }
            }
        }
    }

    fn tick_task(
        &mut self,
        node: usize,
        task: TaskRun,
        dt: f64,
        finish: Option<bool>,
    ) -> (NodeResult, Option<TaskRun>) {
        let to_result = |ok: bool| {
            if ok {
                NodeResult::Succeeded
            } else {
                NodeResult::Failed
            }
        };
        match task {
            TaskRun::Wait(left) => {
                let left = left - dt;
                if left <= 1e-6 {
                    (NodeResult::Succeeded, None)
                } else {
                    (NodeResult::InProgress, Some(TaskRun::Wait(left)))
                }
            }
            TaskRun::Move { id, goal } => {
                let finished = self
                    .world
                    .component::<AIControllerComponent>(self.pawn)
                    .and_then(|ai| ai.last_finished)
                    .filter(|&(f, _)| f == id);
                if let Some((_, result)) = finished {
                    return (to_result(result == ai::MoveResult::Success), None);
                }
                // Follow a changed goal (`bObserveBlackboardValue`).
                if let NodeKind::Task(TaskKind::MoveTo {
                    key,
                    acceptance,
                    allow_strafe,
                    allow_partial,
                    observe: true,
                }) = &self.tree.nodes[node].kind
                {
                    let now = self.value(key);
                    if now.as_ref().is_some_and(|v| *v != goal) {
                        let now = now.unwrap_or(goal);
                        return match self.request_move(
                            &now,
                            *acceptance,
                            *allow_strafe,
                            *allow_partial,
                        ) {
                            Some(Ok(id)) => (
                                NodeResult::InProgress,
                                Some(TaskRun::Move { id, goal: now }),
                            ),
                            Some(Err(done)) => (done, None),
                            None => (NodeResult::Failed, None),
                        };
                    }
                }
                (NodeResult::InProgress, Some(TaskRun::Move { id, goal }))
            }
            TaskRun::Rotate => {
                let (key, precision) = match &self.tree.nodes[node].kind {
                    NodeKind::Task(TaskKind::RotateToFace { key, precision }) => {
                        (key.clone(), *precision)
                    }
                    _ => return (NodeResult::Failed, None),
                };
                let target = match self.value(&key) {
                    Some(BlackboardValue::Object(Some(id))) if self.world.is_valid(id) => {
                        FocusTarget::Actor(id)
                    }
                    Some(BlackboardValue::Vector(Some(p))) => FocusTarget::Point(p),
                    _ => {
                        let _ = ai::clear_focus(self.world, self.pawn, FocusPriority::Gameplay);
                        return (NodeResult::Failed, None);
                    }
                };
                if self.facing(target, precision) {
                    let _ = ai::clear_focus(self.world, self.pawn, FocusPriority::Gameplay);
                    (NodeResult::Succeeded, None)
                } else {
                    (NodeResult::InProgress, Some(TaskRun::Rotate))
                }
            }
            TaskRun::Custom(mut t) => {
                if let Some(ok) = finish {
                    return (to_result(ok), None);
                }
                match t.tick(&mut self.cx(), dt) {
                    NodeResult::InProgress => (NodeResult::InProgress, Some(TaskRun::Custom(t))),
                    done => (done, None),
                }
            }
        }
    }
}

/// `UBehaviorTreeComponent`: runs a tree on an AI pawn (`RunBehaviorTree`;
/// scene: `runtree`). Give the pawn a [`BlackboardComponent`] for the tree's
/// blackboard first ([`run_behavior_tree`] does).
pub struct BehaviorTreeComponent {
    tree: Rc<BehaviorTree>,
    flow: Flow,
    rng: u64,
    tick: u64,
    time: f64,
    cooldowns: HashMap<(usize, usize), f64>,
    service_left: HashMap<(usize, usize), f64>,
    last_task: Option<usize>,
    /// Blackboard changes seen, by the tick they were seen in: observers act
    /// on them in the next tick (observed: a key set before frame 31 aborts
    /// in frame 32).
    changes: Vec<(u64, Vec<usize>)>,
    /// The active task last written to the event log.
    logged: Option<String>,
    /// A Rust task's result given from outside ([`finish_latent_task`]).
    finish: Option<bool>,
    running: bool,
}

impl BehaviorTreeComponent {
    /// A component that starts `tree` on its next tick, drawing random
    /// deviations from `seed`.
    pub fn new(tree: Rc<BehaviorTree>, seed: u64) -> Self {
        Self {
            tree,
            flow: Flow::new(BehaviorTree::ROOT, true, 0),
            rng: seed.max(1),
            tick: 0,
            time: 0.0,
            cooldowns: HashMap::new(),
            service_left: HashMap::new(),
            last_task: None,
            changes: Vec::new(),
            logged: None,
            finish: None,
            running: true,
        }
    }

    /// The tree being run.
    pub fn tree(&self) -> &Rc<BehaviorTree> {
        &self.tree
    }

    /// The task last executed, until the tree's root finishes
    /// (`GetActiveNode`), by name: it may have finished already, or be a
    /// parallel's background task.
    pub fn active_task(&self) -> Option<&str> {
        self.last_task.map(|n| self.tree.nodes[n].name.as_str())
    }

    /// The names of the nodes from the root to the running task.
    pub fn active_path(&self) -> Vec<&str> {
        self.flow
            .stack
            .iter()
            .map(|f| self.tree.nodes[f.node].name.as_str())
            .collect()
    }

    fn exec<'a>(
        &'a mut self,
        owner: ActorId,
        world: &'a mut World,
        dt: f64,
    ) -> (Exec<'a>, &'a mut Flow) {
        (
            Exec {
                tree: &self.tree,
                world,
                pawn: owner,
                tick: self.tick,
                time: self.time,
                dt,
                rng: &mut self.rng,
                cooldowns: &mut self.cooldowns,
                service_left: &mut self.service_left,
                last_task: &mut self.last_task,
            },
            &mut self.flow,
        )
    }

    /// One tick: services, observer aborts and time limits, what is pending,
    /// then the running tasks.
    fn step(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        self.tick += 1;
        self.time += dt;
        let tick = self.tick;
        let seen = world
            .component_mut::<BlackboardComponent>(owner)
            .map(BlackboardComponent::take_changes)
            .unwrap_or_default();
        let mut changed: Vec<usize> = Vec::new();
        self.changes.retain(|(at, keys)| {
            if *at < tick {
                changed.extend(keys);
                false
            } else {
                true
            }
        });
        if !seen.is_empty() {
            self.changes.push((tick, seen));
        }
        let mut finish = self.finish.take();
        let (mut exec, flow) = self.exec(owner, world, dt);
        exec.tick_services(flow, dt);
        if !changed.is_empty() {
            exec.observe(flow, &changed);
        }
        exec.time_limits(flow);
        exec.advance(flow);
        exec.tick_tasks(flow, dt, &mut finish);
    }

    /// Stops the tree (`StopTree`), aborting what runs.
    fn stop(&mut self, owner: ActorId, world: &mut World) {
        let (mut exec, flow) = self.exec(owner, world, 0.0);
        exec.abort_to(flow, 0);
        flow.pending = None;
        self.last_task = None;
        self.running = false;
    }
}

impl Component for BehaviorTreeComponent {
    fn type_name(&self) -> &'static str {
        "BehaviorTreeComponent"
    }
    fn tick_group(&self) -> TickGroup {
        TickGroup::PrePhysics
    }
    fn tick(&mut self, owner: ActorId, world: &mut World, dt: f64) {
        if !self.running {
            return;
        }
        self.step(owner, world, dt);
        let active = self.active_task().unwrap_or("None").to_string();
        if self.logged.as_deref() != Some(active.as_str()) {
            world.log(format!("BTActive {} {active}", world.actor_name(owner)));
            self.logged = Some(active);
        }
    }
}

/// `RunBehaviorTree`: gives the pawn a blackboard for the tree's asset (keeping
/// one it has for the same asset) and starts the tree, replacing one running.
pub fn run_behavior_tree(
    world: &mut World,
    pawn: ActorId,
    tree: Rc<BehaviorTree>,
    seed: u64,
) -> Result<(), String> {
    let name = world.actor_name(pawn);
    if world.component::<AIControllerComponent>(pawn).is_none() {
        return Err(format!(
            "'{name}' has no AI controller (spawn it with ai=true)"
        ));
    }
    if let Some(asset) = &tree.blackboard {
        let same = world
            .component::<BlackboardComponent>(pawn)
            .and_then(BlackboardComponent::asset)
            .is_some_and(|a| Rc::ptr_eq(a, asset) || **a == **asset);
        if !same {
            if world.component::<BlackboardComponent>(pawn).is_some() {
                return Err(format!("'{name}' already has another blackboard"));
            }
            world.add_component(pawn, BlackboardComponent::new(Rc::clone(asset)));
        }
    }
    stop_behavior_tree(world, pawn);
    match world.component_mut::<BehaviorTreeComponent>(pawn) {
        Some(bt) => *bt = BehaviorTreeComponent::new(tree, seed),
        None => {
            world.add_component(pawn, BehaviorTreeComponent::new(tree, seed));
        }
    }
    Ok(())
}

/// `StopTree`: aborts the running tree, if any.
pub fn stop_behavior_tree(world: &mut World, pawn: ActorId) {
    let Some(mut bt) = world
        .component_mut::<BehaviorTreeComponent>(pawn)
        .map(|bt| {
            std::mem::replace(
                bt,
                BehaviorTreeComponent::new(
                    Rc::new(BehaviorTree {
                        name: String::new(),
                        blackboard: None,
                        nodes: Vec::new(),
                    }),
                    1,
                ),
            )
        })
    else {
        return;
    };
    if bt.running && !bt.tree.nodes.is_empty() {
        bt.stop(pawn, world);
    }
    bt.running = false;
    if let Some(slot) = world.component_mut::<BehaviorTreeComponent>(pawn) {
        *slot = bt;
    }
}

/// `FinishLatentTask`: ends the Rust task running in the pawn's tree on its
/// next tick.
pub fn finish_latent_task(world: &mut World, pawn: ActorId, success: bool) {
    if let Some(bt) = world.component_mut::<BehaviorTreeComponent>(pawn) {
        bt.finish = Some(success);
    }
}
