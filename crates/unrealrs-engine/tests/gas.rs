//! The Gameplay Ability System: attributes, gameplay effects and abilities.

use std::cell::Cell;
use std::rc::Rc;

use unrealrs_engine::abilities::{self, AbilityContext, AbilityDef, GameplayEventData};
use unrealrs_engine::gas::{self, AttributeSet, AttributeSetDef, EffectExecuteData};
use unrealrs_engine::script::Session;
use unrealrs_engine::*;

fn scene(lines: &str) -> (Session, Vec<String>) {
    let mut s = Session::new(World::new);
    let (out, err) = s.run_script(lines);
    assert!(err.is_none(), "{err:?}\n{}", out.join("\n"));
    (s, out)
}

/// The frame and message of each event of `kind`, from the printed log.
fn framed(out: &[String], kind: &str) -> Vec<(u64, String)> {
    out.iter()
        .filter_map(|l| {
            let frame = l
                .strip_prefix("[frame")?
                .split(' ')
                .find(|w| !w.is_empty())?;
            let msg = l.split("] ").nth(1)?;
            msg.starts_with(kind)
                .then(|| (frame.parse().unwrap(), msg.to_string()))
        })
        .collect()
}

/// Runs more script on a session, which must not fail; returns what it printed.
fn run(s: &mut Session, lines: &str) -> Vec<String> {
    let (out, err) = s.run_script(lines);
    assert!(err.is_none(), "{err:?}\n{}", out.join("\n"));
    out
}

fn attr(s: &Session, actor: &str, name: &str) -> (f64, f64) {
    let id = s.world.find_actor(actor).unwrap();
    let v = gas::ability_system(&s.world, id)
        .unwrap()
        .attribute(name)
        .unwrap();
    (v.current, v.base)
}

fn tags_of(s: &Session, actor: &str) -> Vec<String> {
    let id = s.world.find_actor(actor).unwrap();
    gas::ability_system(&s.world, id)
        .unwrap()
        .owned_tags()
        .sorted_names()
}

const HERO: &str = "spawn Actor Hero\n\
    attributeset Vital Health=100 MaxHealth=100 Mana=50 Strength=10 clamp=Health:0:MaxHealth\n\
    gas init Hero sets=Vital\n";

#[test]
fn modifiers_aggregate_by_the_documented_formula() {
    let (s, _) = scene(&format!(
        "{HERO}effect Haste duration=infinite mod=Strength:multiply:2 mod=Strength:multiply:3\n\
         effect Weak duration=infinite mod=Strength:divide:2 mod=Strength:divide:2 mod=Strength:add:5\n\
         gas apply Hero Haste\ngas apply Hero Weak\nrun 1\n"
    ));
    // ((10 + 5) * (1 + 1 + 2)) / (1 + 1 + 1) = 20; the base is untouched.
    assert_eq!(attr(&s, "Hero", "Strength"), (20.0, 10.0));
    let (s, _) = scene(&format!(
        "{HERO}effect Grow duration=infinite mod=Strength:multiplycompound:1.5 mod=Strength:multiplycompound:2 mod=Strength:addfinal:1\n\
         effect Lock duration=infinite mod=Strength:override:3 mod=Strength:add:50\n\
         gas apply Hero Grow\nrun 1\n"
    ));
    assert_eq!(attr(&s, "Hero", "Strength"), (31.0, 10.0));
    let mut s = s;
    run(
        &mut s,
        "gas apply Hero Lock
run 1",
    );
    assert_eq!(attr(&s, "Hero", "Strength"), (3.0, 10.0));
}

#[test]
fn instant_effects_change_the_base_and_clamps_hold_it() {
    let (mut s, _) = scene(&format!(
        "{HERO}effect Smash mod=Health:add:-80\neffect Frail duration=infinite mod=MaxHealth:add:-60\n\
         gas apply Hero Smash\ngas apply Hero Smash\nrun 1\n"
    ));
    assert_eq!(attr(&s, "Hero", "Health"), (0.0, 0.0));
    run(
        &mut s,
        "gas setbase Hero Health 90\ngas apply Hero Frail\nrun 1",
    );
    // PreAttributeChange clamps an attribute only when it changes itself.
    assert_eq!(attr(&s, "Hero", "Health"), (90.0, 90.0));
    assert_eq!(attr(&s, "Hero", "MaxHealth"), (40.0, 100.0));
    run(&mut s, "gas apply Hero Smash\nrun 1");
    assert_eq!(attr(&s, "Hero", "Health"), (10.0, 10.0));
}

