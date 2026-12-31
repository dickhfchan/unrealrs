# unrealrs

An exploration of how much of Unreal Engine can be rebuilt as a **headless, pure-Rust runtime**:
no renderer, no editor, one small binary that loads a scene, simulates it, and reports state.

Status: feasibility spike. The gameplay-framework core, collision, projectile and character movement,
scene save/load and an agent interface work and are tested. Character movement has been compared against
UE 5.8.4 recordings: see [conformance/unreal](conformance/unreal/README.md).

## Try it

```sh
cargo test
cargo run --release -p unrealrs-cli -- run examples/lob.ues
cargo run --release -p unrealrs-cli -- run examples/walk.ues
cargo run --release -p unrealrs-cli -- run examples/net.ues    # a server and two clients
cargo run --release -p unrealrs-cli -- classes
cargo run --release -p unrealrs-cli            # usage and the script reference
```

### Playing a scene

```sh
cargo run --release -p unrealrs-cli -- play examples/collector.ues            # http://127.0.0.1:8080/
cargo run --release -p unrealrs-cli -- play examples/collector.ues --port 9000
```

`play` runs the scene script (its `run` lines included), then keeps the world going in real time at a
fixed 1/60 s step and serves it on 127.0.0.1. Open the page in a browser: it draws the player's view in
a canvas (flat-shaded boxes, spheres, capsules and convex hulls, and a floor grid, filled pixel by
pixel through a software depth buffer at up to 960×540 and scaled up) and sends keyboard
and mouse input back: **WASD** to move, the **mouse** (click to capture it, Esc to let go) or the
**arrow keys** to look, **Space** to jump, **C** to crouch. The text game code puts in `World::hud`
(or a scene's `hud` line) shows top left. The first player controller (a `player=true` pawn's, or the one a
`gamemode` logs in as play begins) is the player; if the scene gave it no input mapping context, it
gets the default one (`inputdefaults`).
`examples/collector.ues` is a small game on it: collect the coins before the clock runs out, riding a
lift and a slider and dodging a turret's bolts (its logic is `crates/unrealrs-cli/src/collector.rs`).
The page's depth buffer (`makeRaster` in `play.html`) is checked without a browser by
`crates/unrealrs-cli/src/play_raster_test.js`, which `cargo test` runs when `node` is installed;
it takes about 5 ms a frame for the collector scene.

```sh
cargo run --release -p unrealrs-cli -- play examples/arena.ues               # the second sample game
cargo run --release -p unrealrs-cli -- play examples/collector_bp.ues        # collector, logic in script
```

`examples/arena.ues` is a small third-person shooter that puts the newer systems together (its logic is
`crates/unrealrs-cli/src/arena.rs`). Shoot with **F** or the **left mouse button**: bolts deal point
damage. Three enemies run a behaviour tree from the scene (blackboard keys `Target`, `LastKnown`,
`PatrolPoint`, `InRange`; Rust tasks and a service): they patrol over the navmesh (around a costly mud
area, up a ramp of triangles and down a jump link off a platform), chase you when their sight sees you,
hit you in range, and search where they last saw you or heard your shots. Health is kept by each pawn's
`take_damage`; the dead are tagged `State.Dead` and removed, alerted enemies `Enemy.Alerted`. The game
mode (`ArenaMode`, match flow) spawns you at the `PlayerStart`, restarts you there after a death while
you have lives, respawns killed enemies on a timer, and ends the match on five kills (your
`PlayerState` score), three deaths or the clock; the HUD shows health, lives, score, time and the match
state. Headless, `cargo test -p unrealrs-cli arena` plays it with injected input (a kill raising the
score, an enemy seeing and chasing, a death and respawn, the match's three endings, a repeat run giving
the same frames), and `unrealrs run` takes the scene with `run <frames>` lines added.

The server has no other dependencies and speaks plain HTTP, so it can be driven by other tools too:

