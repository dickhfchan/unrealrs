# Unreal conformance recorder

Replays an unrealrs scene script in real Unreal Engine (headless) and records every actor's pose each
frame in the JSONL format `unrealrs compare` reads. This is the Unreal half of the conformance
harness described in the top-level README.

```sh
conformance/unreal/record.sh examples/walk.ues ue_walk.jsonl
cargo run --release -p unrealrs-cli -- run examples/walk.ues --frames rs_walk.jsonl
cargo run --release -p unrealrs-cli -- compare rs_walk.jsonl ue_walk.jsonl 0.01

# lob.ues uses `gamemode`, whose framework actors the recorder does not create:
cargo run --release -p unrealrs-cli -- compare rs_lob.jsonl ue_lob.jsonl 0.01 \
    --ignore GameModeBase_0,PlayerController_0,Pawn_0
```

Requirements: Unreal Engine 5.8 (`UE_ROOT`, default `/Volumes/Lexar/Applications/UE_5.8`) and Xcode
selected with `xcode-select`. The script builds the project's C++ module on first use (a few minutes);
a recording then takes about 15 s plus engine startup. It runs with `-nullrhi`, so no shaders are
compiled and the Metal Toolchain is not needed.

`UnrealRsConformance/` is a minimal C++ project: `AConformanceGameMode` spawns `ASceneRecorder`, which
parses the script, spawns the scene, feeds input with `AddMovementInput` / `Jump` ahead of the movement
components each frame, and writes the recording. `-benchmark -fps=60` fixes the step at 1/60 s.

- `Actor` / `StaticMeshActor` with `box=`, `capsule=` or `radius=` becomes an actor whose root is a
  `UBoxComponent`, `UCapsuleComponent` or `USphereComponent` (a `USceneComponent` without a shape);
  `vel=`, `gravity=`, `bounce=` add a stock `UProjectileMovementComponent`; `lifespan=` and `attach`
  map to `SetLifeSpan` and `AttachToActor`; `scale=` sets the actor's scale.
- `add <Actor> <Name> box=|capsule=|radius= [loc=] [rot=] [scale=] [collision=] [parent=<Name>]`
  registers another shape component on the actor, attached to its root or to the shape `parent=`
  names, with that relative transform. Each such shape is recorded every frame as `Actor.Name`,
  after the actors, from its world transform.
- `Pawn` + `capsule=` + `walk=` becomes a stock `ACharacter` with no controller. Any other key that
  names a `UCharacterMovementComponent` property (`MaxAcceleration=500`, `Velocity=600,0,0`,
  `bOrientRotationToMovement=true`, `RotationRate=0,90,0` as pitch,yaw,roll, ...)
  sets it; unrealrs reads the same names.
- `gamemode`, `PlayerStart`, `trace` and `dump` are skipped (logged); anything else unsupported stops
  the run with an error.

## Probe scenes

`probes/` holds small scenes written to measure one behaviour each; they run in both engines.

