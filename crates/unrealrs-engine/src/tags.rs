//! Gameplay tags: hierarchical names such as `Damage.Fire.Burning`, a registry of
//! the valid ones, tag containers and tag queries (`FGameplayTag`,
//! `UGameplayTagsManager`, `FGameplayTagContainer`, `FGameplayTagQuery`).
//!
//! Semantics follow Unreal's documentation ("Using Gameplay Tags", the
//! `FGameplayTagContainer` API reference) and were checked against UE 5.8.4
//! (`conformance/unreal/probes/gameplay_tags.ues`):
//!
//! - `A.1` matches `A` (a tag matches its parents) but `A` does not match `A.1`;
//!   the exact forms match only the same tag.
//! - A container *has* a tag when one of its tags matches it: `{A.1}` has `A`,
//!   `{A}` does not have `A.1`.
//! - Asking about an empty set of tags gives false, except the `All` forms,
//!   which give true: no tag is missing.
//! - Query leaves test a set of tags (`AnyTagsMatch`, `AllTagsMatch`,
//!   `NoTagsMatch` and the exact `AnyTagsExactMatch`, `AllTagsExactMatch`), and
//!   the other expressions combine sub-expressions (`AnyExprMatch`,
//!   `AllExprMatch`, `NoExprMatch`); an empty `All` or `No` is true, an empty
//!   `Any` false, and an empty query matches nothing.
//!
//! Names compare without regard to case, as `FName`s do.

use std::collections::BTreeMap;
use std::fmt;

/// One gameplay tag (`FGameplayTag`): a dotted name, valid when it was got
/// from a [`GameplayTagRegistry`].
#[derive(Clone, Debug, Eq)]
pub struct GameplayTag {
    name: String,
}

impl PartialEq for GameplayTag {
    fn eq(&self, other: &Self) -> bool {
        self.name.eq_ignore_ascii_case(&other.name)
    }
}

impl fmt::Display for GameplayTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

/// Whether `name` is a well-formed tag: dot-separated non-empty parts with no
/// spaces, commas, quotes, brackets or other characters Unreal refuses in tags.
pub fn is_valid_tag_name(name: &str) -> bool {
    !name.is_empty()
        && name.split('.').all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| !c.is_whitespace() && !",\"'()[]{}=;#".contains(c))
        })
}

impl GameplayTag {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
        }
    }

    /// The tag's full name (`GetTagName`).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `MatchesTag`: this tag is `other` or one of its children.
    pub fn matches_tag(&self, other: &GameplayTag) -> bool {
        let (a, b) = (self.name.as_bytes(), other.name.as_bytes());
        a.len() >= b.len()
            && a[..b.len()].eq_ignore_ascii_case(b)
            && (a.len() == b.len() || a[b.len()] == b'.')
    }

    /// `MatchesTagExact`: the same tag.
    pub fn matches_tag_exact(&self, other: &GameplayTag) -> bool {
        self == other
    }

    /// `MatchesTagDepth`: how many leading parts the two tags share.
    pub fn matches_tag_depth(&self, other: &GameplayTag) -> usize {
        self.name
            .split('.')
            .zip(other.name.split('.'))
            .take_while(|(a, b)| a.eq_ignore_ascii_case(b))
            .count()
    }

    /// `MatchesAny`: matches one of the container's tags.
    pub fn matches_any(&self, tags: &GameplayTagContainer) -> bool {
        tags.iter().any(|t| self.matches_tag(t))
    }

    /// `MatchesAnyExact`: is one of the container's tags.
    pub fn matches_any_exact(&self, tags: &GameplayTagContainer) -> bool {
        tags.iter().any(|t| self == t)
    }

    /// `RequestDirectParent`: `A.B` for `A.B.C`, `None` for a top-level tag.
    pub fn direct_parent(&self) -> Option<GameplayTag> {
        self.name
            .rfind('.')
            .map(|i| GameplayTag::new(&self.name[..i]))
    }

    /// `GetGameplayTagParents`: this tag and all its parents, itself first.
    pub fn parents(&self) -> GameplayTagContainer {
        let mut out = GameplayTagContainer::new();
        let mut cur = Some(self.clone());
        while let Some(tag) = cur {
            cur = tag.direct_parent();
            out.add_tag(tag);
        }
        out
    }
}