| Request | Does |
|---|---|
| `GET /` | the page |
| `GET /stream` | server-sent events: one JSON frame per step (frame, time, `view`, `hud`, `shapes` in world space, recent `log` lines) |
| `GET /frame` | the latest frame, for polling |
| `POST /input` | lines of `press <Key> [x [y [z]]]`, `release <Key>`, `releaseall`, `mouse <dx> <dy>` (keys are Unreal's `EKeys` names) |
| `POST /exec` | scene-script commands, answered with their output (no file access) |
| `GET /sounds` | the sounds a frame may play, as tones for the page to synthesise |
| `GET /model?f=<file>` | a model a frame names, fetched once by the page (frames name models rather than carry their triangles) |
| `GET /screenshot.png?w=640&h=360` | the player's view as a PNG, as the MCP `screenshot` tool draws it |

```sh
curl -s -X POST --data-binary $'press W\nmouse 100 0' http://127.0.0.1:8080/input
curl -s -X POST --data-binary 'view' http://127.0.0.1:8080/exec
curl -s http://127.0.0.1:8080/frame
```

`examples/lob.ues` lobs a ball through a capsule trigger, bounces it on a floor, and lets it come to rest.
The run prints a timestamped event log (possess, overlaps, hits, EndPlay), a trace result and a JSON dump.
`examples/walk.ues` drops a capsule character onto a floor, walks it into a wall, slides it along the wall,
then jumps it off a ledge.

### Recording and comparing runs

```sh
unrealrs run examples/walk.ues --frames a.jsonl   # every actor's location and rotation, each frame
unrealrs compare a.jsonl b.jsonl 0.01             # tolerance in cm and degrees; exits 1 on mismatch
```

`compare` reports the largest location and rotation error, the first frame beyond the tolerance, and actors
or frames present in only one recording. It is the checking half of a conformance harness: the other half is
a recording of the same scene from real Unreal, in the same one-JSON-object-per-line format
(`{"frame":1,"time":0.0167,"actors":{"Hero":{"loc":[x,y,z],"rot":[pitch,yaw,roll]}}}`).
Every scene's Unreal recording is stored in `conformance/unreal/recordings/`, and
`conformance/unreal/check_recordings.sh` replays them all and fails if any scene drifts further from
Unreal than its recorded baseline.

### As an MCP server

```sh
unrealrs mcp              # save/load disabled
unrealrs mcp --allow-fs   # scripts may read and write scene files
```

Newline-delimited JSON-RPC 2.0 on stdio, with five tools: `exec` (run script commands; the world persists
between calls), `inspect` (world state as JSON), `screenshot`, `play` and `reset`.

`play` serves the game the session built, for a person to play in a browser: the play server runs the
scene script `savescene` would write, on a free port (or `port`), and the tool returns its URL. Calling it
again serves the session's current game in its place; `stop=true` ends it.

`screenshot` lets an agent see what it has built. It returns a PNG of the world, drawn in Rust as the play page
draws it, together with the frame number, the view and the HUD text. Arguments: `width` and `height`
(default 640 by 360); the player's camera by default, `camera=overview` for a view from above the whole scene,
or `location`, `rotation` and `fov` for any view; and `world=client<N>`. `unrealrs_engine::render` holds
the renderer and a PNG encoder with its own deflate, and a test checks it draws the same pixels as the page.

**From session to game.** `savescene <file.ues>` (with `--allow-fs`) writes the game an agent built in its
session as a scene script for `unrealrs play`. It keeps every command that ran without error, class and tree
blocks included, but leaves out those that only look (`dump`, `trace`, `view`, `model`, ...), every `run`,
and, after the first `run`, those that play rather than build (`input`, `press`, `impulse`, `damage`,
`moveto`, ...), so the file starts the game from the beginning and not from where the playtest left it.
`examples/lanterns.ues` was written this way. An agent built it through the MCP tools alone: a village of
imported models, five lanterns to collect, two wisps that wander and chase the player over the navmesh,
round the trees and the house, a clock, widgets, sounds, and R to play again when it ends.
`crates/unrealrs-engine/tests/agent_game.rs` plays it through to a win, a loss, a catch and a restart.

Building it showed what an agent was missing, and the gaps are closed:
- the `exec` tool's help now lists the Blueprint functions and expressions, since an agent cannot read the
  Rust source;
- `dump` and `inspect` count a model's triangle mesh (`"44 triangles"`) instead of listing every corner;
- `tag=solid` draws an overlap shape opaque, for pickups, where a trigger stays translucent;
- Blueprint AI moves: `AIMoveTo`, `MoveToLocation`, `MoveToActor` (which follows a moving actor),
  `StopMovement`, `GetMoveStatus` and `FindPathToLocationSynchronously`, with a `MoveCompleted(Result)`
  event when a move ends, so script pawns find their way over the navmesh;
- `RestartLevel()` builds the level again from the start (the session's `savescene` record), in a session
  and in the play server, and `IsInputKeyDown(GetPlayerController(0), "R")` lets a game offer it;
- `model=/Engine/BasicShapes/Cube` (or `Sphere`, `Cylinder`, `Cone`, `Plane`) shows one of the engine's
  basic shapes, in the actor's colour, with no file to write. They match UE 5.8.4's own assets in size,
  orientation and simple collision, so one can move or simulate physics (`physics=true`);
- the `play` tool above, so an agent can hand its game to a person.

`examples/crates.ues` is a second game made the same way, a physics one: throw balls (F) along where the
camera looks to knock six simulated crates off a table before the minute is up.
`crates/unrealrs-engine/tests/crate_game.rs` plays it. It showed these gaps, now closed:
- `AddImpulse` in Blueprint pushes a simulated body as well as a character (`velchange` true scales it by
  the body's mass);
- a body's ball radius takes the actor's scale, so a scaled sphere (a 0.3 `BasicShapes/Sphere` is a
  15 cm ball) rests on another instead of being thrown up off it;
- Blueprint input events: `InputKey(Key, State)` when a key is `Pressed` or `Released`, and
  `InputAction(Action, State, Value)` for each Enhanced Input event. They reach the player's pawn, its
  controller and any actor that has called `EnableInput(self, GetPlayerController(0))` (undone by
  `DisableInput`), so a game reacts to a press without polling `IsInputKeyDown` each tick;
- `GetControlRotation` and `GetBaseAimRotation`, for aiming where the player looks;
- `Character` as a script class's parent.

Then, from a comparison of unrealrs with what Unreal offers, the Blueprint nodes games most often need:
- traces and overlaps: `LineTraceByChannel`, `SphereTraceByChannel` (the first blocking hit, or None),
  `MultiLineTraceByChannel`, `MultiSphereTraceByChannel` (touches of overlap shapes up to the first
  block, then the block) and `SphereOverlapActors` (with a class filter). A hit is a value read by
  `FHitResult`'s field names (`hit.ImpactPoint`, `hit.HitActor`, `hit.Normal`, ...). Like the nodes'
  default `bIgnoreSelf`, they ignore the calling actor. The queries beneath them are the ones checked
  against UE 5.8.4; the nodes' multi-trace ordering follows Unreal's documentation and is not recorded.
- latent `Delay(seconds)` and `RetriggerableDelay(seconds)` in events: the event waits there, with its
  locals, inside `if` arms too, and goes on when the time is up (at least a frame later). As in Unreal, a
  `Delay` reached again while it counts down is ignored, so `Tick` with a `Delay` runs once per period, and
  a `RetriggerableDelay` starts its count again. Like Unreal's Blueprint compiler, unrealrs refuses a
  `Delay` in a function, and also refuses one in a loop, which would not wait for it. Where in the frame
  a delay ends is not recorded: it ends in the actor's tick, before its `Tick` event.
- wiring actors together: event dispatchers (`dispatcher OnPulled(Who)` in a class, `BindEvent`,
  `UnbindEvent`, `UnbindAllEvents`, `CallDispatcher`), interfaces (`implements Interactable`,
  `DoesImplementInterface`, and `Message(actor, "Interact", ...)`, which, like an interface message, does
  nothing when the actor has no such function), and `Cast(actor, "Class")`, which gives the actor or None.
- flying (`MOVE_Flying`): a character spawned with `DefaultLandMovementMode=MOVE_Flying`, or switched
  with `SetMovementMode(pawn, "Flying")` (`"Walking"` falls and lands), moves in 3D by its input
  (`walk=x,y,z`, `input <Pawn> walk=x,y,z`), with `MaxFlySpeed` and `BrakingDecelerationFlying`, no gravity,
  sliding along what it hits; checked against UE 5.8.4 (`fly_basics.ues`, within 0.42 cm).
- collision channels: a shape's response to particular channels (`respond=pawn:ignore,visibility:block`,
  `SetCollisionResponseToChannel`, `SetCollisionResponseToAllChannels`, `SetCollisionObjectType`) over
  its `collision=`. Two shapes meet by the weaker of each one's response to the other's object type (a
  character is a Pawn, a simulated body a PhysicsBody, a projectile WorldDynamic, others WorldStatic,
  unless `object=` says otherwise), in moves, overlaps and body contacts; a trace by the shape's response
  to its channel: Visibility for Blueprint traces, damage and sight, Camera for the camera arm, and the
  character's own for its floor checks. With no channel responses set, nothing changes (every recorded
  scene is as before). There are no custom channels or profiles.
- AI and abilities from Blueprint: `RunBehaviorTree`, `StopBehaviorTree`, `Set/Get/ClearBlackboardValue`
  (typed by the key), `event TargetPerceptionUpdated(Actor, Sensed, Sense)`, `GrantAbility`,
  `TryActivateAbility[ByTag]`, `ApplyGameplayEffect`, `GetAttribute[Base]`,
  `Add/Remove/HasMatchingGameplayTag` and `SendGameplayEvent`, on the trees, effects and abilities the
  scene defines.
- components declared by a class: `component <Name> box=...|radius=...|capsule=...|particles=<System>|
  skeleton=<Skeleton> ...` lines in a class add shapes, attached effects and skeletal meshes to every actor
  of it, after the spawn line's own shape (the root). Then `event ConstructionScript` runs, and then
  BeginPlay, as with Unreal's deferred spawning. A run-time `SpawnActor` gets all its components before
  its BeginPlay too.
- Blueprint data: `struct`, `enum`, `datatable` and `row` define structs, enums and data tables (rows
  inline or from a CSV file, as Unreal imports one). Scripts make a struct by calling it, read and set
  its fields, use maps (`m[k]`, `Map_*`) and enum values (`EKind.Melee`), and read rows with
  `GetDataTableRow`. Also the `AddUnique`/`Find`/`Remove`/`RemoveIndex`/`Insert` array nodes, the
  `FInterpTo` family, `GetWorldDeltaSeconds`, and actor scale, hiding, collision on and off, and
  attaching.
- skeletal animation: `skeleton <Name> <Bone>:<Parent>:x,y,z ...` defines a bone tree, and `boneanim` with
  `bonekey` define clips of bone rotations and offsets, which are slerped between keys. `skelmesh <Actor>
  <Skeleton>` gives an actor a skeletal mesh that plays one clip (`anim=`, or Blueprint `PlayAnimation`) or
  blends `idle=` toward `walk=` by its speed, with montages on top by their weight (a clip named as the
  montage's sequence). `GetSocketLocation` and `GetSocketRotation` find bones. The view draws the bones in
  place of the actor's collision. There is no skinned mesh; the pose never moves the actor.
- UI layout and images: `image <Name> file=icon.png` loads a picture (PNG, JPEG, GIF or WebP; not SVG,
  which could carry script). `widget <Name> image=<Image>` shows it, `layout=row|column` makes a panel (a
  horizontal or vertical box), `parent=<Panel>` puts a widget in one and `size=w,h` sizes it. The Blueprint
  nodes are `SetWidgetImage`, `SetWidgetPanel`, `SetWidgetParent` and `SetWidgetSize`. There are no
  canvas panels with free positions, grids, padding or alignment per slot, and no widget animations.
- sound files and music: `sound <Name> file=music.ogg loop=true` defines a sound from a WAV, Ogg or MP3
  file, which the play page decodes. `SpawnSound2D` and `SpawnSoundAtLocation` start a sound and return an
  id for `StopSound`, `FadeOutSound` and `IsSoundPlaying`, as an audio component does. A looping sound
  plays until stopped. A sound that is not looping ends by itself after its tones, or after a WAV file's
  length; an Ogg or MP3 file's length is not known, so it counts as playing until it is stopped. A page
  that connects late starts the sounds still playing, such as the music.
- particle effects: `SpawnSystemAtLocation("System", loc[, rot])` and `SpawnSystemAttached("System", actor[,
  offset])` start a system and return its id, for `DeactivateSystem` and `IsSystemActive`. The `emit` command
  does the same from a scene. Explosion, Sparks, Smoke, Fire, Dust and Pickup are built in, and `particles
  <Name> ...` defines more (a burst, a rate, a cone, gravity, drag, and size, colour and opacity over life).
  The particles are only seen: they never collide or change the game, and they draw from their own random
  stream. The play page draws them as soft dots over the world; they are not hidden behind walls.
- levels and save games: `level <Name>` ... `endlevel` blocks hold each level's lines, and the lines
  outside them are shared. The first level is built at the start, and `OpenLevel("Name")` builds another
  in a new world. `SaveGameToSlot("Slot", "Key", value, ...)`, `LoadGameFromSlot("Slot", "Key"[, default])`,
  `DoesSaveGameExist` and `DeleteGameInSlot` keep plain values in slots that outlive levels; `unrealrs play`
  writes them to `Saved/SaveGames/<Slot>.sav` beside the scene.
- buttons and menus: `SetWidgetButton(name, text[, anchor])` makes a button; clicked, the actor that made it
  gets `WidgetClicked(Name)`. The play page draws it as a button and sends the click; agents and tests
  press one with `click <Widget>`. `SetShowMouseCursor(true)` makes the play page let go of the mouse, as
  a menu needs, and `false` lets a click capture it again.

## What exists

| Crate | Contents |
|---|---|
| `unrealrs-core` | `Vector`, `Rotator`, `Quat`, `Transform` in Unreal's conventions (left-handed, Z-up, cm, degrees, f64); `Value` and `PropertyType` for reflected properties; a JSON parser and writer |
| `unrealrs-engine` | `World`, actors with generational handles, components, class registry with inheritance, the spawn → construct → BeginPlay → Tick → EndPlay lifecycle, tick groups and prerequisites, timers, attachment, `KillZ`, life span, the game mode, game state, player state and match flow, gameplay tags, the Gameplay Ability System, collision, the replication model (a server and in-process clients), scene save/load, and the scene script |
| `unrealrs-cli` | the `unrealrs` binary: script runner, MCP server, the `play` server and page, and the sample game's classes |

**No external crates**, by design: std only, including the JSON parser, the MCP server and the reflection
macro. The release binary is about 0.5 MB.

### Collision

- Sphere, box and capsule shape components, each with its own transform relative to the owning actor
  or to another named shape on it (`add` in the scene script). Only the actor's own shape is swept
  when it moves, as in UE 5.8.4; the others are carried along and still block other movers.
- A response per shape (`Ignore`, `Overlap`, `Block`); a pair interacts by the weaker of the two.
- Simulated rigid bodies (`physics=true` in the scene script, `RigidBodyComponent`): gravity, linear
  and angular damping, spin, contacts found where a move ends and pushed out at up to 1000 cm/s,
  restitution and friction averaged with the other surface's, spheres that roll, and bodies that hit
  each other sharing the push by mass and keeping momentum, all stepped together. Contacts have up
  to four points, solved together (an edge resting across a face touches along its length), so
  boxes tip off edges and ledges, rest in stacks and tip on landing (a
  bouncing contact point by point in a fixed order, its friction along world x and y with each
  point's bounce, as UE 5.8.4 turns a landing box; the push's friction point by point in the last
  4 of its 8 passes, each time taking back half of the point's slip so far, so a box sliding along
  an edge keeps 14% of that frame's slip and one across it 1/16, as in UE 5.8.4); each point's
  friction a step is capped by friction × its normal impulse, shared between the push and the
  velocity solve; settled bodies fall asleep until something touches them. Measured in UE 5.8.4
  (`conformance/unreal/probes/rigid_*.ues`).
- Compound bodies: a body of several shapes (boxes, spheres, capsules, convex hulls), or of one off
  its actor's origin, is one body of all its blocking shapes (`spawn ... physics=true` and an `add`
  per shape). Its mass is (total volume / 1000 cm³)^0.75 kg, its centre of mass the volumes'
  centroid, and its inertia the shapes' summed with the parallel-axis rule and kept as principal
  moments about principal axes, as UE 5.8.4 works them out from a body setup; it turns about its
  centre of mass and has a contact for each pair of touching shapes
  (`conformance/unreal/probes/compound_*.ues`). A body of one convex hull or capsule at its origin
  takes the same rules, so it tips, rolls and tumbles: a hull touches with its face clipped to the
  other's (facets within 0.05 cm of one plane are one face) or within 3 cm of touching, a capsule
  with its lower end or, lying down, both ends (`conformance/unreal/probes/single_*.ues`). A body
  stays awake for at least 5 steps after it spawns or wakes, so a capsule tilted 5° on end topples.
- Physics constraints between bodies or a body and the world (`spawn PhysicsConstraint <Name>
  actor1= [actor2=] ...`, `PhysicsConstraintComponent`): each linear axis and the twist and two
  swings free, limited or locked (fixed joints, hinges, ball-and-sockets with swing and twist
  limits, linear limits and rails); breakable joints that log `ConstraintBroken <Name>`; disabled
  collision between the two bodies; angular velocity and orientation drives. Solved in the contact
  iterations, with Unreal's inertia conditioning and projection, as measured in UE 5.8.4
  (`conformance/unreal/probes/joint_*.ues`).
- Static triangle meshes, the "complex collision used as simple" of static geometry
  (`Shape::Mesh`, `TriMesh`; `mesh=<file.obj>` or `tris=x,y,z;...` in the scene script):
  triangles kept in a bounding volume hierarchy, read from Wavefront OBJ (`v`/`f` lines,
  polygons cut into fans, cm, Unreal's axes, placed by the actor's transform; read beside
  the script, and only where file access is allowed, as for `save`/`load`). Traces,
  sphere, box and capsule sweeps, overlaps and penetration test the triangles near the
  query, each as a flat hull; a hit reports the triangle (`Hit::face`: Unreal's
  `FaceIndex` and its face normal), so characters walk, step and perch on mesh floors,
  ramps, stairs and terrain, and see the edges between triangles. Bodies touching a mesh
  merge the contacts of the triangles they rest across. A triangle `a, b, c` faces along
  `(c - a) x (b - a)`, as UE 5.8.4 reports it: casts meet it from either side, but
  characters walk and rigid bodies rest only on its front. A mesh blocks or overlaps but
  never moves under physics or sweeps, as in Unreal. Characters walking over mesh floors,
  ramps, stairs, terrain and pits match UE 5.8.4 to 0.33 cm; the level exporter writes
  meshes whose collision is their triangles as `tris=` (`conformance/unreal/probes/mesh_*.ues`).
- Begin/end overlap events between any shape pair, and hit events for blocked moves, reported in
  the frames UE 5.8.4 reports them (`conformance/unreal/probes/events.ues`).
- `line_trace`, `sweep_sphere` and `sweep_shape` (any shape) against blocking shapes, returning time,
  location, normal and distance. Sphere sweeps use closed forms; box and capsule sweeps use GJK distance
  with conservative advancement.
- `move_actor` offsets an actor, optionally sweeping its first blocking shape so it stops at obstacles,
  short of them by a tenth of the move (0.1 to 1 cm) plus a thousandth, as measured in UE 5.8.4.
  The scene script's `move <Name> d [rot=] sweep=true` is `SetActorLocationAndRotation`: it sweeps
  the root shape without turning it (the turn is taken at the end, as in UE 5.8.4,
  `conformance/unreal/probes/sweep_shapes.ues`), raises a hit when blocked, and a move out of a
  shape it starts inside is not blocked by it, while one along or into it is not made.
- Starting inside blocking geometry (spawned, teleported, or overlapped by a turning actor): a
  character about to move is pushed out to 0.125 cm clear along the shortest way out, without a
  hit, and its floor is then found by a line down from its centre; one that does not move stays
  inside. A bouncing projectile is pushed out the same way, bouncing if it was moving in; one that
  does not bounce stops with a hit (UE 5.8.4, `conformance/unreal/probes/penetration.ues`).
- A sort-and-sweep broad phase on bounding boxes, so only nearby actors are tested shape by shape.
- `ProjectileMovementComponent` sweeps its owner's blocking shape: it stops at the first blocking shape or
  bounces (bounciness, friction, `bBounceAngleAffectsFriction`, `MinFrictionFraction`), raises a hit
  event on both actors, and comes to rest when slow enough (`BounceVelocityStopSimulatingThreshold`).
  A ball whose bounces die out slides: down slopes of any angle under gravity less friction, across
  them turning downhill, over a slope's end into free flight, and off its foot into a bounce, as UE
  5.8.4 does (`conformance/unreal/probes/projectile_slope*.ues`).
- `CharacterMovementComponent` (much reduced): walking at a set speed, sliding along walls, climbing and
  descending walkable slopes, falling off ledges, landing, jumping, and crouching (`input crouch=true`:
  a shorter capsule, `MaxWalkSpeedCrouched`, no walking off ledges, standing up only where it fits),
  and swimming in water volumes (`spawn PhysicsVolume <Name> box= bWaterVolume=true`, with
  `FluidFriction`, `TerminalVelocity` and `Priority`; `MaxSwimSpeed`, `Buoyancy`,
  `BrakingDecelerationSwimming`; `walk=x,y,z` swims up and down).
- Characters and simulated bodies act on each other as in UE 5.8.4 (`conformance/unreal/probes/push_*.ues`):
  a character is blocked by a body as by a wall and pushes it at the impact point
  (`bEnablePhysicsInteraction`, `PushForceFactor`, `InitialPushForceFactor`,
  `bPushForceScaledToMass`, `bPushForceUsingZOffset`, `PushForcePointZOffsetFactor`), presses down
  on a body it stands on (`StandingDownwardForceScale`, `Mass`) and rides it; bodies bounce off a
  character, which they never move.
- Gameplay damage as in UE 5.8.4 (`damage.rs`, `conformance/unreal/probes/damage_*.ues`):
  `damage`, `pointdamage` and `radialdamage` scene commands (`ApplyDamage`, `ApplyPointDamage`,
  `ApplyRadialDamage[WithFalloff]` with inner and outer radius, falloff, minimum damage, full damage,
  prevention channel, ignored actors), `TakeAnyDamage`, `TakePointDamage` and `TakeRadialDamage`
  events, `bCanBeDamaged`, the damage type's `DamageImpulse` and `bRadialDamageVelChange` pushing
  simulated bodies (characters are never pushed by damage), and `impulse` / `radialimpulse` on
  characters (`AddImpulse`, `AddRadialImpulse`, launching a walking character) and bodies.

### Player input, cameras and real time

- Input in the style of Enhanced Input, from its public documentation (`input.rs`): actions with a
  value type (`inputaction <Name> type=bool|axis1d|axis2d|axis3d`, highest-absolute or cumulative
  accumulation), mapping contexts from keys (Unreal's `EKeys` names) to actions with modifiers
  (`Negate`, `Swizzle`, `Scalar`, `Dead Zone`) and triggers (none, `Down`, `Pressed`, `Released`,
  `Hold`, `Hold And Release`, `Tap`; actuation threshold 0.5), contexts added to a player with a
  priority (higher ones consume their keys), and the `Started`, `Ongoing`, `Triggered`, `Completed`
  and `Canceled` events. A `PlayerController` (`player=true`) runs its player's input before anything
  ticks; its bindings (`inputbind`) move the pawn with `AddMovementInput` along the control yaw (the
  same input path as `walk=`), turn the control rotation (pitch held within ±89.9°), jump, stop
  jumping, crouch and stand. The pawn takes the control rotation's axes its
  `bUseControllerRotationPitch/Yaw/Roll` ask for (yaw by default), and `bOrientRotationToMovement`
  turns it toward its movement. `press`/`release` inject keys from a scene or the MCP server;
  `inputdefaults` maps WASD, the arrows, the mouse, Space and C as the UE templates do.
- Cameras (`camera.rs`): `CameraComponent` (field of view, offset, `bUsePawnControlRotation`) and
  `SpringArmComponent` (`TargetArmLength`, `SocketOffset`, `TargetOffset`, `ProbeSize`,
  `bDoCollisionTest` pulling the camera in where the probe's sweep is blocked, control rotation,
  inherited axes, camera lag); the player's view target (`viewtarget`, with a linear blend) is listed
  in each frame as `"view"` (location, rotation, FOV), and cameras as `Actor.Camera`.
  Measured in UE 5.8.4 (`conformance/unreal/probes/input_*.ues`, `camera_arm.ues`, all matched to
  0.0001 cm): controller yaw with `bUseControllerRotationYaw`, its interplay with
  `bOrientRotationToMovement`, `AddMovementInput` from a player controller against the scripted walk,
  look input scaled 2.5° (yaw) and −2.5° (pitch) per unit, and spring arms pulled in by walls.
- Real time (`realtime.rs`): `FixedStepClock` turns elapsed wall-clock time into whole fixed steps,
  carrying the remainder and running at most a set number per call, so an embedder can run a world
  in real time and keep it deterministic step by step. `unrealrs play` uses it.

### Navigation and AI movement

- A navmesh (`navmesh min= max=` in the scene script, `World::set_navmesh`) built from the static
  blocking shapes inside its bounds, with `ARecastNavMesh`'s settings and defaults (`AgentRadius`,
  `AgentHeight`, `AgentMaxStepHeight`, `AgentMaxSlope`, `CellSize`, `CellHeight`, `TileSizeUU`): the
  shapes are rasterised into a height field, steps, ledges and low ceilings are filtered, the walkable
  area is eroded by the agent's radius, cut into tiles and into regions by a watershed
  (`MinRegionArea`, `MergeRegionSize`), outlined, simplified and split into convex polygons
  (`nav.rs`). Characters and simulated bodies are left out, as in Unreal. When a static shape is
  spawned, destroyed or moved, the tiles it touches are built again and paths over them found again.
- Paths by A* over the polygons and the funnel algorithm (`NavMesh::find_path`), partial paths to
  unreachable goals, and `navdump` to print the polygons.
- Navigation areas, query filters and links (`nav_areas.rs`): area classes (`navarea Name
  DefaultCost= FixedAreaEnteringCost= AreaFlags=`, and the stock `NavArea_Default`, `_Null`,
  `_Obstacle`, `_LowHeight`) marked on the mesh by `NavModifierVolume`s and by shapes with
  `bDynamicObstacle` (`AreaClassOverride`, `NavArea_Obstacle` by default), each out to the agent's
  radius; the null area cuts the mesh. Polygons keep to one area and `navdump` names it. Query
  filters (`navfilter Name cost=Area:x entering=Area:x exclude=Area IncludeFlags= ExcludeFlags=`,
  `moveto ... filter=Name`) change what each area costs or leave areas out; A* costs each stretch
  at its area's travel cost plus an area's entering cost, and a path gets a point wherever it
  crosses into another area. `NavLinkProxy` point links (`left= right= direction= SnapRadius=
  AreaClass=`) join the polygons nearest their ends; paths cross them end to end and pawns walk
  them straight. Measured against UE 5.8.4 (`nav_areas`, `nav_obstacles`, `nav_filters`,
  `nav_links`): every polygon and path matches, and pawns are within 0.14 cm.
- AI controllers (`spawn ... ai=true`, `AIControllerComponent`) with `moveto <Pawn> <x,y,z | Actor>`
  (`MoveToLocation` / `MoveToActor`: acceptance radius, stop on overlap, no pathfinding, partial paths)
  and `stopmove`. Path following steers the character's movement with requested velocities, turns the
  pawn to its focal point, follows a moving goal actor, and detects being blocked; frames list
  `MoveRequest` and `MoveCompleted` events and each pawn's `"paths"` (`ai.rs`). Measured in UE 5.8.4
  (`conformance/unreal/probes/nav_*.ues`): polygons match Unreal's corner for corner on 18 of 19
  probes, and paths and walks frame for frame on most; tiles with several holes can still be cut
  into other regions (open difference 9 in `conformance/unreal/README.md`).
- Focus (`focus <Pawn> <Actor | x,y,z> [priority=Default|Move|Gameplay]`, `clearfocus`,
  `ai::set_focus`): the controller's control rotation follows the highest-priority focus (pitched
  from the pawn's eyes, 64 cm up, to an actor; level for a point) and the pawn takes its yaw when
  `bUseControllerRotationYaw` is set; `strafe=` on `moveto` (`bAllowStrafe`). Matches UE 5.8.4 frame
  for frame (`probes/ai_focus.ues`).
- Blackboards (`blackboard.rs`; `blackboard <BB> Key:type ...`, `bbset`, `bbclear`): bool, int,
  float, vector, rotator, object, name, string and enum keys, observers told of each change.
- Behaviour trees (`bt.rs`; `tree <Name> blackboard=<BB>` ... `end`, `runtree`, `stoptree`): a small
  indented text format with selector, sequence and simple parallel; decorators (`@blackboard` with
  observer aborts none/self/lower/both, `@compare` (Compare BBEntries, key against key, with
  aborts), `@cooldown`, `@loop`, `@timelimit`, `@forcesuccess`, `@atlocation`); services (`+focus`, `+log`, Rust services) whose interval deviation comes from a
  seeded generator; tasks `moveto`, `wait`, `waitbb`, `rotate`, `run` (subtree), `finish`, `log`
  and Rust tasks (`AILibrary::register_task`) that may finish later (`bt::finish_latent_task`).
  Frames list `BTActive <Pawn> <task>`, `BTLog` and `ServiceTick` events. Node semantics are from
  Unreal's behaviour tree documentation; the timing (one task per tick, when a root restarts, when
  aborts and services act) matches UE 5.8.4 frame for frame (`probes/ai_bt.ues`; `LowerPriority`
  and `Self` alone, `@compare` and nested simple parallels in `probes/ai_bt_aborts.ues`: a delayed
  parallel ends in the tick its background branch finishes).
- Perception (`perception.rs`; `perception <Pawn> sight|hearing|damage|touch [...]`, `noise`,
  `reportdamage`, `reporttouch`): sight (`SightRadius`, `LoseSightRadius`,
  `PeripheralVisionAngleDegrees`, line of sight, which pawns do not block,
  `AutoSuccessRangeFromLastSeenLocation`, `MaxAge`), hearing (`ReportNoiseEvent`, `HearingRange`,
  loudness, max range), damage (`ReportDamageEvent`; applying damage does not report it) and touch
  (`ReportTouchEvent`), with `TargetPerceptionUpdated <Listener> <Target> <Sense> Sensed|Lost`
  events, each in UE 5.8.4's frame (`probes/ai_sight.ues`, `ai_damage_sense.ues`). Teams
  (`team <Pawn> <id>` on an AI controller, `spawn Pawn ... team=<id>` for a pawn class with a
  team of its own) and `DetectionByAffiliation` (`enemies= neutrals= friendlies=`) as UE 5.8.4
  applies them (`probes/ai_teams.ues`): same team friendly, any other (NoTeam included) hostile;
  sight takes a pawn without a team of its own as neutral, hearing and touch as NoTeam. Sight is
  time-sliced as UE 5.8.4 does it, at most `MaxTracesPerTick` (6) traces a frame for all
  listeners, queries taken by age plus a distance importance (fitted to `probes/ai_sight_slicing.ues`).
- Headless animation (`anim.rs`), only what changes gameplay state (no skeleton, pose or skinning):
  sequences as timed data (`animseq`, `animkey` root bone keys interpolated linearly and stored at
  the sequence's frame rate, `animnotify` notifies and notify states), montages (`montage`,
  `section`) with blends, rate scale and automatic blend out, an anim instance on characters
  (`spawn ... walk= anim=true [RootMotionMode=]`), `playmontage`, `stopmontage`, `jumpsection`,
  `nextsection` and `montagerate`, with `MontageStarted`, `MontageBlendedIn`, `MontageBlendingOut`,
  `MontageEnded` (`Completed`/`Interrupted`), `AnimNotify`, `AnimNotifyBegin` and `AnimNotifyEnd`
  events. With `RootMotionFromMontagesOnly` a montage's root motion moves and turns the character
  in place of its velocity (horizontal only while walking, gravity kept while falling), and root
  motion sources (`rootmotion <Pawn> constantforce|movetoforce|jumpforce`, override or additive,
  `IgnoreZAccumulate`, finish velocity modes) do likewise. Section flow, the `Montage_*` calls and
  the events are from Unreal's documentation; timing (single precision positions, cubic blends,
  when blends out start and montages end, notify spans, root motion around stops) matches UE
  5.8.4 frame for frame (`probes/anim_montage.ues`, `anim_rootmotion.ues`,
  `rootmotion_sources.ues`).

