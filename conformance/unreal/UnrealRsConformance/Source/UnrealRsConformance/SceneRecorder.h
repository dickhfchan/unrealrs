#pragma once

#include "CoreMinimal.h"
#include "GameFramework/Actor.h"
#include "SceneRecorder.generated.h"

class ACharacter;
class AConformanceAIController;

/**
 * Replays an unrealrs scene script (.ues) in a real Unreal world and writes
 * every actor's pose after each frame, in the JSONL format `unrealrs compare` reads.
 *
 * Command line:
 *   -UnrealRsScene=<scene.ues>  the script to replay
 *   -UnrealRsOut=<out.jsonl>    where to write the recording
 * Run with -benchmark -fps=60 so every frame has the script's 1/60 s step.
 *
 * Supported script subset: set kill_z/gravity_z; spawn Actor/StaticMeshActor
 * with box=, capsule= or radius=, collision=, lifespan=, and projectile vel=,
 * gravity=, bounce=, rotating movement spin= (deg/s); rigid bodies with physics=true and vel=, angvel= (deg/s), mass= (kg),
 * friction=, restitution=, damping=, angdamping=; spawn Pawn with capsule= collision=block walk= and character movement
 * properties by their Unreal names (MaxAcceleration=2048, Velocity=600,0,0, ...); attach;
 * add <Actor> <Name> <shape> [loc= rot= scale= collision= parent=], recorded as "Actor.Name";
 * spawn PhysicsVolume <Name> box= with APhysicsVolume properties by their Unreal names
 * (bWaterVolume=true, FluidFriction=, TerminalVelocity=, Priority=), its brush's collision
 * given as one box (see SpawnVolume);
 * spawn StaticMeshActor <Name> mesh=<asset path> (recorder only); export, which writes the
 * world as a scene script to -UnrealRsExport=<out.ues> (see LevelExporter.h). With
 * -UnrealRsExport and no -UnrealRsScene, the loaded map is exported and the run ends;
 * input walk=x,y[,z]/jump=/crouch=; run <frames>; navigation: navmesh min= max= [ARecastNavMesh
 * properties], ai=true on a character (an AAIController possesses it), moveto <Pawn>
 * <x,y,z>|<Actor> [acceptance= overlap= pathfinding= partial= project= strafe=] and stopmove <Pawn>
 * (see README). Paths are recorded as "paths" when they change, and move requests and
 * results as MoveRequest/MoveCompleted events. Each frame also lists the
 * BeginOverlap, EndOverlap and Hit events of the scene's actors that fired
 * since the previous one, as "events": ["BeginOverlap A B", ...]. gamemode, PlayerStart, trace and dump are
 * skipped. Anything else stops the run with an error.
 *
 * The recorder ticks in TG_PrePhysics ahead of every character's movement
 * component. Each tick it first records the pose left by the previous frame,
 * then applies this frame's input, so frame N in the output is the world after
 * N ticks, as in `unrealrs run --frames`.
 */
UCLASS()
class ASceneRecorder : public AActor
{
	GENERATED_BODY()

public:
	ASceneRecorder();

	virtual void BeginPlay() override;
	virtual void Tick(float DeltaSeconds) override;

	/** Records an actor spawned outside the script (a player's pawn) under Name (SceneRecorderFramework.cpp). */
	void AddFrameworkActor(const FString& Name, AActor* Actor);
	/** The script name of a recorded actor, or empty. */
	FString ScriptNameOf(const AActor* Actor) const;

private:
	/** Game framework commands (SceneRecorderFramework.cpp); sets bHandled if Tokens is one. */
	bool FrameworkCommand(const TArray<FString>& Tokens, bool& bHandled);
	/** Adds the framework probes' events of the frame being recorded to PendingEvents. */
	void CollectFrameworkEvents();
	/** GFrameCounter of each recorded frame. */
	TMap<int64, uint64> FrameCounters;

	struct FWalker
	{
		TWeakObjectPtr<ACharacter> Character;
		FVector WalkInput = FVector::ZeroVector;
		bool bJump = false;
		bool bCrouch = false;
		int32 LastMode = -1;
	};