/// The valid tags (`UGameplayTagsManager`). Registering `A.B.C` makes `A`
/// and `A.B` valid too, as nodes of the tag tree.
#[derive(Clone, Debug, Default)]
pub struct GameplayTagRegistry {
    /// Lower-case name to the name as first registered; `true` if registered
    /// explicitly rather than as a parent.
    tags: BTreeMap<String, (String, bool)>,
}

impl GameplayTagRegistry {
    /// Registers a tag and its parents. Fails on a malformed name.
    pub fn register(&mut self, name: &str) -> Result<GameplayTag, String> {
        if !is_valid_tag_name(name) {
            return Err(format!("'{name}' is not a valid gameplay tag name"));
        }
        let tag = GameplayTag::new(name);
        for (i, parent) in tag.parents().iter().enumerate() {
            let entry = self
                .tags
                .entry(parent.name.to_ascii_lowercase())
                .or_insert_with(|| (parent.name.clone(), false));
            entry.1 |= i == 0;
        }
        Ok(self.request(name).unwrap_or(tag))
    }

    /// `RequestGameplayTag(Name, false)`: the tag if it is registered (or a parent
    /// of one), with its registered spelling.
    pub fn request(&self, name: &str) -> Option<GameplayTag> {
        self.tags
            .get(&name.to_ascii_lowercase())
            .map(|(n, _)| GameplayTag::new(n))
    }

    /// The tags registered explicitly, sorted by name.
    pub fn explicit_tags(&self) -> Vec<String> {
        self.tags
            .values()
            .filter(|(_, explicit)| *explicit)
            .map(|(n, _)| n.clone())
            .collect()
    }

    /// Every valid tag, parents included, sorted by name.
    pub fn all_tags(&self) -> Vec<String> {
        self.tags.values().map(|(n, _)| n.clone()).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.tags.is_empty()
    }
}

/// A set of tags (`FGameplayTagContainer`), kept in the order they were added.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GameplayTagContainer {
    tags: Vec<GameplayTag>,
}

impl GameplayTagContainer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_tags(tags: impl IntoIterator<Item = GameplayTag>) -> Self {
        let mut c = Self::new();
        for t in tags {
            c.add_tag(t);
        }
        c
    }

    pub fn iter(&self) -> impl Iterator<Item = &GameplayTag> {
        self.tags.iter()
    }
    pub fn len(&self) -> usize {
        self.tags.len()
    }
    pub fn is_empty(&self) -> bool {
        self.tags.is_empty()
    }

    /// `AddTag`: adds the tag unless it is there already.
    pub fn add_tag(&mut self, tag: GameplayTag) {
        if !self.has_tag_exact(&tag) {
            self.tags.push(tag);
        }
    }

    /// `AddLeafTag`: adds the tag unless the container already has it or one of
    /// its children, and removes its parents from the container.
    pub fn add_leaf_tag(&mut self, tag: GameplayTag) {
        if self.tags.iter().any(|t| t.matches_tag(&tag)) {
            return;
        }
        self.tags.retain(|t| !tag.matches_tag(t));
        self.tags.push(tag);
    }

    /// `RemoveTag`: removes exactly this tag; true if it was there.
    pub fn remove_tag(&mut self, tag: &GameplayTag) -> bool {
        let before = self.tags.len();
        self.tags.retain(|t| t != tag);
        self.tags.len() != before
    }

    /// `HasTag`: one of the tags is `tag` or a child of it.
    pub fn has_tag(&self, tag: &GameplayTag) -> bool {
        self.tags.iter().any(|t| t.matches_tag(tag))
    }

    /// `HasTagExact`: `tag` itself is in the container.
    pub fn has_tag_exact(&self, tag: &GameplayTag) -> bool {
        self.tags.iter().any(|t| t == tag)
    }

    /// `HasAny`: has one of `other`'s tags (false when `other` is empty).
    pub fn has_any(&self, other: &GameplayTagContainer) -> bool {
        other.iter().any(|t| self.has_tag(t))
    }

    /// `HasAnyExact`.
    pub fn has_any_exact(&self, other: &GameplayTagContainer) -> bool {
        other.iter().any(|t| self.has_tag_exact(t))
    }

    /// `HasAll`: has every one of `other`'s tags (true when `other` is empty).
    pub fn has_all(&self, other: &GameplayTagContainer) -> bool {
        other.iter().all(|t| self.has_tag(t))
    }

    /// `HasAllExact`.
    pub fn has_all_exact(&self, other: &GameplayTagContainer) -> bool {
        other.iter().all(|t| self.has_tag_exact(t))
    }

    /// `Filter`: the tags of this container that match one of `other`'s.
    pub fn filter(&self, other: &GameplayTagContainer) -> GameplayTagContainer {
        Self::from_tags(self.tags.iter().filter(|t| t.matches_any(other)).cloned())
    }

    /// `FilterExact`.
    pub fn filter_exact(&self, other: &GameplayTagContainer) -> GameplayTagContainer {
        Self::from_tags(
            self.tags
                .iter()
                .filter(|t| t.matches_any_exact(other))
                .cloned(),
        )
    }

    /// `GetGameplayTagParents`: the tags and all their parents.
    pub fn gameplay_tag_parents(&self) -> GameplayTagContainer {
        Self::from_tags(self.tags.iter().flat_map(|t| t.parents().tags))
    }

    /// `MatchesQuery`.
    pub fn matches_query(&self, query: &GameplayTagQuery) -> bool {
        query.matches(self)
    }

    /// The names, sorted, for printing.
    pub fn sorted_names(&self) -> Vec<String> {
        let mut v: Vec<String> = self.tags.iter().map(|t| t.name.clone()).collect();
        v.sort_by_key(|n| n.to_ascii_lowercase());
        v
    }
}