### Game framework and gameplay tags

- Game mode, game state and player state (`framework.rs`, `conformance/unreal/probes/framework_*.ues`):
  `gamemode GameModeBase|GameMode [pawn=<Class>] [delayedstart=true]`. At startup the game mode spawns
  its game state (`GameStateBase`, or `GameState` for `GameMode`) and logs the player in: a
  `PlayerController` and its `PlayerState` (`PlayerName`, `Score`, `PlayerId` from 256, in the game
  state's `PlayerArray`), reachable from the controller and from the pawn
  (`framework::player_state_of`, `controller_of`). The player's start is found as it logs in and
  kept (`StartSpot`): `FindPlayerStart` returns the start whose `PlayerStartTag` is the name asked
  for, else that start, else `ChoosePlayerStart`: as documented, a random unoccupied start (a
  random occupied one if all are), drawn from the world's seedable random stream (`World::random`,
  a std-only PCG32 in `random.rs`; `set seed=<n>`, default 0, saved with the scene), so runs repeat.
  Pawns spawn at the start's location and yaw.
- `GameModeBase` restarts the player at once. `GameMode` has match flow: `EnteringMap`, then
  `WaitingToStart` when play begins, `InProgress` once `ReadyToStartMatch` (no `bDelayedStart` and a
  player) or on `startmatch`, which restarts every player without a pawn; `endmatch`
  (`WaitingPostMatch`), `abortmatch`, `restartgame`. Each change is a `MatchState <State>` event, in
  the frame UE 5.8.4 has it. `AGameState::ElapsedTime` counts seconds in progress from a one-second
  timer started with the game state (`ElapsedTime <n>` events).
