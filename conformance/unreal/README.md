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

## walk.ues against UE 5.8.4

| | stock | `--instant-accel` |
|---|---|---|
| first frame beyond 0.01 cm | 20 (landing) | 20 (landing) |
| largest location error | 646.7 cm | 2.2 cm |

Differences found:

1. **Acceleration.** Unreal ramps up to `MaxWalkSpeed` at `MaxAcceleration` (2048 cm/s²) with
   `GroundFriction` 8; unrealrs walks at full speed at once. This accounts for nearly all of the
   stock error: Unreal's Hero is still behind the wall when it jumps, so it lands about 600 cm away.
2. **Floor gap.** Unreal holds a walking capsule 1.9–2.4 cm above the floor (it settles at z = 52.15);
   unrealrs keeps 0.01 cm (z = 50.01). Every frame from the landing on is about 2.1 cm off in Z.
3. **Wall gap.** Against the wall Unreal stops at x = 279.90; unrealrs at 279.99. Sliding along it,
   unrealrs also moves slightly less per frame (7.06 against 7.07 cm), about 0.5 cm by the jump.
4. **KillZ timing.** Unreal checks KillZ at the start of the movement tick, so the Hero is
   destroyed one frame after it crosses `kill_z` (frame 216); unrealrs destroys it the same
   frame (215).
