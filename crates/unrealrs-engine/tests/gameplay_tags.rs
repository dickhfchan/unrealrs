use unrealrs_engine::script::Session;
use unrealrs_engine::*;

fn registry() -> GameplayTagRegistry {
    let mut r = GameplayTagRegistry::default();
    for t in ["A.1", "A.B.C", "B.1", "B.2", "C"] {
        r.register(t).unwrap();
    }
    r
}

fn tags(r: &GameplayTagRegistry, names: &[&str]) -> GameplayTagContainer {
    GameplayTagContainer::from_tags(names.iter().map(|n| r.request(n).unwrap()))
}

#[test]
fn a_tag_matches_its_parents_but_not_its_children() {
    let r = registry();
    let (a, a1) = (r.request("A").unwrap(), r.request("A.1").unwrap());
    assert!(a1.matches_tag(&a));
    assert!(!a.matches_tag(&a1));
    assert!(!a1.matches_tag_exact(&a));
    assert!(a1.matches_tag_exact(&r.request("a.1").unwrap()));
    // "A.1" is not a child of "A.1x": parts are compared whole.
    let mut r2 = registry();
    r2.register("A.1x").unwrap();
    assert!(!r2.request("A.1x").unwrap().matches_tag(&a1));
    assert_eq!(
        r.request("A.B.C")
            .unwrap()
            .matches_tag_depth(&r.request("A.B").unwrap()),
        2
    );
}

#[test]
fn container_tests_follow_the_documented_semantics() {
    let r = registry();
    let hero = tags(&r, &["A.1", "B.1"]);
    let t = |n: &str| r.request(n).unwrap();
    assert!(hero.has_tag(&t("A")) && !hero.has_tag_exact(&t("A")));
    assert!(tags(&r, &["A"]).has_tag(&t("A")) && !tags(&r, &["A"]).has_tag(&t("A.1")));
    assert!(hero.has_any(&tags(&r, &["A", "C"])));
    assert!(!hero.has_any_exact(&tags(&r, &["A", "C"])));
    assert!(hero.has_all(&tags(&r, &["A", "B"])));
    assert!(!hero.has_all_exact(&tags(&r, &["A", "B"])));
    assert!(!hero.has_all(&tags(&r, &["A.1", "C"])));
    // An empty set: false, except for the All forms.
    let none = GameplayTagContainer::new();
    assert!(!hero.has_any(&none) && !hero.has_any_exact(&none));
    assert!(hero.has_all(&none) && hero.has_all_exact(&none));
    assert!(none.has_all(&none) && !none.has_any(&none));
    assert_eq!(
        hero.gameplay_tag_parents().sorted_names(),
        ["A", "A.1", "B", "B.1"]
    );
    assert_eq!(hero.filter(&tags(&r, &["A"])).sorted_names(), ["A.1"]);
    assert!(hero.filter_exact(&tags(&r, &["A"])).is_empty());
}

#[test]
fn leaf_tags_replace_their_parents() {
    let r = registry();
    let t = |n: &str| r.request(n).unwrap();
    let mut c = tags(&r, &["A", "A.B"]);
    c.add_leaf_tag(t("A.B.C"));
    assert_eq!(c.sorted_names(), ["A.B.C"]);
    // Not added when a child is there already.
    c.add_leaf_tag(t("A"));
    assert_eq!(c.sorted_names(), ["A.B.C"]);
    assert!(c.remove_tag(&t("A.B.C")) && c.is_empty());
}

#[test]
fn queries_and_their_empty_cases() {
    let r = registry();
    let hero = tags(&r, &["A.1", "B.1"]);
    let q = |text: &str| GameplayTagQuery::parse(text, &r).unwrap().matches(&hero);
    assert!(!q("empty"));
    assert!(q("any(A,C)") && !q("any()"));
    assert!(q("all(A,B)") && !q("all(A,C)") && q("all()"));
    assert!(q("none(C)") && !q("none(A)") && q("none()"));
    assert!(!q("anyexact(A,C)") && q("anyexact(A.1)"));
    assert!(!q("allexact(A,B)") && q("allexact(A.1,B.1)"));
    assert!(q("anyexpr(none(A),all(B))") && !q("anyexpr()"));
    assert!(q("allexpr(any(A),none(C))") && q("allexpr()"));
    assert!(q("noexpr(any(C),all(A,C))") && q("noexpr()"));
    assert!(q("allexpr(anyexpr(any(C),all(B.1)),noexpr(none(A)))"));
    assert!(GameplayTagQuery::parse("any(A.2)", &r).is_err());
    assert!(GameplayTagQuery::parse("most(A)", &r).is_err());
}

#[test]
fn script_tags_are_events_and_survive_save_and_load() {
    let mut s = Session::new(World::new);
    let (out, err) = s.run_script(
        "tags register A.1 A.B.C
spawn Actor Hero
tags add Hero A.1
tags check Hero has A
tags check Hero query none(A.B)
run 1",
    );
    assert_eq!(err, None);
    assert!(out.contains(&"TagCheck Hero has A true".to_string()));
    assert!(out.contains(&"TagCheck Hero query none(A.B) true".to_string()));
    let (_, err) = s.run_script("tags add Hero Unknown.Tag");
    assert!(err.unwrap().contains("not a registered gameplay tag"));

    let mut fresh = Session::new(World::new);
    assert_eq!(
        fresh
            .run_script("tags register A.1 A.B.C\nspawn Actor Hero\ntags add Hero A.1")
            .1,
        None
    );
    let saved = fresh.world.save_json();
    assert!(saved.contains("\"gameplay_tags\":[\"A.1\",\"A.B.C\"]"));
    assert!(saved.contains("\"gameplay_tags\":[\"A.1\"]"));
    let mut loaded = World::new();
    loaded.load_json(&saved).unwrap();
    let hero = loaded.find_actor("Hero").unwrap();
    assert!(loaded
        .actor(hero)
        .unwrap()
        .gameplay_tags
        .has_tag(&loaded.gameplay_tag_registry.request("A").unwrap()));
    assert!(loaded.gameplay_tag_registry.request("A.B").is_some());
    assert!(tags::dump_json(&loaded).contains("\"Hero\":[\"A.1\"]"));
}