	UFUNCTION()
	void OnBeginOverlap(AActor* Overlapped, AActor* Other);
	UFUNCTION()
	void OnEndOverlap(AActor* Overlapped, AActor* Other);
	UFUNCTION()
	void OnHit(AActor* Self, AActor* Other, FVector NormalImpulse, const FHitResult& Hit);
	void AddEvent(const TCHAR* Kind, const AActor* A, const AActor* B);
	/** Logs characters' and simulated bodies' velocities (LogUnrealRsMotion). */
	void LogMotion();

	/** Runs commands until the next `run`. Returns false at the end of the script. */
	bool RunCommandsUntilFrames();
	bool RunCommand(const FString& Line);
	bool Spawn(const TArray<FString>& Tokens);
	static bool SetMovementProperty(class UCharacterMovementComponent* Movement, const FString& Key,
		const FString& Value);
	bool Input(const TArray<FString>& Tokens);
	/** A PhysicsVolume with a box for its brush (`spawn PhysicsVolume <Name> box= ...`). */
	class APhysicsVolume* SpawnVolume(const FString& Name, const FTransform& Transform, const FVector& Box,
		const TArray<TPair<FString, FString>>& Props);
	bool Set(const TArray<FString>& Tokens);
	bool Attach(const TArray<FString>& Tokens);
	bool Add(const TArray<FString>& Tokens);
	/** Settings for a simulated body, applied when it starts simulating. */
	struct FBodySettings
	{
		bool bHasVelocity = false, bHasAngVel = false, bHasMass = false, bHasFriction = false,
			bHasRestitution = false, bHasDamping = false, bHasAngDamping = false;
		FVector Velocity = FVector::ZeroVector, AngVel = FVector::ZeroVector;
		double Mass = 0.0, Friction = 0.0, Restitution = 0.0, Damping = 0.0, AngDamping = 0.0;
	};
	/** Starts `Body` simulating with `Settings`, and logs its mass properties. */
	void StartBody(const FString& Name, class UPrimitiveComponent* Body, const FBodySettings& Settings);
	/** Starts the bodies spawned so far: compound ones once their shapes are all added. */
	void StartPendingBodies();
	bool NavMesh(const TArray<FString>& Tokens);
	bool MoveTo(const TArray<FString>& Tokens);
	bool StopMove(const TArray<FString>& Tokens);
	/** While a `navmesh` is building: true once it is ready (the scene may go on). */
	bool UpdateNavBuild();
	/** Writes the built navmesh's polygons next to the recording, as <out>.nav;
	 * with bAppend (`navdump`), adds them after a `# frame <n>` line. */
	void DumpNavMesh(bool bAppend);
	AActor* FindActor(const FString& Name) const;
	/** Whether a `spawn` line makes a static triangle mesh (`mesh=<file.obj>` or `tris=`). */
	static bool IsTriangleMeshSpawn(const TArray<FString>& Tokens);
	/** `spawn Actor <Name> mesh=<file.obj>|tris=...`: a procedural mesh with collision (SceneRecorderMesh.cpp). */
	bool SpawnTriangleMesh(const TArray<FString>& Tokens);
	/** Navigation areas, filters, modifiers and links (SceneRecorderNav.cpp): `navarea`, `navfilter`. */
	bool NavDefinition(const TArray<FString>& Tokens);
	/** `spawn NavModifierVolume|NavLinkProxy <Name> ...`. */
	bool SpawnNavActor(const FString& Class, const FString& Name, const TArray<FString>& Tokens);
	/** bDynamicObstacle= / AreaClassOverride= on a spawned shape. */
	bool ApplyNavShape(class UPrimitiveComponent* Shape, const TArray<TPair<FString, FString>>& Props);
	/** A scene's area or filter class by its script name (nullptr if none). */
	UClass* FindNavArea(const FString& Name) const;
	UClass* FindNavFilter(const FString& Name) const;
	/** " area <Name>" for a polygon not of the default area, for the navmesh dump. */
	FString NavPolySuffix(const class ARecastNavMesh* NavMesh, uint64 PolyRef) const;
	/** The off-mesh links of the navmesh, as dump lines. */
	void DumpNavLinks(const class ARecastNavMesh* NavMesh, TArray<FString>& Out) const;
	/** `spawn PhysicsConstraint <Name> ...` (SceneRecorderJoints.cpp). */
	bool SpawnConstraint(const FString& Name, const TArray<FString>& Tokens);
	/** Adds a ConstraintBroken event for each joint broken since the last frame. */
	void PollConstraints();