#[test]
fn periodic_effects_execute_on_application_and_each_period() {
    let (s, out) = scene(&format!(
        "tags register State.Burning\n{HERO}\
         effect Burn duration=1 period=0.25 mod=Health:add:-5 grant=State.Burning\n\
         effect Regen duration=0.5 period=0.1 periodiconapply=false mod=Mana:add:3\n\
         run 2\ngas apply Hero Burn\ngas apply Hero Regen\nrun 80\n"
    ));
    let health: Vec<u64> = framed(&out, "Attr Hero Health")
        .iter()
        .map(|f| f.0)
        .collect();
    // On application, in frame 3 (the command's frame), then every 15 frames
    // counted from that frame's end; the fifth period ends with the duration
    // and still executes, as in UE 5.8.4.
    assert_eq!(health, [1, 3, 18, 33, 48, 63]);
    assert_eq!(attr(&s, "Hero", "Health"), (75.0, 75.0));
    assert_eq!(attr(&s, "Hero", "Mana"), (65.0, 65.0));
    let removed = framed(&out, "EffectRemoved Hero Burn");
    assert_eq!(removed[0].0, 63);
    assert!(tags_of(&s, "Hero").is_empty());
}

#[test]
fn stacks_scale_modifiers_up_to_the_limit_and_expire_by_policy() {
    let (mut s, out) = scene(&format!(
        "{HERO}effect Might duration=0.5 mod=Strength:add:2 stacking=target stacklimit=3\n\
         effect Fade duration=0.5 mod=Mana:add:1 stacking=target stackduration=never stackexpire=single\n\
         gas apply Hero Might\ngas apply Hero Might\ngas apply Hero Might\ngas apply Hero Might\n\
         gas apply Hero Fade\ngas apply Hero Fade\nrun 1\n"
    ));
    assert_eq!(attr(&s, "Hero", "Strength"), (16.0, 10.0));
    assert_eq!(attr(&s, "Hero", "Mana"), (52.0, 50.0));
    run(&mut s, "run 30");
    // Fade lost one stack at 0.5 s and its duration began again.
    assert_eq!(attr(&s, "Hero", "Mana"), (51.0, 50.0));
    assert_eq!(attr(&s, "Hero", "Strength"), (10.0, 10.0));
    run(&mut s, "run 30");
    assert_eq!(attr(&s, "Hero", "Mana"), (50.0, 50.0));
    assert_eq!(framed(&out, "EffectApplied Hero Might").len(), 4);
}

#[test]
fn stacking_by_source_keeps_one_stack_per_source() {
    let (s, _) = scene(&format!(
        "{HERO}spawn Actor Mage\nspawn Actor Rogue\ngas init Mage\ngas init Rogue\n\
         effect Bleed duration=infinite mod=Strength:add:-1 stacking=source stacklimit=2\n\
         gas apply Hero Bleed source=Mage\ngas apply Hero Bleed source=Mage\ngas apply Hero Bleed source=Mage\n\
         gas apply Hero Bleed source=Rogue\nrun 1\n"
    ));
    assert_eq!(attr(&s, "Hero", "Strength"), (7.0, 10.0));
    let id = s.world.find_actor("Hero").unwrap();
    assert_eq!(gas::ability_system(&s.world, id).unwrap().effects.len(), 2);
}