/// One node of a [`GameplayTagQuery`] (`FGameplayTagQueryExpression`).
#[derive(Clone, Debug, PartialEq)]
pub enum GameplayTagQueryExpr {
    AnyTagsMatch(GameplayTagContainer),
    AllTagsMatch(GameplayTagContainer),
    NoTagsMatch(GameplayTagContainer),
    AnyTagsExactMatch(GameplayTagContainer),
    AllTagsExactMatch(GameplayTagContainer),
    AnyExprMatch(Vec<GameplayTagQueryExpr>),
    AllExprMatch(Vec<GameplayTagQueryExpr>),
    NoExprMatch(Vec<GameplayTagQueryExpr>),
}

impl GameplayTagQueryExpr {
    pub fn matches(&self, tags: &GameplayTagContainer) -> bool {
        use GameplayTagQueryExpr::*;
        match self {
            AnyTagsMatch(set) => tags.has_any(set),
            AllTagsMatch(set) => tags.has_all(set),
            NoTagsMatch(set) => !tags.has_any(set),
            AnyTagsExactMatch(set) => tags.has_any_exact(set),
            AllTagsExactMatch(set) => tags.has_all_exact(set),
            AnyExprMatch(exprs) => exprs.iter().any(|e| e.matches(tags)),
            AllExprMatch(exprs) => exprs.iter().all(|e| e.matches(tags)),
            NoExprMatch(exprs) => !exprs.iter().any(|e| e.matches(tags)),
        }
    }
}

/// A logical test of a tag container (`FGameplayTagQuery`). The default,
/// empty query matches nothing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GameplayTagQuery {
    pub root: Option<GameplayTagQueryExpr>,
}

impl GameplayTagQuery {
    /// `BuildQuery`.
    pub fn new(root: GameplayTagQueryExpr) -> Self {
        Self { root: Some(root) }
    }

    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    /// `Matches`.
    pub fn matches(&self, tags: &GameplayTagContainer) -> bool {
        self.root.as_ref().is_some_and(|r| r.matches(tags))
    }

    /// Parses the scene script's form: `any(A,B)`, `all(..)`, `none(..)`,
    /// `anyexact(..)`, `allexact(..)` over tags, and `anyexpr(..)`,
    /// `allexpr(..)`, `noexpr(..)` over expressions; `empty` is the empty query.
    /// Every tag must be in `registry`.
    pub fn parse(text: &str, registry: &GameplayTagRegistry) -> Result<Self, String> {
        if text == "empty" {
            return Ok(Self::default());
        }
        let mut pos = 0;
        let expr = parse_expr(text, &mut pos, registry)?;
        if pos != text.len() {
            return Err(format!("query: unexpected '{}'", &text[pos..]));
        }
        Ok(Self::new(expr))
    }
}