- A destroyed pawn is unpossessed (`UnPossess <Controller> <Pawn>`, before its EndPlay); the
  controller keeps its player state and gets a new pawn on `restartplayer <Controller> [start= |
  tag=]` (`RestartPlayer`, `RestartPlayerAtPlayerStart`). `findplayerstart`, `setscore`, `players`.
- Every hook a game mode subclass overrides in Unreal (`ReadyToStartMatch`, `ReadyToEndMatch`,
  `OnSetMatchState`, `PlayerCanRestart`, `GetDefaultPawnClassForController`, `ChoosePlayerStart`,
  `FindPlayerStart`, `OnRestartPlayer`) is a method of `GameModeRules`:
  `world.register_class("MyMode", Some("GameMode"), || Box::new(GameModeBase::with_rules(true, MyRules)))`.
- Gameplay tags (`tags.rs`, `conformance/unreal/probes/gameplay_tags.ues`): a registry
  (`tags register A.B.C` makes `A` and `A.B` valid too), per-actor containers (`tags add|remove|addleaf`),
  `MatchesTag`/`MatchesTagExact`/`MatchesTagDepth`, `HasTag`/`HasAny`/`HasAll` and their `Exact`
  forms, and tag queries (`any(..)`, `all(..)`, `none(..)`, `anyexact(..)`, `allexact(..)`,
  `anyexpr(..)`, `allexpr(..)`, `noexpr(..)`), each answer an event (`tags check`); 58 answers agree
  with UE 5.8.4's. `tags dump` prints them as JSON; save/load keeps the registry and the containers.