#[test]
fn tag_requirements_inhibit_and_immunity_blocks() {
    let (mut s, out) = scene(
        "tags register GAS.Wet GAS.Burning GAS.Fire GAS.Enraged\n\
         spawn Actor Hero\nattributeset Vital Health=100 Strength=10\ngas init Hero sets=Vital\n\
         effect Douse duration=infinite grant=GAS.Wet\n\
         effect Ignite duration=infinite grant=GAS.Burning tags=GAS.Fire ignore=GAS.Wet\n\
         effect Fireproof duration=infinite immunity=GAS.Fire\n\
         effect Rage duration=infinite mod=Strength:add:5 ongoingrequire=GAS.Burning grant=GAS.Enraged\n\
         gas apply Hero Rage\nrun 1\n",
    );
    assert_eq!(attr(&s, "Hero", "Strength"), (10.0, 10.0));
    assert!(tags_of(&s, "Hero").is_empty());
    run(&mut s, "gas tag add Hero GAS.Burning\nrun 1");
    assert_eq!(attr(&s, "Hero", "Strength"), (15.0, 10.0));
    assert_eq!(tags_of(&s, "Hero"), ["GAS.Burning", "GAS.Enraged"]);
    run(
        &mut s,
        "gas tag remove Hero GAS.Burning\ngas apply Hero Douse\nrun 1",
    );
    let lines = run(&mut s, "gas apply Hero Ignite\ngas remove Hero Douse\ngas apply Hero Fireproof\ngas apply Hero Ignite");
    assert!(
        lines.iter().any(|l| l.contains("requirements not met")),
        "{lines:?}"
    );
    assert!(lines.iter().any(|l| l.contains("immune")), "{lines:?}");
    assert_eq!(attr(&s, "Hero", "Strength"), (10.0, 10.0));
    assert!(framed(&out, "EffectApplied Hero Ignite").is_empty());
}

const FIRE: &str = "tags register Ability.Fire Ability.Channel Ability.Dash Cooldown.Fire State.Casting State.Stunned Event.Hit Event.Go\n\
    spawn Actor Hero\nattributeset Vital Health=100 Mana=50\ngas init Hero sets=Vital\n\
    effect FireCost mod=Mana:add:-20\neffect FireCD duration=0.5 grant=Cooldown.Fire\n\
    effect Stun duration=0.3 grant=State.Stunned\n\
    ability Fire tags=Ability.Fire cost=FireCost cooldown=FireCD ownedtags=State.Casting blocked=State.Stunned\n\
      commit\n  wait 0.2\nend\n\
    ability Channel tags=Ability.Channel blockabilities=Ability.Fire\n  waitevent Event.Go\nend\n\
    ability Dash tags=Ability.Dash cancelabilities=Ability.Channel\nend\n\
    ability OnHit trigger=Event.Hit instancing=perexecution\n  apply Stun\nend\n\
    gas grant Hero Fire\ngas grant Hero Channel\ngas grant Hero Dash\ngas grant Hero OnHit\n";

#[test]
fn costs_and_cooldowns_are_effects_checked_before_activation() {
    let (mut s, out) = scene(&format!("{FIRE}gas activate Hero Fire\nrun 1\n"));
    assert_eq!(attr(&s, "Hero", "Mana"), (30.0, 30.0));
    assert_eq!(tags_of(&s, "Hero"), ["Cooldown.Fire", "State.Casting"]);
    let lines = run(&mut s, "gas activate Hero Fire\nrun 12");
    assert!(
        lines.iter().any(|l| l.ends_with("already active")),
        "{lines:?}"
    );
    assert_eq!(tags_of(&s, "Hero"), ["Cooldown.Fire"]);
    let lines = run(&mut s, "gas activate Hero Fire\nrun 20");
    assert!(
        lines.iter().any(|l| l.ends_with("on cooldown")),
        "{lines:?}"
    );
    run(&mut s, "gas activate Hero Fire\nrun 40");
    assert_eq!(attr(&s, "Hero", "Mana"), (10.0, 10.0));
    let lines = run(&mut s, "gas activate Hero Fire\nrun 1");
    assert!(
        lines.iter().any(|l| l.ends_with("cannot pay the cost")),
        "{lines:?}"
    );
    // Paying down to exactly zero is allowed.
    run(
        &mut s,
        "gas setbase Hero Mana 20\ngas activate Hero Fire\nrun 1",
    );
    assert_eq!(attr(&s, "Hero", "Mana"), (0.0, 0.0));
    assert_eq!(framed(&out, "AbilityActivated Hero Fire").len(), 1);
}