| scene | measures | UE 5.8.4 result |
|---|---|---|
| `floor_band.ues` | where a character standing just above a floor settles; whether a non-moving actor below `kill_z` is destroyed | floor gaps of 1.9–2.4 cm are kept, any other gap becomes 2.15 cm; the buried box survives |
| `floor_reach.ues` | the edges of that band, and how far below a character a floor may be for it to start out walking | 1.88 cm is corrected, 1.9 kept; 47.4 cm snaps down, 47.5 falls (with gravity from the first frame) |
| `ledges.ues` | walking off ledges 3–60 cm high; walking into a 60° ramp | at full speed, drops up to 50 cm are walked down (the character stands on the edge 9.5 cm lower first), 60 is fallen; on landing mid-frame the character still covers the frame's full walking distance |
| `edges.ues` | characters at rest perched on a platform's corner 10–20.5 cm past it; characters walking off at 0.5 cm a frame over 200 and 30 cm drops | a character stands on the corner, however steep the contact with its rounded bottom, until the corner is less than 0.15 cm inside its rim; then it falls or steps down |
| `step_up.ues` | walking at full speed into steps 5–50 cm high; walking slowly (0.5 cm a frame) into 20 and 44 cm steps | steps up to 45 cm (`MaxStepHeight`) are climbed in one frame that keeps the whole move, ending perched on the step's edge; higher ones block. A slow walker climbs once the edge would be at least 0.15 cm inside its rim, as for standing on edges |
| `step_limit.ues` | steps of 44.6–45.4 cm climbed standing 1.9 or 2.15 cm above the floor; 19.6–20.4 cm with `MaxStepHeight=20`; a staircase | the limit is the step's height above the floor the character stands on, not above its capsule: 45.0 climbs, 45.2 does not, at either gap; 20.0 and 20.2 likewise |
| `edge_limit.ues`, `edge_limit_fine.ues` | the same limit for capsule radii 10, 20 and 40, in steps of 0.01 cm | 0.15 cm inside the rim stands, 0.14 falls, for all three radii |
| `air_control.ues` | fifteen characters falling in open space with different `AirControl`, `MaxAcceleration`, `MaxWalkSpeed`, `FallingLateralFriction`, `BrakingDecelerationFalling`, starting `Velocity` and input | falling, horizontal velocity follows the walking rules with `FallingLateralFriction` and `BrakingDecelerationFalling` (both 0 by default) in place of the ground's, and `MaxAcceleration × AirControl` (0.05) as acceleration, doubled up to full control below 25 cm/s; a falling character moves by the average of its old and new velocity each frame |
| `projectile_settle.ues` | balls dropped onto a floor from 1–100 cm; balls resting on it given 30–300 cm/s along it | bounces end below 5 cm/s, as in unrealrs; a sliding ball loses 20% of its speed at the first contact, then 0.2 × 980 cm/s² (3.267 cm/s a frame), and stops on the frame it would drop below 5 cm/s; it rests about 0.1 cm above the floor |
| `acceleration.ues` | nine characters with different `MaxAcceleration`, `GroundFriction`, `BrakingDecelerationWalking` and `MaxWalkSpeed` speeding up, letting go, reversing, turning 90° and walking at half input | speed rises by `MaxAcceleration` × input length (2048 cm/s² by default) up to `MaxWalkSpeed` × input length; with input, friction turns the velocity toward it (`v -= (v − dir·|v|) · min(GroundFriction·dt, 1)`) before acceleration is added; without input, speed falls by `GroundFriction × 2 × speed + BrakingDecelerationWalking` per second |
| `overspeed.ues` | characters at 600 cm/s switched to half input (a 300 cm/s cap) along, at 45° to, across and against their motion, under three frictions | over the cap they brake as without input, with acceleration added; braking stops at the cap only if the velocity points at all along the input |
| `overspeed_cap.ues` | characters at 600 cm/s switched to input whose cap lies 0.1–8 cm/s below the speed one frame of braking leaves, at 0°, 45° and 80° to their motion | braking keeps its speed only while it stays more than √1.01 times the cap (squared speed over 1.01 × cap²): 2 cm/s above a 404 cm/s cap is held to the cap, 2.1 keeps its speed; `overspeed_cap_fine.ues`, at 4344 cm/s, puts the ratio between 1.004985 (held) and 1.004988 (kept) |
| `braking_stop.ues` | slow, steady braking from 600 cm/s | a character stops once braking would leave it at 10 cm/s or less; by friction alone, below about 0.023 cm/s |
| `projectile_slide.ues` | balls moving at 100 cm/s dropped from 0.05–5 cm | when the bounces die out the ball slides as above; the switch from bouncing to sliding is fitted in unrealrs (`SLIDE_SPEED`) |
| `blocked_projectile.ues` | balls without `bounce=` moving 0.5–100 cm a frame into a wall, head-on and at 30–80°, as spheres, boxes and capsules, and falling onto a floor | a blocked move stops short of the contact, back along the move, by a tenth of the move's length (at least 0.1, at most 1 cm) plus a thousandth of it: 1.01 cm for 10 cm a frame, whatever the angle or shape; nearer than that, it does not move |
| `blocked_pullback.ues` | that pull-back for moves of 0.3–1000 cm, and the smallest advance still made | 0.1003 cm at 0.3, 0.1515 at 1.5, 0.707 at 7, 1.015 at 15, 2.0 at 1000; 0.000399 cm of advance is not made, 0.0005 is |
| `blocked_walk.ues` | characters at full speed (0.5–20 cm a frame) walking into a wall from 0.02–9.9 cm away, at 30–60° to it, and into a 60 cm step and a 60° ramp | each blocked move stops short as above; the rest of the move is then made again (lifted, as a step-up) and stops short again, sliding along the wall if at an angle; the velocity becomes the ground covered, so the character creeps up to about 0.1006 cm from the wall |
| `orient_rotation.ues` | characters with `bOrientRotationToMovement` turning 90°, 135° and 180° either way, across ±180°, under rates of 0, 90, 200, 360 (default), 720 and −1 deg/s, with analog input, letting go, falling, starting tilted, and with the property off | yaw turns toward the input direction (not the velocity) by `RotationRate.Yaw × dt` a frame, the shorter way, stopping exactly on it; exactly half a turn goes toward lower yaw; with no input yaw holds though the character is still moving; pitch and roll level out at their own rates, input or not; 0 never turns, a negative rate turns at once; the same while falling; off, the character never turns |
| `attach_components.ues` | shapes added to actors, chained three deep with rotation, offset and uniform or non-uniform scale, on still and moving actors; blocking shapes carried ahead of, behind and on overlap-only or shapeless actors moving into a wall | every shape's world transform is its relative transform composed up the chain; only the actor's own (root) shape is swept: a blocking shape attached to it passes into the wall, and an actor whose root does not block passes through. Other movers still stop at an attached blocking shape |