	/** `damage`, `pointdamage` and `radialdamage` (SceneRecorderDamage.cpp). */
	bool Damage(const TArray<FString>& Tokens);
	/** Records the actor's OnTakeAnyDamage, OnTakePointDamage and OnTakeRadialDamage. */
	void BindDamage(AActor* Actor);
	/** The controller of a character spawned with ai=true or player=true. */
	class AController* ControllerOf(const FString& Name) const;
	/** The player controller of local player Index, made if need be. */
	class APlayerController* PlayerControllerFor(int32 Index);
	/** object=: sets the shape's object type by name. */
	static bool SetObjectType(class UPrimitiveComponent* Shape, const FString& Name);
	/** `move <Name> dx,dy,dz [rot=] [sweep=true]` (SceneRecorderMove.cpp). */
	bool MoveActor(AActor* Actor, const TArray<FString>& Tokens);
	/** `impulse` and `radialimpulse` on a character's movement or a body. */
	bool Impulse(const TArray<FString>& Tokens);
	/** Logs each controlled character's control rotation (LogUnrealRsMotion). */
	void LogControllers();
	/** Input and cameras (SceneRecorderInput.cpp): pawn flags on spawn, `input ... move= look=`
	 * held each frame for a player=true character, `camera <Actor> [Name] ...`, and the
	 * players' views logged each frame. */
	/** Projectile settings on spawn (SceneRecorderProjectile.cpp): a key naming a
	 * UProjectileMovementComponent bool or float property exactly, set by reflection. */
	static bool IsProjectileProperty(const FString& Key);
	static bool SetProjectileProperty(class UProjectileMovementComponent* Movement, const FString& Key,
		const FString& Value);
	static bool IsPawnProperty(const FString& Key);
	static bool SetPawnProperty(class APawn* Pawn, const FString& Key, const FString& Value);
	bool HoldInput(const FString& Name, const FString& Key, const FString& Value);
	void ApplyHeldInput(const FString& Name, ACharacter* Character);
	bool Camera(const TArray<FString>& Tokens);
	void LogViews();
	struct FHeldInput
	{
		FVector2D Move = FVector2D::ZeroVector;
		FVector2D Look = FVector2D::ZeroVector;
	};
	TMap<FString, FHeldInput> HeldInputs;
	UFUNCTION()
	void OnTakeAnyDamage(AActor* DamagedActor, float Damage, const class UDamageType* DamageType,
		class AController* InstigatedBy, AActor* DamageCauser);
	UFUNCTION()
	void OnTakePointDamage(AActor* DamagedActor, float Damage, class AController* InstigatedBy, FVector HitLocation,
		class UPrimitiveComponent* FHitComponent, FName BoneName, FVector ShotFromDirection,
		const class UDamageType* DamageType, AActor* DamageCauser);
	UFUNCTION()
	void OnTakeRadialDamage(AActor* DamagedActor, float Damage, const class UDamageType* DamageType, FVector Origin,
		const FHitResult& HitInfo, class AController* InstigatedBy, AActor* DamageCauser);

	/** Writes the world as a scene script to ExportPath (`export`, or -UnrealRsExport with no scene). */
	bool ExportWorld();
	void RecordFrame();
	void Finish();
	void Fail(const FString& Message);

	TArray<FString> Lines;
	int32 NextLine = 0;
	int32 FramesLeft = 0;
	int64 Frame = 0;
	double Time = 0.0;
	bool bDone = false;
	FString OutPath;
	FString ExportPath;

