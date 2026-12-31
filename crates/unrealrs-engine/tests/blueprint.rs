//! Blueprint script classes: game logic defined in a scene, run as actors'
//! events (`crate::blueprint`).

use unrealrs_core::Vector;
use unrealrs_engine::blueprint::{BpValue, ScriptBehavior};
use unrealrs_engine::script::Session;
use unrealrs_engine::*;

fn session(script: &str) -> Session {
    session_log(script).0
}

/// The session and the lines the script printed (its log included).
fn session_log(script: &str) -> (Session, Vec<String>) {
    let mut s = Session::new(World::new);
    let (out, err) = s.run_script(script);
    assert_eq!(err, None, "{out:?}");
    (s, out)
}

fn var(s: &Session, actor: &str, name: &str) -> BpValue {
    let id = s.world.find_actor(actor).unwrap();
    s.world
        .behavior::<ScriptBehavior>(id)
        .unwrap()
        .var(name)
        .cloned()
        .unwrap()
}

#[test]
fn events_run_with_variables_set_from_the_spawn_line() {
    let (s, out) = session_log(
        "class Counter : Actor
  var Step = 1
  var Count = 0
  var Seen = 0.0
  event BeginPlay
    Count = 100
  end
  event Tick(DeltaSeconds)
    Count += Step
    Seen += DeltaSeconds
  end
end
spawn Counter A Step=5
spawn Counter B
run 3",
    );
    assert_eq!(var(&s, "A", "Count"), BpValue::Int(115));
    assert_eq!(var(&s, "B", "Count"), BpValue::Int(103));
    let BpValue::Float(seen) = var(&s, "A", "Seen") else {
        panic!()
    };
    assert!((seen - 3.0 / 60.0).abs() < 1e-12);
    // Variables are properties.
    let json = s.world.to_json();
    assert!(json.contains("\"Count\":115"), "{json}");
    assert!(out.iter().all(|l| !l.contains("ScriptError")));
}

