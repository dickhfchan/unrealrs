//! The line-oriented scene script shared by the CLI and the MCP server.

use unrealrs_core::{json_str, num, Rotator, Transform, Value, Vector};

use crate::ai::{AIControllerComponent, MoveGoal, MoveRequest};
use crate::collision::{CollisionResponse, Shape};
use crate::gameplay::{
    CharacterMovementComponent, ProjectileMovementComponent, RotatingMovementComponent,
    ShapeComponent,
};
use crate::nav::NavMeshSettings;
use crate::physics::RigidBodyComponent;
use crate::trimesh::TriMesh;
use crate::world::World;

/// Reference text for the script language.
pub const HELP: &str = concat!(
    "\
One command per line; # starts a comment.
    set gravity_z=<cm/s2> kill_z=<cm> seed=<n>
                         seed: restarts the world's random stream (default 0)
    class <Name> [: <Parent>] ... end    a Blueprint script class: game logic as text
                         (see `unrealrs_engine::blueprint`), e.g.
                           class Coin : Actor
                             defaults radius=25 collision=overlap
                             var Points = 1
                             event ActorBeginOverlap(Other)
                               if Other == GetPlayerPawn(0)
                                 PrintString(\"Got \" + Points)
                                 DestroyActor(self)
                               end
                             end
                           end
                         lines: defaults <spawn pairs>, var <Name> = <value>,
                         component <Name> radius=|box=|capsule=|convex=|tris= [loc=] [rot=]
                         [scale=] [collision=] [parent=] | particles=<System> [loc=] |
                         skeleton=<Skeleton> [skelmesh options] (added at every spawn,
                         after the spawn line's own; then event ConstructionScript runs,
                         then BeginPlay),
                         dispatcher <OnName>(<params>), implements <Interface>[, ...],
                         var <Name> = <value> replicated[=initial|owner|skipowner|
                         simulated|autonomous|initialorowner] [repnotify[=always]]
                         (OnRep_<Name> runs on clients when it arrives, and where it is
                         set), event <Name>(<params>) server|client|multicast [reliable]
                         (an RPC: calling it sends it; standalone, it runs at once),
                         event <BeginPlay|Tick(dt)|EndPlay(reason)|ActorBeginOverlap(o)|
                         ActorEndOverlap(o)|Hit(o, loc, normal)|AnyDamage(d, by, causer)|
                         InputKey(key, state)|InputAction(action, state, value)>
                         ... end (input events reach the player's pawn and controller,
                         and an actor after EnableInput(self, GetPlayerController(0)):
                         InputKey per key Pressed or Released, InputAction per Enhanced
                         Input event Started, Triggered, Ongoing, Canceled, Completed),
                         function <Name>(<params>) ... end; statements let, =, +=,
                         if/elif/else/end, while, for x in, return, break, continue,
                         Delay(seconds) and RetriggerableDelay(seconds) (in events only,
                         not in loops: the event waits there with its locals; a Delay
                         called again while it counts down is ignored, a
                         RetriggerableDelay starts its count again); expressions: numbers (1 int, 1.0 float), \"text\",
                         true, false, None, self, [a, b], + - * / %, == != < <= > >=,
                         and, or, not, v.X / r.Yaw / actor.Var, a[i]; my functions
                         as Name(...), another actor's as actor.Name(...)
                         Blueprint functions, by node name:
                         math: Vector(x,y,z) Rotator(p,y,r) Abs Min Max Clamp Sqrt
                           Sin Cos Tan (radians) DegSin DegCos Atan2 Pi Floor Ceil
                           Round Truncate ToFloat Lerp VectorLength Normal Dot Cross
                           Distance GetForwardVector(rot) FindLookAtRotation(a, b)
                           ToString FormatFloat(x, digits) Length Contains Add(arr, x)
                         actors: GetActorLocation SetActorLocation GetActorRotation
                           SetActorRotation AddActorWorldOffset AddActorWorldRotation
                           GetActorForwardVector GetVelocity SetVelocity
                           AddImpulse(a, v, velchange) (a character or simulated body)
                           LaunchCharacter(a, v, xy, z) GetControlRotation(pawn | pc)
                           GetBaseAimRotation(pawn) (where the player aims)
                           LineTraceByChannel(start, end[, ignore]) and
                           SphereTraceByChannel(start, end, radius[, ignore]): the first
                           blocking hit or None; MultiLineTraceByChannel and
                           MultiSphereTraceByChannel: an array of hits, the touches of
                           overlap shapes before the first block, then the block; a hit's
                           fields are bBlockingHit, HitActor, Location, ImpactPoint, Normal,
                           ImpactNormal, Distance, Time, bStartPenetrating, FaceIndex,
                           TraceStart, TraceEnd; traces ignore self and ignore (an actor or
                           an array); SphereOverlapActors(center, radius[, class[, ignore]])
                           EnableInput(a, pc) DisableInput(a, pc)
                           SetMovementMode(pawn, \"Flying\" | \"Walking\" | \"Falling\")
                           GetMovementMode(pawn)
                         collision: SetCollisionResponseToChannel(a, \"Pawn\", \"Ignore\")
                           SetCollisionResponseToAllChannels(a, \"Overlap\")
                           SetCollisionObjectType(a, \"WorldDynamic\")
                           GetCollisionResponseToChannel(a, \"Camera\") (on all of a's shapes;
                           channels WorldStatic WorldDynamic Pawn PhysicsBody Visibility
                           Camera); traces take an optional channel name last
                           (default Visibility)
                         wiring: BindEvent(source, \"OnX\", [target,] \"Function\")
                           UnbindEvent(same) UnbindAllEvents(source, \"OnX\")
                           CallDispatcher(\"OnX\", args...) (runs every bound function, in
                           the order bound) Cast(a, \"Class\") (a or None)
                           DoesImplementInterface(a, \"I\") Message(a, \"Function\", args...)
                           (an interface message: does nothing if a has no such function)
                           DestroyActor SpawnActor(class, loc[, rot]) SetLifeSpan
                           ActorHasTag AddTag RemoveTag GetObjectName GetClassName
                           IsA(a, class) IsValid ApplyDamage(target, amount[, by, causer])
                         world: GetPlayerPawn(0) GetPlayerController(0)
                           GetActorOfClass(class) GetAllActorsOfClass
                           GetAllActorsWithTag GetGameTimeInSeconds RandomFloat
                           RandomFloatInRange RandomIntegerInRange PrintString
                           SetHUDText PlaySound2D(sound[, vol, pitch])
                           PlaySoundAtLocation(sound, loc[, vol, pitch])
                           SetWidgetText(name, text[, anchor]) SetWidgetPercent(name,
                           0..1[, anchor]) SetWidgetColor(name, \"rrggbb\")
                           SetWidgetVisibility(name, bool) RemoveWidget(name)
                           RunBehaviorTree(pawn, \"Tree\") StopBehaviorTree(pawn)
                           SetBlackboardValue(pawn, \"Key\", v) GetBlackboardValue(pawn,
                           \"Key\") ClearBlackboardValue(pawn, \"Key\")
                           event TargetPerceptionUpdated(Actor, Sensed, Sense) (perception)
                           GrantAbility(a, \"Ability\") TryActivateAbility(a, \"Ability\")
                           TryActivateAbilityByTag(a, \"Tags\") ApplyGameplayEffect(target,
                           \"Effect\"[, source]) GetAttribute(a, \"Attr\") GetAttributeBase
                           AddGameplayTag/RemoveGameplayTag/HasMatchingGameplayTag(a, \"Tag\")
                           SendGameplayEvent(target, \"Tag\"[, magnitude])
                           SetWidgetButton(name, text[, anchor]) (a button: clicked, the
                           actor that made it gets event WidgetClicked(Name))
                           SetShowMouseCursor([pc,] bool) (a menu: the play page lets go
                           of the mouse so its buttons can be clicked)
                           SetTimerByFunctionName(name, seconds, looping)
                           ClearTimerByFunctionName(name)
                           IsInputKeyDown(GetPlayerController(0), \"R\")
                           RestartLevel() builds the level again from the start
                           GetGameTimeSeconds() GetWorldDeltaSeconds()
                           Structs: s.Field, s.Field = v. Maps: MakeMap() m[k] m[k] = v
                           Map_Add Map_Remove Map_Find(m, k[, default]) Map_Contains
                           Map_Keys Map_Values Map_Length. Enums: EnumToInt(e)
                           IntToEnum(\"E\", i) GetEnumValues(\"E\"). Data tables:
                           GetDataTableRow(\"T\", \"Row\") DoesDataTableRowExist
                           GetDataTableRowNames(\"T\"). Arrays: AddUnique Find Remove
                           RemoveIndex Insert(a, item, i) Clear IsEmpty LastIndex
                           FInterpTo FInterpConstantTo VInterpTo VInterpConstantTo
                           RInterpTo(current, target, dt, speed)
                           SetActorScale3D GetActorScale3D SetActorHiddenInGame IsHidden
                           SetActorEnableCollision GetActorEnableCollision
                           AttachActorToActor(child, parent) DetachFromActor
                           GetAttachParentActor
                           OpenLevel(\"Name\") builds a `level` block in a new world;
                           GetCurrentLevelName()
                           SetWidgetImage(name, image[, anchor]) SetWidgetPanel(name,
                           \"row\"|\"column\"[, anchor]) SetWidgetParent(name, panel|\"\")
                           SetWidgetSize(name, w, h)
                           HasAuthority([actor]) GetLocalRole([actor]) GetRemoteRole([actor])
                           IsLocallyControlled([pawn]) GetOwner([actor]) SetOwner(actor,
                           owner|None) GetNetMode() IsServer() IsDedicatedServer()
                           IsStandalone()
                           SpawnSound2D(sound[, vol, pitch]) SpawnSoundAtLocation(sound,
                           loc[, vol, pitch]) return an id for StopSound(id),
                           FadeOutSound(id, seconds) and IsSoundPlaying(id)
                           SpawnSystemAtLocation(\"System\", loc[, rot])
                           SpawnSystemAttached(\"System\", actor[, offset]) return an id
                           for DeactivateSystem(id) and IsSystemActive(id)
                           PlayAnimation(actor, \"Clip\") GetSocketLocation(actor, \"Bone\")
                           GetSocketRotation(actor, \"Bone\")
                           SaveGameToSlot(\"Slot\", \"Key\", v, ...) LoadGameFromSlot(\"Slot\",
                           \"Key\"[, default]) DoesSaveGameExist DeleteGameInSlot (slots outlive
                           levels; `unrealrs play` writes them to Saved/SaveGames by the scene)
                         AI (an ai=true pawn, a navmesh): AIMoveTo(pawn, loc | actor
                           [, acceptance]) MoveToLocation(pawn, loc[, acceptance])
                           MoveToActor(pawn, actor[, acceptance]) (follows it)
                           StopMovement(pawn) GetMoveStatus(pawn) (Idle, Moving)
                           FindPathToLocationSynchronously(from, to) (points);
                           a move's end raises event MoveCompleted(Result)
                           (Success, Blocked, Aborted, Invalid)
                         a run-time error is logged as ScriptError <Class>.<Event>
    gamemode <Class> [pawn=<Class>] [delayedstart=true]
                         GameModeBase, or GameMode with match flow; delayedstart
                         waits for startmatch
    startmatch | endmatch | abortmatch | restartgame   GameMode match flow
    restartplayer <Controller> [start=<PlayerStart> | tag=<PlayerStartTag>]
                         spawn and possess a pawn (RestartPlayer...)
    findplayerstart <Controller> [tag=<PlayerStartTag>]   FindPlayerStart
    setscore <Controller> <score> | players     player states
    prereq <Actor> <Prerequisite>    AddTickPrerequisiteActor: tick after it
    spawn <Class> [Name] [loc=x,y,z] [rot=pitch,yaw,roll] [scale=s|x,y,z]
          [radius=<cm> | box=hx,hy,hz | capsule=<radius>,<halfheight>
           | convex=x,y,z;x,y,z;...    a convex hull of four or more points
           | mesh=<file.obj>          a static triangle mesh from a Wavefront OBJ
                                      file (v and f lines, cm, x forward, z up),
                                      relative to the script's folder
           | tris=x,y,z;x,y,z;x,y,z;...]   a static triangle mesh, three corners
                                      per triangle
          [model=<file.obj|.gltf|.glb>]   a model shown on the actor, read as
                         Unreal's importer reads it (OBJ: y flipped, cm; glTF: m
                         to cm, y up to z up) with its materials' colours; the
                         actor shows it instead of its collision shapes. With no
                         other shape it is also the actor's static triangle mesh.
                         model=/Engine/BasicShapes/Cube|Sphere|Cylinder|Cone|Plane
                         needs no file: 100 cm across, in the actor's colour, with
                         Unreal's simple collision (it may move: physics=true)
          [modelloc=x,y,z] [modelrot=p,y,r] [modelscale=s|x,y,z]   the model's
                         place on the actor, such as its feet on a capsule's base
          [collision=overlap|block|ignore]      default overlap
          [vel=x,y,z] [gravity=<scale>] [bounce=<bounciness>]   projectile movement
          [spin=pitch,yaw,roll]   rotating movement, deg/s in the actor's own frame
          [walk=x,y[,z]] character movement (needs a blocking shape); x,y is the
                         direction of travel, length 0..1 of full walking speed;
                         z counts only while swimming
          [ai=true]      with walk=: possessed by an AI controller, for moveto
          [team=<0-255>]  a team of the pawn's own (IGenericTeamAgentInterface on it)
          [player=true]  with walk=: possessed by a player controller
          [bCanBeDamaged=false]   damage passes it by
          [object=worldstatic|worlddynamic|physicsbody|pawn]   its shape's object type;
                         radial damage reaches only the dynamic ones
          [respond=<channel>:<response>,...]   its responses to particular channels
                         (WorldStatic, WorldDynamic, Pawn, PhysicsBody, Visibility,
                         Camera; Ignore, Overlap, Block), over collision=: two shapes
                         meet by the weaker of each one's response to the other's
                         object type (a character is a Pawn, a simulated body a
                         PhysicsBody, a projectile WorldDynamic, others WorldStatic); a
                         trace by the shape's response to its channel (Blueprint
                         traces Visibility, the camera arm Camera)
          [lifespan=<s>] [tag=<t>] [tickgroup=PrePhysics|DuringPhysics|PostPhysics|PostUpdateWork]
          (tags: tag=color:rrggbb draws it in that colour; tag=solid draws its
           overlap shapes opaque, as for a pickup, not translucent as for a trigger)
          [<Property>=<value> ...]
                         a property of the actor, else of its first component
                         that has it (such as MaxAcceleration=1000)
    spawn PhysicsVolume <Name> box=hx,hy,hz [bWaterVolume=true] [FluidFriction=]
          [TerminalVelocity=] [Priority=]   a volume; characters whose location is in a
                         water volume swim
    attach <Child> <Parent>
    spawn ... physics=true [vel=x,y,z] [angvel=x,y,z] [mass=kg] [friction=] [restitution=]
          [damping=] [angdamping=] [hitevents=true]   a simulated rigid body on its
                         shape (collision=block); hitevents: a Hit event each frame
                         it is awake and touching something,
                         and on every blocking shape added to it (with no shape of
                         its own, on those alone)
    spawn PhysicsConstraint <Name> actor1=<Name> [actor2=<Name>] [loc=] [rot=]
          [x=|y=|z=locked|limited|free] [limit=<cm>]      linear, default locked
          [swing1=|swing2=|twist=free|limited|locked]     angular, default free
          [swing1limit=|swing2limit=|twistlimit=<deg>]    default 45
          [linearbreak=<kg cm/s2>] [angularbreak=<kg cm2/s2>] [disablecollision=true]
          [projection=false] [angveltarget=x,y,z <rev/s>] [orienttarget=p,y,r]
          [angdrive=spring,damping,forcelimit] [drivemode=slerp|twistswing|twist|swing]
          [lindrive=position,velocity,forcelimit] [linpostarget=x,y,z <cm>]
          [linveltarget=x,y,z <cm/s>] [lindriveaxes=xyz]   linear drive (acceleration
                         mode), on the frame's free or limited axes
          [parentdominates=true]   actor2 is not moved by the joint
          [softlinear=stiffness,damping]   a soft linear limit (softswing=, softtwist=
                         are read; Unreal's default soft angular limits stop as hard)
                         a joint between two bodies, or one and the world; its frame
                         (twist about x, swing1 about z, swing2 about y) is fixed to
                         each body where they are now
    add <Actor> <Name> radius=|box=|capsule=|convex=|mesh=|tris= [loc=] [rot=] [scale=] [collision=]
          [parent=<Name>]       another shape on the actor, relative to the actor or
                                to its shape <Name>; recorded as <Actor>.<Name>
    destroy <Name>
    input <Name> [walk=x,y[,z]] [jump=true] [crouch=true|false]   steer a character
          [control=pitch,yaw,roll]   its controller's control rotation
          [move=right,forward]   held each frame by a player=true character's
                         controller: AddMovementInput along the control yaw
          [look=yaw,pitch]       held each frame: AddYawInput, AddPitchInput (deg)
    inputaction <Name> [type=bool|axis1d|axis2d|axis3d] [accumulate=highest|cumulative]
    inputmap <Context> <Key> <Action> [negate=true|x|y|z|xy] [swizzle=yxz|zyx]
          [scale=s|x,y,z] [deadzone=lower[,upper]]
          [trigger=down|pressed|released|hold|holdandrelease|tap ...] [threshold=<s>]
          [actuation=<0..1>]     map a key (an EKeys name: W, SpaceBar, Left,
                                 Mouse2D, ...) to an action in a mapping context
    inputcontext <Pawn|Controller> <Context> [priority=<n>] [remove=true]
    inputbind <Pawn|Controller> <Action> move|look|jump|stopjumping|crouch|uncrouch
          [on=triggered|started|ongoing|completed|canceled]
    inputdefaults <Pawn|Controller>   WASD move, arrows and Mouse2D look,
                                 SpaceBar jump, C crouch (IMC_Default)
    press <Pawn|Controller> <Key> [value=x[,y[,z]]]   a key goes down (mouse keys
                                 move for one frame); release <Pawn> <Key>
    actions <Pawn|Controller>    print the input actions' states
    click <Widget>               click a button widget (its maker gets WidgetClicked)
    camera <Actor> [Name] [loc=] [rot=] [fov=<deg>] [pawncontrol=true]
          [arm=<cm>] [socket=x,y,z] [target=x,y,z] [probe=<cm>] [collision=false]
          [lag=<speed>] [inherit=pyr]   a camera, on a spring arm if any arm
                                 setting is given; recorded as <Actor>.<Name>
    viewtarget <Pawn|Controller> <Actor> [blend=<s>]   SetViewTarget(WithBlend)
    view                         print the player's view: location, rotation, fov
    hud <text>                   text for the player's HUD (frames list it as \"hud\")
    widget <Name> [kind=text|bar] [anchor=top-left|top|top-right|left|center|right|
                         bottom-left|bottom|bottom-right] [percent=0..1] [color=rrggbb]
                         [visible=true|false] [text=<the rest of the line>] | remove
                         an on-screen text block or progress bar (UMG's), made on first use;
                         also kind=button|image|panel, image=<Image> (a UImage),
                         layout=row|column (a horizontal or vertical box), parent=<Panel>|none
                         (put it in a panel; removing a panel removes what is in it),
                         size=<w>,<h> in pixels
    image <Name> file=<picture.png|jpg|gif|webp>   a picture image widgets can show
    sound <Name> [wave=sine|square|saw|triangle|noise] [freq=<Hz>] [to=<Hz>] [dur=<s>]
                         [attack=<s>] [vol=0..1] [then ...]   a synthesised sound; each
                         then starts another tone; built in: Coin, Jump, Shoot, Hit,
                         Explosion, Click, Pickup, PowerUp, Win, Lose
    sound <Name> file=<file.wav|ogg|mp3> [loop=true]   a sound from an audio file (read
                         when defined; the play page decodes it); loop=true plays it
                         again from the start until stopped
    playsound <Sound> [at=x,y,z] [vol=<v>] [pitch=<p>]   PlaySound2D / PlaySoundAtLocation
    damage <Target> <amount> [causer=<Actor>] [instigator=<Pawn>] [<DamageType property>=...]
                         generic damage (ApplyDamage); damage type properties by
                         their Unreal names: DamageImpulse=, bScaleMomentumByMass=,
                         bRadialDamageVelChange=, bCausedByWorld=, DestructibleImpulse=,
                         DamageFalloff=
    pointdamage <Target> <amount> from=x,y,z [to=x,y,z] [causer=] [instigator=] [...]
                         damage shot from `from` toward `to` (default the target's
                         location), hitting the target's shape (ApplyPointDamage)
    radialdamage origin=x,y,z base=<damage> (radius=<cm> [full=true]
          | outer=<cm> [inner=<cm>] [falloff=<exponent>] [min=<damage>])
          [prevent=visibility|camera|worldstatic|worlddynamic|pawn|physicsbody]
          [ignore=A,B] [causer=] [instigator=] [...]
                         ApplyRadialDamage, or ApplyRadialDamageWithFalloff with outer=
    impulse <Name> x,y,z [velchange=true]       AddImpulse on a character or body
    radialimpulse <Name> origin=x,y,z radius=<cm> strength=<kg cm/s>
          [falloff=linear|constant] [velchange=true]    AddRadialImpulse
    navmesh min=x,y,z max=x,y,z [AgentRadius=] [AgentHeight=] [AgentMaxStepHeight=]
          [AgentMaxSlope=] [CellSize=] [CellHeight=] [TileSizeUU=]
          [MaxSimplificationError=]   a navmesh over the box, built from the static
                                      blocking shapes when first needed
    navarea <Name> [DefaultCost=] [FixedAreaEnteringCost=] [AreaFlags=]
                         a navigation area class; Unreal's own are NavArea_Default,
                         NavArea_Null, NavArea_Obstacle and NavArea_LowHeight
    navfilter <Name> [cost=<Area>:<x>] [entering=<Area>:<x>] [exclude=<Area>]
          [IncludeFlags=<n>] [ExcludeFlags=<n>]   a navigation query filter
    spawn NavModifierVolume <Name> box=hx,hy,hz AreaClass=<Area>   marks the mesh
    spawn NavLinkProxy <Name> [left=x,y,z] [right=x,y,z] [SnapRadius=<cm>]
          [direction=both|lefttoright|righttoleft] [AreaClass=<Area>]
                         a simple navigation link, its ends relative to the actor
    spawn ... bDynamicObstacle=true [AreaClassOverride=<Area>]   the actor's shapes
                         mark the mesh (default NavArea_Obstacle) instead of shaping it
    moveto <Name> <x,y,z | Actor> [acceptance=<cm>] [overlap=true|false]
          [pathfinding=true|false] [partial=true|false] [project=true|false]
          [filter=<Name>]
                         walk an ai=true character there over the navmesh; frames
                         record its path as \"paths\" and its moves as events
    stopmove <Name>      abort the move under way
    focus <Name> <Actor | x,y,z> [priority=default|move|gameplay]
                         SetFocus / SetFocalPoint (default priority gameplay): the AI
                         controller's control rotation looks there and the pawn turns
                         to its yaw (unless bUseControllerRotationYaw=false)
    clearfocus <Name> [priority=...]    ClearFocus
    blackboard <BB> [parent=<BB>] <Key>:<type> ...   a blackboard asset; types bool, int,
                         float, vector, rotator, object, name, string, enum(A|B|C)
    tree <Tree> [blackboard=<BB>] ... end    a behaviour tree, one node a line:
",
    crate::tree_help!(),
    "    runtree <Name> <Tree> [seed=<n>]   RunBehaviorTree on an ai=true pawn, with a blackboard
                         for the tree's; frames list \"BTActive <Pawn> <Task>\" when the
                         running task changes; seed draws the random deviations
    stoptree <Name>      StopTree
    bbset <Name> <Key> <value>   set a key (an actor by name, x,y,z, none to clear)
    bbclear <Name> <Key>         ClearValue
    animseq <Seq> length=<s> [fps=30] [rootmotion=true|false]
                         an animation sequence as timed data: its root bone track
                         (animkey) and notifies (animnotify)
    animkey <Seq> <time> [loc=x,y,z] [rot=pitch,yaw,roll]   a root bone key; keys
                         are interpolated linearly and stored at fps
    animnotify <Seq|Montage> <Name> <time> [duration=<s>]   a notify, or with a
                         duration a notify state; a sequence's before its first montage
    montage <Montage> <Seq> [blendin=0.25] [blendout=0.25] [rate=<RateScale>]
          [autoblendout=true|false] [blendouttrigger=<s>]   a montage playing the sequence
    section <Montage> <Name> <time> [next=<Section>|None]   a section; the one before
                         goes on to it unless it has a next section already
    spawn ... walk= anim=true [RootMotionMode=RootMotionFromMontagesOnly|IgnoreRootMotion|
          NoRootMotionExtraction|RootMotionFromEverything]   a character with an anim instance
    playmontage <Pawn> <Montage> [rate=] [start=<s>] [section=]   Montage_Play; frames list
                         \"MontageStarted|MontageBlendedIn|MontageBlendingOut|MontageEnded <Pawn>
                         <Montage> [Completed|Interrupted]\" and \"AnimNotify|AnimNotifyBegin|
                         AnimNotifyEnd <Pawn> <Notify>\"
    stopmontage <Pawn> [blendout=<s>] [montage=]   Montage_Stop
    jumpsection <Pawn> <Section> [montage=] | nextsection <Pawn> <Section> <Next> [montage=]
    montagerate <Pawn> <rate> [montage=]   Montage_SetPlayRate
    rootmotion <Pawn> constantforce force=x,y,z | movetoforce target=x,y,z [restrict=true]
          | jumpforce [rot=p,y,r] distance= height=   with duration=<s> [additive=true]
          [ignorez=true] [finish=maintain|set|clamp] [finishvel=x,y,z] [clamp=<cm/s>]
                         ApplyRootMotionSource on a character
    perception <Name> sight [SightRadius=] [LoseSightRadius=] [PeripheralVisionAngleDegrees=]
          [AutoSuccessRangeFromLastSeenLocation=] [MaxAge=]
    perception <Name> hearing [HearingRange=] [MaxAge=]
    perception <Name> touch [MaxAge=] | damage [MaxAge=]
                         give an ai=true pawn's controller a perception sense; frames
                         list \"TargetPerceptionUpdated <Name> <Target> <Sense> Sensed|Lost\";
                         sight, hearing and touch take [enemies= neutrals= friendlies=]
                         (DetectionByAffiliation, all true by default)
    team <Name> <0-255>  an ai=true pawn's controller's team (255: NoTeam); spawn a
                         pawn with team=<id> to give the pawn a team of its own
    noise <Instigator> [loc=x,y,z] [loudness=] [range=<cm>] [tag=]   ReportNoiseEvent
    reportdamage <Damaged> <Instigator> [amount=] [loc=x,y,z] [hit=x,y,z] [tag=]
                         ReportDamageEvent (loc defaults to the instigator's location)
    reporttouch <Receiver> <Other> [loc=x,y,z]   ReportTouchEvent
    navdump              print the navmesh's polygons, by tile
    model <file>         read a model and print its triangles, bounds (cm, as
                         imported) and materials
    tags register <Tag> ...              make gameplay tags (and their parents) valid
    tags add|remove|addleaf <Actor> <Tag> ...   change an actor's gameplay tags
    tags check <Actor> has|hasexact <Tag>
    tags check <Actor> hasany|hasanyexact|hasall|hasallexact <Tag,Tag,...|->
    tags check <Actor> query <expr>      expr: any(A,B) all(..) none(..) anyexact(..)
                         allexact(..) over tags, anyexpr(e,e) allexpr(..) noexpr(..)
                         over expressions, or empty; each answer is an event
    tags match <Tag> <Tag>               MatchesTag, MatchesTagExact, MatchesTagDepth
    tags valid <Tag> | tags list <Actor> [parents=true] | tags dump
",
    crate::gas_help!(),
    "\
    move <Name> <dx,dy,dz> [rot=dpitch,dyaw,droll] [sweep=true]
                         offset (and turn) an actor; with sweep it stops at the
                         first blocking shape in the way
    run <frames> [dt=<seconds>]      default dt is 1/60
    trace <x,y,z> <x,y,z> [radius=<cm>]   first blocking hit along the segment
    dump                             print world state as JSON
    net clients=<n> [latency=<ms>|<s>s] [loss=<0..1>|<n>%] [seed=<n>] [smoothing=<s>]
          [predict=true]   make this world a dedicated server with n clients joined by
                         an in-memory net driver (latency one way, each way; loss per
                         packet, seeded); each client gets PC_client<N> on the server.
                         Again without clients= to change the conditions. predict=true:
                         a client moves its own character at once and sends each move;
                         the server moves it by them and corrects the client when it
                         strays (NetCorrection in the client's log). Actors spawned after
                         net that do not replicate are loaded on the clients too
    on server|client<N> <command>    run a command in that world (not run, net, on,
                         reset, save, load); `on client1 dump` inspects a client
    spawn ... [bReplicates=] [bReplicateMovement=] [bAlwaysRelevant=]
          [bOnlyRelevantToOwner=] [bNetUseOwnerRelevancy=] [NetCullDistanceSquared=]
          [NetUpdateFrequency=] [NetPriority=] [NetDormancy=awake|dormantall|initial]
          [owner=<Actor>|client<N>|none]   replication settings (also: netactor)
    netactor <Actor> <setting>=<value> ...   change replication settings or owner
    prop <Actor> <Property>=<value> ...  set reflected properties (replicated ones
                         reach clients); ReplicatedActor has Health, Ammo (owner
                         only), Team (initial only), Score (skip owner), Note
    rpc <Actor> <Function> [arg ...]  call an RPC (sent with the next frame); every
                         actor has ServerInput x,y,z (a character's walk input),
                         ServerLog, ClientLog, MulticastLog and their ...Unreliable
    flushdormancy <Actor>            FlushNetDormancy
    netstat                          roles, remote roles and owners in this world
    save <file> | load <file>        scene JSON; load only before the first run
    struct <Name> <Field>:<type> ... [<Field>=<default> ...]   a Blueprint struct; types
                                 bool int float string vector rotator actor array map,
                                 or a struct or enum defined before. Make one with
                                 <Name>(values in field order) or Make<Name>(...)
    enum <Name> <Value> ...      a Blueprint enum; its values are <Name>.<Value>
    datatable <Table> <Struct> [file=rows.csv]   a data table of the struct's rows (a
                                 CSV's header names the row column first, then fields)
    row <Table> <Row> [<Field>=<value> ...]   a row (values without spaces; use a CSV
                                 file for text with spaces)
    particles <Name> [like=<System>] [burst=n] [rate=n/s] [duration=s] [loop=true]
          [life=a..b] [speed=a..b] [dir=x,y,z] [spread=deg] [gravity=g] [drag=d]
          [size=a..b] [color=rrggbb[..rrggbb]] [alpha=a..b] [radius=cm]
                                 define a particle system (built in: Explosion, Sparks,
                                 Smoke, Fire, Dust, Pickup); only seen, never collides
    emit <System> [at=x,y,z] [rot=p,y,r] [attach=<Actor>]   start one (at= is the
                                 offset when attached)
    skeleton <Name> <Bone>:<Parent|->:x,y,z ... [width=cm]   a bone tree; each bone
                                 placed from its parent (the first is the root)
    boneanim <Clip> length=<s> [loop=true]   a bone clip (named as a montage's
                                 sequence, it poses the bones while the montage plays)
    bonekey <Clip> <Bone> <time> [rot=p,y,r] [loc=x,y,z]   a key: the bone's local
                                 rotation and offset; keys are slerped
    skelmesh <Actor> <Skeleton> [offset=x,y,z] [anim=<Clip>] [idle=<Clip> walk=<Clip>
          [walkspeed=300]]       a skeletal mesh: plays anim=, or blends idle to walk by
                                 speed, with montages on top; drawn bone by bone in place
                                 of the actor's collision
    level <Name> ... endlevel        a level: its lines are built only when it is opened
                                 (the first level at the start, others by OpenLevel)
    savescene <file.ues>             write the game built so far as a scene script
                         for `unrealrs play`: every command that ran, but for
                         looking ones (dump, trace, ...), run, and after the first
                         run, playing ones (input, press, impulse, damage, ...)
    reset                            start again with an empty world
"
);

/// Why a triangle mesh cannot move or simulate.
const MESH_STATIC: &str =
    "a triangle mesh (mesh=, tris=) is static: it takes no physics, walk, vel, gravity, bounce or spin";

/// The most frames one `run` command may advance.
pub const MAX_FRAMES_PER_RUN: u32 = 1_000_000;

/// An `ability` block being read: its name, options and step lines.
type AbilityBlock = (String, Vec<(String, String)>, Vec<String>);

/// A world plus the state needed to run script commands against it.
pub struct Session {
    pub world: World,
    make_world: fn() -> World,
    events_reported: usize,
    /// Whether `save`, `load` and `mesh=` may touch the file system.
    pub allow_fs: bool,
    /// The folder relative file names (`mesh=`) are found in: the script's own
    /// folder when run from a file; the working directory when unset.
    pub base_dir: Option<std::path::PathBuf>,
    /// When set, every frame advanced by `run` appends one `World::frame_json` line here.
    pub frame_log: Option<Vec<String>>,
    /// How many of the world's events earlier frames of `frame_log` listed.
    events_logged: usize,
    /// The clients and net driver, once `net clients=` made this world a server.
    pub net: Option<crate::net::NetSession>,
    /// Animation sequences and montages defined so far.
    pub anim: crate::anim::AnimLibrary,
    /// The scene's levels (`level <Name>` ... `endlevel`), by name, with
    /// their lines, in the order defined.
    pub levels: Vec<(String, Vec<String>)>,
    /// A `level` block being read: its name and lines so far.
    level_block: Option<(String, Vec<String>)>,
    /// The level to build when its block is read: `None` builds the first.
    level_target: Option<String>,
    /// Above zero while a level's own lines run: they are not kept in the
    /// transcript, which keeps the level block itself.
    in_level_body: u32,
    /// A `tree` being read: its name, blackboard and lines so far.
    /// A `class` block being read: its header, its lines and how deep in
    /// nested blocks the next line is.
    class_block: Option<(String, Vec<String>, i32)>,
    tree_block: Option<(
        String,
        Option<std::rc::Rc<crate::blackboard::BlackboardData>>,
        Vec<String>,
    )>,
    /// Attribute sets, gameplay effects and abilities defined so far, and the
    /// Rust abilities and attribute set rules scripts may name.
    pub gas: crate::gas_script::GasLibrary,
    /// An `ability` being read: its name, options and step lines so far.
    ability_block: Option<AbilityBlock>,
    /// The commands that set the game up, for `savescene` (see `scene_script`).
    transcript: Vec<String>,
    /// The lines of a block (`class`, `tree`, `ability`) being read.
    pending_block: Vec<String>,
    /// Whether a `run` has advanced the world yet.
    has_run: bool,
}

struct Args<'a> {
    positional: Vec<&'a str>,
    pairs: Vec<(&'a str, &'a str)>,
}

impl Args<'_> {
    fn no_pairs(&self) -> Result<(), String> {
        match self.pairs.first() {
            Some((k, _)) => Err(format!("unexpected argument '{k}='")),
            None => Ok(()),
        }
    }
}

/// `true` or `false` for `key=`.
pub(crate) fn parse_flag(key: &str, value: &str) -> Result<bool, String> {
    flag(key, value)
}

fn flag(key: &str, value: &str) -> Result<bool, String> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("{key}: expected true or false, got '{value}'")),
    }
}

/// `,"paths":{"Pawn":[[x,y,z],...],...}` for the frame log.
fn paths_json(paths: &[(String, Vec<Vector>)]) -> String {
    let entries: Vec<String> = paths
        .iter()
        .map(|(name, points)| {
            let points: Vec<String> = points
                .iter()
                .map(|p| format!("[{},{},{}]", num(p.x), num(p.y), num(p.z)))
                .collect();
            format!("{}:[{}]", json_str(name), points.join(","))
        })
        .collect();
    format!(",\"paths\":{{{}}}", entries.join(","))
}

fn number(key: &str, value: &str) -> Result<f64, String> {
    match value.parse::<f64>() {
        Ok(f) if f.is_finite() => Ok(f),
        _ => Err(format!("{key}: expected a number, got '{value}'")),
    }
}

/// `rrggbb` (a leading `#` allowed), lower-cased.
pub(crate) fn hex_colour(value: &str) -> Result<String, String> {
    let hex = value.strip_prefix('#').unwrap_or(value);
    if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(hex.to_ascii_lowercase())
    } else {
        Err(format!("color: expected rrggbb, got '{value}'"))
    }
}

fn positive(key: &str, value: &str) -> Result<f64, String> {
    let n = number(key, value)?;
    if n > 0.0 {
        Ok(n)
    } else {
        Err(format!("{key}: must be positive"))
    }
}

fn vec3(key: &str, value: &str) -> Result<Vector, String> {
    Vector::parse(value)
        .filter(|v| v.x.is_finite() && v.y.is_finite() && v.z.is_finite())
        .ok_or_else(|| format!("{key}: expected x,y,z, got '{value}'"))
}

fn moving(slot: &mut Option<ProjectileMovementComponent>) -> &mut ProjectileMovementComponent {
    slot.get_or_insert_with(|| ProjectileMovementComponent::new(Vector::ZERO))
}

/// Parses `x,y` as a direction in the ground plane.
/// `loc=`, `rot=` and `scale=` applied to `transform`; false for any other key.
fn transform_arg(transform: &mut Transform, key: &str, value: &str) -> Result<bool, String> {
    match key {
        "loc" => transform.translation = vec3(key, value)?,
        "rot" => {
            let r = vec3(key, value)?;
            transform.rotation = Rotator::new(r.x, r.y, r.z).quaternion();
        }
        "scale" => {
            let s = match value.parse::<f64>() {
                Ok(_) => Vector::ONE * number(key, value)?,
                Err(_) => vec3(key, value)?,
            };
            if s.x == 0.0 || s.y == 0.0 || s.z == 0.0 {
                return Err("scale: components must be non-zero".into());
            }
            transform.scale = s;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// `radius=`, `box=` or `capsule=` as a shape; `None` for any other key.
fn shape_arg(key: &str, value: &str) -> Result<Option<ShapeComponent>, String> {
    Ok(Some(match key {
        "radius" => ShapeComponent::sphere(positive(key, value)?),
        "box" => {
            let h = vec3(key, value)?;
            if h.x <= 0.0 || h.y <= 0.0 || h.z <= 0.0 {
                return Err("box: half extents must be positive".into());
            }
            ShapeComponent::cuboid(h)
        }
        "capsule" => {
            let (r, h) = value
                .split_once(',')
                .ok_or_else(|| format!("capsule: expected radius,halfheight, got '{value}'"))?;
            let (r, h) = (positive(key, r)?, positive(key, h)?);
            if h < r {
                return Err("capsule: half height must be at least the radius".into());
            }
            ShapeComponent::capsule(r, h)
        }
        "convex" => ShapeComponent::new(Shape::Convex(std::sync::Arc::new(
            crate::gameplay::parse_convex_points(value)?,
        ))),
        "tris" => ShapeComponent::new(Shape::Mesh(std::sync::Arc::new(TriMesh::from_soup(value)?))),
        _ => return Ok(None),
    }))
}

fn collision_arg(value: &str) -> Result<CollisionResponse, String> {
    CollisionResponse::parse(value)
        .ok_or_else(|| format!("collision: expected overlap, block or ignore, got '{value}'"))
}

/// `x,y`, or `x,y,z` (swimming also takes input up and down).
fn walk_input(key: &str, value: &str) -> Result<Vector, String> {
    let bad = || format!("{key}: expected x,y or x,y,z, got '{value}'");
    let parts: Vec<f64> = value
        .split(',')
        .map(|p| p.trim().parse::<f64>().map_err(|_| bad()))
        .collect::<Result<_, _>>()?;
    match parts[..] {
        [x, y] if x.is_finite() && y.is_finite() => Ok(Vector::new(x, y, 0.0)),
        [x, y, z] if x.is_finite() && y.is_finite() && z.is_finite() => Ok(Vector::new(x, y, z)),
        _ => Err(bad()),
    }
}

fn fmt_vec(v: Vector) -> String {
    // Adding 0.0 turns a negative zero into zero, so it does not print as "-0.000".
    format!("{:.3},{:.3},{:.3}", v.x + 0.0, v.y + 0.0, v.z + 0.0)
}

impl Session {
    /// `make_world` builds the starting world (register custom classes there);
    /// it is called again by the `reset` command.
    pub fn new(make_world: fn() -> World) -> Self {
        Self {
            world: make_world(),
            make_world,
            events_reported: 0,
            allow_fs: true,
            base_dir: None,
            levels: Vec::new(),
            level_block: None,
            level_target: None,
            in_level_body: 0,
            frame_log: None,
            events_logged: 0,
            net: None,
            anim: crate::anim::AnimLibrary::default(),
            class_block: None,
            tree_block: None,
            gas: crate::gas_script::GasLibrary::default(),
            ability_block: None,
            transcript: Vec::new(),
            pending_block: Vec::new(),
            has_run: false,
        }
    }

    /// The scene script that sets up the game this session built: every
    /// command that ran without error, in order, except those that only look
    /// (`dump`, `trace`, `view`, `model`, ...), `run`, and, after the first
    /// `run`, those that play the game rather than build it (`input`,
    /// `press`, `impulse`, `damage`, `moveto`, ...). `savescene` writes it,
    /// for `unrealrs play`.
    pub fn scene_script(&self) -> String {
        let mut out = String::from(
            "# A game built in an unrealrs session (savescene): run it with\n\
             # `unrealrs play <this file>`. Model and mesh files are relative to this file's folder.\n",
        );
        for line in &self.transcript {
            out.push_str(line);
            out.push('\n');
        }
        out
    }

    /// If a script called `RestartLevel`, builds the level again: a new world,
    /// set up by the commands `scene_script` keeps. Returns whether it did.
    pub fn restart_if_asked(&mut self) -> bool {
        let open = self.world.open_level_requested.take();
        if let Some(level) = &open {
            if !self
                .levels
                .iter()
                .any(|(n, _)| n.eq_ignore_ascii_case(level))
            {
                self.world.log(format!("OpenLevel: no level '{level}'"));
                return false;
            }
        }
        if !self.world.restart_requested && open.is_none() {
            return false;
        }
        // The level to build: the one asked for, or this one again.
        self.level_target = open.clone().or_else(|| self.world.current_level.clone());
        let slots = std::mem::take(&mut self.world.save_slots);
        let save_dir = self.world.save_dir.take();
        let lines = std::mem::take(&mut self.transcript);
        // The models read before are kept: a play server reads no files once
        // its scene is built.
        let models = std::mem::take(&mut self.world.models);
        let before = std::mem::take(&mut self.world.presentation);
        self.net = None;
        self.world = (self.make_world)();
        self.world.models = models;
        self.events_reported = 0;
        self.gas.clear();
        self.levels.clear();
        self.has_run = false;
        self.world.save_slots = slots;
        self.world.save_dir = save_dir;
        for line in &lines {
            // Each ran once without error; the record is rebuilt as they run.
            let _ = self.exec_line(line);
        }
        self.level_target = None;
        self.world.presentation.continue_from(&before);
        self.world.log(match &open {
            Some(level) => format!("OpenLevel {level}"),
            None => "RestartLevel".to_string(),
        });
        true
    }

    /// A line of a `level` block, or the line starting one. Returns `None`
    /// for a line that is neither.
    fn level_line(&mut self, line: &str) -> Option<Result<Vec<String>, String>> {
        let words: Vec<&str> = line
            .split('#')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .collect();
        if let Some((name, body)) = &mut self.level_block {
            if words.as_slice() != ["endlevel"] {
                body.push(line.to_string());
                return Some(Ok(Vec::new()));
            }
            let (name, body) = (name.clone(), std::mem::take(body));
            self.level_block = None;
            // Kept whole in the transcript: a rebuilt world reads it again.
            if self.in_level_body == 0 {
                self.transcript.push(format!("level {name}"));
                self.transcript.extend(body.iter().cloned());
                self.transcript.push("endlevel".to_string());
            }
            self.levels.push((name.clone(), body.clone()));
            let build = self.world.current_level.is_none()
                && self
                    .level_target
                    .as_ref()
                    .is_none_or(|t| t.eq_ignore_ascii_case(&name));
            if !build {
                return Some(Ok(Vec::new()));
            }
            self.world.current_level = Some(name.clone());
            self.in_level_body += 1;
            let mut out = Vec::new();
            let mut result = Ok(());
            for (i, l) in body.iter().enumerate() {
                match self.exec_line(l) {
                    Ok(lines) => out.extend(lines),
                    Err(e) => {
                        result = Err(format!("level {name}, line {}: {e}", i + 1));
                        break;
                    }
                }
            }
            self.in_level_body -= 1;
            return Some(result.map(|()| out));
        }
        if self.class_block.is_none() && self.tree_block.is_none() && self.ability_block.is_none() {
            match words.as_slice() {
                ["level", name] => {
                    if self.in_level_body > 0 {
                        return Some(Err("a level cannot hold another level".into()));
                    }
                    if self
                        .levels
                        .iter()
                        .any(|(n, _)| n.eq_ignore_ascii_case(name))
                    {
                        return Some(Err(format!("level '{name}' is already defined")));
                    }
                    self.level_block = Some((name.to_string(), Vec::new()));
                    return Some(Ok(Vec::new()));
                }
                ["endlevel"] => return Some(Err("endlevel without level".into())),
                _ => {}
            }
        }
        None
    }

    /// Whether a top-level command belongs in `scene_script`.
    fn builds_the_game(&self, line: &str) -> bool {
        let line = line.split('#').next().unwrap_or("").trim();
        let mut words = line.split_whitespace();
        let Some(first) = words.next() else {
            return false;
        };
        const LOOKS: &[&str] = &[
            "run",
            "dump",
            "trace",
            "view",
            "actions",
            "navdump",
            "model",
            "players",
            "netstat",
            "save",
            "load",
            "savescene",
            "reset",
            "on",
            "findplayerstart",
        ];
        const PLAYS: &[&str] = &[
            "input",
            "press",
            "release",
            "click",
            "emit",
            "impulse",
            "radialimpulse",
            "damage",
            "pointdamage",
            "radialdamage",
            "moveto",
            "stopmove",
            "focus",
            "clearfocus",
            "playsound",
            "bbset",
            "bbclear",
            "runtree",
            "stoptree",
            "playmontage",
            "stopmontage",
            "jumpsection",
            "nextsection",
            "montagerate",
            "rootmotion",
            "noise",
            "reportdamage",
            "reporttouch",
            "startmatch",
            "endmatch",
            "abortmatch",
            "restartgame",
            "restartplayer",
            "setscore",
            "rpc",
            "flushdormancy",
        ];
        if LOOKS.contains(&first) {
            return false;
        }
        if first == "tags" {
            return matches!(
                words.next(),
                Some("register" | "add" | "remove" | "addleaf")
            );
        }
        if first == "gas" && self.has_run {
            return matches!(words.next(), Some("init" | "grant"));
        }
        !(self.has_run && PLAYS.contains(&first))
    }

    /// A world by name: `server` (this session's world) or `client<N>`.
    pub fn world_named(&self, name: &str) -> Option<&World> {
        if name.eq_ignore_ascii_case("server") {
            return Some(&self.world);
        }
        let n: usize = name.strip_prefix("client")?.parse().ok()?;
        self.net.as_ref()?.client(n.checked_sub(1)?)
    }

    /// The function this session builds its worlds with (the start, and `reset`).
    pub fn world_factory(&self) -> fn() -> World {
        self.make_world
    }

    /// World events logged since the last call, formatted one per line.
    pub fn drain_events(&mut self) -> Vec<String> {
        let lines = self.world.events[self.events_reported..]
            .iter()
            .map(|e| format!("[frame {:>4} t={:.3}] {}", e.frame, e.time, e.message))
            .collect();
        self.events_reported = self.world.events.len();
        let mut lines: Vec<String> = lines;
        if let Some(net) = &mut self.net {
            for (i, c) in net.clients.iter_mut().enumerate() {
                lines.extend(c.world.events[c.events_reported..].iter().map(|e| {
                    format!(
                        "[client{} frame {:>4} t={:.3}] {}",
                        i + 1,
                        e.frame,
                        e.time,
                        e.message
                    )
                }));
                c.events_reported = c.world.events.len();
            }
        }
        lines
    }

    /// Runs a whole script, stopping at the first error. Returns everything it
    /// printed (events and command output, in order) and the error, if any.
    pub fn run_script(&mut self, source: &str) -> (Vec<String>, Option<String>) {
        let mut out = Vec::new();
        for (index, line) in source.lines().enumerate() {
            let result = self.exec_line(line);
            out.extend(self.drain_events());
            match result {
                Ok(lines) => out.extend(lines),
                Err(e) => return (out, Some(format!("line {}: {e}", index + 1))),
            }
        }
        (out, None)
    }

    /// `sound`, `widget` and `playsound` (see `HELP`).
    fn presentation_command(&mut self, line: &str) -> Result<Vec<String>, String> {
        use crate::presentation::{parse_sound, Anchor, WidgetKind};
        let mut words = line.split_whitespace();
        let command = words.next().unwrap_or("");
        let name = words
            .next()
            .ok_or_else(|| format!("{command} needs a name"))?;
        let rest: Vec<&str> = words.collect();
        let world = &mut self.world;
        match command {
            "image" => {
                let [file] = rest.as_slice() else {
                    return Err("image: expected 'image <Name> file=<picture>'".into());
                };
                let file = file
                    .strip_prefix("file=")
                    .ok_or("image: expected 'image <Name> file=<picture>'")?;
                let lower = file.to_ascii_lowercase();
                // Pictures only: an SVG could carry script.
                if ![".png", ".jpg", ".jpeg", ".gif", ".webp"]
                    .iter()
                    .any(|e| lower.ends_with(e))
                {
                    return Err(format!(
                        "image: '{file}' is not a PNG, JPEG, GIF or WebP file"
                    ));
                }
                let bytes = read_file(self.allow_fs, self.base_dir.as_deref(), file)?;
                if bytes.len() > 8 << 20 {
                    return Err(format!("image: '{file}' is over 8 MiB"));
                }
                self.world
                    .presentation
                    .define_image(name, file, std::sync::Arc::new(bytes));
                Ok(vec![format!("image {name} defined")])
            }
            "sound" => {
                let (file, looping, rest) = crate::presentation::sound_options(&rest);
                let mut def = parse_sound(name, &rest)?;
                def.looping = looping;
                if let Some(f) = file {
                    if !rest.is_empty() {
                        return Err("sound: a file sound takes only file= and loop=".into());
                    }
                    let bytes = read_file(self.allow_fs, self.base_dir.as_deref(), f)?;
                    if bytes.len() > 32 << 20 {
                        return Err(format!("sound: '{f}' is over 32 MiB"));
                    }
                    def.file = Some((f.to_string(), std::sync::Arc::new(bytes)));
                }
                let world = &mut self.world;
                world.presentation.define_sound(def);
                Ok(vec![format!("sound {name} defined")])
            }
            "playsound" => {
                let (mut at, mut volume, mut pitch) = (None, 1.0, 1.0);
                for word in &rest {
                    match word.split_once('=') {
                        Some(("at", v)) => at = Some(vec3("at", v)?),
                        Some(("vol", v)) => volume = number("vol", v)?,
                        Some(("pitch", v)) => pitch = positive("pitch", v)?,
                        _ => {
                            return Err(format!("playsound: unexpected '{word}' (at, vol, pitch)"))
                        }
                    }
                }
                let frame = world.frame();
                world.presentation.play(frame, name, at, volume, pitch)?;
                Ok(Vec::new())
            }
            _ => {
                // widget <Name> [kind=text|bar] [anchor=..] [percent=..]
                // [color=rrggbb] [visible=true|false] [remove] [text=<rest>]
                let mut kind = WidgetKind::Text;
                let mut anchor = None;
                let (mut percent, mut color, mut visible, mut text) = (None, None, None, None);
                let (mut image, mut size, mut parent, mut row) = (None, None, None, false);
                for (i, word) in rest.iter().enumerate() {
                    if *word == "remove" {
                        return if world.presentation.remove_widget(name) {
                            Ok(Vec::new())
                        } else {
                            Err(format!("no widget '{name}'"))
                        };
                    }
                    let (k, v) = word
                        .split_once('=')
                        .ok_or_else(|| format!("widget: expected key=value, got '{word}'"))?;
                    match k {
                        "kind" => kind = WidgetKind::parse(v)?,
                        "image" => {
                            if !world.presentation.knows_image(v) {
                                return Err(format!("widget: no image '{v}' (define it with image)"));
                            }
                            kind = WidgetKind::Image;
                            image = Some(v.to_string());
                        }
                        "size" => {
                            let (x, y) = v
                                .split_once(',')
                                .ok_or_else(|| format!("size: expected width,height, got '{v}'"))?;
                            size = Some((number(k, x)?.max(0.0), number(k, y)?.max(0.0)));
                        }
                        "parent" => parent = Some(v.to_string()),
                        "layout" => {
                            kind = WidgetKind::Panel;
                            row = match v {
                                "row" => true,
                                "column" => false,
                                _ => return Err(format!("layout: row or column, got '{v}'")),
                            };
                        }
                        "anchor" => anchor = Some(Anchor::parse(v)?),
                        "percent" => percent = Some(number(k, v)?.clamp(0.0, 1.0)),
                        "color" => color = Some(hex_colour(v)?),
                        "visible" => visible = Some(v == "true"),
                        "text" => {
                            // The rest of the line, as written.
                            let tail = rest[i + 1..].join(" ");
                            text = Some(if tail.is_empty() { v.to_string() } else { format!("{v} {tail}") });
                            break;
                        }
                        _ => {
                            return Err(format!(
                                "widget: unknown option '{k}' (kind, anchor, percent, color, visible, image, size, parent, layout, text)"
                            ))
                        }
                    }
                }
                let w = world.presentation.widget_mut(name, kind, anchor);
                if image.is_some() {
                    w.image = image;
                }
                if size.is_some() {
                    w.size = size;
                }
                if w.kind == WidgetKind::Panel {
                    w.row = row;
                }
                if let Some(p) = percent {
                    w.percent = p;
                }
                if let Some(c) = color {
                    w.color = Some(c);
                }
                if let Some(v) = visible {
                    w.visible = v;
                }
                if let Some(t) = text {
                    w.text = t;
                }
                if let Some(p) = parent {
                    let p = (!p.is_empty() && p != "none").then_some(p);
                    world.presentation.set_parent(name, p.as_deref())?;
                }
                Ok(Vec::new())
            }
        }
    }

    /// Runs one command and returns the lines it printed.
    pub fn exec_line(&mut self, line: &str) -> Result<Vec<String>, String> {
        if let Some(result) = self.level_line(line) {
            return result;
        }
        let in_block = |s: &Self| {
            s.class_block.is_some() || s.tree_block.is_some() || s.ability_block.is_some()
        };
        let was_in_block = in_block(self);
        let keep = was_in_block || self.builds_the_game(line);
        let result = self.exec_line_inner(line);
        let now_in_block = in_block(self);
        if now_in_block {
            if result.is_ok() {
                self.pending_block.push(line.to_string());
            }
        } else if was_in_block {
            // The block's last line: keep the whole block if it was defined.
            let block = std::mem::take(&mut self.pending_block);
            if result.is_ok() && self.in_level_body == 0 {
                self.transcript.extend(block);
                self.transcript.push(line.to_string());
            }
        } else if result.is_ok() && keep && !line.trim().is_empty() && self.in_level_body == 0 {
            self.transcript.push(line.to_string());
        }
        let command = line.split_whitespace().next();
        if result.is_ok() && !was_in_block {
            match command {
                Some("run") => self.has_run = true,
                Some("reset") => {
                    self.transcript.clear();
                    self.has_run = false;
                }
                _ => {}
            }
        }
        result
    }

    fn exec_line_inner(&mut self, line: &str) -> Result<Vec<String>, String> {
        if self.class_block.is_some() {
            return self.class_line(line);
        }
        if line
            .split('#')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .next()
            == Some("class")
        {
            self.class_block = Some((line.trim().to_string(), Vec::new(), 1));
            return Ok(Vec::new());
        }
        if self.tree_block.is_some() {
            return self.tree_line(line);
        }
        if self.ability_block.is_some() {
            return self.ability_line(line);
        }
        let line = line.split('#').next().unwrap_or("").trim();
        if let Some(rest) = line.strip_prefix("on ") {
            return self.on_world(rest.trim());
        }
        let first = line.split_whitespace().next();
        if matches!(first, Some("sound" | "widget" | "playsound" | "image")) {
            return self.presentation_command(line);
        }
        if let Some(text) = line.strip_prefix("hud") {
            if text.is_empty() || text.starts_with(char::is_whitespace) {
                self.world.hud = text.trim().to_string();
                return Ok(Vec::new());
            }
        }
        let mut words = line.split_whitespace();
        let Some(command) = words.next() else {
            return Ok(Vec::new());
        };
        let mut args = Args {
            positional: Vec::new(),
            pairs: Vec::new(),
        };
        for word in words {
            match word.split_once('=') {
                Some(pair) => args.pairs.push(pair),
                None if args.pairs.is_empty() => args.positional.push(word),
                None => return Err(format!("'{word}' must come before key=value arguments")),
            }
        }
        let mut out = Vec::new();
        match (command, args.positional.as_slice()) {
            ("set", []) => self.set(&args)?,
            ("gamemode", [class]) => self.gamemode(class, &args)?,
            ("spawn", [class]) => self.spawn(class, None, &args)?,
            ("spawn", [class, name]) => self.spawn(class, Some(name), &args)?,
            ("attach", [child, parent]) => {
                args.no_pairs()?;
                let (c, p) = (self.find(child)?, self.find(parent)?);
                if !self.world.attach(c, p) {
                    return Err(format!(
                        "attaching '{child}' to '{parent}' would create a cycle"
                    ));
                }
            }
            ("add", [actor, name]) => self.add_component(actor, name, &args)?,
            ("destroy", [name]) => {
                args.no_pairs()?;
                let id = self.find(name)?;
                self.world.destroy(id);
            }
            ("input", [name]) => self.input(name, &args)?,
            ("skeleton" | "boneanim" | "bonekey" | "skelmesh", positional) => out.extend(
                crate::skeleton::command(&mut self.world, command, positional, &args.pairs)?,
            ),
            ("struct" | "enum" | "datatable" | "row", positional) => {
                let read = |f: &str| {
                    let bytes = read_file(self.allow_fs, self.base_dir.as_deref(), f)?;
                    String::from_utf8(bytes).map_err(|_| format!("'{f}' is not UTF-8 text"))
                };
                crate::bp_types::command(
                    &mut self.world.bp_types,
                    command,
                    positional,
                    &args.pairs,
                    &read,
                )?;
                self.share_scripts();
            }
            ("particles", [name]) => {
                let def = crate::particles::parse_system(&self.world.particles, name, &args.pairs)?;
                self.world.particles.define(def);
            }
            ("emit", [system]) => {
                let mut at = Vector::ZERO;
                let mut rotation = Rotator::ZERO;
                let mut attach = None;
                for &(k, v) in &args.pairs {
                    match k {
                        "at" => {
                            at = Vector::parse(v)
                                .ok_or_else(|| format!("at: expected x,y,z, got '{v}'"))?
                        }
                        "rot" => {
                            rotation = Rotator::parse(v)
                                .ok_or_else(|| format!("rot: expected pitch,yaw,roll, got '{v}'"))?
                        }
                        "attach" => attach = Some(self.find(v)?),
                        _ => return Err(format!("unknown emit option '{k}'")),
                    }
                }
                let id = self.world.particles.spawn(system, at, rotation, attach)?;
                out.push(format!("emitter {id}"));
            }
            ("click", [widget]) => {
                args.no_pairs()?;
                crate::blueprint::click_widget(&mut self.world, widget)?;
            }
            (
                "inputaction" | "inputmap" | "inputcontext" | "inputbind" | "inputdefaults"
                | "press" | "release" | "actions",
                positional,
            ) => out.extend(crate::input::command(
                &mut self.world,
                command,
                positional,
                &args.pairs,
            )?),
            ("camera" | "viewtarget" | "view", positional) => out.extend(crate::camera::command(
                &mut self.world,
                command,
                positional,
                &args.pairs,
            )?),
            ("navmesh", []) => self.navmesh(&args)?,
            ("navarea", [name]) => {
                crate::nav_areas::area_command(&mut self.world, name, &args.pairs)?
            }
            ("navfilter", [name]) => {
                crate::nav_areas::filter_command(&mut self.world, name, &args.pairs)?
            }
            ("model", [file]) => {
                args.no_pairs()?;
                let read = |f: &str| read_file(self.allow_fs, self.base_dir.as_deref(), f);
                let m = load_model(&mut self.world, &read, file)?;
                out.push(format!("model {file}: {}", m.describe()));
            }
            ("navdump", []) => {
                args.no_pairs()?;
                let mesh = self.world.navmesh().ok_or("navdump: no navmesh")?;
                out.extend(mesh.describe());
            }
            ("moveto", [name, goal]) => self.move_to(name, goal, &args)?,
            ("stopmove", [name]) => {
                args.no_pairs()?;
                let id = self.find(name)?;
                if self.world.component::<AIControllerComponent>(id).is_none() {
                    return Err(format!(
                        "'{name}' has no AI controller (spawn it with ai=true)"
                    ));
                }
                crate::ai::stop_movement(&mut self.world, id);
            }
            ("focus", [name, target]) => self.focus(name, Some(target), &args)?,
            ("clearfocus", [name]) => self.focus(name, None, &args)?,
            ("blackboard", [name, keys @ ..]) => self.blackboard(name, keys, &args)?,
            ("tree", [name]) => {
                let mut bb = None;
                for &(k, v) in &args.pairs {
                    match k {
                        "blackboard" => {
                            bb = Some(
                                self.world
                                    .ai
                                    .blackboard(v)
                                    .ok_or_else(|| format!("no blackboard '{v}'"))?,
                            )
                        }
                        _ => return Err(format!("unknown tree option '{k}'")),
                    }
                }
                self.tree_block = Some((name.to_string(), bb, Vec::new()));
            }
            ("runtree", [name, tree]) => {
                let id = self.find(name)?;
                let tree = self
                    .world
                    .ai
                    .tree(tree)
                    .ok_or_else(|| format!("no tree '{tree}'"))?;
                let mut seed = 1;
                for &(k, v) in &args.pairs {
                    match k {
                        "seed" => {
                            seed = v
                                .parse()
                                .map_err(|_| format!("seed: expected a whole number, got '{v}'"))?
                        }
                        _ => return Err(format!("unknown runtree option '{k}'")),
                    }
                }
                crate::bt::run_behavior_tree(&mut self.world, id, tree, seed)?;
            }
            ("stoptree", [name]) => {
                args.no_pairs()?;
                let id = self.find(name)?;
                crate::bt::stop_behavior_tree(&mut self.world, id);
            }
            ("bbset", [name, key, value]) => {
                args.no_pairs()?;
                let id = self.find(name)?;
                let world = &self.world;
                let bb = world
                    .component::<crate::blackboard::BlackboardComponent>(id)
                    .ok_or_else(|| format!("'{name}' has no blackboard (runtree gives one)"))?;
                let v = bb.parse_value(world, key, value)?;
                if let Some(bb) = self
                    .world
                    .component_mut::<crate::blackboard::BlackboardComponent>(id)
                {
                    bb.set_value(key, v)?;
                }
            }
            ("bbclear", [name, key]) => {
                args.no_pairs()?;
                let id = self.find(name)?;
                self.world
                    .component_mut::<crate::blackboard::BlackboardComponent>(id)
                    .ok_or_else(|| format!("'{name}' has no blackboard (runtree gives one)"))?
                    .clear_value(key)?;
            }
            (
                "animseq" | "animkey" | "animnotify" | "montage" | "section" | "playmontage"
                | "stopmontage" | "jumpsection" | "nextsection" | "montagerate" | "rootmotion",
                positional,
            ) => crate::anim::command(
                &mut self.anim,
                &mut self.world,
                command,
                positional,
                &args.pairs,
            )?,
            ("perception", [name, sense]) => self.perception(name, sense, &args)?,
            ("noise", [name]) => self.noise(name, &args)?,
            ("team", [name, team]) => {
                args.no_pairs()?;
                self.team(name, team)?
            }
            ("reportdamage" | "reporttouch", [a, b]) => {
                self.report_sense_event(command, a, b, &args)?
            }
            ("move", [name, delta]) => out.extend(self.move_actor(name, delta, &args)?),
            ("damage" | "pointdamage" | "radialdamage", positional) => {
                crate::damage::command(&mut self.world, command, positional, &args.pairs)?
            }
            ("impulse" | "radialimpulse", positional) => {
                crate::damage::impulse_command(&mut self.world, command, positional, &args.pairs)?
            }
            ("prereq", [actor, prerequisite]) => {
                args.no_pairs()?;
                let (a, p) = (self.find(actor)?, self.find(prerequisite)?);
                if !self.world.add_tick_prerequisite_actor(a, p) {
                    return Err(format!("'{actor}' cannot tick after '{prerequisite}'"));
                }
            }
            ("startmatch" | "endmatch" | "abortmatch" | "restartgame", []) => {
                args.no_pairs()?;
                self.match_command(command)?
            }
            ("restartplayer", [controller]) => self.restart_player(controller, &args)?,
            ("findplayerstart", [controller]) => {
                out.push(self.find_player_start(controller, &args)?)
            }
            ("setscore", [controller, score]) => {
                args.no_pairs()?;
                let id = self.find(controller)?;
                let score = number("setscore", score)?;
                let ps = crate::framework::player_state_of(&self.world, id)
                    .ok_or_else(|| format!("'{controller}' has no player state"))?;
                if let Some(s) = self.world.behavior_mut::<crate::PlayerState>(ps) {
                    s.score = score;
                }
            }
            ("players", []) => {
                args.no_pairs()?;
                out.extend(self.players());
            }
            ("bpcall", [target, rest @ ..]) => {
                args.no_pairs()?;
                let event = crate::blueprint::library_call(target, rest)?;
                self.world.log(event.clone());
                out.push(event);
            }
            ("tags", positional) => out.extend(crate::tags::command(
                &mut self.world,
                positional,
                &args.pairs,
            )?),
            ("attributeset", [name]) => {
                crate::gas_script::define_attribute_set(&mut self.gas, name, &args.pairs)?
            }
            ("effect", [name]) => {
                crate::gas_script::define_effect(&self.world, &mut self.gas, name, &args.pairs)?;
                self.world.gas_effects = self.gas.effects.clone();
            }
            ("ability", [name]) => {
                let pairs = args
                    .pairs
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect();
                self.ability_block = Some((name.to_string(), pairs, Vec::new()));
            }
            ("gas", positional) => out.extend(crate::gas_script::command(
                &mut self.world,
                &self.gas,
                positional,
                &args.pairs,
            )?),
            ("run", [frames]) => self.run(frames, &args)?,
            ("trace", [from, to]) => out.push(self.trace(from, to, &args)?),
            ("dump", []) => {
                args.no_pairs()?;
                out.push(self.world.to_json());
            }
            ("savescene", [path]) => {
                args.no_pairs()?;
                self.check_fs()?;
                let script = self.scene_script();
                std::fs::write(path, &script).map_err(|e| format!("cannot write '{path}': {e}"))?;
                out.push(format!(
                    "wrote {} lines to {path}; play it with `unrealrs play {path}`",
                    script.lines().count()
                ));
            }
            ("save", [path]) => {
                args.no_pairs()?;
                self.check_fs()?;
                std::fs::write(path, self.world.save_json())
                    .map_err(|e| format!("cannot write '{path}': {e}"))?;
            }
            ("load", [path]) => {
                args.no_pairs()?;
                self.check_fs()?;
                let text = std::fs::read_to_string(path)
                    .map_err(|e| format!("cannot read '{path}': {e}"))?;
                let count = self.world.load_json(&text)?;
                self.reload_models()?;
                out.push(format!("Loaded {count} actors"));
            }
            ("net", []) => self.net(&args)?,
            ("netactor", [name]) => {
                let id = self.find(name)?;
                crate::net::configure(&mut self.world, id, &args.pairs)?;
            }
            ("prop", [name]) => {
                let id = self.find(name)?;
                for &(k, v) in &args.pairs {
                    let value = Value::parse(v);
                    if !self.world.set_property(id, k, &value)
                        && !self.world.set_component_property(id, k, &value)
                    {
                        return Err(format!("'{name}' has no property '{k}' accepting '{v}'"));
                    }
                }
            }
            ("rpc", [name, function, rest @ ..]) => {
                args.no_pairs()?;
                let id = self.find(name)?;
                let values = rest.iter().map(|a| Value::parse(a)).collect();
                crate::net::call_rpc(&mut self.world, id, function, values)?;
                if crate::net::net_mode(&self.world) == crate::net::NetMode::Standalone {
                    crate::net::run_local_rpcs(&mut self.world);
                }
            }
            ("flushdormancy", [name]) => {
                args.no_pairs()?;
                let id = self.find(name)?;
                crate::net::flush_dormancy(&mut self.world, id);
            }
            ("netstat", []) => {
                args.no_pairs()?;
                out.extend(crate::net::describe(&self.world));
            }
            ("reset", []) => {
                args.no_pairs()?;
                self.net = None;
                self.world = (self.make_world)();
                self.events_reported = 0;
                self.gas.clear();
            }
            _ => return Err(format!("bad command: '{line}'")),
        }
        Ok(out)
    }

    /// A shape argument (see `shape_arg`), or `mesh=<file.obj>`: a triangle
    /// mesh read from a Wavefront OBJ file, relative to `base_dir`.
    fn shape_arg(&self, key: &str, value: &str) -> Result<Option<ShapeComponent>, String> {
        if key == "model" {
            return Err("model: give it on spawn, not add".into());
        }
        if key != "mesh" {
            return shape_arg(key, value);
        }
        let read = |file: &str| read_file(self.allow_fs, self.base_dir.as_deref(), file);
        mesh_from_obj(&read, value).map(Some)
    }

    /// Reads the models a loaded scene's actors show, where they are not read yet.
    fn reload_models(&mut self) -> Result<(), String> {
        let read = |file: &str| read_file(self.allow_fs, self.base_dir.as_deref(), file);
        for id in self.world.actor_ids() {
            let Some(file) = self
                .world
                .component::<crate::model::ModelComponent>(id)
                .filter(|c| c.model.is_none() && !c.file.is_empty())
                .map(|c| c.file.clone())
            else {
                continue;
            };
            let m = load_model(&mut self.world, &read, &file)?;
            if let Some(c) = self.world.component_mut::<crate::model::ModelComponent>(id) {
                c.model = Some(m);
            }
        }
        Ok(())
    }

    /// `on <world> <command>`: runs the command with that world as this session's.
    fn on_world(&mut self, rest: &str) -> Result<Vec<String>, String> {
        let (target, command) = rest
            .split_once(char::is_whitespace)
            .ok_or("on: expected a world and a command")?;
        let command = command.trim();
        if target.eq_ignore_ascii_case("server") {
            return self.exec_line(command);
        }
        let first = command.split_whitespace().next().unwrap_or("");
        if matches!(
            first,
            "run" | "net" | "on" | "reset" | "save" | "load" | "savescene"
        ) {
            return Err(format!("on: '{first}' cannot run in one world alone"));
        }
        let index = target
            .strip_prefix("client")
            .and_then(|n| n.parse::<usize>().ok())
            .and_then(|n| n.checked_sub(1))
            .ok_or_else(|| format!("on: expected server or client<N>, got '{target}'"))?;
        let mut net = self
            .net
            .take()
            .ok_or("on: no clients (use 'net clients=<n>' first)")?;
        let Some(client) = net.clients.get_mut(index) else {
            self.net = Some(net);
            return Err(format!("on: no {target}"));
        };
        std::mem::swap(&mut self.world, &mut client.world);
        std::mem::swap(&mut self.events_reported, &mut client.events_reported);
        let result = self.exec_line(command);
        std::mem::swap(&mut self.world, &mut client.world);
        std::mem::swap(&mut self.events_reported, &mut client.events_reported);
        self.net = Some(net);
        result
    }

    /// `net clients=<n> latency= loss= seed= smoothing=`.
    fn net(&mut self, args: &Args) -> Result<(), String> {
        let mut conditions = self
            .net
            .as_ref()
            .map_or_else(crate::net::NetConditions::default, |n| n.conditions);
        let (mut clients, mut seed) = (None, 1u64);
        for &(k, v) in &args.pairs {
            match k {
                "clients" => {
                    clients = Some(
                        v.parse::<usize>()
                            .ok()
                            .filter(|n| (1..=64).contains(n))
                            .ok_or_else(|| format!("clients: expected 1 to 64, got '{v}'"))?,
                    )
                }
                "latency" => {
                    conditions.latency = match (v.strip_suffix("ms"), v.strip_suffix('s')) {
                        (Some(ms), _) => number(k, ms)? / 1000.0,
                        (None, Some(sec)) => number(k, sec)?,
                        (None, None) => number(k, v)? / 1000.0,
                    };
                    if conditions.latency < 0.0 {
                        return Err("latency: must not be negative".into());
                    }
                }
                "loss" => {
                    conditions.loss = match v.strip_suffix('%') {
                        Some(p) => number(k, p)? / 100.0,
                        None => number(k, v)?,
                    };
                    if !(0.0..=1.0).contains(&conditions.loss) {
                        return Err("loss: expected 0 to 1 (or 0% to 100%)".into());
                    }
                }
                "seed" => {
                    seed = v
                        .parse()
                        .map_err(|_| format!("seed: expected a whole number, got '{v}'"))?
                }
                "smoothing" => conditions.smoothing = number(k, v)?.max(0.0),
                "predict" => conditions.predict = v == "true",
                _ => return Err(format!("unknown net option '{k}'")),
            }
        }
        match (&mut self.net, clients) {
            (Some(_), Some(_)) => Err("net: the clients are already connected".into()),
            (Some(net), None) => {
                net.conditions = conditions;
                Ok(())
            }
            (None, None) => Err("net: needs clients=<n>".into()),
            (None, Some(n)) => {
                self.net = Some(crate::net::NetSession::new(
                    &mut self.world,
                    n,
                    conditions,
                    seed,
                    self.make_world,
                )?);
                Ok(())
            }
        }
    }

    fn check_fs(&self) -> Result<(), String> {
        if self.allow_fs {
            Ok(())
        } else {
            Err("file access is disabled in this session".to_string())
        }
    }

    fn find(&self, name: &str) -> Result<crate::ActorId, String> {
        self.world
            .find_actor(name)
            .ok_or_else(|| format!("no actor named '{name}'"))
    }

    fn set(&mut self, args: &Args) -> Result<(), String> {
        for &(k, v) in &args.pairs {
            match k {
                "gravity_z" => self.world.settings.gravity_z = number(k, v)?,
                "kill_z" => self.world.settings.kill_z = number(k, v)?,
                "seed" => {
                    let seed = v
                        .parse::<u64>()
                        .map_err(|_| format!("'seed' must be a whole number from 0, not '{v}'"))?;
                    self.world.set_seed(seed);
                }
                _ => return Err(format!("unknown setting '{k}'")),
            }
        }
        Ok(())
    }

    fn gamemode(&mut self, class: &str, args: &Args) -> Result<(), String> {
        if self.world.has_begun_play() {
            return Err("gamemode must be set before the first run".into());
        }
        if !self.world.class_is_a(class, "GameModeBase") {
            return Err(format!("'{class}' is not a GameModeBase class"));
        }
        let mut pawn = None;
        let mut delayed = false;
        for &(k, v) in &args.pairs {
            match k {
                "pawn" if self.world.class_is_a(v, "Actor") => pawn = Some(v.to_string()),
                "pawn" => return Err(format!("unknown class '{v}'")),
                "delayedstart" => delayed = flag(k, v)?,
                _ => return Err(format!("unknown gamemode option '{k}'")),
            }
        }
        if delayed && !self.world.class_is_a(class, "GameMode") {
            return Err("delayedstart: needs a GameMode (match flow) class".into());
        }
        self.world.settings.delayed_start = delayed;
        self.world.settings.game_mode_class = Some(class.to_string());
        if let Some(pawn) = pawn {
            self.world.settings.default_pawn_class = pawn;
        }
        Ok(())
    }

    /// `add <Actor> <Name> <shape> ...`: another named shape on an existing actor,
    /// attached to the actor or to another of its named shapes.
    fn add_component(&mut self, actor: &str, name: &str, args: &Args) -> Result<(), String> {
        let id = self.find(actor)?;
        let mut relative = Transform::IDENTITY;
        let mut shape: Option<ShapeComponent> = None;
        let mut response = CollisionResponse::Overlap;
        let mut parent = String::new();
        for &(k, v) in &args.pairs {
            if transform_arg(&mut relative, k, v)? {
                continue;
            }
            if let Some(s) = self.shape_arg(k, v)? {
                if matches!(s.shape, Shape::Mesh(_))
                    && self.world.component::<RigidBodyComponent>(id).is_some()
                {
                    return Err(MESH_STATIC.into());
                }
                if shape.replace(s).is_some() {
                    return Err("give only one of radius, box and capsule".into());
                }
                continue;
            }
            match k {
                "collision" => response = collision_arg(v)?,
                "parent" => parent = v.to_string(),
                _ => return Err(format!("unknown add option '{k}'")),
            }
        }
        let shape = shape.ok_or("add: needs radius, box or capsule")?;
        let names = self.world.shape_names(id);
        if names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            return Err(format!("'{actor}' already has a component '{name}'"));
        }
        if !parent.is_empty() && !names.iter().any(|n| n.eq_ignore_ascii_case(&parent)) {
            return Err(format!("'{actor}' has no component '{parent}'"));
        }
        let mut shape = shape.with_response(response).with_relative(relative);
        shape.name = name.to_string();
        shape.attach_parent = parent;
        self.world.add_component(id, shape);
        Ok(())
    }

    /// Validates every argument before spawning, so a bad line leaves no half-built actor.
    fn spawn(&mut self, class: &str, name: Option<&str>, args: &Args) -> Result<(), String> {
        if class.eq_ignore_ascii_case("PhysicsConstraint") {
            return self.spawn_constraint(name, args);
        }
        if class.eq_ignore_ascii_case("NavModifierVolume")
            || class.eq_ignore_ascii_case("NavLinkProxy")
        {
            let mut transform = Transform::IDENTITY;
            let mut rest = Vec::new();
            for &(k, v) in &args.pairs {
                if !transform_arg(&mut transform, k, v)? {
                    rest.push((k, v));
                }
            }
            return crate::nav_areas::spawn_command(&mut self.world, class, name, transform, &rest);
        }
        let base_dir = self.base_dir.clone();
        let allow_fs = self.allow_fs;
        let read = |file: &str| read_file(allow_fs, base_dir.as_deref(), file);
        let mut pairs: Vec<(&str, &str)> = Vec::new();
        let defaults = crate::blueprint::class_defaults(&self.world, class);
        pairs.extend(defaults.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        pairs.extend(args.pairs.iter().copied());
        let id = spawn_actor(&mut self.world, class, name, &pairs, &read)?;
        // An actor of the map that does not replicate is loaded on each
        // client too (`bNetLoadOnClient`), as its level is there.
        if let Some(net) = &mut self.net {
            if !crate::net::settings(&self.world, id).replicates {
                let name = self.world.actor_name(id);
                let local: Vec<(&str, &str)> = pairs
                    .iter()
                    .copied()
                    .filter(|(k, _)| !crate::net::is_net_key(k) && *k != "player")
                    .collect();
                for i in 0..net.clients.len() {
                    if let Some(client) = net.client_mut(i) {
                        if let Err(e) = spawn_actor(client, class, Some(&name), &local, &read) {
                            client.log(format!("MapLoadFailed {name}: {e}"));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn match_command(&mut self, command: &str) -> Result<(), String> {
        let done = crate::framework::with_game_mode(&mut self.world, |mode, me, w| {
            if !mode.match_flow {
                return false;
            }
            match command {
                "startmatch" => mode.start_match(me, w),
                "endmatch" => mode.end_match(me, w),
                "abortmatch" => mode.abort_match(me, w),
                _ => mode.restart_game(me, w),
            }
            true
        });
        match done {
            Some(true) => Ok(()),
            _ => Err(format!(
                "{command}: needs a GameMode (match flow) that has begun play"
            )),
        }
    }

    fn controller(&self, name: &str) -> Result<crate::ActorId, String> {
        let id = self.find(name)?;
        if self.world.behavior::<crate::PlayerController>(id).is_none() {
            return Err(format!("'{name}' is not a player controller"));
        }
        Ok(id)
    }

    /// `restartplayer <Controller> [start=<PlayerStart> | tag=<PlayerStartTag>]`.
    fn restart_player(&mut self, name: &str, args: &Args) -> Result<(), String> {
        let pc = self.controller(name)?;
        let start = match args.pairs.as_slice() {
            [] => None,
            [("start", s)] => Some(Ok(self.find(s)?)),
            [("tag", t)] => Some(Err(t.to_string())),
            [(k, _), ..] => return Err(format!("unknown restartplayer option '{k}'")),
        };
        let done = crate::framework::with_game_mode(&mut self.world, |mode, me, w| match start {
            None => mode.restart_player(me, w, pc),
            Some(Ok(start)) => mode.restart_player_at_player_start(me, w, pc, start),
            Some(Err(tag)) => {
                if let Some(start) = mode.find_player_start(me, w, pc, &tag) {
                    mode.restart_player_at_player_start(me, w, pc, start);
                }
            }
        });
        done.ok_or_else(|| "restartplayer: no game mode".to_string())
    }

    /// `findplayerstart <Controller> [tag=<PlayerStartTag>]`: prints and logs
    /// `FindPlayerStart <Controller> <Start>`.
    fn find_player_start(&mut self, name: &str, args: &Args) -> Result<String, String> {
        let pc = self.controller(name)?;
        let tag = match args.pairs.as_slice() {
            [] => String::new(),
            [("tag", t)] => t.to_string(),
            [(k, _), ..] => return Err(format!("unknown findplayerstart option '{k}'")),
        };
        let start = crate::framework::with_game_mode(&mut self.world, |mode, me, w| {
            mode.find_player_start(me, w, pc, &tag)
        })
        .ok_or("findplayerstart: no game mode")?;
        let line = format!(
            "FindPlayerStart {name} {}",
            start.map_or("None".to_string(), |s| self.world.actor_name(s))
        );
        self.world.log(line.clone());
        Ok(line)
    }

    /// One line per player state: name, id, score and pawn.
    fn players(&self) -> Vec<String> {
        let Some(gs) = crate::framework::game_state(&self.world) else {
            return vec!["no game state".to_string()];
        };
        let Some(state) = self.world.behavior::<crate::GameStateBase>(gs) else {
            return Vec::new();
        };
        let mut out = vec![format!(
            "{} {} ElapsedTime={} ServerWorldTimeSeconds={:.4}",
            self.world.actor_name(gs),
            state.match_state.name(),
            state.elapsed_time,
            self.world.time_seconds()
        )];
        for &ps in &state.player_array {
            if let Some(p) = self.world.behavior::<crate::PlayerState>(ps) {
                out.push(format!(
                    "{} PlayerName={} PlayerId={} Score={} Pawn={}",
                    self.world.actor_name(ps),
                    p.player_name,
                    p.player_id,
                    p.score,
                    p.pawn
                        .map_or("None".to_string(), |x| self.world.actor_name(x))
                ));
            }
        }
        out
    }

    fn navmesh(&mut self, args: &Args) -> Result<(), String> {
        let mut settings = NavMeshSettings::default();
        let (mut min, mut max) = (None, None);
        for &(k, v) in &args.pairs {
            match k {
                "min" => min = Some(vec3(k, v)?),
                "max" => max = Some(vec3(k, v)?),
                _ => {
                    if !settings.set(k, number(k, v)?) {
                        return Err(format!("navmesh: no setting '{k}' accepting '{v}'"));
                    }
                }
            }
        }
        let (Some(min), Some(max)) = (min, max) else {
            return Err("navmesh: give min=x,y,z and max=x,y,z".into());
        };
        self.world.set_navmesh(settings, min, max);
        Ok(())
    }

    fn move_to(&mut self, name: &str, goal: &str, args: &Args) -> Result<(), String> {
        let id = self.find(name)?;
        let goal = match vec3("moveto", goal) {
            Ok(p) => MoveGoal::Location(p),
            Err(_) => MoveGoal::Actor(self.find(goal)?),
        };
        let mut request = MoveRequest::new(goal);
        for &(k, v) in &args.pairs {
            match k {
                "acceptance" => request.acceptance_radius = number(k, v)?,
                "overlap" => request.stop_on_overlap = flag(k, v)?,
                "pathfinding" => request.use_pathfinding = flag(k, v)?,
                "partial" => request.allow_partial = flag(k, v)?,
                "project" => request.project_goal = flag(k, v)?,
                "filter" => {
                    request.filter = Some(
                        self.world
                            .nav_definitions()
                            .filter(v)
                            .ok_or_else(|| format!("filter: no navigation filter '{v}'"))?,
                    )
                }
                "strafe" => request.allow_strafe = flag(k, v)?,
                _ => return Err(format!("unknown moveto option '{k}'")),
            }
        }
        crate::ai::move_to(&mut self.world, id, request)?;
        Ok(())
    }

    /// `perception <Pawn> sight|hearing|damage|touch [<config property>=...]
    /// [enemies= neutrals= friendlies=]`.
    fn perception(&mut self, name: &str, sense: &str, args: &Args) -> Result<(), String> {
        use crate::perception::{
            AIPerceptionComponent, Affiliation, DamageConfig, HearingConfig, SightConfig,
            TouchConfig,
        };
        let id = self.find(name)?;
        if self.world.component::<AIControllerComponent>(id).is_none() {
            return Err(format!(
                "'{name}' has no AI controller (spawn it with ai=true)"
            ));
        }
        if self.world.component::<AIPerceptionComponent>(id).is_none() {
            self.world
                .add_component(id, AIPerceptionComponent::default());
        }
        // The affiliation keys, for the senses that have a filter.
        let mut affiliation = Affiliation::default();
        let mut rest = Vec::new();
        for &(k, v) in &args.pairs {
            match k {
                "enemies" => affiliation.enemies = flag(k, v)?,
                "neutrals" => affiliation.neutrals = flag(k, v)?,
                "friendlies" => affiliation.friendlies = flag(k, v)?,
                _ => rest.push((k, number(k, v)?)),
            }
        }
        let filtered = rest.len() != args.pairs.len();
        let unknown = |k: &str| Err(format!("perception {sense}: unknown setting '{k}'"));
        let p = self
            .world
            .component_mut::<AIPerceptionComponent>(id)
            .ok_or("no perception")?;
        match sense {
            "sight" => {
                let mut c = SightConfig {
                    affiliation,
                    ..SightConfig::default()
                };
                for (k, n) in rest {
                    match k {
                        "SightRadius" => c.sight_radius = n,
                        "LoseSightRadius" => c.lose_sight_radius = n,
                        "PeripheralVisionAngleDegrees" => c.peripheral_vision_angle = n,
                        "AutoSuccessRangeFromLastSeenLocation" => c.auto_success_range = n,
                        "MaxAge" => c.max_age = n,
                        _ => return unknown(k),
                    }
                }
                p.sight = Some(c);
            }
            "hearing" => {
                let mut c = HearingConfig {
                    affiliation,
                    ..HearingConfig::default()
                };
                for (k, n) in rest {
                    match k {
                        "HearingRange" => c.hearing_range = n,
                        "MaxAge" => c.max_age = n,
                        _ => return unknown(k),
                    }
                }
                p.hearing = Some(c);
            }
            "touch" => {
                let mut c = TouchConfig {
                    affiliation,
                    ..TouchConfig::default()
                };
                for (k, n) in rest {
                    match k {
                        "MaxAge" => c.max_age = n,
                        _ => return unknown(k),
                    }
                }
                p.touch = Some(c);
            }
            "damage" => {
                if filtered {
                    return Err(
                        "perception damage: the damage sense has no affiliation filter".into(),
                    );
                }
                let mut c = DamageConfig::default();
                for (k, n) in rest {
                    match k {
                        "MaxAge" => c.max_age = n,
                        _ => return unknown(k),
                    }
                }
                p.damage = Some(c);
            }
            _ => {
                return Err(format!(
                    "perception: expected sight, hearing, damage or touch, got '{sense}'"
                ))
            }
        }
        Ok(())
    }

    /// `team <Pawn> <id>`: the AI controller's team (`SetGenericTeamId`).
    fn team(&mut self, name: &str, team: &str) -> Result<(), String> {
        let id = self.find(name)?;
        let team = team
            .parse::<u8>()
            .map_err(|_| format!("team: expected 0 to 255, got '{team}'"))?;
        self.world
            .component_mut::<AIControllerComponent>(id)
            .ok_or_else(|| format!("'{name}' has no AI controller (spawn it with ai=true)"))?
            .team = crate::perception::TeamId(team);
        Ok(())
    }

    /// `reportdamage <Damaged> <Instigator> [amount=] [loc=] [hit=] [tag=]` and
    /// `reporttouch <Receiver> <Other> [loc=]`.
    fn report_sense_event(
        &mut self,
        command: &str,
        first: &str,
        second: &str,
        args: &Args,
    ) -> Result<(), String> {
        let (a, b) = (self.find(first)?, self.find(second)?);
        let mut amount = 1.0;
        let mut location = self.world.location(b);
        let mut tag = String::new();
        let damage = command == "reportdamage";
        for &(k, v) in &args.pairs {
            match k {
                "loc" => location = vec3(k, v)?,
                "amount" if damage => amount = number(k, v)?,
                // The hit location is recorded by Unreal but senses nothing more.
                "hit" if damage => {
                    vec3(k, v)?;
                }
                "tag" if damage => tag = v.to_string(),
                _ => return Err(format!("{command}: unknown option '{k}'")),
            }
        }
        if damage {
            crate::perception::report_damage_event(&mut self.world, a, b, amount, location, &tag);
        } else {
            crate::perception::report_touch_event(&mut self.world, a, b, location);
        }
        Ok(())
    }

    /// `noise <Instigator> [loc=] [loudness=] [range=] [tag=]`.
    fn noise(&mut self, name: &str, args: &Args) -> Result<(), String> {
        let id = self.find(name)?;
        let mut noise = crate::perception::NoiseEvent {
            location: self.world.location(id),
            loudness: 1.0,
            instigator: Some(id),
            max_range: 0.0,
            tag: String::new(),
        };
        for &(k, v) in &args.pairs {
            match k {
                "loc" => noise.location = vec3(k, v)?,
                "loudness" => noise.loudness = number(k, v)?,
                "range" => noise.max_range = number(k, v)?,
                "tag" => noise.tag = v.to_string(),
                _ => return Err(format!("unknown noise option '{k}'")),
            }
        }
        crate::perception::report_noise_event(&mut self.world, noise);
        Ok(())
    }

    /// A line inside `tree ... end`.
    fn tree_line(&mut self, line: &str) -> Result<Vec<String>, String> {
        if line.split('#').next().unwrap_or("").trim() != "end" {
            if let Some((_, _, lines)) = &mut self.tree_block {
                lines.push(line.to_string());
            }
            return Ok(Vec::new());
        }
        let Some((name, bb, lines)) = self.tree_block.take() else {
            return Ok(Vec::new());
        };
        let tree = crate::bt::BehaviorTree::parse(&name, bb, &lines, &self.world.ai)?;
        self.world.ai.add_tree(tree);
        Ok(Vec::new())
    }

    /// A line inside `class ... end` (see `crate::blueprint`): the class is
    /// defined at the `end` that closes it.
    fn class_line(&mut self, line: &str) -> Result<Vec<String>, String> {
        let Some((_, lines, depth)) = &mut self.class_block else {
            return Ok(Vec::new());
        };
        *depth += crate::blueprint::block_depth_change(line);
        if *depth > 0 {
            lines.push(line.to_string());
            return Ok(Vec::new());
        }
        let Some((header, lines, _)) = self.class_block.take() else {
            return Ok(Vec::new());
        };
        let world = &self.world;
        let class = crate::blueprint::ScriptClass::parse_with_types(
            &header,
            &lines,
            |parent| world.script_class(parent),
            &world.bp_types,
        )?;
        let name = class.name.clone();
        // Its models are read now, so SpawnActor (which reads no files) finds them.
        let read = |file: &str| read_file(self.allow_fs, self.base_dir.as_deref(), file);
        for (_, file) in class.defaults.iter().filter(|(k, _)| k == "model") {
            load_model(&mut self.world, &read, file)?;
        }
        self.world.register_script_class(class)?;
        self.share_scripts();
        Ok(vec![format!("class {name} defined")])
    }

    /// Gives the clients' worlds the server's script classes and types.
    fn share_scripts(&mut self) {
        if let Some(net) = &mut self.net {
            for i in 0..net.clients.len() {
                if let Some(client) = net.client_mut(i) {
                    self.world.share_scripts(client);
                }
            }
        }
    }

    /// A line inside `ability ... end`.
    fn ability_line(&mut self, line: &str) -> Result<Vec<String>, String> {
        if line.split('#').next().unwrap_or("").trim() != "end" {
            if let Some((_, _, lines)) = &mut self.ability_block {
                lines.push(line.to_string());
            }
            return Ok(Vec::new());
        }
        let Some((name, pairs, lines)) = self.ability_block.take() else {
            return Ok(Vec::new());
        };
        crate::gas_script::define_ability(&self.world, &mut self.gas, &name, &pairs, &lines)?;
        self.world.gas_abilities = self.gas.abilities.clone();
        Ok(Vec::new())
    }

    /// `blackboard <Name> [parent=<BB>] Key:type ...`.
    fn blackboard(&mut self, name: &str, keys: &[&str], args: &Args) -> Result<(), String> {
        let mut parent = None;
        for &(k, v) in &args.pairs {
            match k {
                "parent" => {
                    parent = Some(
                        self.world
                            .ai
                            .blackboard(v)
                            .ok_or_else(|| format!("no blackboard '{v}'"))?,
                    )
                }
                _ => return Err(format!("unknown blackboard option '{k}'")),
            }
        }
        let keys = crate::blackboard::BlackboardData::parse_keys(keys)?;
        let data = crate::blackboard::BlackboardData::new(name, parent.as_deref(), keys)?;
        self.world.ai.add_blackboard(data);
        Ok(())
    }

    /// `focus <Pawn> <Actor | x,y,z> [priority=]`, or with no target
    /// `clearfocus <Pawn> [priority=]`.
    fn focus(&mut self, name: &str, target: Option<&str>, args: &Args) -> Result<(), String> {
        let id = self.find(name)?;
        let mut priority = crate::ai::FocusPriority::Gameplay;
        for &(k, v) in &args.pairs {
            match k {
                "priority" => {
                    priority = crate::ai::FocusPriority::parse(v).ok_or_else(|| {
                        format!("priority: expected default, move or gameplay, got '{v}'")
                    })?
                }
                _ => return Err(format!("unknown focus option '{k}'")),
            }
        }
        match target {
            Some(t) => {
                let target = match vec3("focus", t) {
                    Ok(p) => crate::ai::FocusTarget::Point(p),
                    Err(_) => crate::ai::FocusTarget::Actor(self.find(t)?),
                };
                crate::ai::set_focus(&mut self.world, id, target, priority)
            }
            None => crate::ai::clear_focus(&mut self.world, id, priority),
        }
    }

    /// `spawn PhysicsConstraint`: an actor holding a joint, at `loc`/`rot`.
    fn spawn_constraint(&mut self, name: Option<&str>, args: &Args) -> Result<(), String> {
        let mut transform = Transform::IDENTITY;
        for &(k, v) in &args.pairs {
            transform_arg(&mut transform, k, v)?;
        }
        let mut joint = crate::constraints::PhysicsConstraintComponent::default();
        let (a1, a2) = crate::constraints::parse_settings(&mut joint, &args.pairs)?;
        let a1 = self.find(a1.ok_or("PhysicsConstraint: needs actor1=")?)?;
        let a2 = a2.map(|n| self.find(n)).transpose()?;
        joint.set_constrained(&self.world, transform, a1, a2);
        let id = self.world.spawn("Actor", transform, name)?;
        self.world.add_component(id, joint);
        Ok(())
    }

    fn input(&mut self, name: &str, args: &Args) -> Result<(), String> {
        let id = self.find(name)?;
        let mut walk = None;
        let mut jump = false;
        let mut crouch = None;
        let mut control = None;
        let (mut held_move, mut held_look) = (None, None);
        for &(k, v) in &args.pairs {
            match (k, v) {
                ("move", _) => held_move = Some(crate::input::axes(k, v)?),
                ("look", _) => held_look = Some(crate::input::axes(k, v)?),
                ("walk", _) => walk = Some(walk_input(k, v)?),
                ("crouch", "true") => crouch = Some(true),
                ("crouch", "false") => crouch = Some(false),
                ("crouch", _) => return Err(format!("crouch: expected true or false, got '{v}'")),
                ("jump", "true") => jump = true,
                ("jump", "false") => jump = false,
                ("jump", _) => return Err(format!("jump: expected true or false, got '{v}'")),
                ("control", _) => control = Some(vec3(k, v)?),
                _ => return Err(format!("unknown input option '{k}'")),
            }
        }
        if held_move.is_some() || held_look.is_some() || control.is_some() {
            if let Some(pc) = self.world.player_controller_of(id) {
                let c = self
                    .world
                    .behavior_mut::<crate::framework::PlayerController>(pc)
                    .ok_or("player controller is busy")?;
                if let Some(m) = held_move {
                    c.held_move = m;
                }
                if let Some(l) = held_look {
                    c.held_look = l;
                }
                if let Some(r) = control {
                    c.control_rotation = Rotator::new(r.x, r.y, r.z);
                }
            } else if held_move.is_some() || held_look.is_some() {
                return Err(format!(
                    "move, look: '{name}' has no player controller (spawn it with player=true)"
                ));
            }
        }
        let character = self
            .world
            .component_mut::<CharacterMovementComponent>(id)
            .ok_or_else(|| format!("'{name}' has no character movement (spawn it with walk=)"))?;
        if let Some(walk) = walk {
            character.walk_input = walk;
        }
        character.jump_pressed = jump;
        if let Some(crouch) = crouch {
            character.wants_to_crouch = crouch;
        }
        if let Some(r) = control {
            if !character.has_controller() {
                return Err(format!(
                    "control: '{name}' has no controller (spawn it with ai=true or player=true)"
                ));
            }
            character.control_rotation = Rotator::new(r.x, r.y, r.z);
        }
        Ok(())
    }

    fn move_actor(&mut self, name: &str, delta: &str, args: &Args) -> Result<Vec<String>, String> {
        let id = self.find(name)?;
        let delta = vec3("move", delta)?;
        let mut sweep = false;
        let mut turn = None;
        for &(k, v) in &args.pairs {
            match (k, v) {
                ("sweep", "true") => sweep = true,
                ("sweep", "false") => sweep = false,
                ("sweep", _) => return Err(format!("sweep: expected true or false, got '{v}'")),
                ("rot", _) => turn = Some(vec3(k, v)?),
                _ => return Err(format!("unknown move option '{k}'")),
            }
        }
        if let Some(turn) = turn {
            let mut transform = self.world.world_transform(id);
            let r = transform.rotation.rotator();
            transform.rotation =
                Rotator::new(r.pitch + turn.x, r.yaw + turn.y, r.roll + turn.z).quaternion();
            let hit = self
                .world
                .move_actor_turning(id, delta, transform.rotation, sweep);
            return Ok(self.report_move(id, hit));
        }
        let hit = if sweep {
            self.world.move_actor_leaving(id, delta)
        } else {
            self.world.move_actor(id, delta, false)
        };
        Ok(self.report_move(id, hit))
    }

    /// A blocked swept move raises a hit event, as `SetActorLocation` does
    /// (UE 5.8.4, `penetration.ues`), and is described.
    fn report_move(&mut self, id: crate::ActorId, hit: Option<crate::Hit>) -> Vec<String> {
        let Some(hit) = hit else {
            return Vec::new();
        };
        self.world.notify_hit(id, &hit);
        vec![self.describe(&hit)]
    }

    fn describe(&self, hit: &crate::Hit) -> String {
        format!(
            "Hit {} time={:.4} distance={:.3} location={} normal={}",
            self.world.actor_name(hit.actor),
            hit.time,
            hit.distance,
            fmt_vec(hit.location),
            fmt_vec(hit.normal)
        )
    }

    fn run(&mut self, frames: &str, args: &Args) -> Result<(), String> {
        let frames: u32 = frames
            .parse()
            .map_err(|_| format!("run: expected a frame count, got '{frames}'"))?;
        if frames > MAX_FRAMES_PER_RUN {
            return Err(format!(
                "run: at most {MAX_FRAMES_PER_RUN} frames per command"
            ));
        }
        let mut dt = 1.0 / 60.0;
        for &(k, v) in &args.pairs {
            match k {
                "dt" => dt = positive(k, v)?,
                _ => return Err(format!("unknown run option '{k}'")),
            }
        }
        for _ in 0..frames {
            match &mut self.net {
                Some(net) => net.step(&mut self.world, dt),
                None => self.world.tick(dt),
            }
            self.restart_if_asked();
            crate::gas::report_changes(&mut self.world);
            if self.frame_log.is_some() {
                let mut line = self.world.frame_json_since(self.events_logged);
                let paths = crate::ai::take_path_changes(&mut self.world);
                if !paths.is_empty() && line.ends_with('}') {
                    line.pop();
                    line.push_str(&paths_json(&paths));
                    line.push('}');
                }
                if let Some(net) = &mut self.net {
                    let worlds: Vec<String> = net
                        .clients
                        .iter_mut()
                        .enumerate()
                        .map(|(i, c)| {
                            let frame = c.world.frame_json_since(c.events_logged);
                            c.events_logged = c.world.events.len();
                            format!("\"client{}\":{frame}", i + 1)
                        })
                        .collect();
                    if line.ends_with('}') {
                        line.pop();
                        line.push_str(&format!(",\"worlds\":{{{}}}}}", worlds.join(",")));
                    }
                }
                self.events_logged = self.world.events.len();
                if let Some(log) = &mut self.frame_log {
                    log.push(line);
                }
            }
        }
        Ok(())
    }

    fn trace(&self, from: &str, to: &str, args: &Args) -> Result<String, String> {
        let (start, end) = (vec3("trace", from)?, vec3("trace", to)?);
        let mut radius = 0.0;
        for &(k, v) in &args.pairs {
            match k {
                "radius" => radius = positive(k, v)?,
                _ => return Err(format!("unknown trace option '{k}'")),
            }
        }
        Ok(match self.world.sweep_sphere(start, end, radius, &[]) {
            Some(hit) => self.describe(&hit),
            None => "NoHit".to_string(),
        })
    }
}

/// `spawn <Class> [Name] key=value ...` on a world: the actor with the shape,
/// movement, body and properties the pairs give (see the script reference).
/// `read` reads the files `mesh=` and `model=` name.
pub(crate) fn spawn_actor(
    world: &mut World,
    class: &str,
    name: Option<&str>,
    pairs: &[(&str, &str)],
    read: &crate::model::ReadFile,
) -> Result<crate::ActorId, String> {
    let mut transform = Transform::IDENTITY;
    let mut model_file: Option<&str> = None;
    let mut model_relative = Transform::IDENTITY;
    let mut shape: Option<ShapeComponent> = None;
    let mut response = None;
    let mut movement: Option<ProjectileMovementComponent> = None;
    let mut character: Option<Vector> = None;
    let mut life_span = 0.0;
    let mut physics = false;
    let mut ai = false;
    let mut team = None;
    let mut player = false;
    let mut anim = false;
    let mut root_motion_mode = None;
    let mut damageable = true;
    let mut object = None;
    let mut channel_responses = Vec::new();
    let mut spin: Option<Vector> = None;
    // Rigid-body settings, applied once the body exists: (key, value).
    let mut body: Vec<(&str, f64, Option<Vector>)> = Vec::new();
    let mut projectile_only = false;
    let mut tags = Vec::new();
    let mut tick_group = None;
    let mut props = Vec::new();
    let mut net_pairs = Vec::new();
    let (mut dynamic_obstacle, mut obstacle_area) = (false, None);
    let mut set_shape = |s: ShapeComponent| match shape.replace(s) {
        Some(_) => Err("give only one of radius, box and capsule".to_string()),
        None => Ok(()),
    };
    for &(k, v) in pairs {
        if transform_arg(&mut transform, k, v)? {
            continue;
        }
        if k == "model" {
            model_file = Some(v);
            continue;
        }
        if let Some(part) = k.strip_prefix("model") {
            if transform_arg(&mut model_relative, part, v)? {
                continue;
            }
        }
        let s = if k == "mesh" {
            Some(mesh_from_obj(read, v)?)
        } else {
            shape_arg(k, v)?
        };
        if let Some(s) = s {
            set_shape(s)?;
            continue;
        }
        match k {
            "collision" => response = Some(collision_arg(v)?),
            "spin" => spin = Some(vec3(k, v)?),
            "vel" => moving(&mut movement).velocity = vec3(k, v)?,
            "gravity" => {
                projectile_only = true;
                moving(&mut movement).gravity_scale = number(k, v)?;
            }
            "physics" => {
                physics = match v {
                    "true" => true,
                    "false" => false,
                    _ => return Err(format!("physics: expected true or false, got '{v}'")),
                }
            }
            "angvel" => body.push((k, 0.0, Some(vec3(k, v)?))),
            "mass" | "damping" | "angdamping" => {
                let n = number(k, v)?;
                if n < 0.0 || (k == "mass" && n == 0.0) {
                    return Err(format!("{k}: must be positive"));
                }
                body.push((k, n, None));
            }
            "hitevents" => body.push((k, f64::from(u8::from(flag(k, v)?)), None)),
            "friction" | "restitution" => {
                let n = number(k, v)?;
                if n < 0.0 {
                    return Err(format!("{k}: must not be negative"));
                }
                body.push((k, n, None));
            }
            "bounce" => {
                projectile_only = true;
                let b = number(k, v)?;
                if !(0.0..=1.0).contains(&b) {
                    return Err("bounce: must be between 0 and 1".into());
                }
                let m = moving(&mut movement);
                m.should_bounce = true;
                m.bounciness = b;
            }
            "walk" => character = Some(walk_input(k, v)?),
            "ai" => ai = flag(k, v)?,
            "team" => {
                team = Some(crate::perception::TeamId(
                    v.parse::<u8>()
                        .map_err(|_| format!("team: expected 0 to 255, got '{v}'"))?,
                ))
            }
            "player" => player = flag(k, v)?,
            "anim" => anim = flag(k, v)?,
            "RootMotionMode" => {
                root_motion_mode = Some(
                    crate::anim::RootMotionMode::parse(v)
                        .ok_or_else(|| format!("RootMotionMode: unknown mode '{v}'"))?,
                )
            }
            "bCanBeDamaged" => damageable = flag(k, v)?,
            "respond" => channel_responses = crate::collision::Channel::parse_responses(v)?,
            "object" => {
                object = Some(
                    crate::gameplay::ObjectType::parse(v)
                        .ok_or_else(|| format!("object: unknown object type '{v}'"))?,
                )
            }
            "lifespan" => {
                life_span = number(k, v)?;
                if life_span < 0.0 {
                    return Err("lifespan: must not be negative".into());
                }
            }
            "tag" => tags.push(v.to_string()),
            "bDynamicObstacle" => dynamic_obstacle = flag(k, v)?,
            "AreaClassOverride" => obstacle_area = Some(v),
            _ if crate::net::is_net_key(k) => net_pairs.push((k, v)),
            "tickgroup" => {
                tick_group = Some(
                    crate::TickGroup::parse(v)
                        .ok_or_else(|| format!("tickgroup: unknown tick group '{v}'"))?,
                )
            }
            _ => props.push((k, Value::parse(v))),
        }
    }
    if model_file.is_none() && model_relative != Transform::IDENTITY {
        return Err("modelloc, modelrot and modelscale: need model=".into());
    }
    let model = match model_file {
        Some(file) => Some((file, load_model(world, read, file)?)),
        None => None,
    };
    // An actor whose only shape is its model collides with the model's triangles,
    // or with a basic shape's simple collision, which may move.
    let model_collides = model.is_some() && shape.is_none();
    let basic = model
        .as_ref()
        .and_then(|(file, _)| file.strip_prefix(crate::model::BASIC_SHAPES));
    if let (Some(name), true) = (basic, model_collides) {
        let collision = crate::model::Model::basic_collision(name, model_relative.scale)
            .ok_or_else(|| format!("model: no collision for basic shape {name}"))?;
        let mut s = ShapeComponent::new(collision);
        s.relative = Transform {
            scale: Vector::ONE,
            ..model_relative
        };
        shape = Some(s);
    } else if let (Some((_, m)), true) = (&model, model_collides) {
        let moving = physics || character.is_some() || movement.is_some() || spin.is_some();
        if moving {
            return Err(format!(
                "model: a moving actor needs a shape of its own (radius=, box=, capsule=); {MESH_STATIC}"
            ));
        }
        let mut s = ShapeComponent::new(Shape::Mesh(std::sync::Arc::new(m.trimesh()?)));
        s.relative = model_relative;
        shape = Some(s);
    }
    if character.is_some() {
        if movement.is_some() {
            return Err("walk: cannot be combined with vel, gravity or bounce".into());
        }
        if shape.is_none() || response != Some(CollisionResponse::Block) {
            return Err("walk: needs a shape with collision=block".into());
        }
    }
    if shape
        .as_ref()
        .is_some_and(|s| matches!(s.shape, Shape::Mesh(_)))
        && (physics || character.is_some() || movement.is_some() || spin.is_some())
    {
        return Err(MESH_STATIC.into());
    }
    if ai && character.is_none() {
        return Err("ai: needs a character (walk=)".into());
    }
    if (anim || root_motion_mode.is_some()) && character.is_none() {
        return Err("anim: needs a character (walk=)".into());
    }
    if root_motion_mode.is_some() && !anim {
        return Err("RootMotionMode: needs anim=true".into());
    }
    if player && (ai || character.is_none()) {
        return Err("player: needs a character (walk=) without ai=".into());
    }
    if physics {
        if projectile_only || character.is_some() {
            return Err("physics: cannot be combined with gravity, bounce or walk".into());
        }
        // With no shape, its shapes are the blocking ones added to it.
        if shape.is_some() && response != Some(CollisionResponse::Block) {
            return Err("physics: needs a shape with collision=block".into());
        }
    } else if !body.is_empty() {
        return Err(format!("{}: needs physics=true", body[0].0));
    }
    if response.is_some() && shape.is_none() {
        return Err("collision: needs a shape (radius, box or capsule)".into());
    }
    if object.is_some() && shape.is_none() {
        return Err("object: needs a shape (radius, box or capsule)".into());
    }
    let mass = shape
        .as_ref()
        .map_or(1.0, |s| RigidBodyComponent::mass_of(&s.shape));
    // Play begins once its components, its class's and its construction
    // script are in place (as `SpawnActorDeferred` and `FinishSpawning`).
    world.defer_begin_play += 1;
    let spawned = world.spawn(class, transform, name);
    world.defer_begin_play -= 1;
    let id = spawned?;
    // The shape goes first so a movement component finds it when it ticks.
    if let Some(shape) = shape {
        let mut shape = shape.with_response(response.unwrap_or(CollisionResponse::Overlap));
        shape.object_type = object;
        shape.channel_responses = channel_responses;
        world.add_component(id, shape);
    }
    if physics {
        let mut rigid = RigidBodyComponent::new(mass);
        rigid.mass_from_shapes = !body.iter().any(|&(k, _, _)| k == "mass");
        rigid.velocity = movement.take().map_or(Vector::ZERO, |m| m.velocity);
        for &(k, n, vector) in &body {
            match k {
                "angvel" => rigid.angular_velocity = vector.unwrap_or(Vector::ZERO),
                "mass" => rigid.mass = n,
                "friction" => rigid.friction = n,
                "restitution" => rigid.restitution = n,
                "damping" => rigid.linear_damping = n,
                "hitevents" => rigid.notify_hits = n != 0.0,
                _ => rigid.angular_damping = n,
            }
        }
        world.add_component(id, rigid);
    }
    if let Some(rate) = spin {
        world.add_component(id, RotatingMovementComponent::new(rate));
    }
    if let Some(movement) = movement {
        world.add_component(id, movement);
    }
    if let Some(walk_input) = character {
        let mut movement = CharacterMovementComponent::default();
        movement.walk_input = walk_input;
        movement.controlled = ai || player;
        world.add_component(id, movement);
        if anim {
            let mut instance = crate::anim::AnimInstanceComponent::default();
            if let Some(mode) = root_motion_mode {
                instance.root_motion_mode = mode;
            }
            world.add_component(id, instance);
        }
        if player {
            // A player controller possesses it, ahead of its movement each frame.
            let pc = world.spawn("PlayerController", Transform::IDENTITY, None)?;
            if let Some(actor) = world.actor_mut(pc) {
                actor.transient = true;
            }
            crate::framework::possess_quietly(world, pc, id);
        }
        if ai {
            crate::ai::possess(world, id)?;
        }
    }
    if let Some((file, m)) = model {
        let mut c = crate::model::ModelComponent::new(file, m, model_relative);
        c.collides = model_collides;
        world.add_component(id, c);
    }
    if let Some(team) = team {
        world.add_component(id, crate::perception::TeamAgentComponent { team });
    }
    if let Err(e) = crate::nav_areas::obstacle_props(world, id, dynamic_obstacle, obstacle_area) {
        world.destroy(id);
        return Err(e);
    }
    if let Some(actor) = world.actor_mut(id) {
        actor.life_span = life_span;
        actor.can_be_damaged = damageable;
        actor.tags = tags;
        if let Some(group) = tick_group {
            actor.tick_group = group;
        }
    }
    if let Err(e) = crate::net::configure(world, id, &net_pairs) {
        world.destroy(id);
        return Err(e);
    }
    for (k, v) in props {
        if !world.set_property(id, k, &v) && !world.set_component_property(id, k, &v) {
            world.destroy(id);
            return Err(format!(
                "class '{class}' has no property '{k}' accepting '{v:?}'"
            ));
        }
    }
    if let Err(e) = add_class_components(world, id, class) {
        world.destroy(id);
        return Err(e);
    }
    // The construction script, with every component in place.
    world.with_behavior_as::<crate::blueprint::ScriptBehavior, _>(id, |b, w| {
        b.event(id, w, "ConstructionScript", Vec::new())
    });
    world.finish_spawning(id);
    Ok(id)
}

/// Adds the components a script class declares (`component <Name> ...`).
fn add_class_components(world: &mut World, id: crate::ActorId, class: &str) -> Result<(), String> {
    let Some(def) = world.script_class(class) else {
        return Ok(());
    };
    for (name, pairs) in &def.components {
        let fail = |e: String| format!("{class} component {name}: {e}");
        let get = |key: &str| {
            pairs
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.as_str())
        };
        if let Some(system) = get("particles") {
            let mut at = Vector::ZERO;
            for (k, v) in pairs {
                match k.as_str() {
                    "particles" => {}
                    "loc" => at = vec3(k, v).map_err(fail)?,
                    _ => return Err(fail(format!("unknown particles option '{k}'"))),
                }
            }
            world
                .particles
                .spawn(system, at, Rotator::ZERO, Some(id))
                .map_err(fail)?;
            continue;
        }
        if let Some(skeleton) = get("skeleton") {
            let actor = world.actor_name(id);
            let rest: Vec<(&str, &str)> = pairs
                .iter()
                .filter(|(k, _)| k != "skeleton")
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            crate::skeleton::command(world, "skelmesh", &[actor.as_str(), skeleton], &rest)
                .map_err(fail)?;
            continue;
        }
        let mut relative = Transform::IDENTITY;
        let mut shape = None;
        let mut response = CollisionResponse::Overlap;
        let mut parent = String::new();
        for (k, v) in pairs {
            if transform_arg(&mut relative, k, v).map_err(fail)? {
                continue;
            }
            if let Some(s) = shape_arg(k, v).map_err(fail)? {
                shape = Some(s);
                continue;
            }
            match k.as_str() {
                "collision" => response = collision_arg(v).map_err(fail)?,
                "parent" => parent = v.clone(),
                _ => return Err(fail(format!("unknown component option '{k}'"))),
            }
        }
        let shape = shape.ok_or_else(|| fail("needs radius, box or capsule".into()))?;
        if !parent.is_empty()
            && !world
                .shape_names(id)
                .iter()
                .any(|n| n.eq_ignore_ascii_case(&parent))
        {
            return Err(fail(format!("no component '{parent}' to attach to")));
        }
        let mut shape = shape.with_response(response).with_relative(relative);
        shape.name = name.clone();
        shape.attach_parent = parent;
        world.add_component(id, shape);
    }
    Ok(())
}

/// A file's bytes, relative to `base_dir`, where file access is allowed.
pub(crate) fn read_file(
    allow_fs: bool,
    base_dir: Option<&std::path::Path>,
    file: &str,
) -> Result<Vec<u8>, String> {
    if !allow_fs {
        return Err("file access is disabled in this session".to_string());
    }
    let path = match base_dir {
        Some(dir) => dir.join(file),
        None => std::path::PathBuf::from(file),
    };
    std::fs::read(&path).map_err(|e| format!("cannot read '{}': {e}", path.display()))
}

/// `mesh=<file.obj>`: the OBJ's points as they are written, as a static
/// triangle mesh.
fn mesh_from_obj(read: &crate::model::ReadFile, file: &str) -> Result<ShapeComponent, String> {
    let bytes = read(file).map_err(|e| format!("mesh: {e}"))?;
    let text = String::from_utf8(bytes).map_err(|_| format!("mesh: {file}: not UTF-8 text"))?;
    let mesh = TriMesh::from_obj(&text).map_err(|e| format!("mesh: {file}: {e}"))?;
    Ok(ShapeComponent::new(Shape::Mesh(std::sync::Arc::new(mesh))))
}

/// `model=<file>`: the model read before in this world, else read now.
pub(crate) fn load_model(
    world: &mut World,
    read: &crate::model::ReadFile,
    file: &str,
) -> Result<std::sync::Arc<crate::model::Model>, String> {
    if let Some(m) = world.models.get(file) {
        return Ok(m.clone());
    }
    let m = std::sync::Arc::new(
        crate::model::Model::load(file, read).map_err(|e| format!("model: {e}"))?,
    );
    world.models.insert(file.to_string(), m.clone());
    Ok(m)
}