These are observations of a black box: unrealrs is clean-room (see the top-level README), so its
behaviour is designed from recordings like these and from public documentation, not engine source.

## Results against UE 5.8.4

Stock settings throughout, tolerance 0.01 cm, framework actors ignored for `lob.ues`:

| scene | largest location error | first frame beyond tolerance |
|---|---|---|
| `examples/walk.ues` | 0.0002 cm | none |
| `probes/acceleration.ues` | 0.0001 cm | none |
| `probes/overspeed.ues` | 0.0001 cm | none |
| `probes/overspeed_cap.ues` | 0.0001 cm | none |
| `probes/overspeed_cap_fine.ues` | 0.0001 cm | none |
| `probes/braking_stop.ues` | 0.0001 cm | none |
| `probes/air_control.ues` | 0.0003 cm | none |
| `probes/floor_band.ues` | 0 | none |
| `probes/floor_reach.ues` | 0 | none |
| `probes/ledges.ues` | 0.0001 cm | none |
| `probes/edges.ues` | 0.04 cm | 12 (`P19_9`, falling past the edge, open difference 2) |
| `probes/edge_limit.ues` | 0 | none |
| `probes/step_up.ues` | 0.48 cm | 10 (`Slow44` stops short of the face, open difference 1) |
| `probes/step_limit.ues` | 0.25 cm | 1 (characters spawned exactly 2.4 cm up: Unreal moves them to 2.15 once they walk) |
| `probes/edge_limit_fine.ues` | 0.43 cm | 4 (characters falling past the edge, open difference 2) |
| `probes/blocked_projectile.ues` | 0.0001 cm | none |
| `probes/blocked_pullback.ues` | 0.0001 cm | none |
| `probes/blocked_walk.ues` | 0.81 cm | 6 (open difference 1) |
| `probes/attach_components.ues` | 0.0001 cm | none |
| `probes/orient_rotation.ues` | 0.0001 cm, 0.0003° | none |
| `examples/lob.ues` | 0.0001 cm | none |
| `probes/projectile_settle.ues` | 0.0001 cm | none |
| `probes/projectile_slide.ues` | 0.0001 cm | none |