	/** Scene actors in spawn order, by script name. */
	TArray<TPair<FString, TWeakObjectPtr<AActor>>> Actors;
	TMap<FString, FWalker> Walkers;
	/** Shape components added with `add`, by "Actor.Name", recorded after the actors. */
	TMap<FString, TWeakObjectPtr<USceneComponent>> Components;
	TArray<FString> ComponentOrder;
	/** Compound bodies (`spawn Actor <Name> physics=true` with no shape) waiting for their shapes. */
	TArray<TTuple<FString, TWeakObjectPtr<class UPrimitiveComponent>, FBodySettings>> PendingBodies;
	// Each joint with the bodies it holds, so one holding a body that only
	// starts simulating at `run` (a body of added shapes, rebuilt then) can
	// be bound again once it does.
	TArray<TTuple<TWeakObjectPtr<class UPhysicsConstraintComponent>, TWeakObjectPtr<class UPrimitiveComponent>,
		TWeakObjectPtr<class UPrimitiveComponent>>> JointBodies;
	TArray<FString> Recording;
	/** Joints spawned with `spawn PhysicsConstraint`, and those seen broken. */
	TArray<TPair<FString, TWeakObjectPtr<class UPhysicsConstraintComponent>>> Joints;
	TSet<FString> BrokenJoints;
	/** Events since the last recorded frame. */
	TArray<FString> PendingEvents;

	/** AI controllers of characters spawned with ai=true, by the character's name. */
	TMap<FString, TWeakObjectPtr<AConformanceAIController>> AIs;
	/** Player controllers of characters spawned with player=true, by the character's name. */
	TMap<FString, TWeakObjectPtr<class APlayerController>> Players;
	/** The path each AI last followed, as recorded, to record only changes. */
	TMap<FString, TArray<FVector>> LastPaths;
	/** A `navmesh` command's settings, applied to the navmesh once it exists. */
	TArray<TPair<FString, FString>> NavSettings;
	bool bNavPending = false;
	/** Movement components stopped while the navmesh builds. */
	TArray<TWeakObjectPtr<class UMovementComponent>> FrozenMovements;
	bool bNavConfigured = false;
	/** Whether a navmesh build was in progress at the last recorded frame. */
	bool bNavBuilding = false;
	int32 NavWaitTicks = 0;
	/** moveto/stopmove lines given before the navmesh was built, run once it is. */
	TArray<FString> DeferredLines;
	/** Area and filter classes defined by the scene, by script name. */
	TMap<FString, UClass*> NavAreas;
	TMap<FString, UClass*> NavFilters;

	/** Animation (SceneRecorderAnim.cpp): animseq, animkey, animnotify, montage, section,
	 * playmontage, stopmontage, jumpsection, nextsection, montagerate and rootmotion;
	 * bHandled is set for those commands. */
	bool AnimCommand(const TArray<FString>& Tokens, bool& bHandled);
	/** anim= and RootMotionMode= on a spawned character. */
	static bool IsAnimSpawnKey(const FString& Key);
	bool SetupAnim(const FString& Name, ACharacter* Character, const TArray<TPair<FString, FString>>& Props);
	/** Logs the montages playing and the root motion sources (LogUnrealRsAnim). */
	void PollAnim();

	/** focus, clearfocus, perception, noise, blackboard, tree, runtree and bbset
	 * (SceneRecorderAI.cpp); bHandled is set for those commands. */
	bool AICommand(const FString& Line, const TArray<FString>& Tokens, bool& bHandled);
	/** Adds the AI events since the last frame (behaviour trees' active nodes). */
	void PollAI();
	/** attributeset, effect, ability ... end and gas (SceneRecorderGAS.cpp); bHandled is set for those. */
	bool GASCommand(const FString& Line, const TArray<FString>& Tokens, bool& bHandled);
	/** Adds Attr and GASTags events for the attributes and tags that changed since the last frame. */
	void PollGAS();
	/** Objects the AI commands made (perception listeners, trees, blackboards), kept alive. */
	UPROPERTY()
	TArray<TObjectPtr<UObject>> AIObjects;
};