#[test]
fn control_flow_functions_and_arrays() {
    let s = session(
        "class Maths : Actor
  var Result = 0
  var Words = \"\"
  function Fib(n)
    if n < 2
      return n
    end
    return Fib(n - 1) + Fib(n - 2)
  end
  event BeginPlay
    Result = Fib(15)
    let total = 0
    let i = 0
    while true
      i += 1
      if i % 2 == 0
        continue
      elif i > 9
        break
      end
      total += i
    end
    let parts = []
    for w in [\"a\", \"b\", \"c\"]
      parts = Add(parts, w + total)
    end
    Words = parts[0] + parts[2] + Length(parts)
  end
end
spawn Maths M
run 1",
    );
    assert_eq!(var(&s, "M", "Result"), BpValue::Int(610));
    // 1 + 3 + 5 + 7 + 9 = 25.
    assert_eq!(var(&s, "M", "Words"), BpValue::Str("a25c253".into()));
}

#[test]
fn actors_read_and_set_each_others_variables_and_call_their_functions() {
    let s = session(
        "class Bank : Info
  var Gold = 10
  function Pay(amount)
    Gold -= amount
    return Gold
  end
end
class Buyer : Actor
  var Left = 0
  event BeginPlay
    let bank = GetActorOfClass(\"Bank\")
    bank.Gold += 5
    Left = bank.Pay(3)
  end
end
spawn Bank Vault
spawn Buyer B
run 1",
    );
    assert_eq!(var(&s, "Vault", "Gold"), BpValue::Int(12));
    assert_eq!(var(&s, "B", "Left"), BpValue::Int(12));
}

#[test]
fn spawned_actors_take_their_class_defaults_and_overlaps_reach_scripts() {
    let (s, out) = session_log(
        "class Bolt : Actor
  defaults radius=10 collision=overlap gravity=0 tag=bolt
end
class Gun : Actor
  event BeginPlay
    let b = SpawnActor(\"Bolt\", GetActorLocation(self) + Vector(50, 0, 0))
    SetVelocity(b, Vector(600, 0, 0))
  end
end
class Target : Actor
  defaults box=20,20,20 collision=overlap
  var Hits = 0
  event ActorBeginOverlap(Other)
    if ActorHasTag(Other, \"bolt\")
      Hits += 1
      PrintString(GetObjectName(self) + \" hit by \" + GetObjectName(Other))
      DestroyActor(Other)
    end
  end
end
spawn Gun G loc=0,0,100
spawn Target T loc=400,0,100
run 60",
    );
    assert_eq!(var(&s, "T", "Hits"), BpValue::Int(1));
    assert!(out.iter().any(|l| l.contains("T hit by Bolt_0")), "{out:?}");
    assert!(s.world.find_actor("Bolt_0").is_none());
}

#[test]
fn timers_call_functions_by_name() {
    let s = session(
        "class Clock : Actor
  var Ticks = 0
  event BeginPlay
    SetTimerByFunctionName(\"Ring\", 0.5, true)
  end
  function Ring
    Ticks += 1
    if Ticks == 3
      ClearTimerByFunctionName(\"Ring\")
    end
  end
end
spawn Clock C
run 300",
    );
    assert_eq!(var(&s, "C", "Ticks"), BpValue::Int(3));
}

#[test]
fn a_script_class_inherits_from_another_and_from_a_built_in_one() {
    let s = session(
        "class Base : Actor
  var Speed = 1.0
  var Label = \"base\"
  event BeginPlay
    Label = Describe()
  end
  function Describe
    return \"base \" + Speed
  end
end
class Fast : Base
  var Speed = 3.0
  function Describe
    return \"fast \" + Speed
  end
end
class Walker : Pawn
  var Moved = 0.0
  event Tick(DeltaSeconds)
    Moved = GetActorLocation(self).X
  end
end
spawn Base A
spawn Fast B
spawn Walker W loc=0,0,100 capsule=30,60 collision=block walk=1,0
spawn Actor Floor loc=0,0,-10 box=2000,2000,10 collision=block
run 30",
    );
    assert_eq!(var(&s, "A", "Label"), BpValue::Str("base 1.0".into()));
    assert_eq!(var(&s, "B", "Label"), BpValue::Str("fast 3.0".into()));
    // The built-in Pawn's movement runs under the script.
    let BpValue::Float(moved) = var(&s, "W", "Moved") else {
        panic!()
    };
    assert!(moved > 10.0, "{moved}");
    let w = s.world.find_actor("W").unwrap();
    assert!(s.world.class_of_is_a(w, "Pawn"));
    assert!(s.world.component::<CharacterMovementComponent>(w).is_some());
}

#[test]
fn a_script_pawn_can_be_the_player() {
    let mut s = session(
        "class Hero : Pawn
  var Seen = false
  event BeginPlay
    Seen = GetPlayerPawn(0) == self
  end
end
spawn Actor Floor loc=0,0,-10 box=2000,2000,10 collision=block
spawn Hero H loc=0,0,100 capsule=30,60 collision=block walk=0,0 player=true
inputdefaults H
run 1",
    );
    assert_eq!(var(&s, "H", "Seen"), BpValue::Bool(true));
    // The built-in pawn is still found under the script (Cast<APawn>).
    let h = s.world.find_actor("H").unwrap();
    assert!(s.world.player_controller_of(h).is_some());
    s.exec_line("press H W").unwrap();
    s.exec_line("run 30").unwrap();
    assert!(s.world.location(h).x > 10.0, "{:?}", s.world.location(h));
}

#[test]
fn errors_are_reported_and_stop_only_the_event() {
    let mut s = Session::new(World::new);
    let (_, err) =
        s.run_script("class Bad : Actor\n  event BeginPlay\n    let x = 1 +\n  end\nend");
    assert!(err.is_some_and(|e| e.contains("expected")));
    let (mut s, lines) = session_log(
        "class Oops : Actor
  var After = 0
  event BeginPlay
    let n = GetActorLocation(None)
    After = 1
  end
  event Tick(DeltaSeconds)
    After = 2
  end
end
class Spin : Actor
  event BeginPlay
    while true
      let x = 1
    end
  end
end
spawn Oops O
spawn Spin L
run 1",
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("ScriptError Oops.BeginPlay: GetActorLocation: expected an actor")),
        "{lines:?}"
    );
    assert!(lines
        .iter()
        .any(|l| l.contains("ScriptError Spin.BeginPlay: ran more than")));
    // The next event still runs.
    assert_eq!(var(&s, "O", "After"), BpValue::Int(2));
    // A built-in class cannot be redefined; an unknown parent is refused.
    assert!(s.run_script("class Pawn : Actor\nend").1.is_some());
    assert!(s.run_script("class X : Nope\nend").1.is_some());
}

#[test]
fn a_class_can_be_redefined_for_actors_spawned_after() {
    let mut s = session(
        "class Thing : Actor
  var V = 1
end
spawn Thing A",
    );
    s.run_script("class Thing : Actor\n  var V = 2\nend\nspawn Thing B");
    assert_eq!(var(&s, "A", "V"), BpValue::Int(1));
    assert_eq!(var(&s, "B", "V"), BpValue::Int(2));
    let _ = Vector::ZERO;
}

#[test]
fn scripts_play_sounds_and_show_widgets() {
    use unrealrs_engine::presentation::{Anchor, WidgetKind};
    let (s, out) = session_log(
        "sound Zap wave=saw freq=800 to=200 dur=0.1 then wave=sine freq=300\n\
         class Hud : Actor\n\
           var Health = 0.75\n\
           event BeginPlay\n\
             PlaySound2D(\"Zap\")\n\
             PlaySoundAtLocation(\"coin\", Vector(10, 20, 30), 0.5, 2.0)\n\
             SetWidgetText(\"Score\", \"Score \" + 3)\n\
             SetWidgetPercent(\"Health\", Health, \"bottom-left\")\n\
             SetWidgetColor(\"Health\", \"#FF0000\")\n\
             SetWidgetText(\"Gone\", \"x\")\n\
             RemoveWidget(\"Gone\")\n\
             SetWidgetText(\"Hidden\", \"y\", \"center\")\n\
             SetWidgetVisibility(\"Hidden\", false)\n\
             PlaySound2D(\"Nope\")\n\
           end\n\
         end\n\
         widget Banner anchor=top text=Ready, set: go!\n\
         spawn Hud H\n\
         run 1",
    );
    assert!(out.iter().any(|l| l == "sound Zap defined"), "{out:?}");
    // The unknown sound stops BeginPlay, after everything before it ran.
    assert!(
        out.iter()
            .any(|l| l.contains("ScriptError Hud.BeginPlay: PlaySound2D: unknown sound 'Nope'")),
        "{out:?}"
    );
    let p = &s.world.presentation;
    let played: Vec<_> = p
        .played
        .iter()
        .map(|s| (s.seq, s.sound.as_str(), s.location))
        .collect();
    assert_eq!(
        played,
        [
            (1, "Zap", None),
            (
                2,
                "coin",
                Some(unrealrs_core::Vector::new(10.0, 20.0, 30.0))
            )
        ]
    );
    assert_eq!((p.played[1].volume, p.played[1].pitch), (0.5, 2.0));
    assert_eq!(p.sounds[0].notes.len(), 2);
    let names: Vec<_> = p.widgets.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, ["Banner", "Score", "Health", "Hidden"]);
    assert_eq!(p.widget("Banner").unwrap().text, "Ready, set: go!");
    assert_eq!(p.widget("Banner").unwrap().anchor, Anchor::Top);
    let health = p.widget("Health").unwrap();
    assert_eq!(
        (
            health.kind,
            health.anchor,
            health.percent,
            health.color.as_deref()
        ),
        (WidgetKind::Bar, Anchor::BottomLeft, 0.75, Some("ff0000"))
    );
    assert!(!p.widget("Hidden").unwrap().visible);
    assert!(s.world.to_json().contains("\"widgets\":[{\"n\":\"Banner\""));
    // Script commands: playsound checks its sound; widget remove.
    let mut s = s;
    assert!(s.exec_line("playsound Nope").is_err());
    s.exec_line("playsound Explosion at=1,2,3 vol=0.3").unwrap();
    assert_eq!(
        s.world.presentation.played.last().unwrap().sound,
        "Explosion"
    );
    s.exec_line("widget Banner remove").unwrap();
    assert!(s.exec_line("widget Banner remove").is_err());
    assert!(s.exec_line("widget X anchor=middle").is_err());
}

/// Blueprint's arithmetic and text at their edges, as recorded in UE 5.8.4
/// (`conformance/unreal/probes/bp_library.ues`).
#[test]
fn arithmetic_and_text_follow_unreal_at_their_edges() {
    let s = session(
        "class Edges : Actor\n\
           var Out = \"\"\n\
           event BeginPlay\n\
             let big = 2147483647\n\
             let parts = [big + 1, 7 / 0, 7 % 0, Round(-2.5), Round(-0.5), Floor(1e10), Clamp(5, 10, 0), Abs(-2147483648)]\n\
             for p in parts\n\
               Out += ToString(p) + \" \"\n\
             end\n\
             Out += ToString(1.0 / 3) + \" \" + ToString(1.0 / 0) + \" \" + ToString(Sqrt(-1.0)) + \" \"\n\
             Out += ToString(-0.0000001) + \" \" + ToString(Vector(1, 2.5, -3)) + \" \"\n\
             Out += ToString(Contains(\"Hello\", \"hello\")) + \" \" + ToString(Vector(1, 2, 3) == Vector(1.00001, 2, 3)) + \" \"\n\
             Out += ToString(Rotator(0, 180, 0) == Rotator(0, -180, 0)) + \" \" + ToString(Normal(Vector(0.001, 0, 0)))\n\
             Out += \" \" + ToString(FindLookAtRotation(Vector(0, 0, 0), Vector(0, 0, 100)))\n\
           end\n\
         end\n\
         spawn Edges E\n\
         run 1",
    );
    assert_eq!(
        var(&s, "E", "Out"),
        BpValue::Str(
            "-2147483648 0 0 -2 0 1410065408 10 -2147483648 0.333333 0.0 0.0 -0.0 \
             X=1.000 Y=2.500 Z=-3.000 true true true X=0.000 Y=0.000 Z=0.000 \
             P=90.000000 Y=0.000000 R=180.000000"
                .into()
        )
    );
}

#[test]
fn traces_and_overlaps_from_blueprint() {
    let (_, log) = session_log(
        "class Eye : Actor
  event BeginPlay
    let at = GetActorLocation(self)
    let ahead = at + Vector(1000, 0, 0)
    let hit = LineTraceByChannel(at, ahead)
    PrintString(\"line \" + ToString(hit.HitActor) + \" \" + ToString(hit.Distance) + \" \" + ToString(hit.bBlockingHit))
    let ball = SphereTraceByChannel(at, ahead, 20)
    PrintString(\"sphere \" + ToString(ball.Location.X) + \" \" + ToString(ball.ImpactPoint.X))
    for h in MultiLineTraceByChannel(at, ahead)
      PrintString(\"multi \" + ToString(h.HitActor) + \" \" + ToString(h.bBlockingHit))
    end
    PrintString(\"past \" + ToString(LineTraceByChannel(at, ahead, GetActorOfClass(\"Wall\")).HitActor))
    PrintString(\"miss \" + ToString(LineTraceByChannel(at, at + Vector(0, 0, 1000)) == None))
    PrintString(\"near \" + ToString(SphereOverlapActors(at, 450)))
    PrintString(\"walls \" + ToString(SphereOverlapActors(at, 1000, \"Wall\")))
  end
end
class Wall : Actor
end
spawn Actor Trigger loc=300,0,100 box=10,100,100 collision=overlap
spawn Wall W loc=500,0,100 box=10,100,100 collision=block
spawn Actor Behind loc=800,0,100 box=10,100,100 collision=block
spawn Eye E loc=0,0,100 radius=10 collision=block
run 1",
    );
    let has = |text: &str| log.iter().any(|l| l.ends_with(text));
    // The trace starts inside the eye's own sphere, which it ignores.
    assert!(has("line W 490.0 true"), "{log:?}");
    assert!(has("sphere 470.0 490.0"), "{log:?}");
    assert!(has("multi Trigger false") && has("multi W true"), "{log:?}");
    assert!(!log.iter().any(|l| l.contains("multi Behind")), "{log:?}");
    assert!(has("past Behind"), "{log:?}");
    assert!(has("miss true"));
    assert!(has("near [Trigger]"), "{log:?}");
    assert!(has("walls [W]"), "{log:?}");
}

#[test]
fn delay_pauses_an_event_with_its_locals_and_retriggerable_delay_restarts() {
    let (s, log) = session_log(
        "class Door : Actor
  var Ticks = 0
  event BeginPlay
    let who = \"door\"
    Delay(0.5)
    PrintString(\"half \" + who)
    if true
      let inner = 7
      Delay(0.25)
      PrintString(\"inner \" + ToString(inner) + \" \" + who)
    end
    PrintString(\"after if\")
  end
  event Tick(dt)
    Delay(0.2)
    Ticks += 1
  end
  event Knock
    RetriggerableDelay(0.3)
    PrintString(\"settled\")
  end
end
class Driver : Info
  var Frame = 0
  event Tick(dt)
    Frame += 1
    if Frame == 3 or Frame == 9 or Frame == 21
      GetActorOfClass(\"Door\").Knock()
    end
  end
end
spawn Door D
spawn Driver Dr
run 62",
    );
    let at = |text: &str| {
        log.iter()
            .find(|l| l.ends_with(text))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|f| f.trim_end_matches(']').parse::<u32>().ok())
            .unwrap_or_else(|| panic!("no '{text}' in {log:?}"))
    };
    assert_eq!(at("half door"), 30);
    assert_eq!(at("inner 7 door"), 45);
    assert_eq!(at("after if"), 45);
    // Knocked at 3, 9 and 21: it settles 0.3 s after the last.
    assert_eq!(at("settled"), 39);
    assert_eq!(log.iter().filter(|l| l.ends_with("settled")).count(), 1);
    // A Delay called again while it counts down is ignored: Tick goes on
    // once every 0.2 s.
    assert_eq!(var(&s, "D", "Ticks"), BpValue::Int(5));
}

#[test]
fn delay_is_refused_in_functions_and_loops() {
    for body in [
        "function F()\n    Delay(1)\n  end",
        "event BeginPlay\n    for i in [1, 2]\n      Delay(1)\n    end\n  end",
    ] {
        let mut s = Session::new(World::new);
        let (_, error) = s.run_script(&format!("class C : Actor\n  {body}\nend"));
        let error = error.expect("refused");
        assert!(error.contains("Delay"), "{error}");
    }
}

#[test]
fn dispatchers_interfaces_and_cast_wire_actors_together() {
    let (_, log) = session_log(
        "class Lever : Actor
  dispatcher OnPulled(Who)
  implements Interactable
  function Interact(By)
    PrintString(\"lever pulled by \" + ToString(By))
    CallDispatcher(\"OnPulled\", By)
  end
end
class Door : Actor
  event BeginPlay
    BindEvent(GetActorOfClass(\"Lever\"), \"OnPulled\", \"Open\")
    BindEvent(GetActorOfClass(\"Lever\"), \"OnPulled\", \"Open\")
  end
  function Open(Who)
    PrintString(ToString(self) + \" opens for \" + ToString(Who))
  end
end
class Lamp : Actor
  event BeginPlay
    BindEvent(GetActorOfClass(\"Lever\"), \"OnPulled\", self, \"Light\")
  end
  function Light(Who)
    PrintString(\"lamp on\")
    UnbindEvent(GetActorOfClass(\"Lever\"), \"OnPulled\", \"Light\")
  end
end
class Hero : Actor
  event BeginPlay
    for a in [GetActorOfClass(\"Lever\"), GetActorOfClass(\"Door\")]
      PrintString(ToString(a) + \" interactable \" + ToString(DoesImplementInterface(a, \"Interactable\")) + \" cast \" + ToString(Cast(a, \"Door\")))
      Message(a, \"Interact\", self)
    end
    Delay(0.1)
    Message(GetActorOfClass(\"Lever\"), \"Interact\", self)
  end
end
spawn Lever L
spawn Door D1
spawn Door D2
spawn Lamp Lp
spawn Hero H
run 10",
    );
    let lines: Vec<&str> = log
        .iter()
        .filter_map(|l| l.split_once("] ").map(|(_, m)| m))
        .collect();
    assert_eq!(
        lines,
        [
            "L interactable true cast None",
            "lever pulled by H",
            // Bound twice, D1 and D2 each run once, in the order bound; the
            // lamp unbinds itself the first time.
            "D1 opens for H",
            "D2 opens for H",
            "lamp on",
            // A door does not implement Interact: the message does nothing.
            "D1 interactable false cast D1",
            "lever pulled by H",
            "D1 opens for H",
            "D2 opens for H",
        ],
        "{log:?}"
    );
}

#[test]
fn a_dispatcher_must_be_declared() {
    let (_, log) = session_log(
        "class A : Actor
  event BeginPlay
    CallDispatcher(\"OnMissing\")
  end
end
spawn A A1
run 1",
    );
    assert!(
        log.iter().any(|l| l.contains("no dispatcher 'OnMissing'")),
        "{log:?}"
    );
}

#[test]
fn a_button_widget_tells_the_actor_that_made_it_when_clicked() {
    let (mut s, _) = session_log(
        "class Menu : Info
  var Plays = 0
  event BeginPlay
    SetWidgetText(\"Title\", \"Crate toss\", \"center\")
    SetWidgetButton(\"Start\", \"Start\", \"center\")
    SetWidgetButton(\"Quit\", \"Quit\", \"center\")
    SetShowMouseCursor(true)
  end
  event WidgetClicked(Name)
    if Name == \"Start\"
      Plays += 1
      RemoveWidget(\"Title\")
      SetWidgetVisibility(\"Start\", false)
      SetShowMouseCursor(false)
      PrintString(\"started \" + ToString(Plays))
    else
      PrintString(\"quit\")
    end
  end
end
spawn Menu M
run 1",
    );
    let start = s.world.presentation.widget("Start").unwrap();
    assert_eq!(
        start.kind,
        unrealrs_engine::presentation::WidgetKind::Button
    );
    assert!(s.world.presentation.show_cursor);
    assert!(s
        .world
        .presentation
        .widgets_json()
        .contains("\"n\":\"Start\",\"k\":\"button\""));
    s.exec_line("click Start").unwrap();
    s.exec_line("run 1").unwrap();
    let log = s.drain_events();
    assert!(log.iter().any(|l| l.ends_with("started 1")), "{log:?}");
    assert!(!s.world.presentation.show_cursor);
    assert!(s.world.presentation.widget("Title").is_none());
    // Hidden now: clicking it is refused, and nothing runs.
    assert!(s.exec_line("click Start").unwrap_err().contains("hidden"));
    assert!(s
        .exec_line("click Title")
        .unwrap_err()
        .contains("no widget"));
    s.exec_line("click Quit").unwrap();
    assert!(s.drain_events().iter().any(|l| l.ends_with("quit")));
}

#[test]
fn blueprint_drives_behaviour_trees_blackboards_abilities_tags_and_perception() {
    let (s, log) = session_log(
        "tags register Ability.Fire State.Angry Event.Poke\n\
         blackboard BB Alert:bool Goal:vector Target:object Count:int Note:string\n\
         tree T blackboard=BB\n\
         sequence\n\
         \x20 log name=Tick\n\
         \x20 wait 10\n\
         end\n\
         attributeset Vital Health=100 Mana=50\n\
         effect Hurt mod=Health:add:-30\n\
         ability Fire tags=Ability.Fire\n\
         \x20 wait 0.2\n\
         end\n\
         class Guard : Pawn\n\
         \x20 var Seen = 0\n\
         \x20 event BeginPlay\n\
         \x20   RunBehaviorTree(self, \"T\")\n\
         \x20   SetBlackboardValue(self, \"Count\", 3)\n\
         \x20   SetBlackboardValue(self, \"Note\", \"hi\")\n\
         \x20   SetBlackboardValue(self, \"Goal\", MakeVector(1, 2, 3))\n\
         \x20   PrintString(\"count \" + ToString(GetBlackboardValue(self, \"Count\")))\n\
         \x20   PrintString(\"note \" + GetBlackboardValue(self, \"Note\"))\n\
         \x20 end\n\
         \x20 event Tick(DeltaSeconds)\n\
         \x20   if Seen > 0\n\
         \x20     return\n\
         \x20   end\n\
         \x20   Seen = 1\n\
         \x20   GrantAbility(self, \"Fire\")\n\
         \x20   PrintString(\"fire \" + ToString(TryActivateAbility(self, \"Fire\")))\n\
         \x20   ApplyGameplayEffect(self, \"Hurt\")\n\
         \x20   PrintString(\"health \" + ToString(GetAttribute(self, \"Health\")))\n\
         \x20   AddGameplayTag(self, \"State.Angry\")\n\
         \x20   PrintString(\"angry \" + ToString(HasMatchingGameplayTag(self, \"State.Angry\")))\n\
         \x20   RemoveGameplayTag(self, \"State.Angry\")\n\
         \x20   PrintString(\"calm \" + ToString(HasMatchingGameplayTag(self, \"State.Angry\")))\n\
         \x20 end\n\
         \x20 event TargetPerceptionUpdated(Who, Sensed, Sense)\n\
         \x20   if Sensed\n\
         \x20     SetBlackboardValue(self, \"Target\", Who)\n\
         \x20     SetBlackboardValue(self, \"Alert\", true)\n\
         \x20     PrintString(Sense + \" saw \" + GetDisplayName(GetBlackboardValue(self, \"Target\")))\n\
         \x20   end\n\
         \x20 end\n\
         end\n\
         spawn Guard G loc=0,0,90 capsule=34,88 collision=block walk=0,0 ai=true\n\
         gas init G sets=Vital\n\
         perception G sight SightRadius=1000\n\
         spawn Pawn Thief loc=500,0,90 capsule=34,88 collision=block walk=0,0\n\
         run 2\n",
    );
    let has = |log: &[String], text: &str| log.iter().any(|l| l.ends_with(text));
    assert!(has(&log, "count 3"), "{log:?}");
    assert!(has(&log, "note hi"), "{log:?}");
    assert!(has(&log, "Sight saw Thief"), "{log:?}");
    let g = s.world.find_actor("G").unwrap();
    let bb = s
        .world
        .component::<unrealrs_engine::blackboard::BlackboardComponent>(g)
        .unwrap();
    assert_eq!(
        bb.value("Alert"),
        Some(&unrealrs_engine::blackboard::BlackboardValue::Bool(true))
    );
    for text in ["fire true", "health 70.0", "angry true", "calm false"] {
        assert!(has(&log, text), "{text}: {log:?}");
    }
    assert!(s.world.is_valid(g));
}

#[test]
fn levels_open_by_name_and_save_slots_outlive_them() {
    let mut s = unrealrs_engine::script::Session::new(unrealrs_engine::World::new);
    let (_, error) = s.run_script(
        "class Door : Actor\n\
         \x20 event BeginPlay\n\
         \x20   PrintString(\"in \" + GetCurrentLevelName())\n\
         \x20   PrintString(\"best \" + ToString(LoadGameFromSlot(\"Main\", \"Best\", 0)))\n\
         \x20 end\n\
         \x20 event Tick(DeltaSeconds)\n\
         \x20   if GetCurrentLevelName() == \"Menu\"\n\
         \x20     SaveGameToSlot(\"Main\", \"Best\", 42, \"Spot\", MakeVector(1, 2, 3))\n\
         \x20     OpenLevel(\"Arena\")\n\
         \x20   end\n\
         \x20 end\n\
         end\n\
         level Menu\n\
         spawn Door MenuDoor\n\
         endlevel\n\
         level Arena\n\
         spawn Door ArenaDoor\n\
         spawn Actor Rock loc=0,0,0\n\
         endlevel\n",
    );
    assert_eq!(error, None);
    assert!(s.world.find_actor("MenuDoor").is_some());
    assert!(
        s.world.find_actor("Rock").is_none(),
        "only the first level is built"
    );
    s.exec_line("run 1").unwrap();
    // The menu's frame ran, then the arena was built in a new world, whose
    // log starts afresh.
    s.exec_line("run 1").unwrap();
    let log = s.drain_events();
    assert!(
        log.iter().any(|l| l.ends_with("OpenLevel Arena")),
        "{log:?}"
    );
    assert!(log.iter().any(|l| l.ends_with("best 42")), "{log:?}");
    assert_eq!(s.world.current_level.as_deref(), Some("Arena"));
    assert!(s.world.find_actor("MenuDoor").is_none());
    assert!(s.world.find_actor("Rock").is_some());
    // The arena restarts as the arena, and the slot is kept.
    s.world.restart_requested = true;
    assert!(s.restart_if_asked());
    assert_eq!(s.world.current_level.as_deref(), Some("Arena"));
    assert_eq!(s.world.save_slots["Main"]["Spot"], "v:1,2,3");
    // An unknown level is refused, and the world stays.
    s.world.open_level_requested = Some("Nowhere".into());
    assert!(!s.restart_if_asked());
    assert!(s.world.find_actor("Rock").is_some());
    assert!(s.exec_line("level Menu").is_err(), "levels are named once");
}

#[test]
fn save_slots_are_written_to_and_read_from_the_save_folder() {
    let dir = std::env::temp_dir().join(format!("unrealrs-saves-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let script = "class Saver : Actor\n\
         \x20 event BeginPlay\n\
         \x20   PrintString(\"had \" + ToString(DoesSaveGameExist(\"Slot1\")) + \" \" + LoadGameFromSlot(\"Slot1\", \"Name\", \"-\"))\n\
         \x20   SaveGameToSlot(\"Slot1\", \"Name\", \"a=b\\nc\", \"On\", true)\n\
         \x20 end\n\
         end\n\
         spawn Saver S\n\
         run 1\n";
    let run = || {
        let mut s = unrealrs_engine::script::Session::new(unrealrs_engine::World::new);
        s.world.save_dir = Some(dir.clone());
        let (out, error) = s.run_script(script);
        assert_eq!(error, None);
        out
    };
    let first = run();
    assert!(
        first.iter().any(|l| l.ends_with("had false -")),
        "{first:?}"
    );
    let second = run();
    assert!(
        second.iter().any(|l| l.ends_with("had true a=b\nc")),
        "{second:?}"
    );
    assert!(std::fs::read_to_string(dir.join("Slot1.sav"))
        .unwrap()
        .contains("On=b:true"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn particle_systems_burst_stream_follow_their_actor_and_fade() {
    let script = "particles Rain like=Sparks burst=0 rate=100 duration=0.5 spread=0 dir=0,0,-1 speed=100 life=2\n\
         class Torch : Actor\n\
         \x20 var Flame = 0\n\
         \x20 event BeginPlay\n\
         \x20   SpawnSystemAtLocation(\"Explosion\", MakeVector(0, 0, 500))\n\
         \x20   Flame = SpawnSystemAttached(\"Fire\", self, MakeVector(0, 0, 50))\n\
         \x20 end\n\
         \x20 event Tick(DeltaSeconds)\n\
         \x20   if GetGameTimeSeconds() < 1.1 or Flame == 0\n\
         \x20     return\n\
         \x20   end\n\
         \x20   PrintString(\"was \" + ToString(DeactivateSystem(Flame)) + \" now \" + ToString(IsSystemActive(Flame)))\n\
         \x20   Flame = 0\n\
         \x20 end\n\
         end\n\
         spawn Torch T loc=1000,0,0\n\
         emit Rain at=0,2000,1000\n\
         run 1\n";
    let (mut s, _) = session_log(script);
    let p = &s.world.particles;
    // The explosion's 60, the fire's first, nothing of the rain yet but its rate.
    assert!(p.particles.len() >= 60, "{}", p.particles.len());
    s.exec_line("run 30").unwrap();
    // Fire rises from the torch, 50 cm up; the rain falls straight down.
    let fire: Vec<_> = s
        .world
        .particles
        .particles
        .iter()
        .filter(|p| p.def.name == "Fire")
        .collect();
    assert!(!fire.is_empty());
    assert!(fire
        .iter()
        .all(|p| (p.location.x - 1000.0).abs() < 200.0 && p.location.z > 30.0));
    let rain: Vec<_> = s
        .world
        .particles
        .particles
        .iter()
        .filter(|p| p.def.name == "Rain")
        .collect();
    assert!(rain.len() > 30, "{}", rain.len());
    assert!(rain
        .iter()
        .all(|p| p.location.z < 1000.0 && p.velocity.z < 0.0 && p.location.x.abs() < 1e-6));
    // The explosion's particles are gone within a second; the rain stopped emitting.
    s.exec_line("run 40").unwrap();
    let names: Vec<&str> = s
        .world
        .particles
        .particles
        .iter()
        .map(|p| p.def.name.as_str())
        .collect();
    assert!(!names.contains(&"Explosion"));
    s.exec_line("run 1").unwrap();
    let log = s.drain_events();
    assert!(
        log.iter().any(|l| l.ends_with("was true now false")),
        "{log:?}"
    );
    assert!(s.world.particles.json().starts_with("[["));
    // The same scene gives the same particles.
    let (again, _) = session_log(script);
    let (first, _) = session_log(script);
    assert_eq!(again.world.particles.json(), first.world.particles.json());
    assert!(s.exec_line("emit Nope").is_err());
    assert!(s.exec_line("particles Bad color=red").is_err());
}

#[test]
fn a_skeletal_mesh_plays_clips_blends_by_speed_takes_montages_and_shows_its_bones() {
    use unrealrs_engine::skeleton::SkeletalMeshComponent;
    let mut s = Session::new(World::new);
    let (out, err) = s.run_script(
        "skeleton Biped pelvis:-:0,0,90 spine:pelvis:0,0,40 head:spine:0,0,25 thigh:pelvis:0,-10,0 calf:thigh:0,0,-45 foot:calf:0,0,-45\n\
         boneanim Stand length=1 loop=true\n\
         bonekey Stand spine 0 rot=0,0,0\n\
         boneanim Walk length=1 loop=true\n\
         bonekey Walk thigh 0 rot=30,0,0\n\
         bonekey Walk thigh 0.5 rot=-30,0,0\n\
         boneanim Wave length=1\n\
         bonekey Wave spine 0 rot=0,0,40\n\
         animseq Wave length=1\n\
         montage WaveM Wave blendin=0 blendout=0\n\
         spawn Actor Ground loc=0,0,-50 box=5000,5000,50 collision=block\n\
         spawn Pawn Hero loc=0,0,90.15 capsule=34,88 collision=block walk=0,0\n\
         skelmesh Hero Biped offset=0,0,-90 idle=Stand walk=Walk walkspeed=300\n\
         class Probe : Actor\n\
         \x20 event Tick(DeltaSeconds)\n\
         \x20   Where = GetSocketLocation(GetActorOfClass(\"Pawn\"), \"head\")\n\
         \x20 end\n\
         \x20 var Where = MakeVector(0, 0, 0)\n\
         end\n\
         spawn Probe P\n\
         run 1\n",
    );
    assert_eq!(err, None, "{out:?}");
    let hero = s.world.find_actor("Hero").unwrap();
    fn mesh_of(s: &Session, hero: unrealrs_engine::ActorId) -> &SkeletalMeshComponent {
        s.world.component::<SkeletalMeshComponent>(hero).unwrap()
    }
    // The reference pose: the head over the pelvis, 65 cm up from it.
    let head = mesh_of(&s, hero)
        .bone_transform("head")
        .unwrap()
        .translation;
    assert!((head.z - (0.15 + 90.0 + 65.0)).abs() < 0.2, "{head:?}");
    let foot = mesh_of(&s, hero)
        .bone_transform("foot")
        .unwrap()
        .translation;
    assert!(
        (foot.x).abs() < 1e-6 && (foot.z - 0.15).abs() < 0.2,
        "{foot:?}"
    );
    // At rest the walk does not show: the leg hangs straight.
    s.exec_line("run 20").unwrap();
    assert!(
        mesh_of(&s, hero)
            .bone_transform("foot")
            .unwrap()
            .translation
            .x
            .abs()
            < 1e-6
    );
    // Moving at full walking speed swings the leg.
    let mut swing = 0.0f64;
    for _ in 0..40 {
        let id = hero;
        let at = s.world.location(id);
        s.world
            .set_location(id, at + unrealrs_core::Vector::new(5.0, 0.0, 0.0));
        s.exec_line("run 1").unwrap();
        let m = mesh_of(&s, hero);
        let foot = m.bone_transform("foot").unwrap().translation - s.world.location(id);
        swing = swing.max(foot.x.abs());
    }
    assert!(swing > 30.0, "the leg swings: {swing}");
    // A montage poses the spine on top, by its weight.
    s.exec_line("playmontage Hero WaveM").unwrap();
    s.exec_line("run 5").unwrap();
    let spine = mesh_of(&s, hero)
        .bone_transform("spine")
        .unwrap()
        .rotation
        .rotator();
    assert!((spine.roll - 40.0).abs() < 0.5, "{spine:?}");
    // Blueprint finds the bones; the view draws them in place of the capsule.
    match var(&s, "P", "Where") {
        BpValue::Vector(v) => assert!(v.z > 100.0, "{v:?}"),
        other => panic!("{other:?}"),
    }
    let boxes = unrealrs_engine::render::draw_list(&s.world)
        .into_iter()
        .filter(|d| d.actor == "Hero")
        .count();
    assert_eq!(boxes, 5 + 2, "five bones from parents and two ends");
    assert!(s.exec_line("skeleton Bad a:-:0,0,0 b:-:0,0,1").is_err());
    assert!(s.exec_line("bonekey Walk thigh 2 rot=0,0,0").is_err());
}

#[test]
fn structs_maps_enums_and_data_tables_hold_a_games_data() {
    let dir = std::env::temp_dir().join(format!("unrealrs-dt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("weapons.csv"),
        "---,Name,Damage,Kind\nSword,\"Iron sword\",12,Melee\nBow,\"Long bow, yew\",8.5,Ranged\n",
    )
    .unwrap();
    let mut s = Session::new(World::new);
    s.base_dir = Some(dir.clone());
    let (out, err) = s.run_script(
        "enum EKind Melee Ranged Magic\n\
         struct Weapon Name:string Damage:float Kind:EKind Damage=1\n\
         struct Slot Item:Weapon Count:int Count=1\n\
         datatable Weapons Weapon file=weapons.csv\n\
         row Weapons Staff Name=Staff Damage=5 Kind=Magic\n\
         class Bag : Actor\n\
         \x20 var Stock = MakeMap()\n\
         \x20 var Mode = EKind.Melee\n\
         \x20 event BeginPlay\n\
         \x20   let w = GetDataTableRow(\"Weapons\", \"Bow\")\n\
         \x20   PrintString(w.Name + \" \" + ToString(w.Damage) + \" \" + ToString(w.Kind))\n\
         \x20   let slot = Slot(w, 3)\n\
         \x20   slot.Count = slot.Count + 1\n\
         \x20   slot.Item.Damage = 9\n\
         \x20   PrintString(\"slot \" + ToString(slot.Count) + \" \" + ToString(slot.Item.Damage))\n\
         \x20   Stock[\"arrows\"] = 20\n\
         \x20   Stock = Map_Add(Stock, \"potions\", 2)\n\
         \x20   Stock[\"arrows\"] = Stock[\"arrows\"] - 5\n\
         \x20   PrintString(\"stock \" + ToString(Stock) + \" \" + ToString(Map_Contains(Stock, \"gold\")))\n\
         \x20   for name in GetDataTableRowNames(\"Weapons\")\n\
         \x20     let row = GetDataTableRow(\"Weapons\", name)\n\
         \x20     if row.Kind == EKind.Magic\n\
         \x20       Mode = row.Kind\n\
         \x20     end\n\
         \x20   end\n\
         \x20   PrintString(\"mode \" + ToString(Mode) + \" \" + ToString(EnumToInt(Mode)) + \" of \" + ToString(Length(GetEnumValues(\"EKind\"))))\n\
         \x20   PrintString(\"made \" + ToString(MakeWeapon(\"Club\")))\n\
         \x20   PrintString(\"smooth \" + ToString(FInterpTo(0, 10, 0.1, 5)) + \" \" + ToString(FInterpConstantTo(0, 10, 0.1, 5)))\n\
         \x20   let list = AddUnique(AddUnique([1, 2], 2), 3)\n\
         \x20   PrintString(\"list \" + ToString(list) + \" \" + ToString(Find(list, 3)) + \" \" + ToString(RemoveIndex(list, 0)))\n\
         \x20 end\n\
         end\n\
         spawn Bag B\n\
         run 1\n",
    );
    assert_eq!(err, None, "{out:?}");
    let has = |t: &str| out.iter().any(|l| l.ends_with(t));
    for text in [
        "Long bow, yew 8.5 Ranged",
        "slot 4 9.0",
        "stock {arrows: 15, potions: 2} false",
        "mode Magic 2 of 3",
        "made (Name=\"Club\",Damage=1.0,Kind=Melee)",
        "smooth 5.0 0.5",
        "list [1, 2, 3] 2 [2, 3]",
    ] {
        assert!(has(text), "{text}: {out:?}");
    }
    // Types are checked: a field holds its own type.
    assert!(s.exec_line("struct Bad Count:quaternion").is_err());
    assert!(s.exec_line("row Weapons Axe Damage=lots").is_err());
    assert!(s.exec_line("enum EKind A B").is_err(), "named once");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn actors_can_be_scaled_hidden_attached_and_have_collision_turned_off() {
    let (s, out) = session_log(
        "spawn Actor Wall loc=200,0,50 box=20,200,50 collision=block\n\
         spawn Actor Lamp loc=0,0,300 box=5,5,5 collision=block\n\
         class Rig : Actor\n\
         \x20 event BeginPlay\n\
         \x20   let wall = GetActorOfClass(\"Actor\")\n\
         \x20   SetActorScale3D(self, Vector(2, 2, 2))\n\
         \x20   PrintString(\"scale \" + ToString(GetActorScale3D(self)))\n\
         \x20   SetActorEnableCollision(wall, false)\n\
         \x20   let hit = LineTraceByChannel(Vector(0, 0, 50), Vector(400, 0, 50))\n\
         \x20   PrintString(\"through \" + ToString(hit) + \" \" + ToString(GetActorEnableCollision(wall)))\n\
         \x20   SetActorEnableCollision(wall, true)\n\
         \x20   let again = LineTraceByChannel(Vector(0, 0, 50), Vector(400, 0, 50))\n\
         \x20   PrintString(\"blocked \" + ToString(again.bBlockingHit))\n\
         \x20   SetActorHiddenInGame(wall, true)\n\
         \x20   AttachActorToActor(self, wall)\n\
         \x20   PrintString(\"parent \" + GetDisplayName(GetAttachParentActor(self)) + \" \" + ToString(IsHidden(wall)))\n\
         \x20 end\n\
         end\n\
         spawn Rig R\n\
         run 1\n",
    );
    let has = |t: &str| out.iter().any(|l| l.ends_with(t));
    for text in [
        "scale X=2.000 Y=2.000 Z=2.000",
        "through None false",
        "blocked true",
        "parent Wall true",
    ] {
        assert!(has(text), "{text}: {out:?}");
    }
    // A hidden actor is not drawn; the lamp still is.
    let drawn: Vec<String> = unrealrs_engine::render::draw_list(&s.world)
        .into_iter()
        .map(|d| d.actor)
        .collect();
    assert!(!drawn.contains(&"Wall".to_string()) && drawn.contains(&"Lamp".to_string()));
}

#[test]
fn a_class_declares_its_components_and_its_construction_script_and_begin_play_see_them() {
    let (mut s, out) = session_log(
        "skeleton Stick root:-:0,0,0 tip:root:0,0,50\n\
         spawn Actor Ground loc=0,0,-50 box=2000,2000,50 collision=block\n\
         class Torch : Actor\n\
         \x20 defaults box=10,10,40 collision=block\n\
         \x20 component Trigger radius=120 collision=overlap\n\
         \x20 component Flame particles=Fire loc=0,0,45\n\
         \x20 component Pose skeleton=Stick\n\
         \x20 var Tip = MakeVector(0, 0, 0)\n\
         \x20 event ConstructionScript\n\
         \x20   Tip = GetSocketLocation(self, \"tip\")\n\
         \x20 end\n\
         end\n\
         class Ball : Actor\n\
         \x20 defaults radius=20 physics=true mass=10 collision=block\n\
         \x20 event BeginPlay\n\
         \x20   AddImpulse(self, Vector(0, 0, 3000), true)\n\
         \x20   PrintString(\"ball up \" + ToString(GetVelocity(self).Z))\n\
         \x20 end\n\
         end\n\
         class Thrower : Actor\n\
         \x20 event BeginPlay\n\
         \x20   SpawnActor(\"Ball\", Vector(500, 0, 100))\n\
         \x20 end\n\
         end\n\
         spawn Torch T loc=0,0,40\n\
         spawn Thrower Th\n\
         spawn Pawn Walker loc=300,0,90.15 capsule=34,88 collision=block walk=-1,0\n\
         run 30\n",
    );
    assert!(!out.iter().any(|l| l.contains("ScriptError")), "{out:?}");
    let t = s.world.find_actor("T").unwrap();
    // Its own box first (the root), then the trigger sphere.
    let root = s
        .world
        .component::<unrealrs_engine::ShapeComponent>(t)
        .unwrap();
    assert!(root.name.is_empty() && root.response == unrealrs_engine::CollisionResponse::Block);
    assert_eq!(s.world.shape_names(t), ["Trigger"]);
    // The flame follows it, and the construction script saw the skeleton.
    assert_eq!(s.world.particles.emitters[0].attached, Some(t));
    match var(&s, "T", "Tip") {
        BpValue::Vector(v) => assert!((v.z - 90.0).abs() < 1e-6, "{v:?}"),
        other => panic!("{other:?}"),
    }
    // The walker reaches the trigger and overlaps it.
    s.exec_line("run 60").unwrap();
    let log = s.drain_events();
    let overlap = |l: &String| {
        l.contains("BeginOverlap") && l.contains(" T ")
            || l.ends_with("BeginOverlap T Walker")
            || l.ends_with("BeginOverlap Walker T")
    };
    assert!(out.iter().chain(&log).any(overlap), "{out:?}");
    // A ball spawned at run time has its body in its BeginPlay: the impulse lifts it.
    assert!(out.iter().any(|l| l.ends_with("ball up 3000.0")), "{out:?}");
    // A bad component fails the class.
    assert!(s.exec_line("class Bad : Actor").is_ok());
    assert!(s.exec_line("  component X loc=1,2,3").is_ok());
    assert!(s.exec_line("end").is_err());
}

/// A mono 16-bit WAV file of `seconds` of silence at 8 kHz.
fn wav(seconds: f64) -> Vec<u8> {
    let data = (8000.0 * seconds) as u32 * 2;
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&8000u32.to_le_bytes());
    b.extend_from_slice(&16000u32.to_le_bytes()); // bytes per second
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    b.resize(b.len() + data as usize, 0);
    b
}

#[test]
fn sound_files_play_loop_fade_and_stop() {
    let dir = std::env::temp_dir().join(format!("unrealrs-audio-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("music.wav"), wav(2.0)).unwrap();
    std::fs::write(dir.join("ding.wav"), wav(0.5)).unwrap();
    let mut s = Session::new(World::new);
    s.base_dir = Some(dir.clone());
    let (out, err) = s.run_script(
        "sound Music file=music.wav loop=true\n\
         sound Ding file=ding.wav\n\
         class Jukebox : Actor\n\
         \x20 var Song = 0\n\
         \x20 var Bell = 0\n\
         \x20 event BeginPlay\n\
         \x20   Song = SpawnSound2D(\"Music\", 0.5)\n\
         \x20   Bell = SpawnSoundAtLocation(\"Ding\", Vector(100, 0, 0))\n\
         \x20   SpawnSound2D(\"Coin\")\n\
         \x20 end\n\
         end\n\
         spawn Jukebox J\n\
         run 1\n",
    );
    assert_eq!(err, None, "{out:?}");
    let p = &s.world.presentation;
    assert_eq!(p.active.len(), 3);
    assert!(p
        .active_json()
        .contains("\"s\":\"Music\",\"l\":null,\"v\":0.5,\"p\":1,\"o\":true,\"f\":null"));
    assert!(p
        .sounds_json()
        .contains("\"Music\":{\"u\":\"/audio?s=Music\",\"o\":true}"));
    assert_eq!(p.audio_file("Music").unwrap().1.len(), wav(2.0).len());
    // The coin (0.27 s) and the ding (0.5 s, from the WAV header) end by
    // themselves; the music loops.
    s.exec_line("run 40").unwrap();
    let names: Vec<&str> = s
        .world
        .presentation
        .active
        .iter()
        .map(|a| a.sound.as_str())
        .collect();
    assert_eq!(names, ["Music"]);
    s.exec_line("run 300").unwrap();
    assert_eq!(
        s.world.presentation.active.len(),
        1,
        "looping music never ends"
    );
    // Faded out over a second, then gone.
    let song = match var(&s, "J", "Song") {
        BpValue::Int(i) => i,
        other => panic!("{other:?}"),
    };
    assert!(s.world.presentation.fade_out(song as u32, 1.0));
    s.exec_line("run 30").unwrap();
    assert!(s.world.presentation.active_json().contains("\"f\":[1,"));
    s.exec_line("run 31").unwrap();
    assert!(!s.world.presentation.is_playing(song as u32));
    assert!(!s.world.presentation.stop(song as u32));
    assert!(s.exec_line("sound Big file=nope.wav").is_err());
    assert!(s.exec_line("sound Odd file=ding.wav wave=square").is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn image_widgets_and_panels_lay_out_an_inventory() {
    let dir = std::env::temp_dir().join(format!("unrealrs-ui-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("sword.png"), b"\x89PNG fake").unwrap();
    let mut s = Session::new(World::new);
    s.base_dir = Some(dir.clone());
    let (out, err) = s.run_script(
        "image Sword file=sword.png\n\
         widget Bag layout=row anchor=bottom\n\
         class Hud : Actor\n\
         \x20 event BeginPlay\n\
         \x20   for i in [1, 2, 3]\n\
         \x20     let slot = \"Slot\" + i\n\
         \x20     SetWidgetImage(slot, \"Sword\")\n\
         \x20     SetWidgetSize(slot, 48, 48)\n\
         \x20     SetWidgetParent(slot, \"Bag\")\n\
         \x20   end\n\
         \x20   SetWidgetPanel(\"Side\", \"column\", \"right\")\n\
         \x20   SetWidgetText(\"Gold\", \"Gold 5\")\n\
         \x20   SetWidgetParent(\"Gold\", \"Side\")\n\
         \x20 end\n\
         end\n\
         spawn Hud H\n\
         run 1\n",
    );
    assert_eq!(err, None, "{out:?}");
    let json = s.world.presentation.widgets_json();
    assert!(
        json.contains("{\"n\":\"Bag\",\"k\":\"panel\",\"a\":\"bottom\""),
        "{json}"
    );
    assert!(json.contains("\"row\":true"), "{json}");
    assert!(
        json.contains("\"n\":\"Slot2\",\"k\":\"image\"")
            && json.contains("\"i\":\"Sword\",\"z\":[48,48],\"par\":\"Bag\""),
        "{json}"
    );
    assert!(
        json.contains("\"n\":\"Gold\",\"k\":\"text\"") && json.contains("\"par\":\"Side\""),
        "{json}"
    );
    assert_eq!(
        s.world.presentation.image_file("sword").unwrap().0,
        "sword.png"
    );
    // A panel cannot go inside itself, and only panels hold widgets.
    assert!(s.world.presentation.set_parent("Bag", Some("Bag")).is_err());
    assert!(s
        .world
        .presentation
        .set_parent("Gold", Some("Slot1"))
        .is_err());
    // Removing the bag removes what is in it.
    s.exec_line("widget Bag remove").unwrap();
    assert!(s.world.presentation.widget("Slot3").is_none());
    assert!(s.world.presentation.widget("Gold").is_some());
    assert!(s.exec_line("widget X image=Nope").is_err());
    assert!(s.exec_line("image Bad file=evil.svg").is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
