# Unreal conformance recorder

Replays an unrealrs scene script in real Unreal Engine (headless) and records every actor's pose each
frame in the JSONL format `unrealrs compare` reads. This is the Unreal half of the conformance
harness described in the top-level README.

```sh
conformance/unreal/record.sh examples/walk.ues ue_walk.jsonl                  # stock character movement
conformance/unreal/record.sh examples/walk.ues ue_walk_instant.jsonl --instant-accel
cargo run --release -p unrealrs-cli -- run examples/walk.ues --frames rs_walk.jsonl
cargo run --release -p unrealrs-cli -- compare rs_walk.jsonl ue_walk.jsonl 0.01
```

Requirements: Unreal Engine 5.8 (`UE_ROOT`, default `/Volumes/Lexar/Applications/UE_5.8`) and Xcode
selected with `xcode-select`. The script builds the project's C++ module on first use (a few minutes);
a recording then takes about 15 s plus engine startup. It runs with `-nullrhi`, so no shaders are
compiled and the Metal Toolchain is not needed.

`UnrealRsConformance/` is a minimal C++ project: `AConformanceGameMode` spawns `ASceneRecorder`, which
parses the script, spawns the scene (`Actor` + `box=` becomes an actor with a `UBoxComponent`;
`Pawn` + `capsule=` + `walk=` becomes a stock `ACharacter` with no controller), feeds input with
`AddMovementInput` / `Jump` ahead of the movement component each frame, and writes the recording.
`-benchmark -fps=60` fixes the step at 1/60 s. Unsupported commands stop the run with an error;
for now that covers what `walk.ues` uses (`set`, `spawn`, `input`, `run`).

`--instant-accel` sets `MaxAcceleration` and `GroundFriction` very high, which removes Unreal's
acceleration ramp. unrealrs does not model that ramp, so this isolates the remaining differences.

## Probe scenes

`probes/` holds small scenes written to measure one behaviour each; they run in both engines.

| scene | measures | UE 5.8.4 result |
|---|---|---|
| `floor_band.ues` | where a character standing just above a floor settles; whether a non-moving actor below `kill_z` is destroyed | floor gaps of 1.9–2.4 cm are kept, any other gap becomes 2.15 cm; the buried box survives |
| `floor_reach.ues` | the edges of that band, and how far below a character a floor may be for it to start out walking | 1.88 cm is corrected, 1.9 kept; 47.4 cm snaps down, 47.5 falls (with gravity from the first frame) |
| `ledges.ues` | walking off ledges 3–60 cm high; walking into a 60° ramp | drops up to 46 cm are stepped down in one frame, 50 and 60 are fallen; on landing mid-frame the character still covers the frame's full walking distance |

These are observations of a black box: unrealrs is clean-room (see the top-level README), so its
behaviour is designed from recordings like these and from public documentation, not engine source.

## Results against UE 5.8.4

`--instant-accel` recordings, tolerance 0.01 cm:

| scene | largest location error | first frame beyond tolerance |
|---|---|---|
| `examples/walk.ues` | 0.50 cm | 58 (reaches the wall) |
| `probes/floor_band.ues` | 0 | none |
| `probes/floor_reach.ues` | 0 | none |
| `probes/ledges.ues` | 1.0 cm | 54 (reaches the ramp) |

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
3. **Projectiles and KillZ.** Characters are destroyed the frame after the one that carries them below
   `kill_z` (`walk.ues`: frame 216), and unrealrs now does the same. The recorder cannot spawn
   projectiles yet, so unrealrs applies the same rule to them without a recording to confirm it.