fn parse_expr(
    text: &str,
    pos: &mut usize,
    registry: &GameplayTagRegistry,
) -> Result<GameplayTagQueryExpr, String> {
    use GameplayTagQueryExpr::*;
    let rest = &text[*pos..];
    let open = rest
        .find('(')
        .ok_or_else(|| format!("query: expected '(' in '{rest}'"))?;
    let kind = rest[..open].to_ascii_lowercase();
    *pos += open + 1;
    let close = |text: &str, pos: &mut usize| -> Result<(), String> {
        if text[*pos..].starts_with(')') {
            *pos += 1;
            Ok(())
        } else {
            Err("query: missing ')'".to_string())
        }
    };
    if kind.ends_with("expr") {
        let mut exprs = Vec::new();
        while !text[*pos..].starts_with(')') && *pos < text.len() {
            exprs.push(parse_expr(text, pos, registry)?);
            if text[*pos..].starts_with(',') {
                *pos += 1;
            }
        }
        close(text, pos)?;
        return match kind.as_str() {
            "anyexpr" => Ok(AnyExprMatch(exprs)),
            "allexpr" => Ok(AllExprMatch(exprs)),
            "noexpr" => Ok(NoExprMatch(exprs)),
            _ => Err(format!("query: unknown expression '{kind}'")),
        };
    }
    let end = text[*pos..]
        .find(')')
        .map(|i| *pos + i)
        .ok_or("query: missing ')'")?;
    let set = parse_tag_list(&text[*pos..end], registry)?;
    *pos = end;
    close(text, pos)?;
    match kind.as_str() {
        "any" => Ok(AnyTagsMatch(set)),
        "all" => Ok(AllTagsMatch(set)),
        "none" => Ok(NoTagsMatch(set)),
        "anyexact" => Ok(AnyTagsExactMatch(set)),
        "allexact" => Ok(AllTagsExactMatch(set)),
        _ => Err(format!("query: unknown expression '{kind}'")),
    }
}

/// `A,B.1,...` as a container of registered tags; empty text or `-` is empty.
pub fn parse_tag_list(
    text: &str,
    registry: &GameplayTagRegistry,
) -> Result<GameplayTagContainer, String> {
    let mut set = GameplayTagContainer::new();
    for name in text.split(',').filter(|n| !n.is_empty() && *n != "-") {
        set.add_tag(request(name, registry)?);
    }
    Ok(set)
}

/// A registered tag, or an error naming it.
pub fn request(name: &str, registry: &GameplayTagRegistry) -> Result<GameplayTag, String> {
    registry
        .request(name)
        .ok_or_else(|| format!("'{name}' is not a registered gameplay tag"))
}

