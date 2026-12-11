# Unreal conformance recorder

Replays an unrealrs scene script in real Unreal Engine (headless) and records every actor's pose each
frame in the JSONL format `unrealrs compare` reads. This is the Unreal half of the conformance
harness described in the top-level README.

```sh
conformance/unreal/record.sh examples/walk.ues ue_walk.jsonl                  # stock character movement
conformance/unreal/record.sh examples/walk.ues ue_walk_instant.jsonl --instant-accel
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
- `Pawn` + `capsule=` + `walk=` becomes a stock `ACharacter` with no controller.
- `gamemode`, `PlayerStart`, `trace` and `dump` are skipped (logged); anything else unsupported stops
  the run with an error.

`--instant-accel` sets `MaxAcceleration` and `GroundFriction` very high, which removes Unreal's
acceleration ramp. unrealrs does not model that ramp, so this isolates the remaining differences.

## Probe scenes

`probes/` holds small scenes written to measure one behaviour each; they run in both engines.

| scene | measures | UE 5.8.4 result |
|---|---|---|
| `floor_band.ues` | where a character standing just above a floor settles; whether a non-moving actor below `kill_z` is destroyed | floor gaps of 1.9–2.4 cm are kept, any other gap becomes 2.15 cm; the buried box survives |
| `floor_reach.ues` | the edges of that band, and how far below a character a floor may be for it to start out walking | 1.88 cm is corrected, 1.9 kept; 47.4 cm snaps down, 47.5 falls (with gravity from the first frame) |
| `ledges.ues` | walking off ledges 3–60 cm high; walking into a 60° ramp | drops up to 46 cm are stepped down in one frame, 50 and 60 are fallen; on landing mid-frame the character still covers the frame's full walking distance |
| `projectile_settle.ues` | balls dropped onto a floor from 1–100 cm; balls resting on it given 30–300 cm/s along it | bounces end below 5 cm/s, as in unrealrs; a sliding ball loses 20% of its speed at the first contact, then 0.2 × 980 cm/s² (3.267 cm/s a frame), and stops on the frame it would drop below 5 cm/s; it rests about 0.1 cm above the floor |
| `projectile_slide.ues` | balls moving at 100 cm/s dropped from 0.05–5 cm | when the bounces die out the ball slides as above; the switch from bouncing to sliding is fitted in unrealrs (`SLIDE_SPEED`) |

These are observations of a black box: unrealrs is clean-room (see the top-level README), so its
behaviour is designed from recordings like these and from public documentation, not engine source.

## Results against UE 5.8.4

`--instant-accel` recordings (which only affects characters), tolerance 0.01 cm, framework actors
ignored for `lob.ues`:

| scene | largest location error | first frame beyond tolerance |
|---|---|---|
| `examples/walk.ues` | 0.50 cm | 58 (reaches the wall) |
| `probes/floor_band.ues` | 0 | none |
| `probes/floor_reach.ues` | 0 | none |
| `probes/ledges.ues` | 1.0 cm | 54 (reaches the ramp) |
| `examples/lob.ues` | 5.4 cm | 92 (first bounce) |
| `probes/projectile_settle.ues` | 3.6 cm | 1 |
| `probes/projectile_slide.ues` | 4.7 cm | 1 |

With stock character movement, `walk.ues` is off by up to 652 cm from frame 31, when the Hero starts
walking: see the first open difference.

Open differences:

1. **Acceleration.** Unreal's character speeds up to `MaxWalkSpeed` gradually; unrealrs walks at full
   speed at once. In `walk.ues` Unreal's Hero is still behind the wall when it jumps, so it ends up
   about 600 cm away.
2. **Stopping at obstacles it cannot walk up.** Walking at 10 cm a frame, Unreal stops 0.10 cm short of
   a vertical wall (x = 279.90 in `walk.ues`) and 1.01 cm short of a 60° ramp (`ledges.ues`); unrealrs
   stops 0.01 cm short of both. Sliding along the wall, unrealrs also covers slightly less ground per
   frame (7.064 against 7.071 cm). The two gaps differ too much for one fixed distance to match both,
   so this is left for when unrealrs gets step-up, which Unreal attempts at such obstacles.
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