- The Gameplay Ability System (`gas.rs`, `abilities.rs`, `gas_script.rs`; rules from Unreal's
  GAS documentation, timing and undocumented cases from UE 5.8.4, `conformance/unreal/probes/gas_*.ues`,
  all matched frame for frame): an `AbilitySystemComponent` on an actor (`gas init <Actor>
  sets=...`) with attribute sets (`attributeset <Set> Health=100 ... clamp=Health:0:MaxHealth`,
  or Rust `AttributeSetRules` for `PreAttributeChange`, `PreAttributeBaseChange` and
  `PostGameplayEffectExecute`); gameplay effects (`effect <Name> ...`) instant, with a duration
  or infinite, periodic (executing on application or not), with `Add`, `Multiply`, `Divide`,
  `MultiplyCompound`, `AddFinal` and `Override` modifiers aggregated as documented, stacking by
  source or target (limit, duration refresh, period reset, expiration policies), granted tags,
  application and ongoing tag requirements, immunity and loose tags; abilities written in Rust
  (`GameplayAbility`) or as a list of steps (`ability <Name> ... end`), granted and activated by
  handle, by tag or by a gameplay event trigger (`gas grant|activate|cancel|event`), with costs
  and cooldowns as effects (`CommitAbility`), activation owned/required/blocked tags,
  `BlockAbilitiesWithTag`, `CancelAbilitiesWithTag`, per-actor or per-execution instancing and
  `WaitDelay` / `WaitGameplayEvent` tasks. Frames list attribute values and owned tags when they
  change (`Attr`, `GASTags`) and the effect, ability and gameplay event events; `gas dump`
  prints the state as JSON. Effect durations and periods, `WaitDelay` and cooldowns end k frames
  after the frame they start in (`World::set_timer_from_frame_end`).
- Tick prerequisites (`prereq <Actor> <Prerequisite>`, `World::add_tick_prerequisite_actor`): an
  actor ticks after its prerequisites, after the rest of its group (a prerequisite still to tick is
  moved up to where the actor was), and in the prerequisite's group if that is later; actors spawned while the frame ticks tick in that frame, at the end of their own
  group or of the group after the one spawning them, whichever is later
  (`conformance/unreal/probes/tick_*.ues`).

### Networking: the replication model

Unreal's replication *model*, headless and in one process (`net.rs`, `examples/net.ues`); not
wire-compatible with Unreal. Every rule is from Unreal's public networking documentation (Networking
Overview, Actor Role and RemoteRole, Property Replication, RPCs, Actor Relevancy and Priority,
Dormancy, the `FRepMovement` and `UCharacterMovementComponent` API pages); none was recorded in
Unreal (see Known simplifications), and `tests/net.rs` checks each one deterministically.

- `net clients=2 latency=50ms loss=0.1 seed=1` makes the scene's world a dedicated server
  (`NM_DedicatedServer`) with client worlds (`NM_Client`) joined by an in-memory net driver: latency
  one way, each way; packets lost at random from the seed, so a run repeats exactly. Each client gets
  a player controller on the server (`PC_client<N>`). `on client1 <command>` runs a command in a
  client's world (`on client1 dump`, `on client1 netstat`); frame logs (`--frames`) list every
  client's frame under `"worlds"`, and the MCP `inspect` tool takes `world=client<N>`.