/// The scene script's `tags` command. Each answer is printed and logged as an
/// event (`TagValid`, `TagMatch`, `TagCheck`, `TagList`), which `--frames`
/// lists in the next frame, as the recorder does.
pub(crate) fn command(
    world: &mut crate::World,
    positional: &[&str],
    pairs: &[(&str, &str)],
) -> Result<Vec<String>, String> {
    let bool_str = |b: bool| if b { "true" } else { "false" };
    let no_pairs = || match pairs.first() {
        Some((k, _)) => Err(format!("tags: unexpected argument '{k}='")),
        None => Ok(()),
    };
    let message = match positional {
        ["register", names @ ..] if !names.is_empty() => {
            no_pairs()?;
            for name in names {
                world.gameplay_tag_registry.register(name)?;
            }
            return Ok(Vec::new());
        }
        ["valid", name] => {
            no_pairs()?;
            let valid = world.gameplay_tag_registry.request(name).is_some();
            format!("TagValid {name} {}", bool_str(valid))
        }
        ["match", a, b] => {
            no_pairs()?;
            let reg = &world.gameplay_tag_registry;
            let (ta, tb) = (request(a, reg)?, request(b, reg)?);
            format!(
                "TagMatch {a} {b} {} {} {}",
                bool_str(ta.matches_tag(&tb)),
                bool_str(ta.matches_tag_exact(&tb)),
                ta.matches_tag_depth(&tb)
            )
        }
        ["dump"] => {
            no_pairs()?;
            return Ok(vec![dump_json(world)]);
        }
        [op @ ("add" | "remove" | "addleaf"), actor, names @ ..] if !names.is_empty() => {
            no_pairs()?;
            let id = world
                .find_actor(actor)
                .ok_or_else(|| format!("no actor named '{actor}'"))?;
            let tags: Vec<GameplayTag> = names
                .iter()
                .map(|n| request(n, &world.gameplay_tag_registry))
                .collect::<Result<_, _>>()?;
            let container = &mut world.actor_mut(id).ok_or("actor vanished")?.gameplay_tags;
            for tag in tags {
                match *op {
                    "add" => container.add_tag(tag),
                    "addleaf" => container.add_leaf_tag(tag),
                    _ => {
                        container.remove_tag(&tag);
                    }
                }
            }
            return Ok(Vec::new());
        }
        ["list", actor] => {
            let parents = match pairs {
                [] => false,
                [("parents", v)] => crate::script::parse_flag("parents", v)?,
                [(k, _), ..] => return Err(format!("tags: unexpected argument '{k}='")),
            };
            let container = actor_tags(world, actor)?;
            let shown = if parents {
                container.gameplay_tag_parents()
            } else {
                container
            };
            let names = shown.sorted_names();
            let list = if names.is_empty() {
                "-".to_string()
            } else {
                names.join(",")
            };
            format!(
                "TagList {actor} {list}{}",
                if parents { " parents" } else { "" }
            )
        }
        ["check", actor, function, arg] => {
            no_pairs()?;
            let container = actor_tags(world, actor)?;
            let reg = &world.gameplay_tag_registry;
            let result = match *function {
                "has" => container.has_tag(&request(arg, reg)?),
                "hasexact" => container.has_tag_exact(&request(arg, reg)?),
                "hasany" => container.has_any(&parse_tag_list(arg, reg)?),
                "hasanyexact" => container.has_any_exact(&parse_tag_list(arg, reg)?),
                "hasall" => container.has_all(&parse_tag_list(arg, reg)?),
                "hasallexact" => container.has_all_exact(&parse_tag_list(arg, reg)?),
                "query" => GameplayTagQuery::parse(arg, reg)?.matches(&container),
                _ => return Err(format!("tags check: unknown test '{function}'")),
            };
            format!("TagCheck {actor} {function} {arg} {}", bool_str(result))
        }
        _ => return Err("tags: see the script reference for its forms".to_string()),
    };
    world.log(message.clone());
    Ok(vec![message])
}

fn actor_tags(world: &crate::World, actor: &str) -> Result<GameplayTagContainer, String> {
    let id = world
        .find_actor(actor)
        .ok_or_else(|| format!("no actor named '{actor}'"))?;
    Ok(world
        .actor(id)
        .map(|a| a.gameplay_tags.clone())
        .unwrap_or_default())
}

/// The registry and every actor's tags as JSON:
/// `{"registered":[...],"actors":{"Hero":["A.1"]}}`.
pub fn dump_json(world: &crate::World) -> String {
    use unrealrs_core::json_str;
    let list = |names: Vec<String>| {
        let items: Vec<String> = names.iter().map(|n| json_str(n)).collect();
        format!("[{}]", items.join(","))
    };
    let actors: Vec<String> = world
        .actor_ids()
        .into_iter()
        .filter_map(|id| {
            let a = world.actor(id)?;
            (!a.gameplay_tags.is_empty()).then(|| {
                format!(
                    "{}:{}",
                    json_str(&a.name),
                    list(
                        a.gameplay_tags
                            .iter()
                            .map(|t| t.name().to_string())
                            .collect()
                    )
                )
            })
        })
        .collect();
    format!(
        "{{\"registered\":{},\"actors\":{{{}}}}}",
        list(world.gameplay_tag_registry.all_tags()),
        actors.join(",")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg() -> GameplayTagRegistry {
        let mut r = GameplayTagRegistry::default();
        for t in ["A.1", "A.B.C", "B.1"] {
            r.register(t).unwrap();
        }
        r
    }

    #[test]
    fn parents_are_registered_implicitly() {
        let r = reg();
        assert!(r.request("a.b").is_some());
        assert_eq!(r.request("a.b").unwrap().name(), "A.B");
        assert!(r.request("A.2").is_none());
        assert_eq!(r.explicit_tags(), ["A.1", "A.B.C", "B.1"]);
        assert!(!is_valid_tag_name("A..B") && !is_valid_tag_name("A B"));
    }

    #[test]
    fn depth_and_parents() {
        let r = reg();
        let abc = r.request("A.B.C").unwrap();
        assert_eq!(abc.matches_tag_depth(&r.request("A.1").unwrap()), 1);
        assert_eq!(abc.parents().sorted_names(), ["A", "A.B", "A.B.C"]);
    }
}