`walk.ues` and `lob.ues` now match frame for frame. Where a blocked move stops (below) accounted for
the Hero creeping up to the wall and sliding along it, and for the ball's bounces and slide. Jumping
along the wall, a falling move blocked by it makes the rest of the frame at the frame's final velocity
rather than its average (0.136 cm lower that frame), and a move closing on the wall at 0.056° counts as
a hit. Characters falling past an edge still slide off its corner differently (open difference 2).

Open differences:

1. **Stopping at obstacles it cannot walk up.** Walking into a wall or a step too high to climb is
   now modelled (see 2), but three cases still differ. In one lane of `blocked_walk.ues` (`Wf9`, a wall
   9 cm away at 10 cm a frame) Unreal does not make the rest of the blocked move again, where every
   other lane does: 0.81 cm for a frame. Against a 60 cm step (`blocked_walk.ues` `H*` lanes) Unreal
   sometimes ends up to 0.9 cm nearer than its own pull-back allows after a failed step-up (for example
   0.376 cm from the face where 1.01 would be expected); what moves it is not known. In `step_up.ues`,
   `Slow44`, walking 0.5 cm a frame until it would touch a 44 cm step exactly, stops 0.1005 cm short;
   unrealrs's step-up instead lands it on the floor right against the face, 0.1 cm further on, and it
   climbs a frame later with that lead (0.48 cm apart while climbing). This predates the change. In `blocked_walk.ues`, `A60` slides along the
   wall up to 0.02 cm apart after 30 frames.
2. **Where a blocked move stops.** Derived from recordings alone (`blocked_projectile.ues`,
   `blocked_pullback.ues`, `blocked_walk.ues`, then checked against every scene here). A swept move
   that something blocks stops short of the contact, back along the move, by
   `clamp(0.1 × L, 0.1, 1.0) + 0.001 × L` cm for a move of length L (0.1003 cm at L = 0.3, 1.01 at 10,
   2.0 at 1000), the same for projectiles and characters, any shape and any angle of approach; if that
   is behind the start, or less than about 0.0004 cm ahead of it, the mover stays put. That is the
   0.10 cm short of a wall (repeated small moves converge on 0.1006), the 1.01 cm short of a ramp or
   step at 10 cm a frame, and the projectiles' rest heights. After a blocked move:
   - a walking character makes the rest of the move again, lifted as for a step-up, stopping short a
     second time and sliding along the wall if at an angle; its velocity becomes the ground it covered;
   - a falling character makes the rest at the frame's final velocity instead of its average;
   - a projectile's bounce uses the velocity and the time left at where it stopped, not at the contact.
     A hit costs `Friction` of the speed along the surface even with no speed into it; a bounce leaving
     less than about 1 cm/s along the normal (0.68 slides, 1.06 bounces), or a hit on a floor it was
     moving away from, becomes a slide; a slide moves first and brakes after.
   Still unexplained: characters falling past an edge slide off its corner faster in Unreal (`edges.ues`,
   `edge_limit_fine.ues`: 9.27 against 8.67 cm/s outward for `R10_in0_09`, and in some lanes a jump of
   0.28 cm outward on the frame of contact), up to 0.43 cm after 20 frames, erratically from lane to lane.
3. **Projectiles and KillZ.** Characters are destroyed the frame after the one that carries them below
   `kill_z` (`walk.ues`: frame 216), and unrealrs does the same. No recorded scene has carried a
   projectile below `kill_z` yet, so unrealrs applies the same rule to projectiles unconfirmed.

4. **Tilted characters on the ground.** A character spawned standing on a floor with pitch 20° and
   roll 30° stays at its upright standing height in Unreal (52.15 cm) while it levels out; unrealrs
   sweeps its capsule tilted and sits it up to 5 cm lower. `orient_rotation.ues` therefore starts its
   tilted character in the air.