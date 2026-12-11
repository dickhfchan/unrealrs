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
  map to `SetLifeSpan` and `AttachToActor`.
- `Pawn` + `capsule=` + `walk=` becomes a stock `ACharacter` with no controller. Any other key that
  names a `UCharacterMovementComponent` property (`MaxAcceleration=500`, `Velocity=600,0,0`, ...)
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
| `braking_stop.ues` | slow, steady braking from 600 cm/s | a character stops once braking would leave it at 10 cm/s or less; by friction alone, below about 0.023 cm/s |
| `projectile_slide.ues` | balls moving at 100 cm/s dropped from 0.05–5 cm | when the bounces die out the ball slides as above; the switch from bouncing to sliding is fitted in unrealrs (`SLIDE_SPEED`) |

These are observations of a black box: unrealrs is clean-room (see the top-level README), so its
behaviour is designed from recordings like these and from public documentation, not engine source.

## Results against UE 5.8.4

Stock settings throughout, tolerance 0.01 cm, framework actors ignored for `lob.ues`:

| scene | largest location error | first frame beyond tolerance |
|---|---|---|
| `examples/walk.ues` | 2.0 cm | 67 (reaches the wall) |
| `probes/acceleration.ues` | 2.5 cm | 353 (`Fast`, see open difference 1) |
| `probes/overspeed.ues` | 0.0001 cm | none |
| `probes/braking_stop.ues` | 0.0001 cm | none |
| `probes/air_control.ues` | 0.0003 cm | none |
| `probes/floor_band.ues` | 0 | none |
| `probes/floor_reach.ues` | 0 | none |
| `probes/ledges.ues` | 1.0 cm | 62 (reaches the ramp) |
| `probes/edges.ues` | 0.44 cm | 4 (`P19_9`, falling past the edge) |
| `probes/edge_limit.ues` | 0 | none |
| `probes/step_up.ues` | 1.0 cm | 10 (`Slow44` stops short of the face; steps too high stop 1.01 cm short, open difference 2) |
| `probes/step_limit.ues` | 1.03 cm | 1 (characters spawned exactly 2.4 cm up: Unreal moves them to 2.15 once they walk; the rest as for `step_up.ues`) |
| `probes/edge_limit_fine.ues` | 0.44 cm | 4 (characters falling past the edge) |
| `examples/lob.ues` | 5.4 cm | 92 (first bounce) |
| `probes/projectile_settle.ues` | 3.6 cm | 1 |
| `probes/projectile_slide.ues` | 4.7 cm | 1 |

In `walk.ues` the Hero matches exactly while it speeds up and walks (frames 1–65). At the wall it stops
short and creeps up to it, and slides along it slightly faster than unrealrs (open differences 2 and 3);
the 2 cm by the end follows from that.
Characters that fall past an edge slide off its corner; Unreal leaves them a steady 6.6 cm/s
outward, while unrealrs keeps adding to it, 0.44 cm apart after 20 frames. That is how a blocked
falling move is deflected, part of open difference 3.

Open differences:

1. **Over-speed braking near the cap.** In one frame of `acceleration.ues` (the `Fast` character,
   frame 352), braking left it 1.2 cm/s above its cap, and Unreal capped the speed at the cap rather
   than at the braked speed, unlike every other over-speed frame recorded. The model does not explain
   it; the error is 0.02 cm that frame.
2. **Stopping at obstacles it cannot walk up.** Walking at 10 cm a frame, Unreal stops 0.10 cm short of
   a vertical wall (x = 279.90 in `walk.ues` when it arrives at full speed; arriving while still speeding up it stops 0.8 cm short and creeps to 279.95 over a few frames) and 1.01 cm short of a 60° ramp (`ledges.ues`); unrealrs
   stops 0.01 cm short of both. Sliding along the wall, unrealrs also covers slightly less ground per
   frame (7.064 against 7.071 cm). The same 1.01 cm appears whenever a step-up fails (steps just over
   `MaxStepHeight` in `step_up.ues` and `step_limit.ues`), and 0.10 cm when the character then pushes on;
   it is part of open difference 3 and not modelled.
3. **Where a blocked move stops.** Unreal's projectiles also stop short of what they hit by more than
   unrealrs' 0.01 cm: right after the first bounce in `lob.ues` the ball is 1.2 cm higher (0.1 cm lower
   in x), the dropped balls in `projectile_settle.ues` come to rest about 0.1 cm above the floor, and a
   ball resting 0.01 cm above the floor without `bounce=` does not move at all before it stops. Most of
   the remaining projectile error follows from this. It is not modelled yet. Unreal's source for this
   mechanism was read once during development, before the clean-room rule was applied, so the model
   needs a derivation from recordings like these by someone who has not seen that source.
4. **Projectiles and KillZ.** Characters are destroyed the frame after the one that carries them below
   `kill_z` (`walk.ues`: frame 216), and unrealrs does the same. No recorded scene has carried a
   projectile below `kill_z` yet, so unrealrs applies the same rule to projectiles unconfirmed.