#[test]
fn abilities_block_and_cancel_each_other_by_tag() {
    let (mut s, _) = scene(&format!("{FIRE}gas activate Hero Channel\nrun 1\n"));
    let lines = run(&mut s, "gas activate Hero Fire");
    assert!(
        lines.iter().any(|l| l.ends_with("blocked by tags")),
        "{lines:?}"
    );
    let lines = run(&mut s, "gas activate Hero tag=Ability.Dash\nrun 1");
    assert!(
        lines
            .iter()
            .any(|l| l.contains("AbilityEnded Hero Channel cancelled")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("AbilityEnded Hero Dash ended")),
        "{lines:?}"
    );
    // A gameplay event triggers OnHit, whose stun blocks Fire.
    let lines = run(
        &mut s,
        "gas event Hero Event.Hit\ngas activate Hero Fire\nrun 1",
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("AbilityActivated Hero OnHit")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.ends_with("blocked by tags")),
        "{lines:?}"
    );
}

#[test]
fn wait_tasks_resume_the_ability() {
    let (mut s, out) = scene(&format!("{FIRE}gas activate Hero Channel\nrun 5\n"));
    assert!(framed(&out, "AbilityEnded Hero Channel").is_empty());
    // An event of another tag does not reach the task (exact match).
    let lines = run(&mut s, "gas event Hero Event\nrun 1");
    assert!(
        !lines.iter().any(|l| l.contains("AbilityEnded")),
        "{lines:?}"
    );
    let lines = run(&mut s, "gas event Hero Event.Go\nrun 1");
    assert!(
        lines
            .iter()
            .any(|l| l.contains("AbilityEnded Hero Channel ended")),
        "{lines:?}"
    );
    // WaitDelay ends Fire 12 frames (0.2 s) after the frame it is activated in
    // (frame 2, for a command after frame 1).
    let (_, out) = scene(&format!("{FIRE}run 1\ngas activate Hero Fire\nrun 20\n"));
    assert_eq!(framed(&out, "AbilityEnded Hero Fire")[0].0, 14);
}

/// A Rust ability: counts hits it is sent while active, ends on the third.
struct Counter {
    hits: Rc<Cell<u32>>,
}

impl GameplayAbility for Counter {
    fn activate(&mut self, cx: &mut AbilityContext, _trigger: Option<&GameplayEventData>) {
        let tag = cx.world.gameplay_tag_registry.request("Event.Hit").unwrap();
        cx.wait_gameplay_event(tag, 1, false, true);
    }
    fn on_gameplay_event(&mut self, cx: &mut AbilityContext, id: u32, _event: &GameplayEventData) {
        assert_eq!(id, 1);
        self.hits.set(self.hits.get() + 1);
        if self.hits.get() == 3 {
            cx.end_ability();
        }
    }
}

/// Rules that keep Mana at most 10 above its base change, through the hooks.
struct ManaRules;

impl AttributeSetRules for ManaRules {
    fn pre_attribute_change(&self, _set: &AttributeSet, attribute: &str, value: &mut f64) {
        if attribute == "Mana" {
            *value = value.min(60.0);
        }
    }
    fn post_gameplay_effect_execute(&self, set: &mut AttributeSet, data: &EffectExecuteData) {
        if data.attribute == "Mana" {
            let base = set.get("Mana").unwrap().base;
            set.set_base("Mana", base.max(5.0));
        }
    }
}