- Roles (`netstat`, `net::role`, `remote_role`, `has_authority`): the server is authority; a
  replicated actor (`bReplicates`, by default pawns, player controllers, player and game states and
  `ReplicatedActor`) is spawned on clients as a simulated proxy, or an autonomous proxy on the client
  whose player controller owns it (`owner=client1`, a pawn or the controller itself); an actor a
  client spawns is its own authority.
- Properties (`Behavior::replicated_properties`, through `properties!`): conditions `InitialOnly`,
  `OwnerOnly`, `SkipOwner`, `SimulatedOnly`, `AutonomousOnly`, `InitialOrOwner`; RepNotify
  (`Behavior::on_rep`, an `OnRep` event) when the value differs from the client's, or always; a new
  actor's initial values and notifies come before its BeginPlay. Sent when changed, at most
  `NetUpdateFrequency` times a second; a lost update is sent again with current values.
  `ReplicatedActor` has `Health`, `Ammo` (owner only), `Team` (initial only) and `Score` (skip owner)
  for scripts (`prop <Actor> Health=50`).
- Movement (`bReplicateMovement`): location, rotation and velocity, quantized as `FRepMovement` does
  by default; simulated proxies are extrapolated with the velocity and their error smoothed out over
  0.1 s (`NetworkSimulatedSmoothLocationTime`, `smoothing=`), or snapped beyond 384 cm.
- RPCs (`Behavior::rpcs`, `Behavior::rpc`, `net::call_rpc`; `rpc <Actor> <Function> [args]`):
  `Server`, `Client` and `NetMulticast`, routed as the documentation's table says; reliable ones
  arrive once and in order despite loss, unreliable ones are lost with their packet. A Server RPC
  called on a client that does not own the actor is dropped with Unreal's warning (`RPCDropped No
  owning connection for actor ...`). Every actor has `ServerInput x,y,z` (a character's walk input,
  so a client can steer its pawn), and `ServerLog`, `ClientLog`, `MulticastLog`.
- Blueprint: `var Health = 100 replicated` (or `replicated=owner`, `skipowner`, `initial`, `simulated`,
  `autonomous`, `initialorowner`), with `repnotify` (or `repnotify=always`) to run the class's
  `OnRep_Health` when a client receives it; setting it in Blueprint runs `OnRep_Health` there too, as Set
  w/ Notify does. A class replicates with `defaults bReplicates=true`. `event ServerFire(Target) server
  reliable` (or `client`, `multicast`) declares an RPC; calling it sends it through the net driver, and in
  a standalone game it runs at once. Actor arguments travel as their names. Nodes: `HasAuthority`,
  `GetLocalRole`, `GetRemoteRole`, `IsLocallyControlled`, `GetOwner`, `SetOwner`, `GetNetMode`, `IsServer`,
  `IsDedicatedServer`, `IsStandalone`. Clients get the scene's script classes and types.
- Prediction (`net ... predict=true`): a client moves the character it controls (its autonomous proxy) at
  once by its own input, saves each frame's move and sends it with a time stamp (`ServerMove`). The server
  moves the character by those inputs and sends back the time stamp of the move it last moved by, with
  where that left it. Within √3 cm (`MAXPOSITIONERRORSQUARED` 3) the prediction stands. Otherwise the client
  takes the server's position and velocity and moves again by its later saved moves (`ClientAdjustPosition`,
  `ClientUpdatePosition`), logging `NetCorrection`. The client gets the character's movement settings with
  its spawn. Actors of the map (spawned after `net`) that do not replicate are loaded on each client too, as
  `bNetLoadOnClient` does, so a predicting client has the floor to walk on.
- Relevancy: `bAlwaysRelevant`, ownership, `bOnlyRelevantToOwner`, `bNetUseOwnerRelevancy`,
  attachment and `NetCullDistanceSquared` from the connection's pawn; an actor irrelevant for 5 s
  (`RelevantTimeout`) is destroyed on that client and spawned again once relevant. `NetPriority`
  orders each update. Dormancy (`NetDormancy=dormantall|initial`, `flushdormancy`).

### Game logic in Blueprint script

Game logic can also be written in the scene itself, as Blueprint script classes: the text form of a
Blueprint class's variables, event graph and functions, using Blueprint's event and function names.
A class block defines a class that `spawn` lines and `SpawnActor` can then use, so an agent can build
a game entirely through the MCP `exec` tool or the play server's `/exec`, without compiling Rust:

```text
class BP_Pickup : Actor
  defaults radius=25 collision=overlap tag=color:ffd040
  var Points = 1
  event ActorBeginOverlap(Other)
    if Other == GetPlayerPawn(0)
      let game = GetActorOfClass("BP_Game")
      game.Score += Points
      PrintString("Collected " + GetObjectName(self))
      DestroyActor(self)
    end
  end
end
spawn BP_Pickup Coin1 loc=300,0,60 Points=2
```

- `defaults` gives what a `spawn` line would (shapes, collision, movement, tags, properties);
  `var` declares variables, which are the actor's properties (set them on a spawn line, see them in
  `inspect`).
- Events: `BeginPlay`, `Tick(DeltaSeconds)`, `EndPlay`, `ActorBeginOverlap(Other)`,
  `ActorEndOverlap(Other)`, `Hit(Other, Location, Normal)`, `AnyDamage(Damage, InstigatedBy,
  DamageCauser)`; functions are called directly, on another actor as `actor.Fn(...)`, or by
  `SetTimerByFunctionName`.
- A class derives from a built-in class (`Actor`, `Pawn`, `Info`, ...), whose own logic runs first,
  or from another script class, whose variables, defaults, events and functions it inherits.
- Statements: `let`, `=`, `+=`, `if`/`elif`/`else`, `while`, `for x in`, `return`, `break`,
  `continue`. Values: Blueprint's int, float, bool, string, vector, rotator, actor reference and
  array; `7 / 2` is 3 and `7.0 / 2` is 3.5, integers are 32-bit and wrap, and dividing by zero gives 0,
  as UE 5.8.4 does.
- Around 80 functions by their Blueprint node names: actor transforms, velocity and impulses,
  `SpawnActor`, `DestroyActor`, `GetPlayerPawn`, `GetActorOfClass`, `GetAllActorsOfClass`, tags,
  `ApplyDamage`, timers, random numbers, math, vectors, `PrintString` and `SetHUDText`. The full list
  is in `crates/unrealrs-engine/src/blueprint.rs`.
- A run-time error stops only that event and is logged as `ScriptError <Class>.<Event>: ...`, as is
  an event that runs away.

`examples/collector_bp.ues` is the `collector` sample game written this way, with no Rust. A test
plays it beside the Rust version and checks that every frame's positions, events and HUD are the same.

### Sound and on-screen UI

A game can play sounds and show widgets as well as the HUD text. The engine only records them, so they
never change the world; the play page plays the sounds with Web Audio and lays out the widgets in HTML.

- Sounds are synthesised, so a game needs no audio files. Built in: `Coin`, `Jump`, `Shoot`, `Hit`,
  `Explosion`, `Click`, `Pickup`, `PowerUp`, `Win`, `Lose`. The `sound` command defines more, one tone
  or several in turn:
  `sound Zap wave=saw freq=800 to=200 dur=0.1 then wave=sine freq=300`. Blueprint's
  `PlaySound2D(sound[, volume, pitch])` and `PlaySoundAtLocation(sound, location[, volume, pitch])` play
  them, as does the `playsound` command. A sound at a location is quieter with distance and panned by
  where it is.
- Widgets are text blocks and progress bars at one of nine anchors (`top-left`, `top`, `top-right`,
  `left`, `center`, `right`, `bottom-left`, `bottom`, `bottom-right`), stacked in the order they were
  made. A widget is created the first time it is named: `SetWidgetText(name, text[, anchor])` or
  `SetWidgetPercent(name, 0..1[, anchor])`. After that, `SetWidgetColor(name, "rrggbb")`,
  `SetWidgetVisibility(name, visible)` and `RemoveWidget(name)` change it. The `widget` command does the
  same from a scene. `inspect` and `screenshot` list the widgets.
- The page draws the world with WebGL at the window's full size when it can, and with its software
  renderer otherwise (or with `?renderer=software`).

`examples/collector_bp.ues` plays sounds when you collect a coin, a turret fires, a bolt hits you or the
game ends. It also shows a time bar and an end message.

### Models

A scene can show models from files: Wavefront OBJ with its MTL materials, and glTF 2.0 as `.gltf`
(with data URIs or `.bin` files) or `.glb`. `model=<file>` on `spawn` reads one relative to the
script's folder, the way Unreal's own importer (Interchange, default settings) reads it. The test
`crates/unrealrs-engine/tests/models.rs` checks this against what UE 5.8.4 imported from the same files.

- **OBJ:** a point `x y z` lands at `(x, -y, z)` in cm. Polygons are ear-clipped as Unreal cuts
  them, concave ones included.
- **glTF:** metres become cm and y-up becomes z-up: `(x, y, z)` lands at `(100x, 100z, 100y)`.
  Every node's transform is baked in, and all the scene's meshes are combined into one model.
- **Colours and textures:** each triangle takes its material's colour, from an MTL's `Kd` or a
  glTF `baseColorFactor`. A texture (PNG or JPEG, decoded without any library) multiplies it: an
  MTL's `map_Kd` replaces its `Kd`, as Unreal's import does, and a glTF's `baseColorTexture` is
  multiplied by its factor. A triangle is drawn in one colour, its texture averaged over its UVs.
  This suits low-poly models coloured from a palette texture; a detailed texture shows only as
  each face's mean colour.
- **UVs and normals** are read as Unreal makes them: an OBJ's `vt` with v flipped, a glTF's
  `TEXCOORD_0` as written, a glTF's `NORMAL` in Unreal's axes. An OBJ's normals are made from its
  faces, smoothed across edges whose `vn` indices agree (`model.normals`). The page shades each
  face flat.
- **An actor with a model draws the model, not its collision shapes.** Unreal hides collision in
  game the same way. `modelloc=`, `modelrot=` and `modelscale=` place the model on the actor, such
  as a character's feet at its capsule's base: `spawn Pawn Hero capsule=34,88 ... model=hero.glb
  modelloc=0,0,-88`.
- **An actor with no other shape** also collides with the model's triangles, as a static triangle
  mesh (Unreal's "complex as simple"), so it cannot move. A moving actor needs a shape of its own
  (`radius=`, `box=`, `capsule=`) beside its model.
- `model <file>` prints a model's triangle count, bounds and materials, so an agent can size and
  place it.
- A Blueprint class may name a model in its `defaults`. The model is read when the class is
  defined, so `SpawnActor` needs no file access. `save` and `load` keep models, by file name.

Skinned meshes and animation are not read. `examples/garden.ues` is a scene built this way, with a
GLB hero, OBJ trees, an OBJ house coloured by a palette texture and glTF crates
(`examples/models/`).

### Game logic in Rust

Implement `Behavior` (the overridable actor events) and register it as a class. The `properties!` macro
exposes fields to the script, the JSON dump and save/load:

```rust
struct Turret { range: f64, label: String }

