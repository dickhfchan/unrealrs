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

### Checking against the stored recordings

`recordings/` keeps every scene's UE 5.8.4 recording, gzipped: the probes and the two examples in
`recordings/probes/` (with the navmesh polygon dumps, `.nav.gz`), and the exported levels in
`recordings/levels/` (each exported scene as recorded, `<map>.ues`, beside its recording). So no
Unreal is needed to check unrealrs against them:

```sh
conformance/unreal/check_recordings.sh            # every scene; exits 1 if any got worse
conformance/unreal/check_recordings.sh --update   # take the current errors as the new baseline
```

It runs each scene in unrealrs, compares it with its recording, and checks the largest location
error and the number of frames whose events differ against `recordings/baseline.tsv`. A scene is
worse if its error grows by more than 0.0001 cm or more of its frames' events differ; it lists the
scenes that got better, so the baseline can be updated with them. When a scene is recorded again,
copy the new recording in (`gzip -9n`) and update the baseline.

`UnrealRsConformance/` is a minimal C++ project: `AConformanceGameMode` spawns `ASceneRecorder`, which
parses the script, spawns the scene, feeds input with `AddMovementInput` / `Jump` ahead of the movement
components each frame, and writes the recording. `-benchmark -fps=60` fixes the step at 1/60 s.

- `Actor` / `StaticMeshActor` with `box=`, `capsule=` or `radius=` becomes an actor whose root is a
  `UBoxComponent`, `UCapsuleComponent` or `USphereComponent` (a `USceneComponent` without a shape);
  `vel=`, `gravity=`, `bounce=` add a stock `UProjectileMovementComponent`; `lifespan=` and `attach`
  map to `SetLifeSpan` and `AttachToActor`; `scale=` sets the actor's scale; `spin=pitch,yaw,roll`
  (deg/s) adds a stock `URotatingMovementComponent` with that `RotationRate`. Any other key that
  names a `UProjectileMovementComponent` bool or float property exactly (case-sensitive:
  `Friction=`, `bBounceAngleAffectsFriction=`, `MinFrictionFraction=`,
  `BounceVelocityStopSimulatingThreshold=`) sets it on that component by reflection and logs the
  settings it then has (`SceneRecorderProjectile.cpp`); unrealrs reads the same names.
- `physics=true` on such an actor with one blocking shape calls `SetSimulatePhysics` on it; `vel=` and
  `angvel=` (deg/s) then set `SetPhysicsLinearVelocity` and `SetPhysicsAngularVelocityInDegrees`,
  `mass=` `SetMassOverrideInKg`, `damping=`/`angdamping=` linear/angular damping, and `friction=`/
  `restitution=` a physical material override. unrealrs reads the same keys.
- `spawn Actor <Name> physics=true` with no shape is a compound body: its root is a
  `UCompoundBodyComponent` (`CompoundBodyComponent.h`), a primitive component whose body setup gets
  one simple element (`FKBoxElem`, `FKSphereElem`, `FKSphylElem`, `FKConvexElem`) per blocking `add`
  on it, at the shape's place relative to the root; it starts simulating at the first `run` (or
  `export`), once its shapes are all added, as a static mesh with several collision elements does.
  The `add`ed shapes are recorded as `Actor.Name` from a scene component at each shape's place. The
  recorder logs every body's mass properties as Unreal worked them out (`body <Name>: mass ... com
  ... massrot ... inertia ...`, from `GetMass`, `GetMassSpaceLocal` and `GetBodyInertiaTensor`).
- `add <Actor> <Name> box=|capsule=|radius=|convex= [loc=] [rot=] [scale=] [collision=] [parent=<Name>]`
  registers another shape component on the actor, attached to its root or to the shape `parent=`
  names, with that relative transform. Each such shape is recorded every frame as `Actor.Name`,
  after the actors, from its world transform.
- `Pawn` + `capsule=` + `walk=` becomes a stock `ACharacter` with no controller. Any other key that
  names a `UCharacterMovementComponent` property (`MaxAcceleration=500`, `Velocity=600,0,0`,
  `bOrientRotationToMovement=true`, `RotationRate=0,90,0` as pitch,yaw,roll, ...)
  sets it; unrealrs reads the same names.
- `spawn Actor <Name> mesh=<file.obj> | tris=x,y,z;x,y,z;x,y,z;... [loc=] [rot=] [scale=]
  [collision=] [object=]` (`SceneRecorderMesh.cpp`) is a static triangle mesh: an actor whose
  root is a stock `UProceduralMeshComponent` (the engine's ProceduralMeshComponent plugin,
  enabled in the `.uproject` and `Build.cs`) given the triangles with `CreateMeshSection(...,
  bCreateCollision=true)`, `bUseComplexAsSimpleCollision` on (its default) and synchronous
  cooking, so every query meets the triangles themselves, as unrealrs's `Shape::Mesh` does.
  The OBJ file is read relative to the scene script, as unrealrs reads it (`v` and `f` lines,
  faces cut into fans from their first corner, no change of axes or units). A
  `mesh=` that does not end in `.obj` is still a stock static mesh asset (below).
- `spawn PhysicsVolume <Name> box=x,y,z [loc=] [rot=] [bWaterVolume=true] [FluidFriction=]
  [TerminalVelocity=] [Priority=]` spawns a stock `APhysicsVolume` with those properties. A brush
  cannot be built while the game runs, so its `UBrushComponent` is given collision directly: the
  volume is spawned deferred, its properties set by reflection, its brush given a new `UBodySetup`
  (`CTF_UseSimpleAsComplex`, one `FKBoxElem` of the full box), and then it finishes spawning,
  recreates its physics state and updates its bounds and overlaps. Its profile stays the stock
  `OverlapAllDynamic`, so it raises overlap events and characters find it as their physics volume,
  exactly as a box volume placed in the editor would. No map is needed. Spawn volumes before the
  characters in them: a character spawned before the volume it stands in reads an immersion of 0 on
  its first frame. The recorder logs each character's movement mode and physics volume whenever
  its mode changes.
- `spawn PhysicsConstraint <Name> actor1=<Name> [actor2=<Name>] [loc=] [rot=] [x|y|z=free|limited|locked]
  [limit=] [swing1|swing2|twist=free|limited|locked] [swing1limit=] [swing2limit=] [twistlimit=]
  [linearbreak=] [angularbreak=] [disablecollision=true] [projection=false] [angveltarget=x,y,z]
  [orienttarget=pitch,yaw,roll] [angdrive=spring,damping,forcelimit] [drivemode=slerp|twistswing|twist|swing]`
  spawns an actor whose root is a stock `UPhysicsConstraintComponent` at `loc`/`rot`, sets those
  (`SetLinearXLimit`, `SetAngularSwing1Limit`, `SetLinearBreakable`, `SetAngularVelocityTarget`,
  `SetAngularDriveParams`, ...; limits in cm and degrees, break thresholds in kg cm/s² and
  kg cm²/s²) and then calls `SetConstrainedComponents` on the two actors' root shapes (no
  `actor2`: the world). The defaults are the component's: linear locked, angular free, limits 45°.
  The recorder logs the stock profile it starts from, every frame's `GetConstraintForce`
  (`jointforce`), and adds `"ConstraintBroken <Name>"` to the frame's events when `IsBroken()`
  first turns true. unrealrs reads the same keys.
- `input <Name> walk=x,y[,z] jump=true crouch=true|false` maps to `AddMovementInput` (z matters
  only while swimming or flying), `Jump` and
  `Crouch`/`UnCrouch` (characters are spawned with `bCanCrouch`); `CrouchedHalfHeight=` calls
  `SetCrouchedHalfHeight`.
- Player input and cameras (`SceneRecorderInput.cpp`): `input <Name> move=right,forward look=yaw,pitch`
  on a `player=true` character is held each frame as the UE templates' Move and Look actions apply
  it: `AddMovementInput` along the control rotation's yaw axes (without `bForce`) and
  `AddControllerYawInput` / `AddControllerPitchInput`. `bUseControllerRotationPitch|Yaw|Roll=` on
  spawn set the pawn's flags. `camera <Actor> [Name] [loc=] [rot=] [fov=] [pawncontrol=] [arm=]
  [socket=] [target=] [probe=] [collision=] [lag=] [inherit=pyr]` adds a stock
  `USpringArmComponent` (when any arm setting is given; `loc=`/`rot=`/`pawncontrol=` then place the
  arm) with a stock `UCameraComponent` on its socket, recorded as `Actor.Name`; each player's
  camera manager view is logged every frame (`view <frame> <Name> loc= rot= fov=`). Unreal makes at
  most four local players, so a scene may have at most four `player=true` characters. `hud` and
  `view` are skipped.
- Each frame also lists, as `"events"`, the `OnActorBeginOverlap`, `OnActorEndOverlap` and
  `OnActorHit` events of the scene's actors since the previous frame (`"Hit A B"`, ...). `unrealrs run
  --frames` writes the same, and `compare` checks them frame by frame wherever both recordings list
  events, whichever actor of a pair Unreal names first. Events from spawning are not caught: the
  recorder binds to an actor after spawning it.
- `navmesh min=x,y,z max=x,y,z [AgentRadius=] [AgentHeight=] [AgentMaxStepHeight=] [CellSize=] ...`
  adds navigation bounds at runtime (`AddNavigationBoundsUpdateRequest`, reached through a subclass,
  `ConformanceNavigationSystem.h`, since there is no bounds volume to place) and sets those properties on
  the `ARecastNavMesh`, which `Config/DefaultEngine.ini` makes build at runtime
  (`RuntimeGeneration=Dynamic`). The recorder waits for the build before frame 1, with projectiles and
  other non-character movement stopped meanwhile, and writes the built polygons to `<out>.nav`
  (`tile <i> poly x,y,z ...`); `unrealrs`'s `navdump` prints its own in the same form. `navdump` in a
  scene appends the mesh as it is then to `<out>.nav` after a `# frame <n>` line (`(building)` while
  a rebuild is under way), and each frame in which a build starts or finishes is logged.
- `navarea <Name> [DefaultCost=] [FixedAreaEnteringCost=] [AreaFlags=]` and `navfilter <Name>
  [cost=Area:x] [entering=Area:x] [exclude=Area] [IncludeFlags=] [ExcludeFlags=]` configure one of a
  pool of `UNavArea` and `UNavigationQueryFilter` subclasses (`ConformanceNav.h`;
  `SceneRecorderNav.cpp`) and log the result; `moveto ... filter=<Name>` passes the filter to the
  move. `spawn NavModifierVolume <Name> loc= box= AreaClass=` spawns an actor with a
  `UNavModifierComponent` of that extent (an `ANavModifierVolume` whose brush is built at runtime
  marked nothing), and `spawn NavLinkProxy <Name> loc= left= right= [direction=both|lefttoright|
  righttoleft] [SnapRadius=] [AreaClass=]` an `ANavLinkProxy` with one point link. A shape's
  `bDynamicObstacle=true` and `AreaClassOverride=` set its static mesh component's navigation
  properties. Dumped polygons of another area than `NavArea_Default` end in `area <Name>`, and
  each link in the mesh's tiles is dumped as `link x,y,z x,y,z`.
- `destroy <Name>` destroys an actor and `move <Name> dx,dy,dz` teleports it by an offset
  (`SetActorLocation`); both wait while the navmesh is building.
- `spawn Pawn ... walk= ai=true` possesses the character with an `AConformanceAIController`.
  `moveto <Pawn> <x,y,z | Actor> [acceptance= overlap= pathfinding= partial= project= strafe=]` calls
  `MoveToLocation` or `MoveToActor` and `stopmove <Pawn>` `StopMovement`. Frames list
  `"MoveRequest <Pawn> RequestSuccessful|AlreadyAtGoal|Failed"` and, from `OnMoveCompleted`,
  `"MoveCompleted <Pawn> Success|Blocked|OffPath|Aborted|Invalid"` as events, and, as `"paths"`, each AI
  pawn's path points whenever its path changes (`[]` when the move ends). `compare` reports how the
  paths differ but does not judge them.