#[test]
fn rust_abilities_and_attribute_rules() {
    let mut world = World::new();
    world.gameplay_tag_registry.register("Event.Hit").unwrap();
    let hero = world
        .spawn("Actor", unrealrs_core::Transform::IDENTITY, Some("Hero"))
        .unwrap();
    let mut set = AttributeSetDef::new("Arcane", &[("Mana", 50.0)]);
    set.rules = Some(Rc::new(ManaRules));
    assert!(gas::init_ability_system(&mut world, hero, &[Rc::new(set)]));
    let hits = Rc::new(Cell::new(0));
    let h = hits.clone();
    let def = AbilityDef::new(
        "Counter",
        Rc::new(move || Box::new(Counter { hits: h.clone() })),
    );
    let handle = abilities::give_ability(&mut world, hero, Rc::new(def)).unwrap();
    abilities::try_activate(&mut world, hero, handle).unwrap();
    let hit = GameplayEventData {
        tag: world.gameplay_tag_registry.request("Event.Hit").unwrap(),
        instigator: None,
        target: Some(hero),
        magnitude: 1.0,
    };
    for _ in 0..4 {
        abilities::send_gameplay_event(&mut world, hero, hit.clone());
    }
    assert_eq!(hits.get(), 3);
    assert_eq!(abilities::abilities(&world, hero)[0].active, 0);

    let boost = Rc::new(
        GameplayEffectDef::new("Boost", DurationPolicy::Infinite).with_modifier(
            "Mana",
            ModOp::Add,
            30.0,
        ),
    );
    let drain = Rc::new(
        GameplayEffectDef::new("Drain", DurationPolicy::Instant).with_modifier(
            "Mana",
            ModOp::Add,
            -100.0,
        ),
    );
    let asc = |w: &World| {
        gas::ability_system(w, hero)
            .unwrap()
            .attribute("Mana")
            .unwrap()
    };
    assert!(matches!(
        gas::apply_effect(&mut world, hero, &boost, None),
        ApplyResult::Active(_)
    ));
    assert_eq!(asc(&world).current, 60.0);
    assert_eq!(
        gas::apply_effect(&mut world, hero, &drain, None),
        ApplyResult::Executed
    );
    assert_eq!(asc(&world).base, 5.0);
    assert_eq!(asc(&world).current, 35.0);
}

#[test]
fn per_execution_instances_run_side_by_side() {
    let (s, out) = scene(
        "tags register Ability.Bolt\nspawn Actor Hero\ngas init Hero\n\
         ability Bolt tags=Ability.Bolt instancing=perexecution\n  wait 0.1\nend\n\
         gas grant Hero Bolt\ngas activate Hero Bolt\nrun 2\ngas activate Hero Bolt\nrun 20\n",
    );
    let id = s.world.find_actor("Hero").unwrap();
    assert_eq!(framed(&out, "AbilityActivated Hero Bolt").len(), 2);
    let ended: Vec<u64> = framed(&out, "AbilityEnded Hero Bolt")
        .iter()
        .map(|f| f.0)
        .collect();
    assert_eq!(ended, [7, 9]);
    assert_eq!(abilities::abilities(&s.world, id)[0].active, 0);
}

#[test]
fn bad_definitions_are_refused() {
    let mut s = Session::new(World::new);
    for line in [
        "effect X mod=Health:pow:2",
        "effect X duration=0",
        "effect X grant=Nope",
        "attributeset S A=1 clamp=B:0:1",
        "gas init Nobody",
    ] {
        assert!(s.exec_line(line).is_err(), "{line}");
    }
    s.run_script("effect Inst mod=A:add:1\nability A cooldown=Inst\nend")
        .1
        .expect("an instant cooldown is refused");
}

#[test]
fn dump_lists_attributes_effects_and_abilities() {
    let (mut s, _) = scene(&format!("{FIRE}gas activate Hero Fire\nrun 6\n"));
    let lines = run(&mut s, "gas dump Hero");
    let json = unrealrs_core::Json::parse(&lines[0]).unwrap();
    let hero = json.get("Hero").unwrap();
    assert_eq!(
        hero.get("attributes")
            .unwrap()
            .get("Mana")
            .unwrap()
            .get("current")
            .unwrap()
            .as_f64(),
        Some(30.0)
    );
    let effects = hero.get("effects").unwrap().as_array().unwrap();
    assert_eq!(effects[0].get("name").unwrap().as_str(), Some("FireCD"));
    assert_eq!(effects[0].get("remaining").unwrap().as_f64(), Some(0.4));
}