impl Behavior for Turret {
    fn tick(&mut self, me: ActorId, world: &mut World, dt: f64) { /* ... */ }
    properties! { "Range" => range, "Label" => label }
}

world.register_class("Turret", Some("Actor"), || Box::new(Turret { range: 100.0, label: String::new() }));
```

Behaviours also hear of damage taken (`take_damage`, after `TakeAnyDamage` is logged) and, on AI pawns,
of their perception's updates (`target_perception_updated`, as `TargetPerceptionUpdated` is logged).
Game code spawns actors during play with their properties set before BeginPlay
(`World::spawn_deferred`, Unreal's `SpawnActorDeferred` + `FinishSpawning`), gives a character an AI
controller (`ai::possess`, what `ai=true` does) and runs the scene's behaviour trees on it: blackboards,
trees and Rust tasks and services live in `World::ai`, so a world factory can register tasks for every
way a scene runs (`run`, `mcp`, `play`, `reset`).

See `crates/unrealrs-engine/tests/` for worked examples (`composition.rs` for these together, and
`crates/unrealrs-cli/src/arena.rs` for a whole game).

## Feasibility

The reference project, [sculta](https://github.com/wrong-nebula/sculta), is a useful guide mostly for what it
does *not* do: it does not reimplement Blender's data model, `bpy`, or `.blend`. It replaces one headless
workflow (mesh modelling for agents) with a small engine and its own script language, and uses real Blender
only as a benchmark baseline. The same strategy is what makes an Unreal counterpart tractable.

**Practical in Rust**

- Gameplay framework: actors, components, world, tick, timers, game mode and controllers (done here).
- Math and transform conventions, matched to the documented behaviour (done here).
- Collision queries on primitive shapes, and simulated rigid bodies (done here, matching UE 5.8.4 for
  spheres, balls hitting balls, free flight, boxes sliding flat, stacks, sleeping and head-on hits;
  boxes tumbling after they land out of square are approximate).
- Navigation, AI movement, focus, blackboards, behaviour trees and perception (done here); the
  replication *model*: roles, property replication, RPCs, relevancy and dormancy, between in-process
  worlds (done here, from the documentation; not wire-compatible).
- Deterministic, fast, embeddable simulation: the main thing real Unreal cannot offer headless.

**Possible but expensive**

- Reading `.uasset` / `.umap`: the format is undocumented and changes per engine version. Levels are
  exported from inside Unreal instead (`conformance/unreal/export/export.sh`, see `docs/uasset.md`).
- Blueprints: the logic lives in assets as bytecode, so running existing Blueprint projects needs both the
  asset reader and a VM.
- Behavioural parity for character movement, Chaos physics and animation (the Gameplay Ability
  System's basics are done here).
- Wire compatibility with real Unreal clients or servers.

**Out of reach or out of scope**

- Rendering (Nanite, Lumen), the editor, and loading C++ game modules or plugins.
- Running an existing Unreal game unmodified. Real projects are C++ and Blueprint code against Unreal's
  exact API; a Rust runtime can mirror the concepts, not host that code.

So the honest target is "a headless Unreal-style simulation runtime with Unreal's concepts and conventions",
not "a drop-in replacement for Unreal".

## Constraints

- **Clean-room.** Unreal's source is available but licensed under Epic's EULA, which does not allow reusing
  it in another engine. This code is written from the public documentation and observable behaviour only.
- **Conformance is checked against real Unreal only in part.** The tests assert documented conventions,
  closed-form geometry and physics, and agreement between independent methods on random cases.
  `conformance/unreal` records scenes in UE 5.8.4 for `unrealrs compare`; so far that covers character
  acceleration and braking, air control, walking, falling, floors, ledges (`bCanWalkOffLedges`, `PerchRadiusThreshold`, `PerchAdditionalHeight`), standing on edges, moving and turning bases, step-up and KillZ, walking and bouncing on static triangle meshes, turning to face the input, bouncing and sliding projectiles, rigid bodies, overlap and hit events, crouching, where a blocked move stops, and navigation: navmesh polygons, paths and AI movement. Behaviour learned from
  those recordings is black-box observation, consistent with the clean-room rule above.

## Known simplifications

- An actor moves by sweeping only its own (root) shape, without rotation, as UE 5.8.4 does; a spinning
  box projectile still meets a wall up to 0.04 cm off Unreal's (`sweep_shapes.ues` `PSpin`). Only
  characters and bouncing projectiles are pushed out of shapes they start inside (simulated bodies
  are, by their contacts); a character only out of walls, not floors (those keep their own rules).
- Swimming covers box-shaped water volumes only, and a character never jumps out of the water
  (`JumpOutOfWaterPitch`, `OutofWaterZ`, `MaxOutOfWaterStepHeight` are read but unused: in UE 5.8.4
  no swimmer was seen to, with no controller, an AI controller or a player controller at any
  control pitch, `swim_jump.ues`). Character movement rides moving and turning floors (based movement,
  `bIgnoreBaseRotation`), but only the base's location and yaw are followed, and tick order is
  emulated only as far as recordings show it (a character ticks after what it has stood on).
  Acceleration and braking, walking and in the air, follow Unreal's settings, fitted to recordings,
  separate braking friction and braking sub-steps included.
- Triangle meshes are static only (no simulated or swept meshes), have no per-triangle
  materials, and a body touching one uses the deepest triangle's contacts merged with those
  of triangles along the same normal, solved round their outline as UE 5.8.4 solves a
  triangle's; a box landing across the seam of two triangles tilts differently from UE 5.8.4
  (open difference 12 in `conformance/unreal/README.md`). `mesh=` reads an OBJ's positions
  and faces as written (no materials, or axis or unit conversion); `model=` reads it as Unreal
  imports it (see "Models").
- Bounces use one restitution and one friction factor; a sliding projectile does not roll or turn.
  Rolling off a slope's side edge differs from UE 5.8.4 after the first few frames, and with
  `MinFrictionFraction` a slide on a slope brakes every frame where Unreal brakes in only some
  (open difference 2 in `conformance/unreal/README.md`).
- Tick groups are `PrePhysics`, `DuringPhysics`, `PostPhysics`, `PostUpdateWork`. An actor's
  components tick with it, so a tick prerequisite moves them too, and
  `AddTickPrerequisiteComponent` waits for the component's whole owner. Within a group actors tick
  in spawn order, except that from the frame after, the first two actors spawned while a frame
  ticked go first and later ones last, as in eight UE 5.8.4 probes (open difference 13 in
  `conformance/unreal/README.md`).
- Game framework: one local player; no map travel, so `restartgame` leaves and re-enters the same
  world; no spectators; `ChoosePlayerStart` draws its random start from unrealrs's own seeded
  stream, so it cannot pick the start a given Unreal run picks (the probes spawn a tagged start
  after login for this reason); a start counts as occupied when a pawn's location is within twice
  its capsule's radius and half height; and a player's name is `Player`, where Unreal uses the
  computer's.
- The navmesh has no detail mesh, segment or smart links (a link is walked straight to its far
  end), and no per-agent navmeshes; a tile with several holes can be cut into other regions than
  Unreal's. Rebuilt tiles are used a fixed six frames after the change,
  where Unreal builds them in the background over a time that varies with the size of the change.
  A destroyed actor's stimuli are dropped without an event (a choice: not yet recorded in Unreal).
  Sight's time-slicing is fitted, not exact: with many queries the frame a target is first seen or
  lost can differ from UE 5.8.4's by a frame or a few (`probes/ai_sight_many.ues`,
  `ai_sight_slicing.ues` in the conformance results); Unreal's time budget per tick
  (`MaxTimeSlicePerTick`) and asynchronous traces are not modelled. A target that turns friendly or
  neutral to a listener that may not detect it stays sensed, without a `Lost`, as in UE 5.8.4.
  There are no `BTTask_SetKeyValue`-style key-to-key operations, EQS, or prediction and team senses.
- Gameplay Ability System: magnitudes are plain numbers (no scalable floats, curve tables, levels,
  set-by-caller, attribute-based or custom calculations, no executions); attributes are `f64` where
  Unreal keeps `float` (values are compared to three decimals); no prediction or replication,
  `MaxDuration`, overflow effects, `bDenyOverflowApplication`, removal tag requirements, effects
  that remove others or grant abilities, periodic inhibition policies, or ability triggers other
  than gameplay events; `TryActivateAbilitiesByTag` takes abilities whose tags have all the given
  ones; gameplay cues are only logged (`GameplayCue <Actor> <Tag> Executed|OnActive|Removed`) and
  were not recorded. The ability system's attribute sets are not saved with the scene.
- Animation keeps no pose: root motion comes from a root bone track only, rotations between keys
  are interpolated component by component, a montage has one slot track playing one sequence, and
  there are no blend spaces, anim graphs, curves, branching points, sync groups or montages
  started from notifies. Sequences are defined in the scene script (no import). A step-up that
  makes no headway against a wall is kept under a montage's root motion and not otherwise, fitted
  to two recorded cases (`anim_rootmotion.ues` `R8`, `rootmotion_sources.ues` `S11`).
- Class and actor names are case-insensitive strings rather than interned `FName`s.
- Input: several explicit triggers on one mapping trigger when any one does (no implicit or blocker
  triggers, no chorded actions, no per-player input modifiers or `bConsumeInput` off); the highest
  absolute value is taken axis by axis; Only player
  controllers turn their pawns by the control rotation (AI controllers turn theirs as before). The
  spring arm's probe ignores characters and projectiles rather than using a Camera channel, and has
  no rotation lag. The `play` page draws at up to
  960×540 pixels (scaled to the window) with flat shading and no anti-aliasing; translucent
  (overlap) shapes are sorted by their farthest corner among themselves.
- Replication is modelled from the documentation only: no recording compares it with Unreal, whose
  server and clients are separate real-time processes, so its timing is not frame-for-frame
  repeatable. Prediction is off unless `predict=true`, when an autonomous proxy takes the server's
  position (snapped) as updates arrive. With it on, the server moves a predicted character by the
  input of the last move it received, on its own clock: moves are not combined or sent again, a
  client's move does not carry its own location, and replaying moves after a correction raises that
  character's hit and overlap events again; map actors spawned before `net` are not loaded on clients;
  no bandwidth limit (so `NetPriority` only orders), no `DORM_DormantPartial`, `COND_Custom`, push
  model, replication graph or Iris, no replicated subobjects or attachment, no map travel or login
  flow per client; RPCs run when the next frame's net update routes them, and a packet arrives at
  the earliest the frame after it is sent. The game mode's single local player is not tied to a
  connection.
- Blueprint script: `Delay` and `RetriggerableDelay` are the only latent nodes (no latent `MoveTo`),
  there are no sets, and scene `row` values cannot hold spaces
  (a data table's CSV file can); a class is
  defined for the session's world (a `reset` drops it, and `save` does not write it). The maths,
  comparison and text functions and operators are recorded against UE 5.8.4
  (`probes/bp_library.ues`: 32-bit wrapping integers, division by zero giving 0, `Round`'s halves,
  float and vector text, vector and rotator `==` tolerances); the actor and world functions follow
  Blueprint's names and documented behaviour but are not recorded call by call. `Atan2` is this
  script's own: Unreal's math library has no function of that name.
- Saved scenes round numbers to 1e-4, leave out timers and transient framework actors, and can only be
  loaded before play begins. A property must be settable to survive a round trip.

## Suggested next steps

1. Input and cameras: record Enhanced Input itself (mapping contexts, triggers' timing, injected
   keys) and the camera manager's view target blends, camera lag and pawns' eye heights, which
   unrealrs now models from the documentation only.
2. What is left of open differences 1 and 2 in `conformance/unreal/README.md` varies with where a lane
   is and looks like rounding inside Unreal.
3. Rigid bodies: the frame a sliding contact starts matches Unreal, but a lasting contact is settled
   rather than warm-started, so resting boxes do not jitter as Unreal's do and boxes tumbling after
   a landing differ by a few cm, drifting sideways the other way from Unreal's; a ball hit at rest
   spins differently (`rigid_ball_hit.ues` `NearA`). A plain warm start of the pushes was measured
   and changes nothing systematic; Unreal's resting boxes in their second frame of contact move as
   if friction held each point where the contact was found the step before (open difference 5 in
   `conformance/unreal/README.md`): a probe varying how a box first touches (falling onto the
   floor from 0.01–1 cm, sliding 5–20 cm/s) would separate that from the start of the step.
4. Characters pushing boxes: the boxes tip and tumble differently once pushed (open difference 11
   in `conformance/unreal/README.md`), and a light plank under a heavy character is not held by
   the floor.
5. Compound bodies landing on an edge or rim while turning, and rolling on a rim (the engine's
   cone), differ by up to tens of cm once they tumble, as boxes do (open difference 5). A capsule
   lying on the floor, pushed near one end, rolls faster about its axis and yaws less than in
   Unreal (`single_capsule.ues` `Side`); a wedge tipping off a ledge turns 24% faster in its first
   frame (`single_convex.ues` `Wedge`).
6. Swimming at a wall: which moves step up rather than slide for a few swimmers swimming up, and
   leaving the water at a ledge from deep water (open difference 8).
7. Triangle meshes: bodies' contacts with meshes (a ball rolling down a mesh slope, boxes
   landing on terrain; open difference 12), and projectiles rolling off a slope's side edge
   (open difference 2).
8. Navigation: one watershed tie in a corner of `nav_regions` (open difference 9), and Unreal's
   time-sliced tile rebuilds. With a ridge the mesh crosses, Unreal walks straight over rather
   than take a link a little longer that unrealrs's A* prefers, and starts a path at a tile corner
   from another polygon (unstored recordings); segment and smart links are not modelled.
9. Game framework: where actors spawned mid-frame join their group's tick order (open difference 13),
   spectators and `bStartPlayersAsSpectators`, AI controllers with player states (`bWantsPlayerState`),
   several players, and `MinRespawnDelay`.
10. AI: pin down Unreal's sight query ordering exactly (the fitted age-plus-importance rule leaves
   frames of difference in `ai_sight_many`/`ai_sight_slicing`; the recorder's `sighttrace` log of
   each frame's traces is the data to fit against), including the time budget; touch sensed from
   real overlaps rather than reported.
11. Networking: record a dedicated server and `-game` clients with `-nullrhi` on localhost to check
   roles, initial-only and owner-only properties, RepNotify order and the relevant timeout against
   Unreal; client-side prediction and correction for autonomous character movement.
12. Gameplay Ability System: record gameplay cues (an actor with `IGameplayCueInterface`),
   retriggered abilities, level-scaled magnitudes and executions; check whether every Unreal timer
   set before the timer manager ticks counts from the end of its frame, as the ability system's do
   (`World::set_timer` counts that frame).
13. Animation: record sequences with several tracks blended, montages with several slots and
   branching points, `RootMotionFromEverything`, root motion while swimming, on moving bases and
   in multiplayer, more root motion sources (`RadialForce`, `MoveToDynamicForce`) and their
   `Priority` and `AccumulateMode` interplay; an import of sequences from a JSON export.