- AI (`SceneRecorderAI.cpp`): `focus <Pawn> <Actor | x,y,z> [priority=]` and `clearfocus` call
  `SetFocus`/`SetFocalPoint`/`ClearFocus`, and each AI's control rotation is logged every frame
  (`control <frame> <Pawn> P= Y= R=`). `perception <Pawn> sight|hearing|damage|touch [<UAISenseConfig property>=]
  [enemies= neutrals= friendlies=]` gives the controller a `UAIPerceptionComponent` with that sense
  (`DetectionByAffiliation` all true unless set) and `noise <Instigator> [loc= loudness= range= tag=]`
  calls `UAISense_Hearing::ReportNoiseEvent`, `reportdamage <Damaged> <Instigator> [amount= loc= hit=
  tag=]` `UAISense_Damage::ReportDamageEvent` (loc defaults to the instigator's location, hit to the
  damaged actor's) and `reporttouch <Receiver> <Other> [loc=]` `UAISense_Touch::ReportTouchEvent`;
  frames list `"TargetPerceptionUpdated <Listener> <Target> <Sight|Hearing|Damage|Touch>
  <Sensed|Lost>"`. `team <Pawn> <id>` calls the AI controller's `SetGenericTeamId`, and `spawn Pawn
  ... team=<id>` spawns an `AConformanceTeamCharacter` (`ConformanceTeam.h`), a stock character that
  is an `IGenericTeamAgentInterface` with that team. The first sight sense logs `UAISense_Sight`'s
  settings (`MaxTracesPerTick 6`, ...), and every sight stimulus whose location changed in a frame,
  that is every successful trace of a moving target, is logged as `sighttrace <frame> <Listener>
  <Target>`. `blackboard <BB>
  Key:type ...` builds a `UBlackboardData` and `tree <Name> blackboard=<BB>` ... `end` a `UBehaviorTree`
  at runtime from the same text unrealrs reads (`bt.rs`; `@compare A ==|!= B` is a
  `UBTDecorator_CompareBBEntries`), node by node with `NewObject` and their properties set by
  reflection; `runtree`, `stoptree`, `bbset` and `bbclear` drive them. Two
  recorder-only nodes log (`log` task: `"BTLog <Pawn> <Name>"`; `+log` service: `"ServiceTick <Pawn>
  <Name>"`), and every frame in which `GetActiveNode` changes lists `"BTActive <Pawn> <Name|None>"`.
- Animation (`SceneRecorderAnim.cpp`, `ConformanceAnim.h`): `animseq <Seq> length= [fps=30] [rate=]
  [rootmotion=true]`, `animkey <Seq> <time> [loc=] [rot=]` and `animnotify <Seq|Montage> <Name> <time>
  [duration=]` build a `UAnimSequence` at runtime on `/Engine/EngineMeshes/SkeletalCube`'s skeleton,
  with one track on its root bone (keys turned into the bone's reference frame, sampled at the frame
  rate and stored losslessly, as the default ACL compression rounds them) and `UAnimNotify` or
  `UAnimNotifyState` events. `montage <Montage> <Seq> [blendin= blendout= rate= blendouttrigger=
  autoblendout=]` makes a dynamic montage on `DefaultSlot` and `section <Montage> <Name> <time> [next=]`
  adds sections. `spawn Pawn ... walk= anim=true [RootMotionMode=]` gives the character the cube as
  its mesh (`AlwaysTickPoseAndRefreshBones`, so it ticks under `-nullrhi`) with a small anim
  instance whose slot node takes the montages; `playmontage`, `stopmontage`, `jumpsection`,
  `nextsection` and `montagerate` call `Montage_*`. Frames list the `OnMontage*` delegates
  (`"MontageStarted|MontageBlendedIn <Pawn> <Montage>"`, `"MontageBlendingOut|MontageEnded <Pawn>
  <Montage> Completed|Interrupted"`) and notifies (`"AnimNotify|AnimNotifyBegin|AnimNotifyEnd <Pawn>
  <Name>"`); the log has each montage instance's position, weight and blend every frame. `rootmotion
  <Pawn> constantforce force= | movetoforce target= [restrict=] | jumpforce rot= distance= height=`
  with `duration= additive= ignorez= finish=maintain|set|clamp finishvel= clamp=` calls
  `ApplyRootMotionSource` (no assets needed).
- Each character's physics interaction properties (`bEnablePhysicsInteraction`, `PushForceFactor`,
  `InitialPushForceFactor`, `TouchForceFactor`, `RepulsionForce`, `StandingDownwardForceScale`,
  `Mass`, ...) are logged once after spawning, read back by reflection, and every frame
  `LogUnrealRsMotion` logs each character's velocity, movement mode and base (`vel`) and each
  simulated body's linear and angular velocity and whether it is awake (`body`). Hits involving a
  character also log their point, normal, impact normal and impulse. On a `Pawn`, `Mass=` (case
  as written) is the movement component's mass; lower-case `mass=` is a simulated body's.
- `spawn Pawn ... walk= player=true` possesses the character with the `APlayerController` of a new
  local player (`CreateLocalPlayer`; at most four per scene), and `input <Pawn> control=pitch,yaw,roll`
  calls `SetControlRotation` on its controller (AI or player); the recorder logs each controller's
  control rotation every frame (`control`). `bCanBeDamaged=false` calls `SetCanBeDamaged(false)`, and
  `object=worldstatic|worlddynamic|physicsbody|pawn` sets the shape's object type after its collision
  profile (a `BlockAll` shape is `WorldStatic`, which radial damage never reaches).
- `damage <Actor> <amount> [causer=] [instigator=<Pawn>]`, `pointdamage <Actor> <amount> from=x,y,z
  [to=x,y,z]` and `radialdamage origin=x,y,z base= (radius= | inner= outer= [falloff=] [min=])
  [full=true] [prevent=visibility|camera|worlddynamic|pawn|...] [ignore=A,B]` call
  `UGameplayStatics::ApplyDamage`, `ApplyPointDamage` (the hit is `LineTraceComponent` along
  from→to on the target, `to` defaulting to its location, and the shot direction is from→to) and
  `ApplyRadialDamage` / `ApplyRadialDamageWithFalloff`. Any other key names a `UDamageType` property
  (`DamageImpulse=`, `bRadialDamageVelChange=`, `bScaleMomentumByMass=`, `bCausedByWorld=`, ...): the
  recorder then passes `UConformanceDamageType`, its defaults reset to the stock ones and those keys
  set by reflection. Every actor's `OnTakeAnyDamage`, `OnTakePointDamage` and
  `OnTakeRadialDamage` add `"TakeAnyDamage <Actor> <amount> <Causer|None> <Instigator|None>"`,
  `"TakePointDamage ... x,y,z"` (the hit location) and `"TakeRadialDamage ... x,y,z"` (the hit's
  impact point) to the frame's events, amounts to two decimals and points to one, trailing zeros
  dropped; the details go to `LogUnrealRsDamage`.
- `impulse <Actor> x,y,z [velchange=true]` and `radialimpulse <Actor> origin=x,y,z radius= strength=
  [falloff=linear|constant] [velchange=true]` call `AddImpulse` / `AddRadialImpulse` on a character's
  movement component, or on a simulated actor's root shape; `impulse <Actor> x,y,z at=x,y,z` calls
  `AddImpulseAtLocation` on a simulated actor's root shape, at that world point.
- `gamemode GameMode [pawn=Pawn] [delayedstart=true]` makes `record.sh` replay the scene in
  `/Engine/Maps/Entry` under `AConformanceMatchGameMode` (`ConformanceFramework.h`,
  `SceneRecorderFramework.cpp`), a stock `AGameMode` whose default pawn is `AConformancePawn` (a
  pawn with a scene component for its root, unrealrs's `Pawn`). In `InitGame`, before the player
  logs in, it removes the map's player starts and spawns the scene's (`spawn PlayerStart <Name>
  [loc=] [rot=] [PlayerStartTag=]` before the first `run`; later ones when the recorder reaches
  them) and sets `bDelayedStart`; in `StartPlay` it spawns the recorder.
  Frames list `MatchState <State>` (`OnMatchStateSet`), `Possess <Controller> <Pawn>` and
  `UnPossess ...` (the pawn's `PossessedBy` / `UnPossessed`) and `ElapsedTime <n>` events; the
  player's pawns are recorded as `Pawn_0`, `Pawn_1`, ... and its controller is
  `PlayerController_0`, the names unrealrs gives them. `startmatch`, `endmatch`, `abortmatch`,
  `restartplayer <Controller> [start=|tag=]` (`RestartPlayer`, or `RestartPlayerAtPlayerStart` at
  the start or at `FindPlayerStart(tag)`), `findplayerstart <Controller> [tag=]` (a
  `FindPlayerStart <Controller> <Start>` event) and `setscore <Controller> <n>` call the stock
  functions. `LogUnrealRsFramework` logs the game mode's hooks, the game state's server time,
  `ElapsedTime` and `PlayerArray` (each player state's name, id and score) every frame.
- `spawn TickProbe <Name> [tickgroup=] [spawnon=<n> spawnname= spawngroup=] [prereqon=<n>
  prereqname=]` spawns an `AConformanceTickProbe`, which adds `BeginPlay <Name>` and, each tick,
  `Tick <Name> <Group> <i>` (i counting the frame's probe ticks before it) to the frame's events; on
  its n-th tick it spawns another probe, or calls `AddTickPrerequisiteActor` on the one named.
  `prereq <A> <B>` calls it from the script (taking effect the frame after, since the recorder
  runs commands inside a frame). Events from the game mode and probes are stamped with
  `GFrameCounter` and filed into the frame of that engine frame.
- `tags register|add|remove|addleaf|check|match|valid|list ...` (`SceneRecorderTags.cpp`) evaluate
  the stock `FGameplayTag`, `FGameplayTagContainer` and `FGameplayTagQuery` and add each answer
  (`TagCheck ...`, `TagMatch ...`, `TagValid ...`, `TagList ...`) to the frame's events; the tags
  must be listed in `Config/DefaultGameplayTags.ini`.
- `bpcall <Library>.<Function> <arg> ...` (`SceneRecorderBlueprint.cpp`) calls a stock Blueprint
  function library's function (`KismetMathLibrary`, `KismetStringLibrary`, ...) by name through
  reflection, as a Blueprint node does, and adds `BPCall <Function> <args> = <result>` to the frame's
  events. Arguments go in the parameters' order: numbers, `true`/`false`, `x,y,z`, `pitch,yaw,roll`,
  strings (`~` for a space); numbers in results have up to six decimals. unrealrs answers with what its
  Blueprint script's operator or built-in gives for the same function. `bplist <Library> [filter]` logs
  a library's functions and parameters (`LogUnrealRsBlueprint`).
- Gameplay Ability System (`SceneRecorderGAS.cpp`, `ConformanceGAS.h`; the `GameplayAbilities`
  plugin is enabled in the `.uproject` and `Build.cs`): `gas init` gives the actor a stock
  `UAbilitySystemComponent` (`InitAbilityActorInfo` with the actor as owner and avatar) and one
  `UConformanceAttributeSet`, whose attributes are fixed (`Health`, `MaxHealth`, `Mana`, `MaxMana`,
  `Strength`, `Armor`) and set to the scene's `attributeset` values; its `PreAttributeChange` and
  `PostGameplayEffectExecute` apply the scene's `clamp=`s. Each `effect` is a `UGameplayEffect`
  made with `NewObject` and set up as the script says: `DurationPolicy`, `DurationMagnitude`,
  `Period`, `bExecutePeriodicEffectOnApplication`, `Modifiers` (`AddBase`, `MultiplyAdditive`,
  `DivideAdditive`, `MultiplyCompound`, `AddFinal`, `Override`), the stacking properties, and gameplay
  effect components for asset tags, granted tags, tag requirements and immunity (a query on the
  incoming effect's tags), applied with a spec built from the object. Each `ability` runs as one of
  six `UConformanceAbilityN` classes whose tags, instancing policy, retrigger and triggers are set
  from the scene in their constructors (and their default objects), and whose `ActivateAbility`
  runs the steps with `CommitAbility`, `UAbilityTask_WaitDelay`, `UAbilityTask_WaitGameplayEvent`,
  `EndAbility` and `CancelAbility`; cost and cooldown come from `GetCostGameplayEffect` /
  `GetCooldownGameplayEffect` / `GetCooldownTags`, applied as specs of the scene's objects. `gas
  apply|remove|grant|activate|cancel|event|tag|setbase` call the component's functions
  (`ApplyGameplayEffectSpecToTarget/Self`, `RemoveActiveGameplayEffect`, `GiveAbility`,
  `TryActivateAbility(AbilitiesByTag)`, `CancelAbilityHandle`, `CancelAbilities`,
  `HandleGameplayEvent`, loose tags, `SetNumericAttributeBase`). Each frame the attributes'
  current and base values and the owned tags are sampled and listed as `Attr` / `GASTags` events
  when they change; `OnGameplayEffectAppliedDelegateToSelf`, `OnAnyGameplayEffectRemovedDelegate`,
  `AbilityActivatedCallbacks`, `OnAbilityEnded` and `AbilityFailedCallbacks` give the other
  events. Gameplay cues are not recorded (unrealrs only logs them).
- `gamemode GameModeBase`, `trace` and `dump` are skipped (logged); anything else unsupported stops
  the run with an error.

## Model import

`import/import.sh <out.jsonl> <file>...` imports model files with UE 5.8.4's own importers
(Interchange, default settings), headless. It runs `import/dump_import.py` through the Python
plugin in a content-only project, so nothing is built. For each static mesh it makes, it writes the
triangles in Unreal units, corner order included, by material slot, with each corner's normal and
UV; for each material, its colour, texture and scalar parameters; for each texture, its size.
`import/recordings/imports.jsonl` holds the recorded imports of `import/assets/`:
- OBJ with MTL materials, quads, polygons of five and six corners, concave polygons, `v/vt/vn`
  corners and negative indices;
- glTF and GLB with data URIs and a `.bin` file, TRS and matrix nodes, a mesh used by two nodes,
  a triangle strip, byte and short indices, and primitives with and without materials;
- textures: an OBJ with `vt`, `vn` and a `map_Kd` PNG beside a `Kd`, and a glTF with `NORMAL`,
  `TEXCOORD_0` and a JPEG `baseColorTexture` beside a `baseColorFactor`;
- normals: two faces bent at a shared edge, as an OBJ without `vn`, with `s 1`, with `vn` indices
  that differ along the edge, with ones that agree, with a UV seam along it, and as a fan of three
  faces; and as a glTF without `NORMAL`.

`crates/unrealrs-engine/tests/models.rs` reads the same files with `unrealrs_engine::model` and
checks the same triangles, winding and places, by material, with the same normals (within
Unreal's 8-bit packing) and UVs at every corner, the same colours, and textures of the same size.
All sixteen files match. What the recordings showed:

- OBJ points land at `(x, -y, z)` with no scaling. A triangle keeps its corners. A polygon is
  ear-clipped: the clipper starts at corner 0. If that corner is an ear (convex, with no other
  corner inside its triangle or on its edges), it is cut off as `(previous, corner, next)` and the
  clipper steps back to the previous corner; otherwise it steps on to the next corner. Material
  slots follow the order of first use, and a face with no material gets `WorldGridMaterial`. An
  OBJ with no `vt` lines makes Interchange log a handled ensure about UVs; the import is unaffected.
- glTF points land at `100 * (x, z, y)`, with every node's world transform baked into the
  vertices. One mesh node gives one static mesh named after the file; several give one static mesh
  per node, all in the scene's frame, which unrealrs combines into one model. Strips follow the
  glTF rule (odd triangles swap their first two corners). A primitive with no material gets slot
  `-1`.
- Colours: an MTL's `Kd` becomes `DiffuseColor`, and `baseColorFactor` becomes `BaseColorFactor`
  (white if absent).
- Textures: an MTL's `map_Kd` becomes `DiffuseColorMap` (weight 1) and its `Kd` is dropped. A glTF
  `baseColorTexture` becomes `BaseColorTexture` beside `BaseColorFactor`. Both import as sRGB.
- UVs: an OBJ's `vt u v` becomes `(u, 1 - v)`; a glTF's `TEXCOORD_0` stays as written (0 where
  there is none). Interchange makes up UVs for an OBJ without `vt` lines; unrealrs leaves them 0,
  and the test skips them.
- Normals: a glTF's `NORMAL` stays, in Unreal's axes; without one, each triangle is flat. An OBJ's
  `vn` values are never used. Each corner's normal is made instead: an edge between two faces is
  hard where their corners' `vn` indices differ at either end (never, without `vn`); the normal is
  the mean of the face normals around the point that the corner reaches across soft edges, weighted
  by each face's area times its angle there. `s` lines and UV seams change nothing.

**Basic shapes.** `import/dump_basic_shapes.py` (run as `import.sh` runs `dump_import.py`, with
only `UNREALRS_IMPORT_OUT` set) writes the engine's own `/Engine/BasicShapes/` assets to
`recordings/basic_shapes.jsonl`: their bounds, which way up they are, their triangle and point
counts, and the simple collision each carries. All five are 100 cm across and centred on their
origin. The cone's tip is up. The sphere is 32 sides round by 15 rings at steps of 1/16 of a turn
(482 points, 960 triangles). Their collision: the cube a 100 cm box, the sphere a 50 cm sphere,
the cylinder one 32-sided convex prism, the cone four convex hulls whose union is its 24-sided
base and tip, and the plane a box 100 by 100 with no depth. `model=/Engine/BasicShapes/<name>`
in unrealrs makes the same shapes. An actor whose only shape is the model collides with that
simple collision (the cone with one hull of the same points), so a basic shape can move or
simulate physics. `models.rs` `basic_shapes_are_unreals` checks bounds, top, the sphere's mesh
and the collision against the recording.

## Level exporter

`export/export.sh <map> <out.ues>` plays a map headless with the conformance game mode and writes
its actors as an unrealrs scene script (`LevelExporter.cpp`, public API only, no `.uasset` reading;
see `docs/uasset.md`). The map must be loadable by the conformance project: an engine map such as
`/Engine/Maps/Templates/VR-Basic`, or one copied into `UnrealRsConformance/Content`.

- `set kill_z=` and `set gravity_z=` from the world settings; `PlayerStart`s as `spawn PlayerStart`.
- Characters as `spawn Pawn ... capsule= collision=block walk=0,0` with their movement settings by
  their Unreal names.
- Every other actor with colliding components: box, sphere and capsule components directly; static
  meshes by their simple collision (box, sphere, capsule and convex elements, convex ones as
  `convex=` hulls of their points; one without vertex data as its bounding box, marked
  `# convex collision as its bounding box`). One shape at the actor's root is
  one `spawn`; anything else is a bare `spawn` plus an `add` per shape, placed relative to the root.
- Simulated bodies get `physics=true` and their velocities and damping (and `mass=` if the body
  overrides its mass or scales it): one shape at the root on its `spawn`, several shapes (or one off
  the root's centre) as a bare `spawn ... physics=true` with an `add` per shape, which unrealrs
  simulates as one compound body.
- Plain `APhysicsVolume`s (not the world's default one, nor kill or pain volumes) as
  `spawn PhysicsVolume ... box=` with `bWaterVolume`, `FluidFriction`, `TerminalVelocity` and
  `Priority`: the box is the bounding box of the brush's collision in the volume's own space, which
  is exact for a volume made with the box brush builder. Characters' swimming settings are exported
  with their other movement settings. `export/check.sh export/water.ues <dir>` checks it: a water
  volume turned 30° with its own `FluidFriction`, a dry one of higher `Priority` inside it and three
  swimmers match to 0.0001 cm for 150 frames, every event in its frame.
- Meshes whose collision is their triangles (`LevelExporterMesh.cpp`): a static mesh whose body
  setup uses complex as simple (`CTF_UseComplexAsSimple`), a static mesh with no simple collision
  at all, and a `UProceduralMeshComponent` using complex as simple, are exported as `tris=` with
  every collision triangle in the component's space, from the mesh's own
  `GetPhysicsTriMeshData` (the triangles Unreal cooks its collision from), so the level keeps its
  real geometry. A static mesh with no simple collision and the default trace flag is marked
  `# complex collision only`: by the documented default trace flag, Unreal's simple queries
  (movement sweeps) use simple collision only, so there it would not block movement. The
  collision data lists each triangle with its last two corners the other way round from the
  procedural mesh section it was made from, so the exporter swaps them back (observed:
  `export/check.sh export/trimesh.ues`, a turned ramp, stairs scaled 1.2 high and terrain from
  the probes' OBJ files, with three characters, matches to 0.17 cm over 180 frames, every event in
  its frame; the 0.17 cm is the terrain walker's first floor check on the slope, as in
  `mesh_walk.ues`). `export/check.sh export/trimesh.ues <dir>` checks it end to end (below).
- The collision of each shape is its response to the Pawn channel. What cannot be exported (BSP
  brushes, landscapes, simulated actors with blocking shapes on
  components other than their root) is listed in comments at the end.

The recorder's `export` command writes the scene being replayed the same way, to the path given as
`UNREALRS_EXPORT` (`record.sh`), and `spawn StaticMeshActor <Name> mesh=<asset>` (recorder only)
places stock meshes for it to convert. `export/check.sh export/meshes.ues <dir>` checks the exporter
end to end: it records `meshes.ues`, a level built from the engine's cube, cylinder and sphere with
two characters and a trigger, runs the exported scene plus the script's lines after `export` in
unrealrs, and compares. Everything matches to 0.01 cm for all 150 frames (0.0072 cm at most): a
character walking off the high end of the tilted cube rises with its slope for the frame it leaves it
(a walking move follows the plane of the floor, on an edge the plane of the surface the edge belongs
to), then falls from there; it was 2.7 cm off before that rule. The events differ
only in the trigger touching the floor at spawn (the recorder binds to an actor after spawning it).

After `export`, the recorder also records every actor it exported, under its exported name, so a
whole level can be compared. `export/level_check.sh <map> <frames> <dir>` does that for a map
(`UNREALRS_MAP` in `record.sh` replays a scene in a given map): it plays the map in Unreal, runs its
export in unrealrs for as long, and compares. On `/Engine/Maps/Templates/VR-Basic` (a room of 13
convex walls, 13 simulated cubes, a convex pyramid and a ball, 180 frames) the events all match
and positions stay within 0.073 cm (0.098 cm before a settled contact's points were taken in a fixed order; re-recorded after the friction budget and sleep, it was 0.88 cm;
0.086 cm while a lone hull could not turn, 0.107 cm before the sliding friction hold). What is left is the cubes settling onto the floor and
each other in the first frames, and the pyramid creeping 0.1 cm on the cube under it as it settles
(open difference 5).

`export/check.sh export/cones.ues <dir>` checks compound bodies end to end: the engine's cone
(`/Engine/BasicShapes/Cone`, whose simple collision is four overlapping convex hulls; of the stock
`/Engine` meshes only it and `VREditor/BasicMeshes/SM_Room_01`, 13 hulls, have more than one simple
element) dropped upright, tilted, on its side, scaled 0.5, leaning, onto a crate and the crate
itself, all simulated. The exporter writes each cone as a bare `spawn ... physics=true` and four
`add ... convex=`; unrealrs simulates it as one body with Unreal's mass properties. Every event
matches; cones landing on their base or resting stay within 1.3 cm (`Upright`), `Tilted` 3.4 cm,
`Small` 4.6 cm, and cones that land on their rim or side and roll differ by 11-36 cm once they roll
(`Thrown`, `Side`, `Rolled`, `Leaning`: rolling on a rim, open difference 5).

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
| `edge_limit.ues`, `edge_limit_fine.ues` | the same limit for capsule radii 10, 20 and 40, in steps of 0.01 cm | 0.15 cm inside the rim stands, 0.14 falls, for all three radii (0.149 falls, `character_block.ues`) |
| `air_control.ues` | fifteen characters falling in open space with different `AirControl`, `MaxAcceleration`, `MaxWalkSpeed`, `FallingLateralFriction`, `BrakingDecelerationFalling`, starting `Velocity` and input | falling, horizontal velocity follows the walking rules with `FallingLateralFriction` and `BrakingDecelerationFalling` (both 0 by default) in place of the ground's, and `MaxAcceleration × AirControl` (0.05) as acceleration, doubled up to full control below 25 cm/s; a falling character moves by the average of its old and new velocity each frame |
| `projectile_settle.ues` | balls dropped onto a floor from 1–100 cm; balls resting on it given 30–300 cm/s along it | bounces end below 5 cm/s, as in unrealrs; a sliding ball loses 20% of its speed at the first contact, then 0.2 × 980 cm/s² (3.267 cm/s a frame), and stops on the frame it would drop below 5 cm/s; it rests about 0.1 cm above the floor |
| `acceleration.ues` | nine characters with different `MaxAcceleration`, `GroundFriction`, `BrakingDecelerationWalking` and `MaxWalkSpeed` speeding up, letting go, reversing, turning 90° and walking at half input | speed rises by `MaxAcceleration` × input length (2048 cm/s² by default) up to `MaxWalkSpeed` × input length; with input, friction turns the velocity toward it (`v -= (v − dir·|v|) · min(GroundFriction·dt, 1)`) before acceleration is added; without input, speed falls by `GroundFriction × 2 × speed + BrakingDecelerationWalking` per second |
| `overspeed.ues` | characters at 600 cm/s switched to half input (a 300 cm/s cap) along, at 45° to, across and against their motion, under three frictions | over the cap they brake as without input, with acceleration added; braking stops at the cap only if the velocity points at all along the input |
| `overspeed_cap.ues` | characters at 600 cm/s switched to input whose cap lies 0.1–8 cm/s below the speed one frame of braking leaves, at 0°, 45° and 80° to their motion | braking keeps its speed only while it stays more than √1.01 times the cap (squared speed over 1.01 × cap²): 2 cm/s above a 404 cm/s cap is held to the cap, 2.1 keeps its speed; `overspeed_cap_fine.ues`, at 4344 cm/s, puts the ratio between 1.004985 (held) and 1.004988 (kept) |
| `braking_stop.ues` | slow, steady braking from 600 cm/s | a character stops once braking would leave it at 10 cm/s or less; by friction alone, below about 0.023 cm/s |
| `braking_friction.ues` | `bUseSeparateBrakingFriction`, `BrakingFriction`, `BrakingFrictionFactor` and `BrakingSubStepTime` (0.005, 0.01) walking (released, turning, over speed at half input) and falling (coasting, steering, over speed) | braking uses `BrakingFriction` × `BrakingFrictionFactor` in place of `GroundFriction` or `FallingLateralFriction` when separate (also over speed with input); turning with input keeps the ordinary friction; `BrakingSubStepTime` below the frame brakes a 1/60 s frame in two half steps (0.005 too, so it is held to some minimum; unrealrs takes 1/75 s; anything from 1/120 s up fits), 1/33 in one; a step that would reverse the velocity stops it |
| `projectile_slide.ues` | balls moving at 100 cm/s dropped from 0.05–5 cm | when the bounces die out the ball slides as above; the switch from bouncing to sliding is fitted in unrealrs (`SLIDE_RATIO`) |
| `projectile_slope.ues` | bouncing balls on box slopes of 10–60°: dropped from 10–40 cm, left at rest 0.05 cm above the face, moving 200 cm/s up it or 150 across it; `Friction` 0, 0.5, 1; bounce 0 | once its bounces die out a ball slides on any of these slopes: each frame it moves at its velocity along the surface, then gravity along the surface is added and the sum loses `Friction` × the gravity pressing into it (g cos θ dt) along its own direction, so it gains g sin θ − μ g cos θ (320.26 cm/s² at 30°), turns down the slope when moving across it, and stops below 5 cm/s only where friction wins (10° with `Friction` 1). A bounce slides when the speed it leaves along the normal is under about 0.011 of its speed along the surface (1.10 cm/s at 111 cm/s slides, where 1.06 at 64 bounces on a floor) |
| `projectile_slope_edges.ues` | balls sliding down a 30° slope onto a level floor (`Friction` 0.2, 0.5, 0) or into a wall at its foot, down a 10° slope onto a floor, across a 100 cm wide slope off its side edge, from 30° onto 10°, along a floor into a 20° ramp up, down into a valley of two 20° slopes | a slide lasts while the frame's free move (with gravity) would meet the surface it slides on; it then follows that surface's normal as it turns (rolling over an edge). Past a slope's end the ball flies on freely from that frame. Anything else it meets (the floor at the foot, a wall, the other side of a valley) is a hit at its velocity along the surface whose friction takes `Friction` × the speed into the surface off the speed along it (462 cm/s along x and 267 down onto the floor leave 408.8 along x), not 1 − `Friction` of it |
| `projectile_slope_opts.ues` | on a floor and 10° and 30° slopes: `bBounceAngleAffectsFriction` with `Friction` 0.2 and 0.6, `MinFrictionFraction` 0 and 0.5; `BounceVelocityStopSimulatingThreshold` 20 and 100; bounce 0 and 0.8; `ProjectileGravityScale` 0.5 | with `bBounceAngleAffectsFriction` every bounce takes `Friction` × the speed into the surface off the speed along it, at most `Friction` of it and at least `Friction` × `MinFrictionFraction` of it; with `MinFrictionFraction` 0.5 a slide on a floor also keeps 1 − 0.2 × 0.5 of its speed each frame (on slopes only in some frames). The recorder logs the defaults: `Friction` 0.2, `MinFrictionFraction` 0, `BounceVelocityStopSimulatingThreshold` 5 |
| `blocked_projectile.ues` | balls without `bounce=` moving 0.5–100 cm a frame into a wall, head-on and at 30–80°, as spheres, boxes and capsules, and falling onto a floor | a blocked move stops short of the contact, back along the move, by a tenth of the move's length (at least 0.1, at most 1 cm) plus a thousandth of it: 1.01 cm for 10 cm a frame, whatever the angle or shape; nearer than that, it does not move |
| `blocked_pullback.ues` | that pull-back for moves of 0.3–1000 cm, and the smallest advance still made | 0.1003 cm at 0.3, 0.1515 at 1.5, 0.707 at 7, 1.015 at 15, 2.0 at 1000; 0.000399 cm of advance is not made, 0.0005 is |
| `blocked_walk.ues` | characters at full speed (0.5–20 cm a frame) walking into a wall from 0.02–9.9 cm away, at 30–60° to it, and into a 60 cm step and a 60° ramp | each blocked move stops short as above; the rest of the move is then made again (lifted, as a step-up) and stops short again, sliding along the wall if at an angle; the velocity becomes the ground covered, so the character creeps up to about 0.1006 cm from the wall |
| `orient_rotation.ues` | characters with `bOrientRotationToMovement` turning 90°, 135° and 180° either way, across ±180°, under rates of 0, 90, 200, 360 (default), 720 and −1 deg/s, with analog input, letting go, falling, starting tilted, and with the property off | yaw turns toward the input direction (not the velocity) by `RotationRate.Yaw × dt` a frame, the shorter way, stopping exactly on it; exactly half a turn goes toward lower yaw; with no input yaw holds though the character is still moving; pitch and roll level out at their own rates, input or not; 0 never turns, a negative rate turns at once; the same while falling; off, the character never turns |
| `attach_components.ues` | shapes added to actors, chained three deep with rotation, offset and uniform or non-uniform scale, on still and moving actors; blocking shapes carried ahead of, behind and on overlap-only or shapeless actors moving into a wall | every shape's world transform is its relative transform composed up the chain; only the actor's own (root) shape is swept: a blocking shape attached to it passes into the wall, and an actor whose root does not block passes through. Other movers still stop at an attached blocking shape |
| `sweep_shapes.ues` | bars turned by `RotatingMovement` into a post and through a standing character; swept moves (`move ... rot= sweep=true`, `SetActorLocationAndRotation`) turning in place through a post, and moving at a wall while turning 45° or -90°; a swept move and a walking character with a blocking shape attached ahead of the root; a spinning box projectile | rotation is never swept: turning bars pass through posts and characters (the character stays put, walking on the floor below), a swept move sweeps its root shape at its starting rotation and takes the turn at the end (ending inside the wall when the turn widens it); attached shapes are carried, not swept |
| `penetration.ues` | characters 5, 8, 15 and 30 cm into a wall (standing, walking into, away, along, diagonally, falling beside it, teleported 10 and 90 cm in), one under a box lying 7 cm into its head; projectiles 5 or 25 cm into a wall moving into, away from and along it, bouncing or not, and bouncing balls 5 cm into the floor; plain actors in a wall moved with sweep away, into, along and diagonally out, and teleported in | a character pushes out only when it moves: to 0.125 cm clear along the shortest way out, no hit, velocity untouched, then it makes its move; its floor is found by a line from its centre while its floor sweep starts in a wall (axis inside: it falls); a bouncing projectile pushes out likewise, bouncing with a hit only if moving in; a non-bouncing one stops with a hit; a swept plain move out of the shape it is in is made in full, along or into it not at all (with a hit) |
| `floor_band_walk.ues` | the floor band for characters walking, coasting or standing 1.89–2.4 cm up | walking makes no difference: 2.3–2.4 and 1.9 are kept, 1.89 becomes 2.15 |
| `floor_band_top.ues` | the band's top, 2.39–2.44 cm, on floors of four sizes, standing and walking | 2.39 is kept and 2.41 corrected everywhere; exactly 2.4 is a rounding tie, kept on 3000 × 3000 floors (as in `floor_band.ues`) and corrected on 1000 × 6000, 6000 × 1000 and 200 × 200 ones (as in `step_limit.ues`) |
| `blocked_redo.ues`, `blocked_repeat.ues` | `blocked_walk.ues`'s `Wf9` (a wall 9 cm away at 10 cm a frame) repeated along two walls, and approaches from 6–9.9 cm | the rest of the blocked move is made again in every lane but one place along `blocked_walk.ues`'s wall: y = −3500 there (and −3700 in `blocked_walk.ues`) skips it, 29 other places and all 24 lanes before another wall do not |
| `step_fail.ues` | walking at 10 cm a frame into steps 46–200 cm high from 0.5–9 cm away, and into a 60 cm step at 1–20 cm a frame | the step-up lifts the capsule until its bottom is `MaxStepHeight` above the floor (42.85 cm from a 2.15 cm gap), then makes the rest of the move: up to 55 cm the lifted capsule gets over far enough to stand on the edge, which is too high, so the rest of the move is undone (1.01 cm from the face); at 60 cm the edge meets its rounded bottom 19.36 cm out from its axis and the move ends that much nearer (0.375 cm from the face after a move of 10 cm from 0.5 cm away); from 65 cm the face meets its straight side, as a wall |
| `step_touch.ues` | slow walkers (0.5 cm a frame) reaching 30, 44 and 45 cm steps exactly, or up to 0.4 cm further | a move ending exactly against the face is blocked (0.1005 cm short), and the step-up from there, whose capsule slides down past the edge touching it side on, fails; it climbs the next frame. 0.02–0.1 cm further, the edge is less than 0.1495 cm inside the rim, so that step-up fails too; from 0.15 cm it climbs at once |
| `tilted.ues` | characters pitched 20–90°, rolled 30–60° or both, standing, walking into a wall, falling 100 cm, starting 10 cm up, and levelling out | standing, they keep the upright capsule's height (52.15 cm); their moves sweep the tilted capsule (pitched 60°, one stops `30 sin 60 + 20 + 0.10` = 46.08 cm from a wall) |
| `tilted_step_reach.ues` | characters rolled 31–34° or pitched 32.8° and 33.1° walking into a wall, with `MaxStepHeight` 30, 45 and 60, and pitched 90° or rolled 60° walking at 120 cm/s | the frame one reaches the wall, it is sat 2.15 cm above the floor on its tilted capsule if that capsule's lowest point is less than 6.95 cm (`2.15 + 2 × 2.4`) above the floor (32.8°: 6.93 cm, sat at 47.37; 33.1°: 6.99, not), whatever `MaxStepHeight`; then it stays put one frame, two if its upright capsule was left in the floor |
| `tilted_land.ues` | 10/50, 20/50 and 30/50 capsules pitched 20–90° falling onto a floor | a falling character lands only if it touches the floor less than its radius out from its axis: 20/50 pitched 40° (19.28 cm out) lands and stands up to 52.15, pitched 45° (21.21) does not, falls on, and lies 0.1 cm above the floor; 10/50 at 20° (13.7 of 10) does not; 30/50 at 90° (20 of 30) does |
| `tilted_buried.ues`, `tilted_buried_sizes.ues` | characters lying on a floor (pitch 90) whose upright capsule would be buried, radii 5–40 | each floor check lifts them by at most their radius plus 2.15 cm (7.15 for radius 5, 12.15 for 10, 22.15 for 20, 32.15 for 30), two checks on the first frame, until the upright capsule stands 2.15 cm above the floor |
| `moving_base.ues` | characters on blocking boxes moved by projectile movement without gravity: standing on platforms moving at 100–600 cm/s, up at 50 and down at 50 and 400 cm/s; walking with, against and across the motion and off the end; a platform stopped by a wall; a platform whose life span ends | a character is carried by its base's whole move the frame the base makes it (horizontal, up or down, keeping its 2.15 cm gap), its own velocity unchanged, so walking adds to it; walking off, it falls on at its walking velocity plus the platform's (−600 + 200 = −400 cm/s); when the platform stops the character stops with it; when the platform is destroyed it falls straight down, taking nothing along |
| `moving_spin.ues` | characters on platforms turned by `spin=` at 45, 90 and 180 deg/s: at the centre, 100 cm out, walking, on a platform both moving and turning, and with `bIgnoreBaseRotation` | the character keeps its place on the base and turns with it by the base's change in yaw (to 0.0001 cm and degrees); its velocity is not turned, so one walking on a turning platform walks straight on in the world; with `bIgnoreBaseRotation` it is carried round but keeps its yaw |
| `moving_base2.ues` | jumping off a moving platform, walking off a turning one, landing on a moving one, a platform stopped by a wall then walked off, platforms rising at 200 and sinking at 1000 cm/s | on the frame it jumps the character is not carried, but takes the base's velocity along; walking off a turning platform it takes the speed of the point it stands on (ω × r: 213 cm/s at 135.6 cm, 90 deg/s); the velocity taken along is the base's of the frame before (`moving_base.ues` `WalkWith`: 200 cm/s when the platform was stopped short that frame); a character landing on a platform it has never stood on is carried two frames' moves the next frame, as if it had ticked before the platform; landing back on the one it jumped off, one |
| `ledge_settings.ues` | `bCanWalkOffLedges=false` walking at full speed and slowly off drops of 10–200 cm; at rest on edges 2–12 cm inside the rim with `PerchRadiusThreshold` 5 and 10 over floors 30–200 cm down, with `PerchAdditionalHeight` 0, 20, 40 and 60; walking slowly off with a threshold | a character that may not walk off a ledge has a move that would leave it without a floor within reach undone and stops (perched 19.3156 cm past the edge at 10 cm a frame, 19.5 at 0.5); a drop it can step down to is no ledge (from that perch a 60 cm drop is within 47.4 cm of its bottom and is stepped down); an edge less than `PerchRadiusThreshold` inside the rim does not hold the character unless there is walkable ground close enough below (next rows), in which case it perches as usual |
| `perch_fine.ues`, `perch_height.ues` | the threshold to 0.02 cm (thresholds 0.1, 0.3 and 5), and how far below that ground may be, to 0.02 cm, for edges 2, 5 and 8 cm inside the rim, with `PerchAdditionalHeight` 20 and `MaxStepHeight` 25 | the edge must be at least the threshold inside the rim (5.01 stands, 4.99 falls) and at least 0.1495 as always (threshold 0.1: 0.16 stands, 0.13 falls); otherwise the capsule narrowed by the threshold must find walkable ground at most `MaxStepHeight + PerchAdditionalHeight + 2.4` below the edge: 87.39 cm stands and 87.41 falls whichever edge, 67.39 and 67.41 with `PerchAdditionalHeight` 20 or `MaxStepHeight` 25 |
| `ledge_angle.ues`, `ledge_turned.ues` | `bCanWalkOffLedges=false` walking at 10–70° into an edge, slowly and at 20 cm a frame, on a level platform and one turned 30° | a move that would leave the floor is made instead without its part across the edge (along the horizontal normal of the edge contact), if that keeps a floor; the next frame's velocity is that move; straight at the edge nothing is left and it stops |
| `character_block.ues` | characters walking from rest into a standing character (`P*`) or a static capsule of the same size (`C*`) 30–124 cm away; `bCanWalkOffLedges=false` walking at 45° along a ledge into a wall or a standing character (`K*`); at rest on an edge 0.144–0.152 cm inside the rim (`E*`) | a character is not stepped up onto: the rest of a move blocked by one only slides along it, so it stops one pull-back short (the static capsule is pressed up to again, as a wall); along a ledge, the move along it is made at the velocity from before the undone move was blocked, and if anything blocks it, it is undone too, with its hits, and the character stops (starting from rest the next frame); 0.149 cm inside the rim falls, 0.15 stands |
| `edge_repeat.ues` | `edge_limit_fine.ues` lanes `R10_in0_09` and `R10_in0_12` repeated at 24 places along the edge | the same fall gives different results at different places: 9 of 24 lanes are pushed 0.27–0.29 cm out along the contact normal on the contact frame, and the outward speed after it ranges 8.67–10.5 cm/s (unrealrs: 8.66 and 9.97) |
| `offset_band.ues`, `offset_blocked.ues`, `offset_edge.ues` | `floor_band_top.ues` lanes A and B, `blocked_repeat.ues` `Q7`–`Q11` and `edge_repeat.ues` `A*`/`B*`, each layout (floors, walls and characters) repeated translated by (0, 0, 0), (20000, 0, 0), (100000, 0, 0), (0, 20000, 0) and (0, 0, 10000) | the outcome does not depend on absolute position: every lane repeats the untranslated one to 0.0000 cm at every offset, including x = 100000 where single precision would round positions to 0.008 cm, with one exception: `Q9` skips the redo of its blocked move at the first four offsets but makes it at z + 10000 |

These are observations of a black box: unrealrs is clean-room (see the top-level README), so its
behaviour is designed from recordings like these and from public documentation, not engine source.

### Events and crouching

| probe | what it varies | what UE 5.8.4 does |
|---|---|---|
| `events.ues` | characters walking through a trigger box and into a wall, one falling onto the floor, projectiles stopping on and bouncing off a wall, one passing through a trigger sphere and a wall it only overlaps, a rigid ball dropped on the floor | overlaps begin and end in the frame the shapes first and last touch; a character pressing into a wall hits it every frame, and the frame it reaches the wall also hits the floor stepping back down; landing hits the floor once; walking along the floor hits nothing, and so does walking up the walkable slope it stands on (an exported level's ramp: hit once, the frame it walks onto it); a rigid body reports no hits (`bNotifyRigidBodyCollision` is off by default) |
| `crouch.ues` | crouching standing still, with `CrouchedHalfHeight=60`, walking, under a low ceiling crawling at `MaxWalkSpeedCrouched=60`, in the air, and walking crouched to a ledge | on the ground the capsule shrinks keeping its bottom (90 → 40 cm: 50 cm lower), in the air keeping its centre; walking is capped at `MaxWalkSpeedCrouched` (300) whatever `MaxWalkSpeed` is; standing up needs room for the full capsule and ends 1.999 cm lower than its crouched bottom (90.151 cm), where a character standing still stays; a crouched character does not walk off a ledge: the move is undone and it stops, perched on the edge |
| `press_floor_hits.ues` | characters starting at rest 0.001–0.05 cm from something too high to climb and walking straight at it: a 400 cm wall, boxes 60–150 cm high, a 60 cm step, boxes 100 and 400 cm high turned 45° so a vertical edge faces them, a 34/88 capsule; and the same diagonal slide along a wall (`D0`–`D3`) and a step at four and two places | straight at a flat face: only the obstacle is hit, every frame (the step-up's lifted move makes no headway and is undone with its hits); straight at a vertical edge: the obstacle twice and the floor every frame (the step-up is kept without headway and steps back down; the capsule's height drifts by 1e-6 cm a frame); sliding diagonally along a wall: the step-up and its floor hit happen in 57–80 % of the frames, in runs that differ from place to place for the same motion; along the 60 cm step, never |

### Player input and cameras

| probe | what it varies | what UE 5.8.4 does |
|---|---|---|
| `input_controller.ues` | player controllers with control yaw 90; moving forward along control yaw 30 beside the same direction by the scripted walk; moving right with `bOrientRotationToMovement` with and without `bUseControllerRotationYaw` | the pawn takes the control yaw (`bUseControllerRotationYaw` is on by default) the frame it is set; `AddMovementInput` through a player controller moves exactly as the forced scripted input does; with both flags, each frame the pawn is set to the control yaw and then turned toward its movement by one frame of `RotationRate` (stuck at 45 + 6 = 51°); matched to 0.0001 cm |
| `input_look.ues` | `AddControllerYawInput(2)` and `AddControllerPitchInput(1)` each frame, then none; looking while moving forward; control yaw with `bUseControllerRotationYaw=false` | yaw turns 2.5° and pitch −2.5° per unit of input (the deprecated `InputYawScale` / `InputPitchScale` defaults, still applied), the same frame; pitch stops at −89.9° (shown as 270.1); a move made in the same frame goes along the control yaw from before that frame's look input; with the flag off the pawn keeps its yaw; matched to 0.0001 cm |
| `camera_arm.ues` | spring arms 250–400 cm: into a wall behind the pawn, with socket and target offsets, turned by the control rotation (−30, 45) over a wall, on a character walking away from a wall, probe 4 cm, collision test off; a camera on a plain actor with an offset, rotation and FOV 60 | the arm's end is `TargetArmLength` back along its rotation from the arm's origin plus `TargetOffset` (world), plus `SocketOffset` turned by the rotation; a blocked probe sweep from the origin leaves the camera where the sphere stopped (`ProbeSize` short of the wall); the arm follows the character's move of the same frame; matched exactly |

### Rigid bodies

| probe | what it varies | what UE 5.8.4 does |
|---|---|---|
| `rigid_drop.ues` | boxes and spheres in free flight (thrown, damped, spinning, heavy), dropped onto the floor with restitution 0, default and 0.8, and boxes sliding with friction 0, default and 1 | each frame velocity gains g·dt, then keeps a factor 1 − damping·dt (default 0.01; mass does not matter), then the body moves by it; spin keeps 1 − angular damping·dt and turns 2·atan(ω·dt/2) a frame; friction and restitution are averaged with the floor's default material (0.7, 0.3); a sphere bounces at restitution × its approach speed, every bounce to rest; contacts are found where a move ends and pushed out the shortest way at no more than 1000 cm/s, a push that does not add to velocity beyond stopping the approach, so a 40 cm box falling 40 cm a frame is pushed on through a 20 cm floor |
| `rigid_spheres.ues` | spheres sliding into rolling under three frictions, an oblique bounce, a spinning drop, a wall hit, a head-on hit on a 50 kg sphere by one of default mass, rolling down a 20° slope | friction takes up to friction × the normal push off the contact point's slip, 2/7 of it from the centre and the rest as spin (a solid ball), so a sphere rolls on at 5/7 of its sliding speed; friction changes velocity only on a contact the body moves into |
| `rigid_bounce_threshold.ues` | spheres meeting the floor at 18–60 cm/s with restitution 0.65 | an approach of 26.3 cm/s bounces; a resting sphere (16.3 cm/s each frame) does not |
| `rigid_box_threshold.ues` | boxes and spheres 0.01 or 0.5 cm above the floor thrown down at 2–60 cm/s, restitution 1 | boxes bounce at the same approach speeds as spheres, judged by the speed before the push; a bounce also brakes the slip at the contact by friction × the speed it adds along the normal, never past stopping it |
| `rigid_pairs.ues` | two bodies meeting in the air: spheres and boxes, default and set masses, restitution 0, default and 1, a spinning sphere, an off-centre hit | the overlap is pushed apart shared by inverse mass (10 and 40 kg move 4/5 and 1/5 of it), and the next frame they part at restitution × the approach speed, keeping momentum; default mass is the mass at 1 g/cm³ raised to the power 0.75 (the default physical material's `RaiseMassToPower`: a 40 cm box and a 20 cm sphere share momentum 1.6235 : 1); friction between spinning spheres turns both the same way in the frame they meet |
| `rigid_box_tip.ues` | 40 cm boxes and an 80 × 40 × 20 slab left on one edge (pitch 10–60°, with friction 0 and 1, turned 45°) or one corner, so gravity tips them, and dropped 30 cm onto an edge or a corner | a box turns about the edge it touches through its inertia m/3·(b² + c²) for half-sides a, b, c (`P30` is 12.48° and 23.84 cm high at frame 16 and lies flat by frame 30); contact points are pushed out together, friction holding where they slide |
| `rigid_box_slide.ues` | boxes sliding along the floor at 100–500 cm/s with friction 0, 0.3, default and 1: resting on it, or landing on it from 0.5 cm; a slab and a tall 20 × 20 × 80 box | a box resting on its face slides flat even with friction 1 (within 0.14°); landing while sliding, the bounce's friction pitches it forward, about −0.92° by frame 3 with friction 1 whatever its speed, −0.52° with the default and none with 0.35, enough to tip it over at 300 and 500 cm/s |
| `rock_slide.ues`, `yaw_slide.ues` | 50 cm boxes (and a 40 cm one) sliding on the floor at 320 cm/s, started rocking at 10 or 30 deg/s about pitch or roll, or turning at ±2 or 10 deg/s in yaw | a rocking box settles within two frames and slides on without turning (`R10`, rolled, keeps the −1.7° its first frames give it); every box stops at x 71.73; a yaw spin is braked by friction like a slide |
| `rigid_push_point.ues` | 50 cm boxes resting on the floor given 12500 kg cm/s along +x at a point of their back face (z 5, 22.15, 25, 40, 49.99), 6000 at 22.15, and 250 then 12500 the next frame, as a character pushes `push_walk.ues`'s `BoxD_B` | a push at the capsule's height, the centre's or 40 cm is matched to 1 cm/s; one at the top edge tips the box over its front edge; one 20 cm below the centre digs the back edge in and the box turns 3.5° that frame; after a 250 nudge the full push lifts the box faster (4.69 cm/s, unrealrs 3.87) and it brakes less while it rocks |
| `rigid_push_moving.ues` | 50 cm boxes set sliding at 0 to 229 cm/s by a push at their centre, then given 12500 kg cm/s the next frame at the centre's height (`C*`) or at z 22.15 (`L*`) | a push at the centre's height is matched to 0.03 cm/s at every speed, so a box already sliding takes a push as one at rest does; one at 22.15 keeps 320.4–320.9 cm/s at every speed (unrealrs 319.6–320.0), pivoting on its back edge (pitch 0.29°, rising 3.3 cm/s; unrealrs 0.16° and 4.6) |
| `killz_movers.ues` | projectiles falling under gravity, thrown down and up, moving straight down without gravity so the frame that crosses `kill_z` ends 0.01–9.9 cm below it, one already below it moving sideways; a simulated sphere and box and a character falling from rest | a projectile is destroyed on the frame after the one that carries it below `kill_z`, as a character is; a simulated body is destroyed in the same frame, after the physics step carries it below |
| `rigid_hit_events.ues` | spheres and boxes with `hitevents=true` dropped, bouncing, resting, sliding, rolling into a wall, hitting each other in the air, stacked; one without | a body that generates hit events reports a hit for each actor it touches every frame it is awake, from the frame contact starts to the frame before it sleeps; only bodies that generate them report, static geometry never |
| `inertia_roll.ues` | balls of 2-60 cm thrown along a floor at 200 cm/s, and 5-18 cm balls of 1-1000 kg | a free ball under 20 cm rolls on as if its moment were 0.4 m r · 20 (a 15 cm ball at 129.6 cm/s, not a solid sphere's 141.8), whatever its mass, until its moment reaches 10000 kg cm² (a 10 cm ball of 249 kg is conditioned, one of 250 kg not): Unreal's inertia conditioning, which `GetBodyInertiaTensor` does not show |
| `mesh_roll.ues` | 15 cm balls rolling down triangle-mesh slopes (`meshes/slope10.obj`, `slope20`, `slope45`, and `slope30`) and box slopes of 10-45°; 5 and 30 cm balls and a 100 kg ball on the 30° mesh; a ball thrown along a flat mesh panel and a flat box | on a mesh and on a box a ball rolls alike: 0.649 g sin θ for 15 cm, 0.383 for 5 cm, 5/7 for 30 cm (inertia conditioning, as `inertia_roll.ues`) |
| `box_land_yaw.ues` | 40 cm cubes dropped flat from 40 cm, turned 0-45° about the vertical, onto a box floor (`B*`) and onto a floor of two triangles, on its seam (`M0`, `M30`, `M45`) and off it (`M30O`) | on a box a cube lands tilting a little (`B30` 0.17° pitch, −0.58° roll the frame after) as unrealrs's ordered push-out gives; on a triangle it tilts less (`M30O` −0.18° roll) and bounces higher (21.25 cm against 21.22), and across the seam at 30° not at all: a triangle's corners are solved round its outline |
| `mesh_rest_push.ues` | 50 cm cubes resting on a floor of two triangles, untouched or pushed as `rigid_push_point.ues` pushes them on a box (12500 kg cm/s at z 22.15, 5 and 40) and 8000 up near an edge; 40 cm cubes turned 0 or 30° dropped flat at six spots in one triangle | a cube rests and is pushed on a triangle as on a box; landing it tilts as its corners solved from the deepest round the outline give, clockwise from above (`L1` 0.12° pitch, −0.181° roll; a box solves the opposite corner second), wherever on the triangle it lands |
| `mesh_seam_land.ues` | 40 cm cubes dropped flat from 40 cm across the seam of a floor of two triangles, turned 0-60° and 0-20 cm off the seam | across a seam a cube bounces lower than on one triangle (it rises 0.95-1.19 cm the frame after, against 1.22-1.25), and how it tilts changes with its turn and how far off the seam it is: turned 30° on the seam not at all, turned 0° 5 cm off 0.66° roll and 0.53° yaw |
| `rigid_box_stack.ues` | boxes stacked two and three high, one 10 cm aside, a 20 cm cube on a 40 cm one, two dropped onto each other | a stack rests, the top box sinking about 0.003 cm into the one below; a box 10 cm aside rests too; settled bodies freeze, a touching group together (`Offa`/`Offb` from frame 5, `S3*` from 13): asleep |
| `rigid_ledge.ues` | 40 cm boxes on a 100 cm ledge overhanging its edge by 5–35 cm, and sliding off it at 50–200 cm/s | a box whose centre is over the ledge stays; one whose centre is past it tips off its edge and falls |
| `rigid_ball_hit.ues` | a ball rolling at 100–400 cm/s into one resting 300 cm ahead, of default mass, 5 kg or 50 kg, frictionless, or hit 60 cm ahead while still sliding | the ball hit leaves at the speed of the hit alone but spinning at about two steps of floor friction (`F0`: 81.9 deg/s, one step 40.9), and the ball that hit loses as much more spin: each contact's friction a step is capped by friction × the normal impulse it keeps, and what the push's friction left unused stops the slip the bounce gave |
| `rigid_spin_land.ues` | 40 cm boxes dropped 60 cm spinning about y at 90–540 deg/s (friction 0, moving at 100 cm/s, turned 30° in yaw); balls rolling at 0.8, 1.5 and 3 cm/s and a box sliding at 30 cm/s | a box landing on an edge or corner takes the impulse through the contact where free flight put it (`F0` matches to 0.004 cm/s in the landing frame); landing on an edge it also starts turning about x and z by 30–60 deg/s, as if the edge's two ends were solved one after the other; a ball rolling at 0.8 cm/s freezes from frame 5 (asleep: under 1 cm/s and 0.05 rad/s), at 1.5 and 3 it rolls on; the box sliding at 30 cm/s freezes from frame 15 |
| `rigid_land_flat.ues` | 40 cm cubes dropped flat onto the floor: turned in yaw, roll or pitch, from 1–300 cm, wider and bigger boxes, friction 0–1, restitution 0 and 1, moving at 100 cm/s | a cube landing flat with friction drifts sideways and turns in proportion to its landing impulse, the same whatever the friction from 0.2 up, turned with the cube by 90° but not by 45° |
| `rigid_land_air.ues`, `rigid_land_air2.ues`, `rigid_land_air3.ues`, `rigid_land_air4.ues` | 40 cm boxes thrown down at 300 or 440 cm/s onto 100 t slabs falling with them, so both materials are set: landing flat, on an edge (also right below the centre, pitched 45°) and on a corner, friction 0–2, turned in yaw, roll and pitch | frictionless, two passes over the points, one at a time in a fixed order (see open difference 5) give the landing velocity and spin exactly; with friction, the second pass also brakes each point along world x and y (see `rigid_fric_*.ues`) |
| `rigid_fric_edge.ues`, `rigid_fric_flat.ues`, `rigid_fric_edge2.ues`, `rigid_fric_mu.ues` | 40 cm boxes thrown down at 300 cm/s onto 100 t slabs falling with them, landing on an edge right below the centre or flat, friction 0.01–1.5, with a small slide or spin added, turned in yaw, on a slab turned with the box, a static slab, the box spawned first, a longer box, a heavier one | in the second pass over a bouncing manifold's points, each point's normal impulse and its friction are worked out from the same velocity and applied together: friction is two 1D constraints along world x and y (on a level contact), each stopping the point's slip along it through the point's effective mass along it, the pair capped together by friction × (the point's push as velocity + its normal impulse so far). A box landing flat leaves drifting −14.46 cm/s and turning (16.65, −13.58, −3.18) deg/s, one on an edge turns 59.34 deg/s from friction 0.7 up and 41.3 yawed 45°, all within 0.01; a box face's corners are the points whichever body is spawned first, the larger face the reference |
| `rigid_fric_hold.ues` | 40 cm boxes on the floor sliding at 5–20 cm/s on a face (along x, y, both, turned 30°, 200 kg, friction 0.2) or along an edge, and landing on it at 300 cm/s while sliding the same ways, on a face or an edge, or at 100 cm/s with friction 0.2 | the frame a contact starts, where only the position iterations have acted: in each of the 8, every point is pushed out in turn, once; in the last 4, every point's friction in turn then takes back half of its slip since the start of the step, along world x and y through its own effective mass along each, the pair capped by friction × its push. A box sliding across an edge, free to turn, keeps 1/16 of its slip; one along an edge keeps 14% there (the edge's ends, pushed in turn, undo part of the turn friction gives it) and turns; one flat keeps about 5%. Mass does not matter; turned 30° the axes are still world x and y. Every lane's first frame within 0.0013 cm and 0.008° |

### Flying

| probe | what it varies | what UE 5.8.4 does |
|---|---|---|
| `fly_basics.ues` | characters started flying (`DefaultLandMovementMode=MOVE_Flying`, which the recorder now sets as an enum by name): along, up and diagonally, with `MaxFlySpeed` 300, coasting and braking (`BrakingDecelerationFlying` 2000), hovering, into a wall at an angle, down onto the ground and then along it, and into a 40 cm step | no gravity; 2048 cm/s² to `MaxFlySpeed` (600) with friction 0.15, half the default volume's fluid friction, as swimming; coasting loses 0.75% a frame, braking adds its deceleration; at a wall it slides along it, on the ground it stays flying and hits it each frame it presses on it, and it does not step up a 40 cm step (it stops at it); its velocity after a blocked move is the move it made |

### Swimming

The water volume is a `PhysicsVolume` with `bWaterVolume=true`, spawned by the recorder as above
(no map needed). Scenes put the water's top at z = 0 and its bottom 1 cm into the floor.

| probe | what it varies | what UE 5.8.4 does |
|---|---|---|
| `swim_basics.ues` | `Buoyancy` 0–2 from rest at mid-depth; swimming up, down, diagonally, at half input, with a higher `MaxSwimSpeed` and lower `MaxAcceleration`; coasting and braking (`BrakingDecelerationSwimming`); rising at 600 cm/s; floating at the surface; falling in, straight and at 300 cm/s, then sinking onto the bottom; turning; jump at the surface; `bOrientRotationToMovement` | see the rules below |
| `swim_volumes.ues` | water with `FluidFriction` 1 and 0 (with `TerminalVelocity` 200); a dry volume of higher `Priority` inside water; a dry volume with `TerminalVelocity` 200 and `FluidFriction` 2 | `FluidFriction` only acts in water; `TerminalVelocity` limits falling (down only) and not swimming; inside the higher-priority dry volume a character falls, and swims as soon as its location is back in the water |
| `swim_shore.ues` | swimming level into a wall, head on and at 30°; at the bottom into steps 30 and 50 cm high; at the surface into ledges 20–100 cm above it, also swimming up; up a 20° ramp out of the water; walking into and out of the water along the bottom; falling in while moving | a character with no controller never climbs out at a ledge (nor with `JumpOutOfWaterPitch=-90`); up the ramp it leaves the water, falls one frame and walks |
| `swim_jump.ues` | swimming at the surface into ledges 20 cm below to 60 cm above it, along and up, with an AI controller (`JumpOutOfWaterPitch` -90 and default), a local player controller looking 45°, 20° or 0° up, or none; along into a ledge from 300 cm down | no swimmer jumps out: controllers, control pitch, `JumpOutOfWaterPitch`, `OutofWaterZ` and `MaxOutOfWaterStepHeight` change nothing (lanes with the same input match to the last digit, here and in further unrecorded variations: pitch 10, 12, -30, ledges -30 to 60, `OutofWaterZ` 600, `MaxOutOfWaterStepHeight` 80); swimming up, every one breaches the surface, falls and swims again, and from deep water one pops out onto the ledge; swimming along into the ledge from deep water it ends each frame at rest against it and creeps up by one frame of buoyancy (3.27 cm/s) |
| `swim_steps.ues` | swimming at mid-depth into blocks 10–110 cm above the capsule's bottom, edging onto them at 15 cm/s; into ledges near the surface; down into a wall | blocks up to 45 cm (`MaxStepHeight`, no floor needed) are stepped onto, 46 and over are not; edging onto the 44 cm one at its capsule's rim it does not step |
| `swim_wallrise.ues` | swimming along and up (input up 0.1 to 0.6, and half input) at neutral buoyancy into a wall from deep water | every one slides up the wall keeping its rise: a swimmer swimming up and rising does not step up |
| `swim_wallstep.ues` | swimming along into a wall from deep water with input up −0.1 to 0.3 and `Buoyancy` 0.9 to 1.2 | without input up (or with it, sinking) it steps at the wall every frame and keeps no speed up or down; with input up and rising it slides up, but for two lanes (input 0.1 at `Buoyancy` 0.9 and 1.05) that step all the same (open difference 8) |

Rules, from these recordings (`CharacterMovementComponent::swim` in unrealrs, for a capsule of half
height h whose location is z, under water whose top straight above it is at s):

- Immersion d = clamp((s − (z − h)) / 2h, 0, 1). The character swims while its location is in a water
  volume (the highest-`Priority` volume containing it), from its first frame if spawned there, even
  standing on the bottom; falling or walking in, the frame it enters is finished as a fall or walk
  and it swims from the next. If the location leaves the water it falls from the next frame,
  keeping its velocity, and lands even while still rising.
- Each frame: if v.z > 0.33 `MaxSwimSpeed` and it is buoyed, v.z becomes max(0.33 `MaxSwimSpeed`,
  v.z d²); otherwise, if d < 0.65 (and it is not rising along a wall it slid up the frame before), input up is cut to
  0.1 / `MaxAcceleration`, so that it cannot swim out of the top. Then velocity changes as walking
  does, in three dimensions, with friction `FluidFriction` × d / 2, braking
  `BrakingDecelerationSwimming`, top speed `MaxSwimSpeed` × input, and the fluid's drag
  v (1 − friction dt) after the braking step (the over-speed limit included). Then
  v.z += g (1 − `Buoyancy` d) dt. The move is v dt (not the average a fall uses), and afterwards the
  velocity is the move made over dt, less whatever a step-up moved it up or down. Over the maximum
  speed counts from v² > 1.01 `MaxSwimSpeed`² on, as walking (`swim_jump.ues` `Free`: swimming along at
  300 cm/s while rising, its rise is turned toward the input by friction).
- Blocked moves are hits. Blocked by anything too steep to stand on (or an edge) on the first try,
  unless it is swimming up (input up beyond the cut above) and the move rises, it
  steps up `MaxStepHeight` (plus any rise in the move), makes the rest of the move across, and
  sinks back as far (plus any sink in the move). The step is undone if it makes no headway at all,
  if what it comes down on is more than `MaxStepHeight` above its bottom before the step, or if it
  lands on an edge at its capsule's rim (outside radius − 0.15 cm). After a step its velocity is the
  move made less the step's own rise or sink: at a wall it keeps only what it rose or sank before
  reaching it, so it ends each blocked frame at rest and creeps by one frame of net buoyancy
  (`swim_jump.ues` `Dn`). Otherwise it slides along what blocked it, keeping the move as its
  velocity. A
  swimmer that has come within 1e-5 cm of the bottom is pushed up 0.25 cm clear of it first.
- Jumping does nothing in water. `TerminalVelocity` clamps only falling (v.z ≥ −terminal), and comes
  from the volume at the location.

### Navigation and AI movement

Floor top at z = 0, characters `capsule=34,88`, navmesh `AgentRadius=34 AgentHeight=176`, other
navmesh settings stock (cell 19 × 10 cm, tiles of 52 cells, step 35 cm, slope 44°).

| probe | what it varies | what UE 5.8.4 does |
|---|---|---|
| `nav_open.ues` | moves across open floor: default acceptance, 0, 50 and 100 cm with and without stop-on-overlap, a slower character, no strafing, turning round, already at the goal, `stopmove`, a new order mid-move, `pathfinding=false`, a goal 300 cm up | one polygon per tile, the edge 2 cells in from a floor's edge plus the partial cell; paths bend at a tile corner where A* costs each polygon at the middle of the edge it is entered by; the move ends `Success` once the character is within the acceptance radius of the path's end, plus 1.1 × its radius with stop-on-overlap (3.4 + 37.4 cm by default), and it stops dead; a goal too far above the mesh fails (`Invalid`, then `Failed`) |
| `nav_box.ues` | walking round a 200 cm cube, a long block and a cube turned 45° | corners 52 cm out from the faces (2 eroded cells plus the cell the face is in), cut at 45°; the inside of a hollow box 200 cm tall gets mesh too, as does its top at z = 210 |
| `nav_lwall.ues` | an L of two walls, the goal behind it, and its mirror image | the path goes round the short arm's end, then the long arm's |
| `nav_ramp.ues` | up an 18.4° ramp onto a 200 cm platform, onto it from the side, and over a 25 cm step | the ramp and step join the floor; mesh heights are cell-rounded (floor 10, ramp top 210) |
| `nav_unreachable.ues` | an island 200 cm up, a top reached only by a 50° slope, a pen with no way in, a goal past the bounds | partial paths (allowed by default) end at the nearest point of the polygon nearest the goal and the move ends `Success` there; with `partial=false`, or off the mesh, the request fails |
| `nav_actor.ues` | `MoveToActor` to a standing character and to one walking away at 200 cm/s | the last segment heads for where the actor is; every 0.5 s a new path is found if it has gone 100 cm from the path's end; bumping into it ends the move `Success` |
| `nav_actor_goal.ues` | moving to a bare actor, one with an overlapping box (which the mesh leaves out), one 20 cm without stop-on-overlap, and a drone flying away | no radius is added for the goal actor; the pawn faces the actor itself on the last segment |
| `nav_blocked.ues` | a corridor blocked by a standing character | the mesh ignores characters; ten samples 0.5 s apart all within 10 cm of their centre end the move `Blocked` |
| `nav_bounds.ues` | bounds ending inside the floor; a goal 30 cm past them | the mesh stops at the cells the bounds touch, not eroded there; the goal is found within the query extent and the path ends at the edge, where the move succeeds |
| `nav_concave.ues` | a U, a C across a tile border, an L room with a door | regions are a watershed over each tile's distance field, the tile's edge counting as a wall; levels go down 2 at a time, regions growing (8 steps) before new ones start; ties go to the last span; a corner is left 1.64 cm before it, not 1.77 |
| `nav_holes.ues` | five pillars, a pen, a cube and two cubes in a row | holes are joined to their region's outline; regions smaller than `MergeRegionSize` squared merge, in order, into their smallest neighbour (the first made of equals) met along a single stretch of border, never one met twice (a merge would close a ring round something) |
| `nav_regions.ues` | `nav_holes` with `MinRegionArea=150 MergeRegionSize=0` | the region settings, in cm, are squared into cells; one tie in a corner goes otherwise than in unrealrs (open difference 9) |
| `nav_corridor.ues` | corridors 120 to 300 cm wide, one narrowing | a cell takes in its upper boundary, so a face on y = 190 does not block the cell above it |
| `nav_rampfoot.ues` | ramps of 18.4° and 30° crossing a tile border, one turned 90° | the step is rounded up (4 cells); a polygon's heights come from cutting it along its shortest diagonals, an even pair through the higher corner; strips of the platforms' tops 2 cells wide at a tile's edge, where every cell is at the edge, get no polygons (islands as small away from the edge, in `nav_holes`, do) |
| `nav_areas.ues` | modifier volumes of a costly area, the null area, an area with an entering cost of 1500, a cheap lane (0.5), a raised null volume and one turned 45°; pawns crossing each | a modifier marks out to the agent's radius beyond its box (a 300 cm box to 334 cm): every cell it overlaps when axis-aligned, only cells whose centres are inside when turned; the null area cuts the mesh with no erosion; regions and polygons keep to one area, and an area's outline is kept like a wall's; a one-cell strip between the lane and the mesh's edge keeps its polygons; paths go round the costly patch, the hole and the entering cost, and take the cheap lane, which only a search whose estimate is scaled by the cheapest area's cost (0.5) finds |
| `nav_obstacles.ues` | shapes with `bDynamicObstacle`: a blocking box, and overlapping boxes with `AreaClassOverride` of a costly area and of `NavArea_Null` | an obstacle's area is `NavArea_Obstacle` (cost 1e6) unless overridden, marked out to the agent's radius (150 cm box to 190 cm, by cells); the obstacle does not cut the mesh as a static shape would |
| `nav_filters.ues` | `MoveToLocation` with query filters: a travel cost override, an excluded area, an entering cost override, areas excluded by flag, a filter needing a flag no floor has | each filter changes the path as documented; the excluded patch is walked round; the move needing the flag fails (`Invalid`, then `Failed`); a path straight over a patch gets a point where it goes on and where it comes off |
| `nav_links.ues` | `ANavLinkProxy` point links over a ridge the mesh cannot cross: two-way, one-way, and two with an end 36 cm off the mesh (snap radius 30 and 60) | an end snaps to the nearest point of the mesh within `SnapRadius` (default 30); a link with an end that snaps to nothing is left out; paths cross links with both ends as points, one-way links only one way, and a pawn walks straight to the far end (it steps over the ridge) |
| `nav_rebuild.ues` | a wall destroyed under one path, a gate moved into another | the change is built in the background, and how long it takes varies from run to run in Unreal itself: the wall's tiles were used 6 to 13 frames later (7 in most runs), the path dropped (`[]`) and found again 1 or 2 frames after that, the pawn keeping on meanwhile; the gate's tiles came in two batches, 8 to 9 and 16 to 17 frames after the move, with the path found again on each (once, in the first recording, one by one over 47 frames). Five recordings of this scene differ from unrealrs by 59.5 to 894 cm (four by 59.5 to 76.4 cm); the stored one is the run nearest their median |

The controller turns the pawn at the start of each frame toward a focal point 500 cm on along the
current segment (or the goal actor), from where the pawn began the frame; nothing moves in the frame a
move is ordered. The path following runs after the character has moved: it moves on to the next point
once the pawn has passed the current one, then requests a velocity toward it at full speed, or on the
last segment at the speed that lands on the goal. The character turns its velocity toward the request
by ground friction, then accelerates toward it by at most `MaxAcceleration`, capped at the requested
speed.

### AI: focus, behaviour trees and perception

| probe | what it varies | what UE 5.8.4 does |
|---|---|---|
| `ai_focus.ues` | focus on a moving actor while moving and standing, a focal point, priorities, `bUseControllerRotationYaw` off, strafing | the control rotation looks from the pawn's location at the start of the frame to the focus actor's (pitched from 64 cm up), level to a point; the highest priority wins; the pawn takes its yaw; `bAllowStrafe` made no visible difference |
| `ai_bt.ues` | a selector over a failing and a waiting sequence, an observer abort both ways with a service, loop/force-success/cooldown/time-limit decorators, a simple parallel with a move and a background branch, rotate-to-face, a subtree | one task is executed per tick: a task finishing (at once or later) is followed by the next on the next tick; a wait of T ends ⌈T / dt⌉ ticks after it starts; when the root finishes no task is active for a tick, then it starts again; a subtree is searched the tick after `RunBehavior` starts; a parallel's background starts on the next tick and restarts at once; a blackboard change aborts on the tick after it is seen; a time limit counts from the start of the tick its node was entered in; a service's first tick counts the tick it became relevant in, and its timer is kept while it is not; `MoveTo` defaults `AcceptableRadius` 5, partial paths allowed; `RotateToFaceBBEntry` `Precision` 10 |
| `ai_sight.ues` | sight with a 45° half angle crossing a target into view, behind a wall and out past `LoseSightRadius`; `AutoSuccessRangeFromLastSeenLocation`; hearing near and far, loud, range-limited, with `MaxAge` | sight is checked every frame (no time-slicing seen with five pawns), from the eyes (64 cm up) along the control rotation, in 3D, with a trace to the target's location; auto-success keeps a target seen without a trace while it is within range of where a trace last saw it; a noise is heard the frame after it is reported, within `HearingRange` × loudness and its range; stimuli age in 0.3 s steps, and a heard one is reported `Lost` on the step that reaches `MaxAge` |
| `ai_sight_many.ues` | four guards and sixteen targets behind a screen that is lifted, put back and lifted again; then the targets walk off | sight is time-sliced: at most 6 traces a frame (`MaxTracesPerTick`, logged) for all listeners together, so 64 targets coming into view are seen over 20 frames, nearer ones first |
| `ai_sight_slicing.ues` | two guards, eighteen slowly drifting targets from 150 to 1900 cm (each successful trace logged as `sighttrace`), others behind the guards and out of range; a screen drops and lifts | exactly 6 traces a frame; out-of-cone and out-of-range targets cost none; a target behind another pawn is seen (pawns do not block sight). Each query is traced about every 1 + d² / 80000 frames: fitted as age (frames) plus an importance of 60 within 300 cm, falling linearly in d² to 10 at the sight radius (the lose-sight radius once seen, taking effect a look later) |
| `ai_teams.ues` | listeners on team 1 detecting only enemies, friendlies or neutrals by sight, hearing and touch; targets with a team of their own (1, 2, 255), a pawn whose controller is on team 2, a pawn without a controller; a listener changing team; a listener with no team | the same team is friendly, any other hostile (255 too); sight takes a pawn without a team interface as neutral (its controller's team does not count); hearing and touch take it as NoTeam (hostile to team 1, friendly to no team); after a change of team a newly detectable target is seen in that frame and one no longer detectable stays sensed (no `Lost`) |
| `ai_bt_aborts.ues` | `abort=lower` alone, `abort=self` alone, `@compare A == B abort=both` with either key changing, simple parallels nested in immediate and delayed parallels | lower: no abort when the condition stops holding; self: none when it starts; Compare BBEntries watches both keys and aborts like the Blackboard decorator, on the tick after the change; a parallel nested as a background restarts with it; a delayed parallel waits for its background branch's current run and the next node runs in the tick that branch finishes |
| `ai_damage_sense.ues` | `ReportDamageEvent` with default and given locations and a tag, `ReportTouchEvent`, `ApplyDamage`, `MaxAge` | damage and touch are sensed in the frame they are reported (hearing a frame later), every event reported anew; `ApplyDamage` reports nothing to the damage sense; both forget on the 0.3 s aging step that reaches `MaxAge`, reported as `Lost` |

### Animation and root motion

| probe | what it varies | what UE 5.8.4 does |
|---|---|---|
| `anim_montage.ues` | blends in and out, montage and sequence notifies and notify states, replaying, stopping, interrupting by another montage, play rate changed, jumping to a section, a looping section left by `SetNextSection`, no auto blend out, a 0/0 blend montage played backwards from its end | positions advance by `dt × rate` in single precision from the frame the montage is played; blends follow `3a² − 2a³`, the blend in advancing in the play frame; the automatic blend out starts once the time left (following the sections) is at most `BlendOut` or the position is within 1e-4 s of the end, and lasts only the time left; an ended blend ends the montage that update, a 0 s blend out only the update after, unless it was clamped at its end; a notify fires when `(previous, current]` passes it, a state is active while its window overlaps that span; a looping section wraps with its overshoot; an interrupted montage ends its states at once and fires no more notifies, a completed one keeps firing them while blending out; without auto blend out it holds 5e-5 s short of the end |
| `anim_rootmotion.ues` | root motion forward with and without blends, a turned actor, a track that turns, one that rises, one that speeds up, walking off a ledge, falling, into a wall, rate 2, reverse, with walking input and a starting velocity, `IgnoreRootMotion`, stopped part way | the root's move over the update, in the actor's frame, becomes the velocity (not scaled by the blend weight), the turn is added to the actor's yaw; root motion counts from the play frame until the update after a stop or automatic blend out begins; walking uses only its horizontal part, falling keeps gravity's vertical speed; the velocity is kept through blocked moves and after the montage, then braked |
| `rootmotion_sources.ues` | constant forces overriding and adding, upward, in the air with and without `IgnoreZAccumulate`, ending mid-frame, each finish mode; move-to forces, one into a wall, one rising with `bRestrictSpeedToExpected`; a jump force | a source runs while its single-precision time is below its duration (61 frames for 1 s); an override replaces the velocity (lifting a walker off when upward), an additive one adds to the move but not to the velocity kept; after it ends `MaintainLastRootMotionVelocity` keeps the velocity, `SetVelocity` and `ClampVelocity` set or cap it; a move-to force heads for where its path is at the end of the frame from where the character is, its last frame only 1e-4 s past its duration; a jump force follows `height × 4f(1 − f)` along its distance |

### Joints

Bodies on `PhysicsConstraint`s, in open space unless a floor is named (`kill_z` far below).

| probe | what it varies | what UE 5.8.4 does |
|---|---|---|
| `joint_pendulum.ues` | balls and a box on a 100 cm ball-and-socket to the world; hinges with one angular motion free; swing limits of 30°; a 100 cm linear limit (rope); a free and a limited linear axis (rail, stop); a cone limit thrown sideways; everything locked | a hung ball starts to fall at 5/7 g whatever its mass or shape (inertia conditioning); twist is about the frame's x, swing1 about z, swing2 about y; a limit stops the swing dead at 30.04° and a linear limit at exactly 50 cm (no spring from the default soft limit); each swing is limited on its own, not by an elliptical cone (swing1 held at 29.94° while swing2 reached 30.6) |
| `joint_chain.ues` | chains of 4 boxes lying flat, 3 balls and 5 hanging boxes (the last thrown at 400 cm/s), collision between links disabled | the first hanging link stays exactly 15 cm below the world joint (2985.0000): projection takes the error left out of the child |
| `joint_door.ues` | a door hinged at its edge, with and without a 45° limit, hit by a ball; a see-saw plank; a trapdoor with a 60° limit | doors swing and stop at their limit; bodies as large as the door or trapdoor keep their own inertia |
| `joint_door_hit.ues` | without gravity, a 15 cm ball at 600 cm/s hits a door hinged at its edge: 100 × 10 × 200 hit 30–90 cm from the hinge, doors 50 and 200 wide, of 10 and 213 kg, 40 thick, and the same door with no joint | the hinge holds, and the frame of the hit matches unrealrs to the digit; after it the door turns 4–6% slower than one that kept its angular momentum about the hinge (14% for the thick door, 2% for the narrow one) while the ball leaves as fast relative to it; the free door matches |
| `joint_fixed.ues` | pairs on fixed joints dropped flat and tilted onto a floor, flying spinning, and of very different mass | a fixed pair falls and lands as one; landing tilted it gives a little at the impact frame |
| `joint_break.ues` | a ball hung 50 cm below the world (weight 2871 kg cm/s²) with linear break thresholds 1000–100000; a ball thrown at 500 cm/s round the joint with 10000–40000; a box on a locked joint with angular thresholds 1e4–1e8 | a joint breaks when the positional impulse it applied this step, over dt², passes the threshold; it is checked after each position iteration (`LV10k` after the first, `A4` after the second, `A5` the third) and the body keeps where that iteration left it; `ConstraintBroken` comes in frame 1 |
| `joint_inertia.ues` | boxes of 20×10×10, 10×10×20, 20 cm cubes, 10 cm balls, a 100×100×10 plate and a 30 cm ball, hung level 6–120 cm from a joint | a body with every moment below 0.4 m 20² is given at least 0.4 m max(d, e) max(d, 20) about each axis (d the joint's distance, e its largest half extent); larger bodies keep their own |
| `joint_drive.ues` | a box on a vertical hinge driven to 0.5 rev/s with damping 1, 10, 100; driven to 90° of twist with spring 100 and 1000, damping 10 | in acceleration mode the drive is a soft constraint in the position iterations, 1.5 times as strong as on a unit angular mass; with only an orientation target the damping has no effect |
| `joint_linear_drive.ues`, `joint_linear_drive2.ues` | linear drives on free axes: velocity targets with strength 1, 10, 100; position targets with strength 10 and 100, with and without velocity strength; an 80 kg box; a force limit; one axis driven; the frame turned 90°; two bodies of 8 and 80 kg driven apart; boxes held up against gravity; a drive 30 cm off the centre with rotation free | acceleration mode: the implicit spring-damper on the relative motion, independent of mass; the force limit caps the acceleration (1000 cm/s²); damping only with a velocity target; targets in the joint's frame |
| `joint_soft_limits.ues` | boxes spinning into 10° twist and swing limits and sliding into a 10 cm linear limit, hard and soft at stiffness 50 and 500 and damping 5 and 50, one at 80 kg | angular limits are soft at 50 and 5 by default and stop as hard ones; a soft linear limit is a two-way spring-damper past the limit at 1.5 × stiffness and 1.2 × damping, independent of mass |
| `joint_parent_dominates.ues` | pairs of 20 cm boxes on a ball joint, child or parent moving at 200 cm/s, with and without `parentdominates`, an 80 kg child, a child pulled straight away, a child jointed to the world | a dominating parent is not moved by the joint at all, and the child moves as if jointed to the world, but following the parent |
| `joint_fling.ues` | balls of 5-20 cm and boxes of 10-40 cm flung at 200 cm/s round a joint to the world 12-60 cm away | the inertia conditioning's exemption is by size: a box of half extent 20 is conditioned; the shape does not matter |
| `joint_fling_shapes.ues` | boxes of 50 and 60 cm, capsules of radius 10-30 and half height 20 or 50, and a ball, flung round a joint 40 cm away | jointed bodies are conditioned whatever their size or own moment, to 0.4 m a², a the joint's distance or a capsule's half height |
| `joint_fling_hulls.ues` | cube hulls of 30-80 cm, `single_convex`'s wedge and a ball flung round a joint 40 cm away | a jointed hull is conditioned as a box of its widest half span |

### Compound bodies

Bodies of several shapes, or of one shape off their actor's origin: `spawn Actor <Name>
physics=true` with no shape, and a blocking `add` per shape (in Unreal, one `UCompoundBodyComponent`
body setup of that many elements).

| probe | what it varies | what UE 5.8.4 does |
|---|---|---|
| `compound_mass.ues` | 13 bodies without gravity: one box, two cubes side by side and in one place, an L of two boxes (also with each box turned, and with `mass=10`), a dumbbell of two balls and a capsule, a cube 30 cm off the origin, a cube scaled 2, a convex cube, a ball, a capsule, a shape attached to another | the mass is (total volume / 1000 cm³)^0.75: two 40 cm cubes 38.05 kg, not 2 × 22.63; overlapping shapes count twice; scale counts; the centre of mass is the volumes' centroid; the inertia is the mass times the volume-weighted inertia of a unit mass, the shapes' summed by the parallel-axis rule, kept as principal moments about principal axes (`GetMassSpaceLocal` turns with them); `mass=` scales the inertia with it |
| `compound_l.ues` | an L of an 80 × 20 × 20 bar and a 20 × 20 × 60 post: dropped flat and turned, thrown up spinning, stood on its post, spinning in free flight | free flight turns about the centre of mass at the angular velocity given, with no gyroscopic torque: `Free` matches to 0.0001 cm until it lands |
| `compound_dumbbell.ues` | two 20 cm balls joined by a capsule: dropped level and tilted, rolled across and slid along its bar, stood on one ball | it lands, rolls and tips over like the bodies of one shape |
| `compound_offset.ues` | a cube 30 cm off its actor's origin: dropped, turned, spinning in free flight, tilted on its edge; a ball 40 cm above its origin, rolled | the body turns about the cube's centre, the origin circling round it; `GetMassSpaceLocal` is the cube's centre |
| `compound_hammer.ues` | a 60 cm handle with a heavy head on top stood tilted 5° on its handle's edge (about either axis), on a capsule handle, dropped turned, and lying on the floor hit by a ball | the hammers on a box handle fall asleep in frame 13 standing tilted, their centre of mass still moving 2.46 cm/s: bodies sleep below 2.5 cm/s (the default material's `SleepLinearVelocityThreshold` is 1) |
| `compound_stack.ues` | tables of a top on four legs stacked two high, a cube on a table, two Ls crossed, a table dropped onto a table | stacks of compound bodies rest, each leg a contact of its own |
| `single_capsule.ues` | lone capsules (10 cm radius, 50 cm half height, `spawn ... capsule= physics=true`): stood on end tilted 5° and 20°, lying and rolled sideways, dropped tilted 10° from lying, standing and hit high by a ball, and shot by point damage 35 cm from the centre lying and 30 cm above it standing | the mass and inertia are the capsule's by the compound rules (12.60 kg, 9522.4 and 612.0 kg cm²); it rolls on its hemisphere, lies on both ends, rolls at the friction limit; tilted 5°, it starts below the sleep thresholds for 3 frames and still topples |
| `single_convex.ues` | lone hulls added at the origin: a wedge and a pyramid set overhanging a platform's edge, a pyramid tilted 30° onto a base edge, a 12-corner rock dropped spinning | the hulls' mass, centre of mass and principal inertia match the compound rules from tetrahedra (the wedge's axes turned 60° about y); they tip off the edge, fall back flat and tumble |

### Characters and simulated bodies

Stock `ACharacter`s (capsule 20×50, 100 kg) and simulated boxes and balls on a floor. Every lane
sets one thing; the defaults are `PushForceFactor` 750000, `InitialPushForceFactor` 500,
`bScalePushForceToVelocity` true, `TouchForceFactor` 1, `MaxTouchForce` 250, `RepulsionForce` 2.5,
`StandingDownwardForceScale` 1.

| probe | what it varies | what UE 5.8.4 does |
|---|---|---|
| `push_walk.ues` | walking at 600 cm/s into 25 cm boxes of 5–1000 kg and 25 cm balls (default mass and 200 kg); at 200 and 1200 cm/s; into a tall box; glancing (35 cm off centre); at 30° | the character is blocked by a simulated body exactly as by a static one, and slides along it when glancing; each blocking hit gives the body an impulse along -ImpactNormal at the impact point, in the same frame's physics step: 0.5 × `InitialPushForceFactor` (250 kg cm/s) if the body is at rest (every velocity component under about 1 cm/s), else `PushForceFactor` × dt (12500 kg cm/s); the character's speed does not matter |
| `push_props.ues` | one property per lane: `bEnablePhysicsInteraction` false, `PushForceFactor` 1e5 and 0, `bPushForceScaledToMass`, `bScalePushForceToVelocity` false, `InitialPushForceFactor` 0 and 5000, `bPushForceUsingZOffset` (factor -0.75 and 1), the touch forces, `Mass` 1 and 1000 | `bPushForceScaledToMass` multiplies both impulses by the body's mass; `bPushForceUsingZOffset` moves the point to the centre plus factor × half the bounds' height; with no initial push a box at rest is never pushed; physics interaction off: no impulse at all; the touch forces, `bScalePushForceToVelocity` and the character's `Mass` change nothing visible here |
| `push_stand.ues` | falling onto boxes and a ball resting on the floor, onto an edge, into a box's side; standing still on them with `StandingDownwardForceScale` 0, 1, 10; on a hinged plank (see-saw) 70 cm from the hinge; on a box sliding at 300 cm/s; walking over a 5 kg plank | each frame a walking character on a simulated body pushes it down with `Mass` × g × `StandingDownwardForceScale` at its feet: the see-saw turns 3.66° in two frames, and stays level with scale 0 or interaction off (the capsule itself weighs nothing); the character rides the body as a moving base, in the same frame, its feet carried; the sliding box stops in 20.3 cm, its friction raised by the weight; a box or ball on the floor does not move |
| `push_drop.ues` | boxes (37 kg, 5 kg, 500 kg) and a ball dropped from 100 cm onto a standing character's head and edge; balls and boxes thrown at 600 cm/s at it; a ball rolled into its feet; a ball overlapping it by 10 cm, with `RepulsionForce` 2.5 and 0 | the character never moves, whatever the mass; bodies bounce off the capsule as off static geometry (restitution averaged), and a box dropped flat comes to rest on top of the head; an overlapping ball is pushed out to touching in frame 1 and keeps no speed, with or without `RepulsionForce`; no `Hit` events are listed for the body's contacts (the recorder does not enable hit notification on simulated bodies) |

### Damage

`UGameplayStatics`' damage functions, stock `ACharacter`s (capsule 20×50, 100 kg) and simulated
40 cm boxes and 20 cm balls; the damage type is stock (`DamageImpulse` 800, `bScaleMomentumByMass`
true, `bRadialDamageVelChange` false, `DamageFalloff` 1) unless a lane sets a property.

| probe | what it varies | what UE 5.8.4 does |
|---|---|---|
| `damage_point.ues` | generic damage, with a causer and an instigator; point damage shot along, up through and with `bScaleMomentumByMass` false; AI and player controllers; `bCanBeDamaged` false; zero damage; `bCausedByWorld`; boxes and balls shot in the air, off centre, a heavy ball, a ball resting on the floor, a static box | 0 damage or `bCanBeDamaged` false: no event at all; otherwise `TakePointDamage` (or `TakeRadialDamage`) then `TakeAnyDamage`, the same frame; characters are never moved by damage, with or without controllers, whatever the impulse; point damage gives a simulated body `DamageImpulse` along the shot at the hit location (`AddImpulseAtLocation`), generic damage none, and a static actor takes the events but does not move |
| `damage_radial.ues` | radius 500 at distances 100–520; inner/outer radii with minimum damage, falloff 2 and 0.5; full damage; overlap-only, static, ignore-collision and `WorldDynamic` shapes; blockers on the visibility and pawn channels; causers, ignored actors, actors that cannot be damaged in the way; impulses on bodies; characters just beyond the outer radius with and without a minimum | only shapes of a non-static object type that block or overlap the prevention channel and overlap the sphere (not just touching) are found; each is traced from the origin to its centre on the prevention channel: if its own shape is hit first the distance is to that point, if nothing is hit to its centre, and if anything else blocks it takes nothing (causers and ignored actors do not block, actors that cannot be damaged do; characters block the pawn channel, not visibility); damage = min + (base − min) × ((outer − d) / (outer − inner))^falloff, 1 inside the inner radius and 0 beyond the outer, so a shape reaching into the sphere whose point is beyond still takes the minimum; the type's `DamageFalloff` is ignored; full damage gives the base damage to every hit within the radius; bodies get `AddRadialImpulse(origin, outer radius, DamageImpulse, linear)` toward their centre, a velocity change with `bRadialDamageVelChange` |
| `damage_impulse.ues` | character impulses along, up, as velocity changes, radial (linear, constant, out of reach), on a falling character, two in a frame, with `Mass` 50; walking characters given 1–200 cm/s up at gravity scales 1, 0.5 and 0; bodies pushed in the air | a character's impulse is divided by `Mass` unless it is a velocity change, added up over the frame and applied at the start of its next tick, before braking; a radial impulse points from the origin to the character's location and is nothing beyond the radius; a walking character still rising once a frame of gravity is taken off starts falling (16.4 cm/s up does, 16.3 does not; 8.3 and 8.1 at half gravity; 0.1 with none), otherwise its vertical speed is dropped |

### Triangle meshes

Static triangle meshes (`mesh=<file.obj>`, `tris=`), recorded as `UProceduralMeshComponent`s using
their triangles as simple collision (`SceneRecorderMesh.cpp`). The OBJ files are in
`probes/meshes/` (faces up) and `probes/meshes/back/` (the same, every face turned over).

| probe | what it varies | what UE 5.8.4 does |
|---|---|---|
| `mesh_walk.ues` | stock-sized characters walking straight, diagonally and slowly over a two-triangle floor (across its seam), up a 20° ramp onto a platform and off its 100 cm ledge, into a 50° ramp, up six 20 cm steps and down six 15 cm ones, over bumpy terrain on a 50 cm grid, through, beside and along the rim of a 60 cm pit | as on boxes: the floor gap, slopes, step-ups, perching on edges and ledges follow the same rules, each triangle a face of its own; a capsule against an edge between two triangles meets the edge (the hit's normal is between their faces) |
| `mesh_bounce.ues` | bouncing projectiles on a 30° slope, terrain and a flat panel (one shot up at it from below); rigid spheres and boxes dropped, thrown and slid on the slope, the terrain and a two-triangle floor, one landing across the seam | projectiles bounce off triangles as off box faces, from either side; bodies rest and roll on them |
| `mesh_back_walk.ues`, `mesh_back_bounce.ues` | the same scenes with every triangle facing down or in | a triangle a, b, c faces along (c − a) × (b − a): that is the `ImpactNormal` Unreal reports (and points down here). Casts meet a triangle from either side, but a character judges whether it can walk on a hit by its `ImpactNormal`: a ramp facing down blocks it as a wall, and a step-up onto stairs facing down fails, while a floor facing down is walked on (the floor check's line trace finds it, its normal toward the tracer). Rigid bodies fall through triangles facing away from them |

### Game framework, gameplay tags, the ability system and tick order

| probe | what it varies | what UE 5.8.4 does |
|---|---|---|
| `framework_auto.ues` | `AGameMode` without a delayed start, one player start (yaw 30), 130 frames | before frame 1: `WaitingToStart`, then (the player has logged in) `InProgress`, the pawn spawned at the start and possessed, then actors' BeginPlay; `ElapsedTime` 1 at frame 60 and 2 at 120; `PlayerId` 256; the player's name is the computer's, cut to 20 characters |
| `framework_match.ues` | `bDelayedStart`, `startmatch` after 5 frames, the pawn destroyed and restarted, restarted at a tagged start, `findplayerstart` with and without the tag, `endmatch` | `WaitingToStart` before frame 1 (actors begin play and tick), `InProgress` and the pawn in the frame of `startmatch`; the pawn's rotation is the start's yaw only (start 10, 45, 5: pawn 0, 45, 0); a destroyed pawn is unpossessed before its EndPlay and the controller keeps its player state; `RestartPlayer` and `FindPlayerStart` without a tag go back to the start found when the player logged in, also after a restart elsewhere; `ElapsedTime` counts from the game state's spawn (1 at frame 60, though the match started at 6) and stops after `WaitingPostMatch`. Which start the player gets at login, `ChoosePlayerStart`, is random as documented: with two starts one run took the first and another the second, and of four untagged starts one took the last; so the probe spawns its tagged start after the login (the recorder spawns player starts that come after the first `run` when it reaches them). A tag no start has gives the login start |
| `bp_library.ues` | 125 Blueprint library calls: integer and float arithmetic at its edges, rounding, clamping, small vectors normalised, vector and rotator equality, look-at rotations near vertical, numbers, vectors and rotators to text, string search | integers are 32-bit and wrap (`2147483647 + 1` is `-2147483648`, `FFloor(1e10)` 1410065408); dividing by zero, integer or float, and `%` by zero give 0, a vector divided by one with a zero component the zero vector; `Sqrt` of a negative is 0; `Round` sends halves up (-2.5 to -2); `Clamp` gives the minimum below it, else at most the maximum (so `Clamp(5, 10, 0)` is 10); `Normal` is zero below a squared length of its tolerance (1e-4); vector `==` allows 1e-4 a component and rotator `==` 1e-4 on each angle's wrapped difference (180 equals -180); `FindLookAtRotation` within about 1e-4 of vertical rolls (180 straight up, -90 or 135 just off it, 0 straight down); float to string has six decimals with trailing zeros dropped to one (`0.333333`, `90.0`, `0.0` for 1e-7 and -0, `-0.0` for -1e-7), vectors three (`X=1.000 Y=2.500 Z=-3.000`), rotators six; `Contains` ignores case by default; unrealrs agrees on every call |
| `gameplay_tags.ues` | 58 tag matches, container tests and queries, implicit parent tags, `AddLeafTag`, `RemoveTag`, `GetGameplayTagParents` | as documented: `A.1` matches `A`, not the reverse; `{A.1}` has `A`; an empty set gives false except for the `All` forms; an empty query matches nothing; `all()`, `none()`, `allexpr()`, `noexpr()` match; parents of registered tags are valid tags; `AddLeafTag` drops the tag's parents and adds nothing if a child is there; unrealrs agrees on every answer |
| `gas_effects.ues` | instant, duration and infinite effects; periods of 0.25 s (executed on application) and 0.1 s (not), one infinite and removed; two `Multiply`s, two `Divide`s with an `Add`, `MultiplyCompound` and `AddFinal`, `Override` with an `Add`; an instant `Multiply`; `Health` clamped to 0..`MaxHealth` while `MaxHealth` drops | the documented aggregation: ((10 + 5) × (1 + 1 + 2)) / (1 + 1 + 1) = 20, (10 × 1.5 × 2) + 1 = 31, `Override` wins; instant and periodic effects change the base, duration effects the current value; a duration or period of k frames started in frame F (a command before frame F runs in it) ends in frame F + k; a period ending in the frame the duration does still executes, before the effect goes; `PreAttributeChange` clamps `Health` only when `Health` itself changes, not when `MaxHealth` drops below it |
| `gas_stacking.ues` | stacking by target (limit 3, applied 4 times), by source (two sources, limit 2), duration never refreshed with `RemoveSingleStackAndRefreshDuration`, `RefreshDuration` expiry, a periodic effect stacked with and without period reset | modifiers and periodic executions scale with the stack count; an application over the limit keeps the count and still refreshes the duration; by source keeps one effect per source; a single stack expires each duration; `RefreshDuration` lasts until removed (`stacks=1` takes one stack off); a stack that resets the period executes the effect at once, then counts a full period |
| `gas_abilities.ues` | an ability with cost and cooldown activated while active, during its cooldown and around its end, until the cost cannot be paid and then with exactly enough; `BlockAbilitiesWithTag`, `CancelAbilitiesWithTag`, `ActivationBlockedTags`, `WaitGameplayEvent`, a `GameplayEvent` trigger on an instanced-per-execution ability, activation by tag | activation while active, on cooldown, blocked or unaffordable fails with `AbilityFailed`; the cooldown's granted tag blocks until it is removed, k frames after the commit's frame; paying down to exactly 0 is allowed; `ActivationOwnedTags` are owned while active; a block tag blocks without cancelling; a cancel tag cancels the other ability before the new one runs; `WaitDelay` ends k frames after the frame it starts in; a triggered ability runs within `HandleGameplayEvent` |
| `gas_tags.ues` | an infinite effect with an ongoing requirement, satisfied by another effect and by a loose tag; an application requirement (`IgnoreTags`), a `RequireTags` one, and immunity by asset tag | an effect whose ongoing requirement fails stays but is inhibited (no modifiers, no granted tags) and comes back when it is met; application requirements and immunity stop the effect without an event |
| `tick_prereq.ues` | probes in all four groups; at their 4th–8th ticks three add prerequisites in the same, a later and an earlier group | without prerequisites, a group ticks in spawn order; a prerequisite added during a frame counts from the next; when the walk through a group reaches an actor whose prerequisite has not ticked, the prerequisite is queued at once and the actor ticks after the rest of the group (A after C in A B C E gives C B E A); a prerequisite in a later group delays the actor to the end of that group; one in an earlier group changes nothing |
| `tick_spawn.ues` | probes spawning probes during PrePhysics and PostPhysics, into PrePhysics and PostPhysics | an actor spawned while the frame ticks ticks in that frame, at the end of its own group or of the group after the spawning one, whichever is later (spawned in PrePhysics: a PrePhysics one after the DuringPhysics ticks, a PostPhysics one last in PostPhysics; spawned in PostPhysics: both after PostUpdateWork); from the next frame on, the first two spawned tick first in their group, the rest last (see `tick_spawn_each.ues`) |
| `tick_spawn_more.ues` | probes spawning probes during DuringPhysics and PostUpdateWork, two into one group in one frame, and during PrePhysics into DuringPhysics and PostUpdateWork | the frame they are spawned they tick as `tick_spawn.ues` says; from the next frame on `S1` and `R1`, the first two spawned, tick first in spawn order and the rest last, in spawn order |
| `tick_spawn_frames.ues`, `tick_spawn_each.ues`, `tick_spawn_late.ues`, `tick_spawn_post.ues`, `tick_spawn_into.ues`, `tick_spawn_during.ues` | probes spawned in different frames (2 and 4; one each frame 1-6; only in frame 4), the first ones spawned during PostPhysics or DuringPhysics, or ticking in DuringPhysics and PostUpdateWork | from the frame after, the first two actors spawned while a frame ticks in a run lead their own groups, whichever group spawned them and whichever they tick in, the later frame's first (`N2` before `N1`) and one frame's in spawn order; every later one ticks last in its group, in spawn order (`N3` on, and `Sa1` spawned in frame 4 after five others); why two, Unreal's tick lists do not show |

## Results against UE 5.8.4

Stock settings throughout, tolerance 0.01 cm, framework actors ignored for `lob.ues`:

| scene | largest location error | first frame beyond tolerance |
|---|---|---|
| `examples/walk.ues` | 0.0002 cm | none; events differ in 18 frames (open difference 6) |
| `probes/acceleration.ues` | 0.0001 cm | none |
| `probes/overspeed.ues` | 0.0001 cm | none |
| `probes/overspeed_cap.ues` | 0.0001 cm | none |
| `probes/overspeed_cap_fine.ues` | 0.0001 cm | none |
| `probes/braking_stop.ues` | 0.0001 cm | none |
| `probes/braking_friction.ues` | 0.0021 cm | none |
| `probes/air_control.ues` | 0.0003 cm | none |
| `probes/floor_band.ues` | 0 | none |
| `probes/floor_reach.ues` | 0 | none |
| `probes/ledges.ues` | 0.0001 cm | none |
| `probes/edges.ues` | 0.04 cm | 12 (`P19_9`, falling past the edge, open difference 2) |
| `probes/edge_repeat.ues` | 0.30 cm | 4 (rounding in Unreal, open difference 2) |
| `probes/offset_band.ues` | 0.25 cm | 1 (`floor_band_top.ues`'s tie at 2.4 cm, at every offset) |
| `probes/offset_blocked.ues` | 0.81 cm | 6 (`Q9`, open difference 1, except at z + 10000) |
| `probes/offset_edge.ues` | 0.30 cm | 4 (`edge_repeat.ues`'s lanes, identically at every offset) |
| `probes/edge_limit.ues` | 0 | none |
| `probes/step_up.ues` | 0.03 cm | 129 (`H30` falling off the far end of the floor, open difference 2) |
| `probes/step_fail.ues` | 0.0004 cm | none; events differ in frame 6 (`H100s10f0_5`, open difference 6) |
| `probes/step_touch.ues` | 0.0001 cm | none |
| `probes/step_limit.ues` | 0.25 cm | 1 (characters spawned exactly 2.4 cm up, a rounding tie in Unreal; 0.0001 cm without them) |
| `probes/floor_band_walk.ues` | 0 | none |
| `probes/floor_band_top.ues` | 0.25 cm | 1 (exactly 2.4 cm up, as in `step_limit.ues`; 0 without them) |
| `probes/edge_limit_fine.ues` | 0.43 cm | 4 (characters falling past the edge, open difference 2) |
| `probes/blocked_projectile.ues` | 0.0001 cm | none |
| `probes/blocked_pullback.ues` | 0.0001 cm | none |
| `probes/blocked_walk.ues` | 0.81 cm | 6 (`Wf9`, open difference 1; 0.019 cm without it); events differ in 25 frames (open difference 6) |
| `probes/blocked_redo.ues` | 0 | none |
| `probes/blocked_repeat.ues` | 0.81 cm | 6 (`Q9`, at y = −3500, open difference 1) |
| `probes/tilted.ues` | 0.0001 cm | none; every event in its frame |
| `probes/tilted_step_reach.ues` | 0 | none; every event in its frame |
| `probes/press_floor_hits.ues` | 0.0001 cm | none; events differ in 23 frames, all from the diagonal `D*` lanes (open difference 6) |
| `probes/tilted_land.ues` | 0.0001 cm | none |
| `probes/tilted_buried.ues`, `tilted_buried_sizes.ues` | 0 | none |
| `probes/attach_components.ues` | 0.0001 cm | none |
| `probes/sweep_shapes.ues` | 0.0544 cm | frame 37 (`PSpin`, a spinning box meeting the wall 0.039 cm off; `CArm` 0.054 cm, a blocked walk as in open difference 1); one event frame (a step-up's floor hit) |
| `probes/penetration.ues` | 0.3781 cm | frame 2, `CDiag` (walking diagonally into the wall after being pushed out of it: which frames its step-up hits the floor, and 0.38 cm along the wall by frame 88, as in open difference 1); every other lane within 0.0001 cm, every other event in its frame |
| `probes/orient_rotation.ues` | 0.0001 cm, 0.0003° | none |
| `probes/rigid_bounce_threshold.ues` | 0.054 cm | 6 (`V30`, `V32`: the threshold, open difference 5) |
| `probes/rigid_box_threshold.ues` | 0.18 cm (was 0.097) | 4 (`Ba60` 0.18, `Bb60` 0.10: boxes chatter and drift, open difference 5); spheres 0.06 cm or less |
| `probes/rigid_drop.ues` | 1.24 cm (was 1.50) | 3 (`SlideRough` tumbles 1.2 cm (was 1.5): open difference 5); `DropBox` 1.07 cm, `Dead` 0.21, `Heavy`, pushed through the floor, 0.0005, sliding boxes 0.08 cm, sphere and free-flight lanes 0.07 cm or less |
| `probes/rigid_pairs.ues` | 1.35 cm (was 1.30) | 13 (spinning and off-centre hits, boxes: open difference 5); head-on sphere hits match |
| `probes/rigid_spheres.ues` | 0.66 cm (was 0.68) | 5 (`RollRough`); `HitB` 0.66 cm, rolling, bouncing, spinning and slope lanes 0.19 cm or less |
| `probes/rigid_box_tip.ues` | 2.97 cm (was 2.87) | 2 (`C`; `P30F0` 3.0 cm, `D10` 2.3, `C` 2.3, `P30` 1.7 (was 0.9), `DC` 1.5, landing and tipping onto a face, open difference 5); every first frame within 0.0004 cm |
| `probes/rigid_box_slide.ues` | 1.83 cm (was 4.16) | 1 (`Tall`; `Tall` 1.8 cm, `TallSlow` 1.4 (4.1 and 3.2 before a free box of half extent 40 was conditioned), `L500F1` 0.95, `L300F1` 1.2: open difference 5); boxes resting while sliding 0.23 cm or less, `L100F1` 0.49 cm |
| `probes/rock_slide.ues` | 0.059 cm | none; `R10` turns −1.81° (Unreal −1.72°), the rest within 0.06° (they turned up to 7° with the bounce threshold at 20) |
| `probes/yaw_slide.ues` | 0.063 cm | none |
| `probes/rigid_push_point.ues` | 49.8 cm | none; `Z22` 0.10 (was 0.40), `Z25` 0.07, `Half` 0.19; `Z5` 2.8 (was 13.7: the push near the floor digs its back edge in, and it turns 4.5° its first frame where Unreal's turns 3.5°, 6.8° before each end of the edge rubbed as it was pushed out); `Z40` 7.7 and `Z50` 49.8 after tumbling; `Seq` 1.76 (was 2.2), the nudged box of open difference 11 |
| `probes/rigid_push_moving.ues` | 0.18 cm | none; `C*` 0.004–0.18 (their push frames to 0.03 cm/s), `L*` 0.04–0.15 (from the low push's first frame, open difference 11) |
| `probes/killz_movers.ues` | 0.0001 cm | none; every actor destroyed on Unreal's frame |
| `probes/rigid_hit_events.ues` | 0.81 cm | 4 event frames (`Low`, `High`, `Slide`, `DropB` fall asleep 1–2 frames off Unreal's) |
| `probes/inertia_roll.ues` | 0.17 cm | none |
| `probes/mesh_roll.ues` | 3.7 cm | none; the 15 cm balls 0.2 cm on the 10° slopes to 3.0 on the 45°, the 5 cm ball 3.7 (was 182 before free bodies were conditioned) |
| `probes/box_land_yaw.ues` | 2.6 cm (was 5.3) | none; the box floor's lanes 0.47 cm or less (identical through the bounce); `M30O`, on one triangle, 0.45 (was 2.3) now a triangle's corners are solved round its outline; across the seam `M45` 1.1, `M30` 1.3, `M0` 2.6 (open difference 12) |
| `probes/mesh_rest_push.ues` | 7.7 cm | none; `L1`-`L5` 0.45 cm, `L6` 0.22 (were 2.3 and 1.3, solved as on a box), the frame after landing within 0.001°; `R` 0, `Z22` 0.06; `Z5` 2.8, `Z40` 7.7 and `Up` 5.1 as on a box (`rigid_push_point.ues`) |
| `probes/mesh_seam_land.ues` | 3.2 cm | none; turned 30-60° 1.1-1.8 cm, turned 0° 1.3-3.2 (open difference 12) |
| `probes/rigid_box_stack.ues` | 0.26 cm (was 0.33) | 1 (`Fall2b` 0.24 cm); `S3c` 0.11 cm (was 0.28), `Offa`/`Offb` 0.02 cm, asleep from frame 5 as in Unreal |
| `probes/rigid_ledge.ues` | 3.2 cm (was 13.6) | 2 (`O25` and `O35`, within 0.4 cm until they land on the floor and tumble, then 2–3 cm; they were 11–14 cm, drifting sideways the other way from Unreal's, until a settled contact took its corners in a fixed order, open difference 5); boxes sliding off 0.05 cm or less |
| `probes/rigid_ball_hit.ues` | 9.81 cm (was 5.23) | 2 (`V100DA`); `NearA` 9.8 cm (was 1.0) and `NearB` 1.3 (was 5.2), open difference 5; `V400M5B` 1.4, every other lane 0.7 cm or less |
| `probes/rigid_spin_land.ues` | 4.89 cm (was 3.71) | 2 (`Ball08`); boxes landing spinning on an edge 0.5–4.9 cm (`S270V` 4.9, `S270F0` 3.8, `S270` 2.4: open difference 5), slow balls and box 0.1 cm or less, asleep in the same frames |
| `probes/rigid_land_flat.ues` | 1.77 cm (was 5.70) | 9 (`H5`); cubes landing flat with friction 1.1 cm or less, `F0` 1.8, `X100` (sliding) 1.5 cm (was 5.7) |
| `probes/rigid_land_air.ues` | 0.067 cm (was 0.056) | 3 (`B5`); frictionless `B1`, `B2`, `B4` match to 0.0005 cm; with friction 0.067 cm or less |
| `probes/rigid_land_air2.ues` | 3.29 cm (was 3.06) | 1 (`C0`); frictionless corners and edges 0.14 cm or less; with friction, landing on a corner or an edge off the centre 0.02–1.2 cm, `E1Y` 3.3 (turned 90° from `E1`, which is 0.13: open difference 5) |
| `probes/rigid_land_air3.ues` | 0.028 cm (was 0.18) | 1 (`C010`); frictionless `FR180`, `FP90`, `FY30` match to 0.0005 cm; with friction 0.028 cm or less |
| `probes/rigid_land_air4.ues` | 0.0007 cm (was 0.0004) | none |
| `probes/rigid_fric_edge.ues` | 0.23 cm (was 5.71) | 2 (`KWm10`, its manifold's points taken in the other order, 0.23 cm, as before); `KU100` 0.008 (was 5.7), `KU30` 0.0006, `KU5` 0.0001; every other lane 0.01 cm or less |
| `probes/rigid_fric_flat.ues` | 0.92 cm (was 1.24) | 2 (`FWy10` 0.92 cm, `FWz20` 0.29, spinning as they land, as before: open difference 5); `FU100` 0.003 (was 1.2); every other lane 0.0001 cm or less |
| `probes/rigid_fric_edge2.ues` | 3.89 cm (was 4.09) | 1 (`KS45` 1.9, `KS30` 1.3 (were 4.1, 3.4) and their slabs 3.9: a box on its edge landing on a slab turned with it; `FSwap` 0.92: open difference 5); every other lane 0.01 cm or less |
| `probes/rigid_fric_mu.ues` | 0.0001 cm | none |
| `probes/rigid_fric_hold.ues` | 1.59 cm | 1 (`HD5`, 0.0004 cm); every lane's first frame within 0.0013 cm; after it, `LD5` (landing while sliding diagonally) 1.6 cm, the rest 0.6 cm or less: resting boxes jitter by a few hundredths in Unreal |
| `probes/events.ues` | 0.0001 cm | none; every event in its frame |
| `probes/fly_basics.ues` | 0.42 cm | `W` the frame it reaches the wall (0.97 cm short of it, Unreal 0.55), settling to 0.04 cm, as walkers stop at walls (open difference 1); every event in its frame |
| `probes/swim_basics.ues` | 0.0003 cm | none; every event in its frame |
| `probes/swim_volumes.ues` | 0.0023 cm | none; every event in its frame |
| `probes/swim_shore.ues` | 19.3 cm | 153 (`L20up`/`L40up`, rising along a ledge at the surface, open difference 8); every other lane 0.0005 cm or less; every event in its frame |
| `probes/swim_steps.ues` | 0.0004 cm | none; every event in its frame |
| `probes/swim_wallrise.ues` | 0.0001 cm | none; every event in its frame |
| `probes/swim_wallstep.ues` | 141 cm | 61 (`I1B105` and `I1B09`, which step at the wall while swimming up, open difference 8); every other lane 0.0004 cm or less; every event in its frame |
| `probes/crouch.ues` | 0 | none; every event in its frame |
| `probes/moving_base.ues` | 0.25 cm | 52 (`PStop`, a platform reaching a wall exactly at the end of a move, open difference 7) |
| `probes/moving_spin.ues` | 0.0001 cm | none |
| `probes/moving_base2.ues` | 0.0064 cm | none |
| `probes/ledge_settings.ues` | 2.1 cm (was 7.8) | 5 (characters sliding off a corner, open difference 2: up to 0.16 cm, 2.1 cm for one frame where they land a frame apart); `NLdiag` matches; events differ in 4 frames, the same corner slides |
| `probes/character_block.ues` | 0.014 cm | 27 (`E0_149`, falling off the edge, open difference 2); events differ in 1 frame (`KW40` sliding along the wall, open difference 6) |
| `probes/perch_fine.ues` | 0.12 cm | 5 (characters sliding off a corner, open difference 2) |
| `probes/perch_height.ues` | 0.08 cm | 5 (likewise) |
| `probes/ledge_angle.ues`, `ledge_turned.ues` | 0.002 cm | none |
| `examples/lob.ues` | 0.0001 cm | none |
| `probes/projectile_settle.ues` | 0.0001 cm | none |
| `probes/projectile_slide.ues` | 0.0001 cm | none |
| `probes/projectile_slope.ues` | 0.127 cm | none; `A60_F0` 0.13 cm, `A*_B0` (bounce 0) up to 0.08 cm, every other lane 0.07 cm or less |
| `probes/projectile_slope_edges.ues` | 162 cm | 3 (`Side150`, rolling off the slope's side edge: 0.02 cm when it reaches the edge, 162 cm after it falls off differently); `Wall` 0.86 cm wedged at the foot; every other lane 0.03 cm or less |
| `probes/projectile_slope_opts.ues` | 44.4 cm | 40 (`O10_AM5`, `O30_AM5`: `MinFrictionFraction` on slopes, 12.6 and 44.4 cm); `O30_AFS` 8.7 cm rolling across the 30° slope; every other lane 0.05 cm or less |
| `probes/nav_open.ues` | 0.0002 cm | none; every path and event in its frame |
| `probes/nav_box.ues` | 0.0038 cm | none; paths match; one frame of `Hit L Floor` sliding along the block (open difference 6) |
| `probes/nav_actor.ues` | 0.0001 cm | none; paths and repaths match |
| `probes/nav_blocked.ues` | 0 | none; `Blocked` in the same frame |
| `probes/nav_bounds.ues` | 0.0001 cm | none |
| `probes/nav_actor_goal.ues` | 1.96 cm | 2 (`S3`, following the drone, open difference 9) |
| `probes/nav_ramp.ues` | 0.13 cm (was 11.1) | 130 (`Up` standing on the platform's top, a character floor height); polygons and paths match, heights too |
| `probes/nav_unreachable.ues` | 0.0009 cm (was 37.4) | none; every path and event in its frame |
| `probes/nav_lwall.ues` | 0.0002 cm (was 975) | none |
| `probes/nav_concave.ues` | 0.073 cm | 92 (`D` grazing a wall corner: hits differ in 5 frames, open difference 6); polygons and paths match |
| `probes/nav_corridor.ues` | 0.0001 cm | none |
| `probes/nav_rampfoot.ues` | 0.23 cm | 73 (`B` and `C` bumping on the ramp, character movement); paths match, heights too; every polygon matches |
| `probes/nav_holes.ues` | 0.0003 cm | none; every polygon matches; every event in its frame |
| `probes/nav_regions.ues` | 10.5 cm | 68 (`A`, through tile (1, 0), where one tie differs, open difference 9); 65 of 69 polygons match |
| `probes/nav_rebuild.ues` | 64.9 cm (was 894 against an earlier, atypical run) | none (`B`: Unreal applied the gate's tiles in two batches, 9 and 17 frames after the move, going first round the gate's far end and then under it, unrealrs all at once after 6 frames and under it); `A` 0.0001 cm, its path dropped a frame later than in unrealrs; the rebuilt mesh matches. Unreal's own runs differ from each other here (see the probe table) |
| `probes/nav_areas.ues` | 0.0002 cm | none; all 50 polygons, their areas and every path match |
| `probes/nav_obstacles.ues` | 0.0001 cm | none; all 44 polygons and every path match |
| `probes/nav_filters.ues` | 0.0001 cm | none; all 64 polygons and every path match, the failed move included |
| `probes/nav_links.ues` | 0.14 cm | none (pawns stepping onto the ridge, character movement); every polygon, link end and path matches |
| `probes/ai_focus.ues` | 0.0001 cm | none; control rotations within 0.001° |
| `probes/ai_bt.ues` | 0.0000 cm | none; every node and service event in its frame |
| `probes/ai_sight.ues` | 0.0002 cm | none; every perception event in its frame |
| `probes/ai_bt_aborts.ues` | 0 cm | none; every node event in its frame |
| `probes/ai_teams.ues`, `probes/ai_damage_sense.ues` | 0 cm | none; every perception event in its frame |
| `probes/ai_sight_slicing.ues` | 0.0000 cm | 55 event frames: the same 104 perception events, 47 in Unreal's frame, 90 within a frame, 98 within two (the fitted sight query order) |
| `probes/ai_sight_many.ues` | 0.0037 cm | 101 event frames: 227 of 229 perception events the same, 73 in Unreal's frame, 171 within two frames, a few targets leaving the view up to 35 frames apart (the fitted sight query order) |
| `probes/anim_montage.ues` | 0 cm | none; every montage event and notify in its frame |
| `probes/anim_rootmotion.ues` | 0.21 cm | none; `R10` and `R11` bumping after their root motion ends (character movement), all others under 0.007 cm |
| `probes/rootmotion_sources.ues` | 0.0079 cm | none |
| `probes/joint_pendulum.ues` | 7.41 cm | `Rope` 7.4 (open difference 10), `Cone` 6.4; `S`, `M`, `Box`, `H2` 0.11; `V` 0.10; `L1`, `L2` 0.07; `Rail`, `H1`, `HT`, `Held` 0.001 or less; events in their frames |
| `probes/joint_chain.ues` | 2.41 cm | `K5` 2.4, `B3` 1.2, `C4` 1.2; first links 0.13–0.25 |
| `probes/joint_door.ues` | 14.8 cm (was 35.7) | `DoorBall` 14.8, `SawBall` 6.9 (was 35.7, conditioned now it is free as well as jointed), `Door` 9.9, `DoorLim` 4.9 (after the ball hits: open difference 10); `Trap` 0.13 |
| `probes/joint_door_hit.ues` | 3.7 cm | none; the doors 0.4–2.9 cm and the balls 0.7–3.7 by frame 40, turning faster after the hit (open difference 10); `Free` 0.23 |
| `probes/joint_fixed.ues` | 6.72 cm | `Tilt` 6.7 (landing tilted), `Fly` 1.8, `Drop` 1.3 |
| `probes/joint_break.ues` | 6.87 cm | `LV40k` 6.9 (looping the loop, drifting from frame 1); every other lane under 0.01 cm; every `ConstraintBroken` in its frame |
| `probes/joint_inertia.ues` | 1.77 cm | the plate 120 cm out by frame 60; small bodies 0.23 or less |
| `probes/joint_drive.ues` | 4.68 cm | `Ori100` 4.7, `Ori1000` 2.5; velocity drives 0.64 or less |
| `probes/joint_linear_drive.ues` | 0.0001 cm | none |
| `probes/joint_linear_drive2.ues` | 0.63 cm | `Arm`, tumbling after frame 10 (open difference 10); the other lanes 0.0001 cm |
| `probes/joint_soft_limits.ues` | 0.57 cm | `L50_50` 0.57 (Unreal's box sleeps past the limit), the soft linear lanes 0.2 cm or less, angular lanes 0.52° or less |
| `probes/joint_parent_dominates.ues` | 1.50 cm | the swinging children, as the world-jointed `WorldC` (box inertia conditioning); pairs without dominance 0.24 |
| `probes/joint_fling.ues` | 0.85 cm | every lane 1-2% fast at 12-20 cm from the joint, as above |
| `probes/joint_fling_shapes.ues` | 0.07 cm | every lane within the solver's 0.5% |
| `probes/joint_fling_hulls.ues` | 0.92 cm | `Wedge` (unequal moments, above); the cube hulls within the solver's 0.5% |
| `probes/push_walk.ues` | 1962 cm (57 event frames, was 64) | balls: `Ball` 0.22, `Ball_B` 0.016, `BallM200` 8.6 (`_B` 11.2); `Off35` 0.10, `Angle30` 0.58 (`_B` 2.3); boxes, once pushed hard, tip and tumble differently (open difference 11), and which edge of a box a push meets turns on a tilt of hundredths of a degree: `BoxD_B` now tips at frame 44 as Unreal's does, within 0.75 cm to frame 45, then misses the second hit (`BoxD` 63.0, `_B` 271); `BoxM5` 0.01 (`_B` 1972), `BoxM50` 53.3 (`_B` 147), `BoxM200` 53.0 (`_B` 59.4), `BoxM1000` 126, `Slow` 22.9 (`_B` 291), `Tall` 69.0 (`_B` 268), `Fast` 225 (`_B` 898) |
| `probes/push_props.ues` | 10206 cm (41 event frames, was 39; every lane parting at the frame it did) | `NoPhys`, `Init0` match; `Push0` 3.2 (its box nudged 0.8 cm); `ZOffTop` 2.2, `ZOff` 34.0 (`_B` 317); `Push1e5` 25.8 (`_B` 116); the others are `BoxD` with another push and tumble alike (open difference 11): characters 29–66, boxes 87–5570 (`PerKg`) |
| `probes/push_stand.ues` | 35.4 cm (was 1004) | `Ride` 0.078; `FallBoxM5`, `OnBox*`, `FallSide` 0.12 or less; `FallEdge` 2.4; `Saw` 35.4 and `SawS3` 32.7, after 9 frames of tipping within 1.7 cm, when the character slides off the steepened plank; `WalkOn` and its 5 kg plank stay flat on the floor as in Unreal |
| `probes/compound_mass.ues` | 0 | none |
| `probes/compound_l.ues` | 668 cm (was 317) | `Free` 0.0001 cm in free flight, 668 cm after it lands spinning at 120 deg/s (chaotic once it lands); `Tilt` 4.3 (was 26); `Flat` 0.13, `Post` 1.7; `Tilt` 26, `Spin` 35 (landing on an edge or corner while turning: open difference 5) |
| `probes/compound_dumbbell.ues` | 4.46 cm (was 3.84) | every lane 2.3 cm or less (`Slide`, `End`; `Tilt` 0.03, was 1.9; `Drop` 0.0004), a ball of `End` 4.5 |
| `probes/compound_offset.ues` | 62.3 cm (was 62.1) | `Box`, `Ball`, `Turned` 1.1 cm or less, `Edge` 2.0; `Free` 0.0001 in free flight, 62 after landing spinning (open difference 5) |
| `probes/compound_hammer.ues` | 91.8 cm (was 87.6; `Cap` 20.9, was 139) | `Up`, `Side` 0.009 cm (asleep standing, as in Unreal); `Hit` 12.5 and `Ball` after the hit; `Drop` 33; `Cap`, on a capsule handle, 139: it tips a little slower in its first frame here and falls asleep standing, where Unreal's tips over |
| `probes/compound_stack.ues` | 14.1 cm (was 14.6) | the tables, the cube and the bottom L 0.19 cm or less, `T5` dropped onto a table 1.1; `Lb`, the crossed L on top, 9.6 (a shape of it 21.9) as it slides off |
| `probes/single_capsule.ues` | 54.6 cm | `Roll` 0.21, `Drop` 0.97, `Push` 4.3, `Tip20` 5.5, `Tip5` 8.6, `Hit` 8.6 (`HitBall` 22 after); `Side` 54.6 (132 before the sliding friction hold): shot near one end it rolls about its axis faster and yaws less here (was: `Tip5` 66, `Roll` 286, `Side` 192, `Push` 47, `Hit` 66, none of them turning) |
| `probes/single_convex.ues` | 29.5 cm | `Lean` 1.5, `Pyramid` 8.8 (tipping off the edge matches to 0.3 cm for 20 frames), `Wedge` 14.6 (turns 0.41° in its first frame where Unreal's turns 0.33°), `Rock` 26.1 (36.9 before conditioning was exempted by size, not moment) once it tumbles on landing (open difference 5; it lands nearer Unreal's with its inertia conditioned, 2.7 cm off 10 frames on where it was 4.5, but tumbles apart later) |
| `probes/push_drop.ues` | 30.8 cm | `Drop*` boxes and characters match but `DropEdge` (box 10.8 after it slides off the head); `ThrowBall*`, `ThrowOff`, `Roll` 0.04 or less; `ThrowBox` 30.8; `Rep`, `Rep0` match (the ball falls clear of the capsule on Unreal's frames) |
| `probes/damage_point.ues` | 0.012 cm | `Rball` 0.012 (a ball shot along the floor, rolling); every other lane within 0.01; every damage event in its frame |
| `probes/damage_radial.ues` | 3.17 cm | `Ibox2` 3.2 from frame 37 and `Fbody` 0.04, boxes landing on or resting on the floor (open difference 5); every other lane within 0.01; every damage event in its frame |
| `probes/damage_impulse.ues` | 0.12 cm | `U40`, landing after its 40 cm/s launch, for a frame; every other lane, `G*` included, within 0.01; events in their frames |
| `probes/mesh_walk.ues` | 0.33 cm | the terrain lanes `T1`–`T3`, 0.12 cm from their first floor check on the slope (started 8 cm above it) and up to 0.33 by the end; every other lane within 0.07 cm (`S2`, slow on the stairs), most within 0.001; events differ in 3 frames (when two hikers brush) |
| `probes/mesh_bounce.ues` | 647 cm (was 358) | none (was 57); `B1`, `B3`, projectiles whose bounces die out on the 30° slope, slide down it and off its end as in Unreal (0.005 cm; were 1207 cm, stopping on the slope); `K1`, the ball rolling down the slope, within 2.6 cm for 106 frames (was 95 cm by then) now its inertia is conditioned as in Unreal, until `B3` sliding down meets it (frame 114) and the two part (`K1` 647, `B3` 137); `K4` 37, a box landing on terrain; `K5` 9.0, `K6` 2.4, a box landing flat across the seam; every other lane within 3 cm |
| `probes/mesh_back_walk.ues` | 113 cm | the terrain lanes from frame 47 on (`T4` standing, then `T3` where it stalls), and Unreal's hits with the terrain walking down it (frames 26-29) that unrealrs does not report; `R1`/`R3` 4.7 and 9.9 cm pressed against the ramp; every other lane within 0.05 cm. On a floor only the line trace finds, a move stays level, and the floor check keeps the height while the swept capsule is nearer than the band to the faces though the line's floor is not (`T3` frames 11-16); with these the terrain lanes match to frame 47 (was 1061 cm from frame 2) |
| `probes/mesh_back_bounce.ues` | 76.4 cm (was 1207) | none (was 57); the projectiles as in `mesh_bounce.ues` (`B4`, crossing terrain triangles, too); the bodies fall through as in Unreal (`K3` 45 cm, `K7` 77 cm on the way, turned by the contacts they still meet) |
| `probes/framework_auto.ues`, `probes/framework_match.ues` | 0 | none; every event in its frame (the game mode, game state, controller and player state are not recorded) |
| `probes/bp_library.ues` | 0 | none; every call's answer |
| `probes/gameplay_tags.ues`, `probes/tick_prereq.ues`, `probes/tick_spawn*.ues` (8) | 0 | none; every event (each answer, each tick in its place) in its frame |
| `probes/gas_effects.ues`, `probes/gas_stacking.ues`, `probes/gas_abilities.ues`, `probes/gas_tags.ues` | 0 | none; every attribute value, owned tag set, effect and ability event in its frame |
| `probes/swim_jump.ues` | 174 cm | `Adeep` 174 (leaves the water at 420 cm/s in Unreal) and `Aupm20` 155 (steps out onto the ledge below the surface), open difference 8; `Aup03` 19.4 (steps while rising at the surface); every other lane 0.0004 cm or less; events differ in 52 frames (hits at the ledges) |

`walk.ues` and `lob.ues` now match frame for frame. Where a blocked move stops (below) accounted for
the Hero creeping up to the wall and sliding along it, and for the ball's bounces and slide. Jumping
along the wall, a falling move blocked by it makes the rest of the frame at the frame's final velocity
rather than its average (0.136 cm lower that frame), and a move closing on the wall at 0.056° counts as
a hit. Characters falling past an edge still slide off its corner differently (open difference 2).

Open differences:

1. **Stopping at obstacles it cannot walk up.** Mostly explained now; what is left looks like
   rounding inside Unreal rather than a rule.
   - Against a 60 cm step (`blocked_walk.ues` `H*`), Unreal ending up to 0.9 cm nearer the face than
     its pull-back allows was the step-up's lift: it lifts the capsule until its bottom is
     `MaxStepHeight` above the floor (42.85 cm from the usual 2.15 cm gap), not by `MaxStepHeight`, so
     the lifted capsule's rounded bottom meets the 60 cm edge 19.36 cm out from its axis and the rest of
     the move ends that much nearer (`step_fail.ues`, steps 46–200 cm, all matched).
   - `step_up.ues` `Slow44`: a move that ends exactly against the face is blocked, and the step-up from
     there fails because the capsule's straight side slides down past the step's edge touching it; a
     step-up's floor check counts such a grazing contact, walking off a ledge does not (`step_touch.ues`,
     all matched). `step_up.ues` is now 0.03 cm, from `H30` falling off the far end of its floor (open
     difference 2).
   - `blocked_walk.ues` `Wf9` (a wall 9 cm away at 10 cm a frame), where Unreal does not make the rest of
     the blocked move again, depends only on where the lane is: the same approach repeated at 30 places
     along the same wall skips it only at y = −3500 (`blocked_repeat.ues`), and 24 lanes at 6–9.9 cm
     before another wall all make it (`blocked_redo.ues`). unrealrs always makes it (0.81 cm for a frame).
   - `blocked_walk.ues` `A60` still slides along the wall up to 0.02 cm apart after 30 frames.
   - A character spawned exactly 2.4 cm above the floor, the top of the floor band, is a rounding tie in
     Unreal: kept on 3000 × 3000 floors, moved to 2.15 on 1000 × 6000, 6000 × 1000 and 200 × 200 ones,
     standing or walking (`floor_band_top.ues`; 2.39 is always kept, 2.41 always moved). unrealrs keeps
     it, so `step_limit.ues` lane `G2_4*` and `floor_band_top.ues` differ by 0.25 cm.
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
     less speed along the normal than about 0.011 of its speed along the surface (fitted: 0.010–0.012
     all match), or a hit on a surface it was moving away from, becomes a slide, on a floor or a slope
     of any angle up to 60° at least; a slide moves first and brakes after, and gains gravity along
     the slope (`projectile_slope*.ues`). Left open: a ball rolling off a slope's side edge falls off
     it differently after the first frames (`projectile_slope_edges.ues` `Side150`: from the frame
     its centre passes the edge Unreal's gains 7.3 cm/s down the slope, near the frictionless 8.2,
     where unrealrs keeps the slide's 5.4; braking and pulling by the normal where the slide ends,
     or ending the slide once the hit normal turns by 0.8°, both make the first frames worse), and with
     `MinFrictionFraction` a slide on a slope brakes by it in only some frames in Unreal, every frame
     in unrealrs (`projectile_slope_opts.ues` `O10_AM5`, `O30_AM5`).
   Characters falling past an edge's corner (`edges.ues`, `edge_limit_fine.ues`) slide off it at a
   speed that varies erratically from lane to lane in Unreal, and in some lanes jump 0.27–0.29 cm
   outward along the contact normal on the frame of contact. That too depends on where the lane is,
   not on how it falls: the same fall repeated at 24 places along one edge (`edge_repeat.ues`) jumps in
   9 of them, and leaves the corner at 8.67–10.5 cm/s; the lanes that do not jump leave at 8.67–8.71
   cm/s for `R10_in0_09`, where unrealrs gives 8.66. It looks like the precision of Unreal's contact
   normal (its height component varies by about 0.01) and an occasional push out of a contact it
   finds itself inside, neither of which unrealrs reproduces: up to 0.43 cm after 20 frames.
   **Not single-precision world coordinates.** One explanation for these place-dependent results
   (here and in open difference 1) would be collision queries run in 32-bit floats in world space.
   Measured against it: translating whole layouts by up to 100000 cm (`offset_*.ues`) changes
   nothing, to 0.0000 cm, in the floor-band tie, the edge falls (the same lanes jump by the same
   amounts) or `Q9`, where single precision at x = 100000 (steps of 0.008 cm) would have moved every
   lane; and rounding unrealrs's collision inputs (shape positions and sweep vectors) to f32 left
   every one of these scenes unchanged while breaking `floor_reach.ues` (45 cm, its 47.4/47.5 cm
   limit). What the lanes depend on is where they are relative to the shapes they touch: the
   floor's size for the 2.4 cm tie (same local position, different outcome on 1000 × 6000 and
   3000 × 3000 floors), the place along the edge or wall for the others. The one change seen,
   `Q9` making its redo when its layout is raised 10000 cm suggests a knife-edge tie that the
   double-precision rounding of heights can flip, not single-precision positions. Not modelled.
3. **Projectiles and KillZ.** Explained. Characters and projectiles are destroyed the frame after the one
   that carries them below `kill_z` (`walk.ues`: frame 216; `killz_movers.ues`, every projectile lane);
   a simulated body is destroyed in the same frame, once the physics step has carried it below
   (`killz_movers.ues` `BSphere`, `BBox`, kept a frame longer in unrealrs before). A move that ends
   exactly on `kill_z` is a tie that Unreal's single-precision frame time decides (it ends 0.000005 cm
   below), so the probe's lanes end at least 0.01 cm below.

4. **Tilted characters.** Explained. A tilted character's moves sweep
   its tilted capsule, but its floor checks use the same capsule stood upright at the same place
   (`tilted.ues`: it stands at 52.15 cm pitched 20–90° or rolled 30–60°, and walking pitched 60° stops
   46.08 cm from a wall). An upright capsule that would start buried in the floor is checked from its
   radius higher, so each floor check lifts the character by at most its radius plus 2.15 cm, two
   checks on the first frame (`tilted_buried*.ues`). A falling character lands only if its contact is
   less than its radius out from its axis; otherwise it falls on and lies on the floor
   (`tilted_land.ues`). Walking into a wall, the step-up that makes the rest of the blocked move
   looks down for the floor with the tilted capsule, `MaxStepHeight + 2 × 2.4` cm from the lifted
   height, which is 6.95 cm below where the character started. If the tilted capsule finds the floor
   there, the character ends the frame 2.15 cm above it, measured with the tilted capsule, and that
   frame's own floor check is skipped (pitched 20°, lowest point 3.96 cm up: 50.34 cm; rolled 30°,
   6.17 cm up: 48.13); the next frame's floor check stands it back up. If not (pitched 20° and
   rolled 30°, 7.74 cm up; pitched 60° or 90°; rolled 60°), the upright floor check decides and its
   velocity does not become the ground covered, so the next, longer move is pulled back to nothing
   and it does not move (`WP90`, `WP20R30`). A step-up whose lifted move makes no headway is undone,
   so a character already against the wall is not sat down again. A tilted character that starts a
   frame with its upright capsule in the floor (sat down by the frame before) keeps its velocity too,
   so it stays put a second frame (`WR30`, 1.87 cm in; `WP20`, 0.34 cm clear, moves on the second).
   `tilted_step_reach.ues` confirms the reach: rolled or pitched 32.8° (lowest point 6.93 cm up) the
   character is sat down, at 33.1° (6.99 cm) it is not, with `MaxStepHeight` 30, 45 or 60.
   `orient_rotation.ues` still starts its tilted character in the air.
5. **Rigid bodies.** Free flight; spheres bouncing, sliding, rolling and spinning on static geometry;
   balls hitting balls on the floor; boxes landing, sliding flat and tipping off an edge; stacks; and
   two bodies hitting head-on match to 0.3 cm or better (most lanes 0.1 cm). unrealrs solves contacts
   as Unreal appears to: each contact is a manifold of up to four points (the incident face clipped
   to the reference face, corners within 0.5 cm of the deepest, depth measured square to the
   reference face), every contact of every body is pushed out together over 8 passes, and boxes turn
   through their inertia. In each pass each point is pushed out in turn; in the last 4, each point's
   friction then takes back half of its slip since the start of the step, along world x and y
   through its own effective mass along each, capped by friction × its push (`rigid_fric_hold.ues`):
   the frame a contact starts, one sweep over the points a pass gives Unreal's first frame to 0.001 cm
   on every landing and sliding lane, a box sliding along an edge keeping 14% of its slip there and
   one across it 1/16. A contact that pushed the step before is swept once a pass too, but its
   points are taken by their place on the face, not by depth: the face's first corner, the opposite
   one, then the other two, every step. A box sliding on its face then settles within a few steps,
   and stays, tilted back and rolled by thousandths of a degree and sunk thousandths of a
   centimetre, as Unreal's does (`rigid_box_slide.ues` `R500F0`: pitch +0.0107, roll +0.0029,
   z 19.9978; `Slab` +0.0027, +0.0004, 9.9976; `R500F03`, `R500` within 0.002° and 0.0004 cm).
   Taken by depth, the deepest corner changes every step and the roll flips with it; taken in last
   step's order, a box rocked by a push takes its corners back in another order and tilts the other
   way; settling the points fully each pass (16 sweeps, as before) holds the box level, which put a
   second push on the wrong edge of it (open difference 11) and sent `rigid_ledge.ues`'s boxes
   tumbling sideways the other way from Unreal's. Impulses act through the contact points where free flight put them, not
   where the push turns them (`rigid_ledge.ues` `O25`: a box landing on its corner at 271 deg/s leaves
   at exactly one Coulomb impact through the corner 0.77 cm behind its centre; `rigid_spin_land.ues`
   `S270F0` to 0.004 cm/s). Two balls touch along the line between their centres as the solve moves
   them (`rigid_pairs.ues` `Spin`). The velocity pass settles a manifold's points against each other
   (each point's impulse turns the box under the others) and the bounces before their friction brakes
   the slip. A manifold that bounces is solved otherwise: point by point, each point's impulse applied
   before the next is looked at, twice over, then braked by friction point by point the same way. The
   points are taken in a fixed order: the deepest, the one farthest from it, the one spanning the
   largest triangle with those two, then the rest, a box face's corners listed counter-clockwise from
   outside from its (−, −) corner; face to face, the larger face is the reference and the smaller
   one's corners the points, whichever body was spawned first (`rigid_fric_flat.ues` `F0`). Frictionless, that matches Unreal exactly: a box landing flat leaves
   turning 9.1 and 4.1 deg/s per 300 cm/s of bounce and bouncing 1.5% higher than its restitution
   (`rigid_land_air.ues` `B1`, `B2`, `B4`, `rigid_land_air3.ues` `FR180`, `FP90`, `FY30`), and one
   landing on an edge right below its centre leaves at 88.68 cm/s turning 3.71 deg/s
   (`rigid_land_air4.ues` `K0`, `K0Y30`). With friction, the second pass brakes each point as it
   bounces it: from the same velocity, its normal impulse and two friction impulses along world x and
   y (on a level contact), each stopping the point's slip along that axis through the point's own
   effective mass along it, the pair capped together by friction × (the point's push, as velocity,
   plus its normal impulse after this step), all applied at once. A sliding box's push already held
   part of the slip by friction; each point's push friction shares that point's budget. This gives every flat and edge landing in `rigid_fric_*.ues` and `rigid_land_air*.ues`
   to 0.01 cm/s and deg/s: a box landing flat at 300 cm/s with friction 1 leaves drifting −14.46 cm/s
   and turning (16.65, −13.58, −3.18) deg/s, one landing on an edge right below its centre 98.39 cm/s
   and 59.34 deg/s from friction 0.7 up, and the friction sweeps 0.01–1.5 of `rigid_fric_mu.ues`
   to 0.0001 cm. Spheres keep a brake after the passes, by friction × the bounce's impulse (the
   per-axis rule over-turns `rigid_pairs.ues` `Spin`, 1.53 cm against 0.78).
   Each point's friction a step is capped by friction × the normal impulse it keeps (the push, as
   velocity, less what the velocity pass takes back): the push's friction uses part of it, the velocity
   pass spends the rest stopping the slip, and friction the push gave beyond it is taken back. So a
   ball resting on the floor that another hits spins up two friction steps in the frame it is hit,
   and a box turning fast over a ledge's edge, pressed into it by its own turning, is not braked by
   that. Settled bodies sleep: a group of touching bodies whose smoothed speeds stay under 4 cm/s and
   0.05 rad/s for 10 steps, or under 0.2 cm/s and 0.05 deg/s for 5, freezes until something awake
   touches it. The sleep frame is measured: a body generating hit events reports a hit every frame
   it is awake and touching something, and stops when it sleeps (`rigid_hit_events.ues`), so every
   rigid-body probe recorded again with `hitevents=true` on its simulated actors gives each body's
   sleep frame (`recordings/sleep_frames.tsv`, 426 bodies in 33 probes). The smoothing (half of each
   step), thresholds and step counts are fitted on those: 382 bodies sleep within 2 frames of Unreal
   and 279 on its frame (smoothing 0.3, 2.5 cm/s and 3 steps before: 298 and 260). A body spawned
   resting sleeps at frame 5 in Unreal and one that landed at frames 11–14, for Unreal's landed bodies
   jitter for a few frames (below) where unrealrs's are still at once; the 10 steps stand in for
   that, so the stacks that settle in unrealrs still jitter too much to take the 5-step tier
   (`rigid_box_stack.ues` `S2*`, `Off*`, frame 10 against 5). What is left:
   - the warm start of a lasting contact is modelled by settling it, not measured: Unreal's resting
     boxes jitter by ±0.5 cm/s and ±3 deg/s for a few frames (`rigid_fric_hold.ues` `H*`), unrealrs's
     do not; and the velocity pass's friction is point by point as the bounce's, fitted on
     `rigid_ledge.ues`, `compound_hammer.ues` and `rigid_spin_land.ues` rather than measured;
   - a box pivoting on a ledge's edge rests on both ends of it (an edge across a face within 1e-6
     of square to it touches with the face as the reference; before, rolled by 0.01°, the nearest
     axis was the two edges' cross product and it touched at one corner and rolled off sideways):
     `rigid_ledge.ues` `O35` and `O25` follow Unreal within 0.4 cm until they land on the floor,
     where, as every box that tumbles end over end on landing, they drift sideways by 2–8 cm,
     here the other way from Unreal's (Unreal drifts to −y in `O25`, `O35`, `rigid_drop.ues`
     `SlideRough` and `rigid_box_slide.ues` `L500F1` alike; unrealrs's direction follows from a
     0.002–0.008 cm difference in depth between the two ends of the edge it pivots on);
   - a warm start was tried and measured, not adopted: each body keeps last step's contact points
     (keyed by the other actor, the pair of shapes and the point's place on the body, within 1 cm)
     and a lasting contact's points start the position solve from last step's pushes (all or
     part of them), with one sweep a pass in place of the 16. Against the stored recordings it
     changed no lane's first frames and moved tumbling lanes both ways (19 of 141 scenes changed;
     the error summed over every rigid lane's first 30 frames moved by 0.1%), and it kept the
     standing hammer (`compound_hammer.ues` `Up`) just over the sleep threshold so it falls over
     (141 cm). Unreal's resting boxes in `rigid_fric_hold.ues` `H*` show something else: in the
     frame after the contact starts they move on 0.6–0.7 of their starting speed (`H5` 3.59 cm/s,
     `H20` 12.26, unrealrs about 0), ending close to where free flight put them in the first frame,
     as if friction held each point at where the contact was found last step rather than where it
     started this one; holding the points there gives those frames (3.58 and 10.99 cm/s) but rocks
     them ±2 cm/s after (Unreal ±0.5) and breaks `rigid_land_air4.ues` `K1R0`, matched now to
     0.001 cm, whose second frame needs the start of the step;
   - a box landing on an edge on a slab turned with it in yaw (`rigid_fric_edge2.ues` `KS45`, `KS30`)
     and a flat box spawned before its slab (`FSwap`, turning mirrored about x = y) differ;
   - once a box tumbles, where it ends up follows from that (`rigid_drop.ues` `SlideRough`,
     `rigid_box_slide.ues` `L*F1`, `Tall`, `rigid_box_tip.ues` `D*`, `rigid_ledge.ues` `O25`,
     `rigid_spin_land.ues` `S270`, `S270V`, whose twist dies out more slowly than in Unreal;
     `compound_l.ues` `Free`; `O25` is 8.8 cm off for a few frames as it tumbles);
   - a tall box sliding on its end tips 20% more slowly in its first frame in Unreal
     (`rigid_box_slide.ues` `Tall`, 71.8 against 87.0 deg/s), and a box landing spinning on an edge
     takes 7% less friction than stopping the edge (`rigid_spin_land.ues` `S270`); a box landing on
     its corner from a turn matches exactly;
   - a ball hit while the one hitting it still slides is pressed 0.08 cm into the floor in Unreal and
     spins up 1.6 friction steps the frame after; unrealrs keeps it on the floor (`rigid_ball_hit.ues`
     `NearB` 1.3 cm by frame 120, and the ball that hit it, `NearA`, 9.8);
   - a box landing on an edge turned 90° in yaw does not mirror the unturned one (`rigid_land_air2.ues`
     `E1Y` 3.3 cm against `E1` 0.13), and one landing sliding backwards on its edge turns the other
     way (`rigid_fric_edge.ues` `KWm10`, 0.23 cm): the order of the manifold's points, it seems;
   - in spinning and off-centre hits in the air, the push's friction over-stops the slip by 11% and
     the velocity pass gives some back (`rigid_pairs.ues` `Spin`, `Off*`, 1.3 cm over 30 frames);
     a sphere's bounce friction is still the old brake after the passes.
   The bounce threshold is bracketed by a sphere thrown down at 6 cm/s, which meets the floor at
   22.3 cm/s and does not bounce, and one at 10 (26.3), which does; unrealrs uses 24. At 20, as
   before, a box sliding while it rocks at 10 deg/s met the floor with a corner at about 21 cm/s
   each frame, bounced on it and rocked on, every frame's bounce turning it further in yaw, 6°
   over half a second (`rock_slide.ues` `K10`; the box pushed in `push_walk.ues` `BoxD_B` turned
   1° before its second push), where Unreal's settles in two frames.
6. **Hits from stepping back down.** A walking character blocked by something it cannot climb
   tries a step-up; when the step-up is kept, its lifted move hits the obstacle a second time and
   stepping back down hits the floor. Which frames report that floor hit:
   - A step-up whose lifted move makes no headway is undone with its hits when a flat face stopped
     it, but kept when an edge or corner did (`press_floor_hits.ues`: straight into a wall or box
     face at 0.001–0.05 cm, and `events.ues` `Bumper` at 0.1006 cm, never; straight into a box turned 45°, every frame; also the round convex
     pillar of an exported level and `blocked_walk.ues` `Hf0_05`, whose lifted capsule meets the
     60 cm step's top edge). Modelled.
   - A tilted character's step back down is the look down with its tilted shape: it hits the floor
     only if that finds the floor (`tilted.ues`, `tilted_step_reach.ues`: rolled 32.8° hits it,
     33.1° does not, though both end the frame on the floor). Modelled.
   - **Not modelled: sliding along a flat wall at an angle.** The step-up makes headway along the
     wall, yet Unreal keeps it (two wall hits and a floor hit) in only some frames and reports the
     wall alone in the others: `walk.ues` 18 of 50 frames, `blocked_walk.ues` `A30`/`A45`/`A60` 5–13
     of 35. It depends on where the character is, not on how it moves: `A60` repeats an identical
     move from frame 11 on and still alternates, and `press_floor_hits.ues` `D0`–`D3`, the same
     slide at four places along one wall, skip it in 8, 6, 10 and 13 of 30 frames in different
     runs. Like open difference 2 this looks like the precision of Unreal's contact on a face the
     capsule's straight side lies flat against, not a rule; the end position is the same either
     way, and unrealrs reports the step-up every frame.
   - Two frames where the lifted move's advance is 0.000399 cm, at the 0.0004 cm minimum
     (`step_fail.ues` `H100s10f0_5` frame 6, `blocked_walk.ues` `Wf0_5` frame 7): Unreal keeps the
     step-up there but not in the identical `H65`–`H200` lanes, another place-dependent tie
     (unrealrs does not), and `Wf9`'s frame 6, open difference 1.
   - 2 frames of `blocked_repeat.ues` / `offset_blocked.ues` follow lane Q9's 0.807 cm difference.
   - `attach_components.ues` ends an overlap one frame early (2 frames differ). There the shapes
     touch exactly, and Unreal's frame time is 1/60 s rounded to single precision, a little over,
     so its actors are 0.00002 cm further along than in unrealrs. That is timing, not behaviour.
7. **Moving bases and ledges.** Matched, but for one lane.
   - A platform moved by projectile movement that reaches a wall exactly at the end of a frame's move
     (2.5 cm a frame, 2.5 cm away) is not blocked in Unreal and stops touching the wall the next frame;
     unrealrs counts the touch and stops 0.25 cm short (`moving_base.ues` `PStop`; 0.3 cm off
     the touch, `moving_base2.ues` `Stop2`, matches). A character walking into a step exactly is
     blocked in both (`step_touch.ues`), so this looks like a rounding tie, as at 2.4 cm above a floor.
     Unreal's platform moves 2.5000002 cm a frame (150 cm/s times a single-precision frame time)
     and ends 0.000007 cm into the wall with no hit, so it is not a contact-at-the-end rule: letting
     moves that touch only at their very end pass matches `PStop` and breaks six probes
     (`step_touch`, `step_up`, `events`, `attach_components`, `mesh_bounce`, `mesh_back_bounce`).
   `ledge_settings.ues` `NLdiag`, which walks diagonally along its ledge onto the next lane's platform
   and into the character standing there, is now matched: a character is not stepped up onto, a
   move along a ledge is made at the velocity from before the blocked move and is undone if anything
   blocks it, and an edge holds a character from 0.15 cm inside its rim, 0.149 not
   (`character_block.ues`).
   unrealrs follows Unreal's tick order only as far as these recordings show it: a character ticks
   after anything it has stood on and before other movers. Bases moved some other way than by
   projectile or rotating movement, and a base's pitch and roll, are not recorded yet.
8. **Swimming into a wall.** Mostly explained: a step-up's own rise or sink is not kept as velocity
   (so a swimmer stepping at a wall ends each frame at rest, `swim_jump.ues` `Dn`, `swim_steps.ues`
   `Dn`, and `swim_shore.ues` `L20up`'s −7.42, −5.19, −7.40, −4.7 cm/s), a swimmer swimming up and
   rising slides up a wall instead of stepping (`swim_wallrise.ues`), and the surface cut is lifted
   only after sliding (`swim_jump.ues` `Aup20`). What is left: two lanes of `swim_wallstep.ues`
   (input up 0.1 at `Buoyancy` 0.9 and 1.05) step although swimming up and rising, while the same
   input at 1.0 and 1.2 slides, and `swim_jump.ues` `Aup03` (input up 0.3 at the surface) steps on
   while rising at 6 cm/s (19 cm once it bobs out of step); no rule found yet tells these apart.
   Unreal decides in the frame the wall is reached: `I1B105` ends it at x 279.618, where every
   lane that slides stops 0.5 cm short of the wall (279.50); and neither the rise (`swim_wallrise`
   `K10` slides rising at 29.85 cm/s, `I1B105` steps at 37.56, `swim_jump` `Dn` at 31.09 without
   input) nor how far into the frame the wall is met (steps at 0, 0.24 and 0.05 of it, slides at
   0, 0.11, 0.45, 0.63, 0.73 and 0.80) separates them. At
   the surface, rising along the wall Unreal's rise is up to 0.3 cm/s slower a frame (`L20up` 0.01
   to 0.33 cm/s over four frames), and as the swimmer peaks above the water it is lifted 0.033 cm
   once, so it falls back a frame out of step (19 cm). From deep water a swimmer that breaches the
   surface at the ledge leaves at `OutofWaterZ` (420 cm/s, `Adeep`) and one that steps onto a ledge
   below the surface carries on out of the water faster (`Aupm20`); unrealrs does neither
   (150-175 cm). Controllers make no difference to any of this.
9. **Navigation mesh regions.** The mesh is built as Recast-style meshes are generally described
   (rasterise, filter, erode, watershed regions, contours, convex polygons), from that description
   and from the recorder's dumps of Unreal's polygons, not from Recast. Polygons match Unreal's corner
   for corner, heights included, on 18 of the 19 probes. Small regions merge only into a neighbour
   met along one stretch of border (`nav_holes`), and regions started from what no region reached
   are left out where they reach the tile's edge (`nav_rampfoot`'s slivers on the ramps' tops)
   unless they border another area (`nav_areas`' strip beside the lane).
   With merging off (`nav_regions`, tile (1, 0)), the region in the corner above the fourth pillar
   takes the strip beside the pillar in unrealrs, as its mirror image does on the left in both, while
   Unreal gives it to the region below: the distance field is mirror-symmetric there, so the tie
   is broken by something not yet found (4 polygons, 10.5 cm on lane `A`). Rebuilds are applied a fixed 6 frames after a change,
   which matches a small one (`nav_rebuild` `A`); Unreal builds a larger one tile by tile over a
   variable time, so paths in between differ (`B`). In a scene with nothing else going on
   (a floor of 6000 cm, recorded twice, not stored) the first tiles were used 3 frames after each
   change and the rest one or two a frame: a 1-tile change after 3 frames, 4 tiles after 3–6, a
   9-tile one after 3–10, the same in both runs; in `nav_rebuild`, with pawns walking, the same
   kind of change took 6 to 47 frames. The build seems to be time-sliced by the wall clock, so
   unrealrs keeps the fixed delay rather than fit one run. `nav_actor_goal` `S3`: in the frame after the
   order Unreal still faces where the drone started, a frame later than unrealrs, probably from the
   recorder restarting the drone's movement after the build; 1.96 cm at most.
10. **Joints.** Pendulums, hinges, limits, chains, fixed pairs, breaking and drives follow Unreal
   to a few centimetres (above). Left open:
   - a ball or body hitting a jointed body: the see-saw plank turns faster after the ball lands
     on it (1.75 against 1.53 °/frame) and the door after the ball's hit, so the ball goes
     elsewhere (`joint_door.ues`). `joint_door_hit.ues` narrows it to the velocity solve after
     the hit: the hit frame matches to the digit and the hinge holds in both, but afterwards
     Unreal's door turns 5.5% slower (1.755 against 1.854 rad/s 70 cm out) while the ball leaves
     it as fast (179 cm/s apart), so Unreal keeps 7% less angular momentum about the hinge than
     the hit gave; unrealrs keeps all of it. The loss is 2% for a 50 cm wide door and 14% for a
     40 cm thick one; neither a hinge fixed after the bounce nor one fixed as if at the door's
     centre gives it;
   - a fixed pair landing tilted gives a little at the impact frame in Unreal, not in unrealrs
     (`joint_fixed.ues` `Tilt`);
   - the rope (a limited linear distance) and the cone drift by a few centimetres after the
     limit is first hit (`joint_pendulum.ues` `Rope`, `Cone`), and a ball thrown round its joint
     at 500 cm/s drifts (`joint_break.ues` `LV40k`): Unreal's first frame also looks less
     converged (0.1 cm off its anchor);
   - inertia conditioning raises every moment to 0.4 m a max(a, 20), a the larger of the joint's
     distance and the body's extent (a capsule's half height), and spares only bodies over 10000
     kg cm² and free compound bodies, hulls and capsules over 20 cm (`joint_fling.ues`,
     `joint_fling_shapes.ues`: boxes of 40-60 cm and capsules of half height 50 are raised when
     jointed, whatever their own moments; the free-body exemption is fitted). Flung round a joint,
     every body still turns as if 39-79 kg cm² lighter than in Unreal (1.8% at 20 cm, 0.2% at 60),
     the same for every shape, which no factor or size term gives, so from the solver it seems;
     `single_convex` `Wedge` falls off its edge as if conditioned (2.7 cm, 14.6 as it is), but
     conditioning free hulls breaks `single_capsule` and `compound_offset`. Jointed hulls are
     conditioned as boxes are, a hull's extent its half span along its widest axis
     (`joint_fling_hulls.ues`: cube hulls of 30-80 cm match boxes; the recorder now binds a
     joint again once a body of added shapes starts simulating). The wedge there, its centre of
     mass off its origin and its principal axes tilted 60°, turns 3.16° and rolls -0.36° in its
     first frame where unrealrs's turns 3.06° and rolls +0.65°, so how Unreal raises unequal
     moments is not known (scaling the whole tensor until its largest moment reaches the least,
     rather than raising each moment, brings the wedge to 3.11° and +0.45° but breaks
     `joint_inertia`, 1.8 to 16 cm); the drive gain of 1.5 is fitted, not explained; angular soft limits other than
     Unreal's default are not modelled.
   `parentdominates` is matched (`joint_parent_dominates.ues`): the joint moves only the child
   (actor1), its parent as if of no end of mass, whatever the masses, while the child is held to the
   parent's own motion; a child swung round a parent at rest moves exactly as one jointed to the
   world there, in Unreal and here (1.49 cm by frame 60, the box's inertia conditioning, see
   `inertia_roll.ues`), and so does one dragged round by a moving parent.
   Soft limits (`joint_soft_limits.ues`): Unreal's swing and twist limits are soft by default, with
   stiffness 50 and damping 5, and those stop a box spinning into a 10° limit 0.05° past it and settle
   it 0.5° inside, as unrealrs's hard angular limit does to 0.52°; stiffer or more damped ones (500, or
   damping 50) settle it at 9.77°, also within 0.23–0.37° here. The linear limit is hard by default.
   Made soft, it is a spring-damper on the distance past the limit, both ways, nothing inside it,
   whatever the masses, at 1.5 times its stiffness and 1.2 times its damping as an acceleration-mode
   spring (each frame past the limit gives 1.50 and 1.20 to three decimals); unrealrs follows its
   bounces within 0.2 cm over 120 frames (`L50_50` 0.57, from Unreal's box falling asleep past the
   limit).
   Linear drives are matched (`joint_linear_drive.ues`, `joint_linear_drive2.ues`): in acceleration
   mode, Unreal's default for them, each driven axis of the second frame is a soft constraint in the
   position iterations, as the angular drive is but with no gain: one step from rest is the implicit
   spring-damper `v = dt (k (target - x) + d v_target) / (1 + d dt + k dt²)`, whatever the masses (an
   80 kg box moves as an 8 kg one, and two bodies driven apart share the motion by their masses), the
   force limit caps its acceleration, damping acts only with a velocity target, the targets are in
   the second frame's axes, and a drive held against gravity settles where its spring balances it.
   A drive acting 30 cm off a body's centre with its rotation free turns it as Unreal's does for the
   first frames (0.03°), then, tumbling, drifts as free boxes do (open difference 5; `Arm` 32° and
   0.63 cm by frame 120).
11. **Characters and simulated bodies.** Pushing, standing and being hit follow the rules above
   (`push_*.ues`); the balls, the glancing and angled lanes, riding and the see-saw's first frames
   match to a few millimetres. Left open:
   - a box pushed hard tips, slides and tumbles differently, as boxes landing do (open
     difference 5), so the box lanes drift by tens of centimetres, and the character with them.
     A push low on the face is where it starts (`rigid_push_moving.ues`): pushed at z 22.15,
     Unreal's box pivots on its back edge (pitch 0.29° and rising 3.3 cm/s that frame) and keeps
     0.85 cm/s more than unrealrs's, which rises more and turns less (4.6 cm/s, 0.16°), at every
     speed it was already sliding at; pushed at the centre's height, both match at every speed.
     So `rigid_push_point.ues` `Seq`'s extra 3 cm/s in Unreal (against `Z22`) comes from its first
     nudge, also low on the face, not from its sliding;
     in unrealrs a box at rest needs nudging into motion before full pushes count (static
     friction stops the 250 kg cm/s first push), which is fitted, not measured: half of each
     initial push's speed is remembered for the next frame's test;
   - a box is pushed where the capsule first meets its face, so the face's tilt decides it: in
     every logged hit of `push_walk.ues` and `push_props.ues`, a box pitched back towards the
     character by 0.0013–0.055° is pushed at its top edge (z 49.97–50.0, 25 cm above its centre,
     which tips it over its front edge and throws it), one pitched away at the capsule's lower
     hemisphere (22.15 less 20 × the sine of the pitch: 21.31 at 2.41°, 20.06 at 6.0°); unrealrs
     does the same. On a level face Unreal's point has no rule (22.15 mostly, 37.34 on some
     boxes), and unrealrs keeps the lower hemisphere's centre. The tilt itself comes from the
     contact solve (open difference 5): a box sliding on its face rides on its trailing edge,
     pitched +0.011 to +0.021° and sunk 0.002–0.003 cm, as unrealrs now gives it, so `BoxD_B`
     slides into the hit at frame 44 pitched +0.0185° (Unreal +0.0170°), is pushed at its top
     edge and tips −12.8° that frame (Unreal −14.1°). It then turns on where Unreal's, hit a
     second time at frame 46 low on its tilted back face, is thrown: in unrealrs the character
     trails by 1.8 cm after the first hit (the box slid 0.91 cm less after the push at frame 30,
     losing 1.7 cm/s in the push and 2.3 more in the rocking after it, where Unreal's box lifts
     more as it is pushed, 4.7 cm/s up against 3.9 (1.9 before an edge's ends rubbed as each
     was pushed out), and brakes less while it rocks) and misses
     it. With friction 1 a sliding box rides its leading edge instead (−0.12°), which
     unrealrs gives only in part (−0.01°);
   - a 100 kg character standing on a 5 kg plank on the floor (`push_stand.ues` `WalkOn`) now
     leaves it lying flat, as in Unreal: a pressed body's contacts are found where free flight would
     have put it without the press (its far end would otherwise be tipped out of reach in the step
     and then turned through the floor). `push_walk` `Fast`, already metres off, ends nearer
     Unreal's (1010 cm, was 1028) with one more differing event frame;
   - `RepulsionForce`, the touch forces and `bScalePushForceToVelocity` showed no effect and are
     read but unused (a ball spawned overlapping a capsule, `push_drop.ues` `Rep`, now matches);
   - hit events for simulated bodies' own contacts are matched (`rigid_hit_events.ues`): with
     `hitevents=true` (the recorder sets `bNotifyRigidBodyCollision` on the root shape), a body logs
     `Hit <Body> <Other>` each frame it is awake and a contact pushes it against another actor,
     static or simulated; a body without it, and static geometry, report none. Every lane starts and
     goes on reporting on Unreal's frames; where they stop is when the body sleeps (above).
12. **Triangle meshes.** Characters on meshes facing up match to 0.33 cm (`mesh_walk.ues`).
   Left open:
   - boxes landing on terrain or across a seam turn differently (`mesh_bounce.ues` `K4`, `K6`).
     A ball rolls down a mesh slope as down a box slope (`mesh_roll.ues`): `K1` rolled 8% slower
     in Unreal because a 15 cm ball's inertia is conditioned (see `inertia_roll.ues`);
     a body's contacts with a mesh are the deepest triangle's merged with those of triangles
     touched along nearly the same normal, which is not measured. On one triangle a cube's
     corners are solved round the outline (`mesh_rest_push.ues`, within 0.001° the frame after
     landing); across a seam Unreal tilts it differently again (`box_land_yaw.ues`: `M30` not at
     all, `M0`, the seam through two corners, 1° and turned 0.7°), and solving each triangle's
     points in turn, unmerged, fits `M30` better (0.65 cm) and `M0` worse (3.5). On
     `mesh_seam_land.ues` (13 lanes, summed worst error over 30 frames 22.5 cm), each triangle's
     points in turn give 19.9 (turned cubes 0.2-1.0 cm, unturned ones worse), the other
     triangle's first 20.0, and every point merged round one outline 27.3; with any of them the
     unturned cubes' tilt does not follow the distance off the seam as Unreal's does;
   - which triangle's face is reported at an edge two triangles share is fitted from one stair
     edge; walking on terrain facing down, characters follow Unreal to frame 47 now (a move over a
     floor only the line trace finds stays level, and the height is kept while the swept capsule
     is nearer than the band, `mesh_back_walk.ues`), but where they stall and slide later differs,
     and Unreal reports hits with the faces walking down them that unrealrs does not.
13. **Tick order of actors spawned mid-frame.** Where an actor spawned while the frame ticked joins
   its group's order from the next frame on matches eight probes (`tick_spawn*.ues`) event for
   event: the first two spawned in a run lead their groups, the rest tick last. Why two is not
   known: it looks like two free places in a list being filled, and may depend on what the
   level and the recorder spawn and destroy, which unrealrs does not have. An actor's
   components tick with it in unrealrs, while Unreal schedules them separately.
