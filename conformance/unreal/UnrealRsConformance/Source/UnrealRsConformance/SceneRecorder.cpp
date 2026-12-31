#include "SceneRecorder.h"

#include "AIController.h"
#include "Components/BoxComponent.h"
#include "CompoundBodyComponent.h"
#include "ConformanceAIController.h"
#include "ConformanceNavigationSystem.h"
#include "NavMesh/RecastNavMesh.h"
#include "NavigationPath.h"
#include "Navigation/PathFollowingComponent.h"
#include "Components/CapsuleComponent.h"
#include "Components/SphereComponent.h"
#include "Components/StaticMeshComponent.h"
#include "Engine/StaticMesh.h"
#include "Engine/StaticMeshActor.h"
#include "LevelExporter.h"
#include "Engine/CollisionProfile.h"
#include "Engine/World.h"
#include "GameFramework/Character.h"
#include "GameFramework/CharacterMovementComponent.h"
#include "Components/BrushComponent.h"
#include "GameFramework/PhysicsVolume.h"
#include "GameFramework/ProjectileMovementComponent.h"
#include "PhysicsEngine/BodySetup.h"
#include "GameFramework/RotatingMovementComponent.h"
#include "GameFramework/PlayerController.h"
#include "ConformanceTeam.h"
#include "GameFramework/WorldSettings.h"
#include "HAL/PlatformMisc.h"
#include "Misc/CommandLine.h"
#include "HAL/FileManager.h"
#include "Misc/FileHelper.h"
#include "Misc/Parse.h"
#include "PhysicalMaterials/PhysicalMaterial.h"
#include "PhysicsEngine/PhysicsConstraintComponent.h"

DEFINE_LOG_CATEGORY_STATIC(LogUnrealRs, Log, All);
// Per-frame velocities of characters and simulated bodies, and characters' hits,
// in scenes that have both (kept out of LogUnrealRs, which record.sh prints).
DEFINE_LOG_CATEGORY_STATIC(LogUnrealRsMotion, Log, All);

namespace
{
	bool ParseNumber(const FString& Text, double& Out)
	{
		if (!FCString::IsNumeric(*Text))
		{
			return false;
		}
		Out = FCString::Atod(*Text);
		return true;
	}

	/** Parses "a,b" or "a,b,c" into Out (missing components stay zero). */
	bool ParseNumbers(const FString& Text, int32 Count, FVector& Out)
	{
		TArray<FString> Parts;
		Text.ParseIntoArray(Parts, TEXT(","), false);
		if (Parts.Num() != Count)
		{
			return false;
		}
		Out = FVector::ZeroVector;
		for (int32 i = 0; i < Count; ++i)
		{
			double V;
			if (!ParseNumber(Parts[i], V))
			{
				return false;
			}
			Out[i] = V;
		}
		return true;
	}

	/** Splits "key=value" arguments; returns false for a bare word. */
	bool SplitPair(const FString& Token, FString& Key, FString& Value)
	{
		return Token.Split(TEXT("="), &Key, &Value);
	}

	FString Num(double V)
	{
		// Enough digits for a 0.01 cm tolerance, without float noise in the file.
		FString S = FString::Printf(TEXT("%.6f"), V);
		while (S.Contains(TEXT(".")) && (S.EndsWith(TEXT("0")) || S.EndsWith(TEXT("."))))
		{
			S.LeftChopInline(1);
		}
		return S == TEXT("-0") ? TEXT("0") : S;
	}
}

ASceneRecorder::ASceneRecorder()
{
	PrimaryActorTick.bCanEverTick = true;
	PrimaryActorTick.TickGroup = TG_PrePhysics;
}

void ASceneRecorder::BeginPlay()
{
	Super::BeginPlay();

	const TCHAR* CommandLine = FCommandLine::Get();
	FParse::Value(CommandLine, TEXT("UnrealRsExport="), ExportPath);
	FString ScenePath;
	if (!FParse::Value(CommandLine, TEXT("UnrealRsScene="), ScenePath) && !ExportPath.IsEmpty())
	{
		// Export the loaded map and quit.
		bDone = true;
		SetActorTickEnabled(false);
		const bool bOk = ExportWorld();
		FPlatformMisc::RequestExitWithStatus(false, bOk ? 0 : 1, TEXT("UnrealRsSceneRecorder"));
		return;
	}
	if (ScenePath.IsEmpty() ||
		!FParse::Value(CommandLine, TEXT("UnrealRsOut="), OutPath))
	{
		Fail(TEXT("pass -UnrealRsScene=<scene.ues> and -UnrealRsOut=<out.jsonl>, or -UnrealRsExport=<out.ues> and a map"));
		return;
	}

	FString Source;
	if (!FFileHelper::LoadFileToString(Source, *ScenePath))
	{
		Fail(FString::Printf(TEXT("cannot read %s"), *ScenePath));
		return;
	}
	Source.ParseIntoArrayLines(Lines, false);
	UE_LOG(LogUnrealRs, Display, TEXT("Replaying %s (%d lines)"), *ScenePath, Lines.Num());

	// Build the scene now, so everything it spawns ticks from the first frame on.
	if (!RunCommandsUntilFrames() && !bDone)
	{
		Finish();
		return;
	}
	// Nothing moves while the navmesh builds: frame 1 starts when it is done.
	// Characters stand still without the input frames give them, and their
	// movement, re-enabled, would miss frame 1: only other movement is stopped.
	if (bNavPending)
	{
		for (const TPair<FString, TWeakObjectPtr<AActor>>& Entry : Actors)
		{
			if (AActor* Actor = Entry.Value.Get())
			{
				TArray<UMovementComponent*> Movements;
				Actor->GetComponents(Movements);
				for (UMovementComponent* Movement : Movements)
				{
					if (!Movement->IsA<UCharacterMovementComponent>() && Movement->IsComponentTickEnabled())
					{
						Movement->SetComponentTickEnabled(false);
						FrozenMovements.Add(Movement);
					}
				}
			}
		}
	}
}

void ASceneRecorder::Tick(float DeltaSeconds)
{
	Super::Tick(DeltaSeconds);
	if (bDone)
	{
		return;
	}
	// The frames wait for the navmesh: the characters stand still meanwhile.
	if (bNavPending && !UpdateNavBuild())
	{
		return;
	}
	if (Frame > 0)
	{
		PollConstraints();
		PollAI();
		PollGAS();
		PollAnim();
		RecordFrame();
		LogMotion();
		// Log when a navmesh rebuild (after a `destroy` or `move`) starts and ends.
		if (UNavigationSystemV1* Nav = Cast<UNavigationSystemV1>(GetWorld()->GetNavigationSystem()))
		{
			const bool bBuilding = Nav->IsNavigationBuildInProgress();
			if (bBuilding != bNavBuilding)
			{
				const FString What = bBuilding ? TEXT("started") : TEXT("finished");
				UE_LOG(LogUnrealRs, Display, TEXT("frame %d: navmesh build %s"), int32(Frame), *What);
				bNavBuilding = bBuilding;
			}
		}
		LogControllers();
		LogViews();
	}
	if (FramesLeft == 0 && !RunCommandsUntilFrames())
	{
		if (!bDone)
		{
			Finish();
		}
		return;
	}
	--FramesLeft;
	++Frame;
	Time += DeltaSeconds;
	FrameCounters.Add(Frame, GFrameCounter);

	// Input is consumed each frame (AddMovementInput), so re-apply the held input.
	for (TPair<FString, FWalker>& Pair : Walkers)
	{
		FWalker& Walker = Pair.Value;
		ACharacter* Character = Walker.Character.Get();
		if (!Character)
		{
			continue;
		}
		Character->AddMovementInput(Walker.WalkInput, 1.0f, true);
		ApplyHeldInput(Pair.Key, Character);
		if (Walker.bCrouch)
		{
			Character->Crouch();
		}
		else
		{
			Character->UnCrouch();
		}
		if (Walker.bJump)
		{
			Character->Jump();
			Walker.bJump = false;
		}
		else
		{
			Character->StopJumping();
		}
	}
}

bool ASceneRecorder::RunCommandsUntilFrames()
{
	while (NextLine < Lines.Num())
	{
		const int32 LineNumber = NextLine + 1;
		const FString Line = Lines[NextLine++];
		if (!RunCommand(Line))
		{
			if (!bDone)
			{
				Fail(FString::Printf(TEXT("line %d: cannot replay '%s'"), LineNumber, *Line.TrimStartAndEnd()));
			}
			return false;
		}
		if (FramesLeft > 0)
		{
			return true;
		}
	}
	return false;
}

bool ASceneRecorder::RunCommand(const FString& RawLine)
{
	FString Line = RawLine;
	int32 Hash;
	if (Line.FindChar(TEXT('#'), Hash))
	{
		Line.LeftInline(Hash);
	}
	TArray<FString> Tokens;
	Line.ParseIntoArrayWS(Tokens);
	if (Tokens.Num() == 0)
	{
		return true;
	}
	const FString Command = Tokens[0];
	// AI commands (SceneRecorderAI.cpp) come first: a behaviour tree's lines may
	// start with words that are commands here too (run, set).
	bool bHandled = false;
	const bool bAIOk = AICommand(Line, Tokens, bHandled);
	if (bHandled)
	{
		return bAIOk;
	}
	bool bGAS = false;
	const bool bGASOk = GASCommand(Line, Tokens, bGAS);
	if (bGAS)
	{
		return bGASOk;
	}
	bool bAnim = false;
	const bool bAnimOk = AnimCommand(Tokens, bAnim);
	if (bAnim)
	{
		return bAnimOk;
	}
	bool bFramework = false;
	const bool bFrameworkOk = FrameworkCommand(Tokens, bFramework);
	if (bFramework)
	{
		return bFrameworkOk;
	}
	if (Command == TEXT("set"))
	{
		return Set(Tokens);
	}
	if (Command == TEXT("spawn"))
	{
		if (Frame > 0)
		{
			UE_LOG(LogUnrealRs, Error, TEXT("spawn after the first run is not supported yet"));
			return false;
		}
		return Spawn(Tokens);
	}
	if (Command == TEXT("input"))
	{
		return Input(Tokens);
	}
	if (Command == TEXT("attach"))
	{
		return Attach(Tokens);
	}
	if (Command == TEXT("add"))
	{
		return Add(Tokens);
	}
	if (Command == TEXT("navarea") || Command == TEXT("navfilter"))
	{
		return NavDefinition(Tokens);
	}
	if (Command == TEXT("navmesh"))
	{
		if (Frame > 0 || bNavPending)
		{
			UE_LOG(LogUnrealRs, Error, TEXT("navmesh: only one, before the first run"));
			return false;
		}
		return NavMesh(Tokens);
	}
	if (Command == TEXT("moveto") || Command == TEXT("stopmove"))
	{
		if (bNavPending)
		{
			DeferredLines.Add(Line);
			return true;
		}
		return Command == TEXT("moveto") ? MoveTo(Tokens) : StopMove(Tokens);
	}
	if (Command == TEXT("destroy") || Command == TEXT("move"))
	{
		if (bNavPending)
		{
			DeferredLines.Add(Line);
			return true;
		}
		AActor* Actor = Tokens.Num() >= 2 ? FindActor(Tokens[1]) : nullptr;
		if (!Actor)
		{
			UE_LOG(LogUnrealRs, Error, TEXT("%s: no actor '%s'"), *Command, Tokens.Num() >= 2 ? *Tokens[1] : TEXT(""));
			return false;
		}
		if (Command == TEXT("destroy"))
		{
			if (Tokens.Num() != 2)
			{
				return false;
			}
			UE_LOG(LogUnrealRs, Display, TEXT("frame %d: destroying %s"), int32(Frame), *Tokens[1]);
			Actor->Destroy();
			return true;
		}
		// move <Name> dx,dy,dz [rot=] [sweep=true] (SceneRecorderMove.cpp).
		return MoveActor(Actor, Tokens);
	}
	if (Command == TEXT("navdump"))
	{
		if (bNavPending)
		{
			DeferredLines.Add(Line);
			return true;
		}
		DumpNavMesh(true);
		return true;
	}
	if (Command == TEXT("damage") || Command == TEXT("pointdamage") || Command == TEXT("radialdamage") ||
		Command == TEXT("impulse") || Command == TEXT("radialimpulse"))
	{
		return Damage(Tokens);
	}
	if (Command == TEXT("export"))
	{
		if (ExportPath.IsEmpty())
		{
			UE_LOG(LogUnrealRs, Error, TEXT("export: pass -UnrealRsExport=<out.ues>"));
			return false;
		}
		StartPendingBodies();
		return ExportWorld();
	}
	if (Command == TEXT("camera"))
	{
		return Camera(Tokens);
	}
	if (Command == TEXT("gamemode") || Command == TEXT("trace") || Command == TEXT("dump") ||
		Command == TEXT("hud") || Command == TEXT("view"))
	{
		// These move nothing; `gamemode` would add framework actors the recorder does not
		// model, so leave them out of comparisons (`unrealrs compare --ignore`).
		UE_LOG(LogUnrealRs, Display, TEXT("skipping '%s'"), *Line.TrimStartAndEnd());
		return true;
	}
	if (Command == TEXT("run"))
	{
		if (Tokens.Num() != 2 || !Tokens[1].IsNumeric())
		{
			UE_LOG(LogUnrealRs, Error, TEXT("run: only 'run <frames>' at the default dt is supported"));
			return false;
		}
		StartPendingBodies();
		FramesLeft = FCString::Atoi(*Tokens[1]);
		return true;
	}
	UE_LOG(LogUnrealRs, Error, TEXT("'%s' is not supported by the recorder"), *Command);
	return false;
}

bool ASceneRecorder::Set(const TArray<FString>& Tokens)
{
	AWorldSettings* Settings = GetWorld()->GetWorldSettings();
	for (int32 i = 1; i < Tokens.Num(); ++i)
	{
		FString Key, Value;
		double V;
		if (!SplitPair(Tokens[i], Key, Value) || !ParseNumber(Value, V))
		{
			return false;
		}
		if (Key == TEXT("kill_z"))
		{
			Settings->KillZ = V;
		}
		else if (Key == TEXT("gravity_z"))
		{
			Settings->bGlobalGravitySet = true;
			Settings->GlobalGravityZ = V;
			Settings->bWorldGravitySet = false;
		}
		else if (Key == TEXT("seed"))
		{
			// unrealrs's own random stream; Unreal's choices stay its own.
			UE_LOG(LogUnrealRs, Display, TEXT("set seed is unrealrs-only; ignored"));
		}
		else
		{
			return false;
		}
	}
	return true;
}

bool ASceneRecorder::SetMovementProperty(UCharacterMovementComponent* Movement, const FString& Key,
	const FString& Value)
{
	double V = 0.0;
	if (Key == TEXT("CrouchedHalfHeight"))
	{
		if (!ParseNumber(Value, V))
		{
			return false;
		}
		Movement->SetCrouchedHalfHeight(float(V));
		return true;
	}
	FProperty* Property = FindFProperty<FProperty>(UCharacterMovementComponent::StaticClass(), *Key);
	// A pawn's flag, such as bUseControllerRotationYaw, set on the character.
	if (FBoolProperty* PawnBool = Property ? nullptr : FindFProperty<FBoolProperty>(APawn::StaticClass(), *Key))
	{
		if (Value != TEXT("true") && Value != TEXT("false"))
		{
			return false;
		}
		PawnBool->SetPropertyValue_InContainer(Movement->GetOwner(), Value == TEXT("true"));
		return true;
	}
	if (FBoolProperty* Bool = CastField<FBoolProperty>(Property))
	{
		if (Value != TEXT("true") && Value != TEXT("false"))
		{
			return false;
		}
		Bool->SetPropertyValue_InContainer(Movement, Value == TEXT("true"));
		return true;
	}
	if (FStructProperty* Struct = CastField<FStructProperty>(Property))
	{
		FVector Vector;
		if (!ParseNumbers(Value, 3, Vector))
		{
			return false;
		}
		if (Struct->Struct == TBaseStructure<FVector>::Get())
		{
			*Struct->ContainerPtrToValuePtr<FVector>(Movement) = Vector;
			return true;
		}
		if (Struct->Struct == TBaseStructure<FRotator>::Get())
		{
			// pitch,yaw,roll, as rot= on spawn.
			*Struct->ContainerPtrToValuePtr<FRotator>(Movement) = FRotator(Vector.X, Vector.Y, Vector.Z);
			return true;
		}
		return false;
	}
	// An enum, by its name: DefaultLandMovementMode=MOVE_Flying.
	if (Property && (Property->IsA<FEnumProperty>() ||
		(Property->IsA<FByteProperty>() && CastField<FByteProperty>(Property)->Enum)))
	{
		return Property->ImportText_Direct(*Value, Property->ContainerPtrToValuePtr<void>(Movement), Movement,
			PPF_None) != nullptr;
	}
	if (!ParseNumber(Value, V))
	{
		return false;
	}
	if (FFloatProperty* Float = CastField<FFloatProperty>(Property))
	{
		Float->SetPropertyValue_InContainer(Movement, float(V));
		return true;
	}
	if (FDoubleProperty* Double = CastField<FDoubleProperty>(Property))
	{
		Double->SetPropertyValue_InContainer(Movement, V);
		return true;
	}
	return false;
}

bool ASceneRecorder::Spawn(const TArray<FString>& Tokens)
{
	if (Tokens.Num() < 3 || Tokens[2].Contains(TEXT("=")))
	{
		UE_LOG(LogUnrealRs, Error, TEXT("spawn: the recorder needs 'spawn <Class> <Name> ...'"));
		return false;
	}
	const FString Class = Tokens[1];
	const FString Name = Tokens[2];
	if (Class == TEXT("PhysicsConstraint"))
	{
		return SpawnConstraint(Name, Tokens);
	}
	if (IsTriangleMeshSpawn(Tokens))
	{
		return SpawnTriangleMesh(Tokens);
	}
	if (Class == TEXT("NavModifierVolume") || Class == TEXT("NavLinkProxy"))
	{
		return SpawnNavActor(Class, Name, Tokens);
	}

	FVector Location = FVector::ZeroVector;
	FVector Rotation = FVector::ZeroVector;
	FVector Scale = FVector::OneVector;
	FVector Box = FVector::ZeroVector;
	FVector Capsule = FVector::ZeroVector;
	FVector Walk = FVector::ZeroVector;
	FVector Velocity = FVector::ZeroVector;
	double Radius = 0.0, GravityScale = 1.0, Bounciness = 0.0, LifeSpan = 0.0;
	bool bHasBox = false, bHasCapsule = false, bHasRadius = false, bHasWalk = false;
	bool bHasVelocity = false, bHasGravity = false, bHasBounce = false;
	// Rigid bodies: physics=true simulates the root shape; vel= and angvel= (deg/s) then
	// set its initial velocities, and the rest its body and material settings.
	bool bPhysics = false, bHasAngVel = false, bHasMass = false, bHasFriction = false,
		bHasRestitution = false, bHasDamping = false, bHasAngDamping = false;
	FVector AngVel = FVector::ZeroVector;
	// spin=pitch,yaw,roll (deg/s) adds a stock URotatingMovementComponent.
	FVector Spin = FVector::ZeroVector;
	bool bHasSpin = false;
	double Mass = 0.0, Friction = 0.0, Restitution = 0.0, Damping = 0.0, AngDamping = 0.0;
	FString Collision = TEXT("overlap");
	FString MeshPath;
	bool bAI = false, bPlayer = false, bTeam = false;
	double TeamId = 255;
	// bCanBeDamaged=false on any actor (AActor::SetCanBeDamaged).
	bool bDamageable = true;
	bool bHitEvents = false;
	// object=worlddynamic|physicsbody|pawn|worldstatic: the shape's object type
	// (SetCollisionObjectType), its responses kept.
	FString ObjectType;
	TArray<TPair<FString, FString>> MovementProps;
	TArray<TPair<FString, FString>> PawnProps;
	TArray<TPair<FString, FString>> AnimProps;
	TArray<TPair<FString, FString>> VolumeProps;
	TArray<TPair<FString, FString>> NavShapeProps;
	TArray<TPair<FString, FString>> ProjectileProps;
	for (int32 i = 3; i < Tokens.Num(); ++i)
	{
		FString Key, Value;
		if (!SplitPair(Tokens[i], Key, Value))
		{
			return false;
		}
		bool bOk = true;
		if (IsProjectileProperty(Key)) { ProjectileProps.Emplace(Key, Value); }
		else if (Key == TEXT("loc")) { bOk = ParseNumbers(Value, 3, Location); }
		else if (Key == TEXT("rot")) { bOk = ParseNumbers(Value, 3, Rotation); }
		else if (Key == TEXT("scale"))
		{
			double S;
			bOk = ParseNumber(Value, S) ? (Scale = FVector(S), true) : ParseNumbers(Value, 3, Scale);
		}
		else if (Key == TEXT("box")) { bOk = bHasBox = ParseNumbers(Value, 3, Box); }
		else if (Key == TEXT("capsule")) { bOk = bHasCapsule = ParseNumbers(Value, 2, Capsule); }
		else if (Key == TEXT("radius")) { bOk = bHasRadius = ParseNumber(Value, Radius); }
		else if (Key == TEXT("walk")) { bOk = bHasWalk = ParseNumbers(Value, 2, Walk) || ParseNumbers(Value, 3, Walk); }
		else if (Key == TEXT("vel")) { bOk = bHasVelocity = ParseNumbers(Value, 3, Velocity); }
		else if (Key == TEXT("gravity")) { bOk = bHasGravity = ParseNumber(Value, GravityScale); }
		else if (Key == TEXT("bounce")) { bOk = bHasBounce = ParseNumber(Value, Bounciness); }
		else if (Key == TEXT("lifespan")) { bOk = ParseNumber(Value, LifeSpan); }
		else if (Key == TEXT("physics")) { bPhysics = Value == TEXT("true"); bOk = bPhysics || Value == TEXT("false"); }
		else if (Key == TEXT("angvel")) { bOk = bHasAngVel = ParseNumbers(Value, 3, AngVel); }
		else if (Key == TEXT("spin")) { bOk = bHasSpin = ParseNumbers(Value, 3, Spin); }
		// Case-sensitive: a character's `Mass=` is its movement component's.
		else if (Key.Equals(TEXT("mass"), ESearchCase::CaseSensitive)) { bOk = bHasMass = ParseNumber(Value, Mass); }
		else if (Key == TEXT("friction")) { bOk = bHasFriction = ParseNumber(Value, Friction); }
		else if (Key == TEXT("restitution")) { bOk = bHasRestitution = ParseNumber(Value, Restitution); }
		else if (Key == TEXT("damping")) { bOk = bHasDamping = ParseNumber(Value, Damping); }
		else if (Key == TEXT("angdamping")) { bOk = bHasAngDamping = ParseNumber(Value, AngDamping); }
		else if (Key == TEXT("collision")) { Collision = Value; }
		else if (Key == TEXT("mesh")) { MeshPath = Value; }
		else if (Class == TEXT("PhysicsVolume") && FindFProperty<FProperty>(APhysicsVolume::StaticClass(), *Key))
		{
			// A physics volume property by its Unreal name, such as bWaterVolume.
			VolumeProps.Emplace(Key, Value);
		}
		else if (Key == TEXT("ai")) { bAI = Value == TEXT("true"); bOk = bAI || Value == TEXT("false"); }
		else if (Key == TEXT("team")) { bOk = ParseNumber(Value, TeamId) && TeamId >= 0 && TeamId <= 255; bTeam = bOk; }
		else if (Key == TEXT("player")) { bPlayer = Value == TEXT("true"); bOk = bPlayer || Value == TEXT("false"); }
		else if (Key == TEXT("object")) { ObjectType = Value; }
		else if (Key == TEXT("bDynamicObstacle") || Key == TEXT("AreaClassOverride")) { NavShapeProps.Emplace(Key, Value); }
		else if (Key == TEXT("bCanBeDamaged")) { bDamageable = Value == TEXT("true"); bOk = bDamageable || Value == TEXT("false"); }
		// hitevents=true: the root shape's "Simulation Generates Hit Events".
		else if (Key == TEXT("hitevents")) { bHitEvents = Value == TEXT("true"); bOk = bHitEvents || Value == TEXT("false"); }
		else if (IsAnimSpawnKey(Key)) { AnimProps.Emplace(Key, Value); }
		else if (IsPawnProperty(Key)) { PawnProps.Emplace(Key, Value); }
		else if (FindFProperty<FProperty>(UCharacterMovementComponent::StaticClass(), *Key) ||
			FindFProperty<FBoolProperty>(APawn::StaticClass(), *Key))
		{
			// A character movement property by its Unreal name, such as MaxAcceleration.
			MovementProps.Emplace(Key, Value);
		}
		else
		{
			UE_LOG(LogUnrealRs, Error, TEXT("spawn: '%s' is not supported by the recorder"), *Key);
			return false;
		}
		if (!bOk)
		{
			return false;
		}
	}
	FName Profile;
	if (Collision == TEXT("block")) { Profile = UCollisionProfile::BlockAll_ProfileName; }
	else if (Collision == TEXT("overlap")) { Profile = TEXT("OverlapAll"); }
	else if (Collision == TEXT("ignore")) { Profile = UCollisionProfile::NoCollision_ProfileName; }
	else { return false; }

	const FTransform Transform(FRotator(Rotation.X, Rotation.Y, Rotation.Z), Location, Scale);
	FActorSpawnParameters Params;
	Params.Name = FName(*Name);
	Params.SpawnCollisionHandlingOverride = ESpawnActorCollisionHandlingMethod::AlwaysSpawn;

	if (Class == TEXT("PlayerStart"))
	{
		// unrealrs uses it to place the game mode's pawn, which the recorder does not spawn.
		UE_LOG(LogUnrealRs, Display, TEXT("spawn: skipping PlayerStart '%s' (no game-mode pawn here)"), *Name);
		return true;
	}

	const bool bProjectile = !bPhysics && (bHasVelocity || bHasGravity || bHasBounce);
	const bool bBodySettings = bHasAngVel || bHasMass || bHasFriction || bHasRestitution || bHasDamping || bHasAngDamping;
	// physics=true with no shape (on a plain Actor) is a compound body: its
	// blocking `add`s are its shapes.
	const int32 ShapeCount = int32(bHasBox) + int32(bHasCapsule) + int32(bHasRadius) + int32(!MeshPath.IsEmpty());
	const bool bCompound = bPhysics && ShapeCount == 0 && Class == TEXT("Actor");
	if (bPhysics && (bHasGravity || bHasBounce || bHasWalk || (Collision != TEXT("block") && !bCompound) ||
		(ShapeCount != 1 && !bCompound)))
	{
		UE_LOG(LogUnrealRs, Error, TEXT("spawn: physics=true needs one blocking shape (or none, for a compound body of added shapes), and takes no gravity=, bounce= or walk="));
		return false;
	}
	if (ProjectileProps.Num() > 0 && !bProjectile)
	{
		UE_LOG(LogUnrealRs, Error, TEXT("spawn: projectile movement properties need vel=, gravity= or bounce="));
		return false;
	}
	if (bBodySettings && !bPhysics)
	{
		UE_LOG(LogUnrealRs, Error, TEXT("spawn: angvel=, mass=, friction=, restitution=, damping= and angdamping= need physics=true"));
		return false;
	}
	if ((MovementProps.Num() > 0 || PawnProps.Num() > 0 || AnimProps.Num() > 0 || bAI || bPlayer) && !(Class == TEXT("Pawn") && bHasWalk))
	{
		UE_LOG(LogUnrealRs, Error, TEXT("spawn: movement properties need a walking Pawn"));
		return false;
	}
	AActor* Actor = nullptr;
	if (Class == TEXT("PhysicsVolume"))
	{
		if (!bHasBox || bHasCapsule || bHasRadius || bHasWalk || bProjectile || bPhysics || bHasSpin)
		{
			UE_LOG(LogUnrealRs, Error, TEXT("spawn: a PhysicsVolume takes box= and its own properties only"));
			return false;
		}
		Actor = SpawnVolume(Name, Transform, Box, VolumeProps);
		if (!Actor)
		{
			return false;
		}
	}
	else if (Class == TEXT("Pawn") && bHasCapsule && bHasWalk && Collision == TEXT("block") && !bProjectile)
	{
		// Deferred, so the settings below are in place before the character finishes
		// spawning. Setting bRunPhysicsWithNoController after a plain SpawnActor left the
		// character with no movement mode: it never moved.
		// Named as in the script, so that overlaps begun while it spawns name it too.
		FActorSpawnParameters CharacterParams = Params;
		CharacterParams.bDeferConstruction = true;
		// team=<id>: a character with a team of its own (ConformanceTeam.h).
		ACharacter* Character = GetWorld()->SpawnActor<ACharacter>(
			bTeam ? AConformanceTeamCharacter::StaticClass() : ACharacter::StaticClass(), Transform, CharacterParams);
		if (bTeam && Character)
		{
			Cast<AConformanceTeamCharacter>(Character)->SetGenericTeamId(FGenericTeamId(uint8(TeamId)));
		}
		if (!Character)
		{
			return false;
		}
		Character->AutoPossessAI = EAutoPossessAI::Disabled;
		Character->GetCapsuleComponent()->SetCapsuleSize(Capsule.X, Capsule.Y);
		UCharacterMovementComponent* Movement = Character->GetCharacterMovement();
		// The script's characters have no controller; move them anyway.
		Movement->bRunPhysicsWithNoController = true;
		Movement->GetNavAgentPropertiesRef().bCanCrouch = true;
		for (const TPair<FString, FString>& Prop : MovementProps)
		{
			if (!SetMovementProperty(Movement, Prop.Key, Prop.Value))
			{
				UE_LOG(LogUnrealRs, Error, TEXT("spawn: cannot set %s=%s"), *Prop.Key, *Prop.Value);
				return false;
			}
		}
		for (const TPair<FString, FString>& Prop : PawnProps)
		{
			if (!SetPawnProperty(Character, Prop.Key, Prop.Value))
			{
				return false;
			}
		}
		Character->FinishSpawning(Transform);
		{
			// The physics interaction settings it ends up with, defaults included.
			static const TCHAR* const Names[] = {TEXT("bEnablePhysicsInteraction"), TEXT("PushForceFactor"),
				TEXT("InitialPushForceFactor"), TEXT("bPushForceScaledToMass"), TEXT("bPushForceUsingZOffset"),
				TEXT("PushForcePointZOffsetFactor"), TEXT("bScalePushForceToVelocity"), TEXT("TouchForceFactor"),
				TEXT("bTouchForceScaledToMass"), TEXT("MinTouchForce"), TEXT("MaxTouchForce"),
				TEXT("RepulsionForce"), TEXT("StandingDownwardForceScale"), TEXT("Mass")};
			FString Line;
			for (const TCHAR* PropName : Names)
			{
				FString Text;
				if (FProperty* P = FindFProperty<FProperty>(UCharacterMovementComponent::StaticClass(), PropName))
				{
					P->ExportTextItem_Direct(Text, P->ContainerPtrToValuePtr<void>(Movement), nullptr, nullptr, PPF_None);
				}
				Line += FString::Printf(TEXT(" %s=%s"), PropName, *Text);
			}
			UE_LOG(LogUnrealRs, Display, TEXT("physics %s%s"), *Name, *Line);
		}
		if (Movement->MovementMode == MOVE_None)
		{
			UE_LOG(LogUnrealRs, Error, TEXT("spawn: '%s' has no movement mode, so it would never move"), *Name);
			return false;
		}
		if (AnimProps.Num() > 0 && !SetupAnim(Name, Character, AnimProps))
		{
			return false;
		}
		// Input must be applied before the movement component consumes it.
		Movement->AddTickPrerequisiteActor(this);
		Character->AddTickPrerequisiteActor(this);
		Walkers.Add(Name, FWalker{Character, Walk, false, false});
		Actor = Character;
		if (bAI)
		{
			// A stock AI controller (reporting its finished moves) possesses it.
			FActorSpawnParameters ControllerParams;
			ControllerParams.Name = FName(*(Name + TEXT("_AI")));
			AConformanceAIController* Controller = GetWorld()->SpawnActor<AConformanceAIController>(
				AConformanceAIController::StaticClass(), Transform, ControllerParams);
			if (!Controller)
			{
				return false;
			}
			Controller->Possess(Character);
			Controller->OnMoveFinished = [this, Name](const FString& Result)
			{
				PendingEvents.Add(FString::Printf(TEXT("MoveCompleted %s %s"), *Name, *Result));
			};
			AIs.Add(Name, Controller);
		}
		else if (bPlayer)
		{
			// A local player's stock player controller possesses it and holds a
			// control rotation (`input ... control=`): the game's first one, then
			// one per further local player. A controller with no local player
			// would not move the character.
			APlayerController* Controller = PlayerControllerFor(Players.Num());
			if (!Controller)
			{
				UE_LOG(LogUnrealRs, Error, TEXT("spawn: no local player controller for '%s'"), *Name);
				return false;
			}
			Controller->Possess(Character);
			Players.Add(Name, Controller);
		}
	}
	else if (Class == TEXT("StaticMeshActor") && !MeshPath.IsEmpty() && !bHasWalk && !bProjectile &&
		!bHasBox && !bHasCapsule && !bHasRadius)
	{
		// A stock static mesh actor (recorder only: unrealrs has no meshes), so the
		// level exporter can be checked against meshes' simple collision.
		UStaticMesh* Mesh = LoadObject<UStaticMesh>(nullptr, *MeshPath);
		if (!Mesh)
		{
			UE_LOG(LogUnrealRs, Error, TEXT("spawn: no static mesh '%s'"), *MeshPath);
			return false;
		}
		AStaticMeshActor* MeshActor = GetWorld()->SpawnActor<AStaticMeshActor>(AStaticMeshActor::StaticClass(),
			Transform, Params);
		if (!MeshActor)
		{
			return false;
		}
		UStaticMeshComponent* MeshComponent = MeshActor->GetStaticMeshComponent();
		MeshComponent->SetMobility(EComponentMobility::Movable);
		MeshComponent->SetStaticMesh(Mesh);
		MeshComponent->SetCollisionProfileName(Profile);
		MeshComponent->SetGenerateOverlapEvents(true);
		MeshActor->SetActorTransform(Transform);
		if (bPhysics)
		{
			MeshComponent->SetSimulatePhysics(true);
			if (bHasVelocity) { MeshComponent->SetPhysicsLinearVelocity(Velocity); }
		}
		Actor = MeshActor;
	}
	else if ((Class == TEXT("Actor") || Class == TEXT("StaticMeshActor")) && !bHasWalk &&
		int32(bHasBox) + int32(bHasCapsule) + int32(bHasRadius) <= 1)
	{
		// A plain actor whose root is its shape (or a bare scene component), so
		// the actor's location is the shape's, as in unrealrs.
		Actor = GetWorld()->SpawnActor<AActor>(AActor::StaticClass(), Transform, Params);
		if (!Actor)
		{
			return false;
		}
		USceneComponent* Root = nullptr;
		UPrimitiveComponent* Shape = nullptr;
		if (bHasBox)
		{
			UBoxComponent* B = NewObject<UBoxComponent>(Actor, TEXT("Box"));
			B->SetBoxExtent(Box, false);
			Shape = B;
		}
		else if (bHasCapsule)
		{
			UCapsuleComponent* C = NewObject<UCapsuleComponent>(Actor, TEXT("Capsule"));
			C->SetCapsuleSize(Capsule.X, Capsule.Y, false);
			Shape = C;
		}
		else if (bHasRadius)
		{
			USphereComponent* S = NewObject<USphereComponent>(Actor, TEXT("Sphere"));
			S->SetSphereRadius(Radius, false);
			Shape = S;
		}
		if (bCompound)
		{
			Shape = NewObject<UCompoundBodyComponent>(Actor, TEXT("Compound"));
			Shape->SetCollisionProfileName(UCollisionProfile::BlockAll_ProfileName);
			Shape->SetGenerateOverlapEvents(true);
			Root = Shape;
		}
		else if (Shape)
		{
			Shape->SetCollisionProfileName(Profile);
			if (!ObjectType.IsEmpty() && !SetObjectType(Shape, ObjectType))
			{
				return false;
			}
			if (NavShapeProps.Num() > 0 && !ApplyNavShape(Shape, NavShapeProps))
			{
				return false;
			}
			Shape->SetGenerateOverlapEvents(true);
			Root = Shape;
		}
		else
		{
			Root = NewObject<USceneComponent>(Actor, TEXT("Root"));
		}
		Root->SetMobility(EComponentMobility::Movable);
		Actor->SetRootComponent(Root);
		Root->RegisterComponent();
		Actor->SetActorTransform(Transform);

		if (bPhysics)
		{
			FBodySettings Settings;
			Settings.bHasVelocity = bHasVelocity; Settings.Velocity = Velocity;
			Settings.bHasAngVel = bHasAngVel; Settings.AngVel = AngVel;
			Settings.bHasMass = bHasMass; Settings.Mass = Mass;
			Settings.bHasFriction = bHasFriction; Settings.Friction = Friction;
			Settings.bHasRestitution = bHasRestitution; Settings.Restitution = Restitution;
			Settings.bHasDamping = bHasDamping; Settings.Damping = Damping;
			Settings.bHasAngDamping = bHasAngDamping; Settings.AngDamping = AngDamping;
			if (bCompound)
			{
				// It simulates once its shapes are added (StartPendingBodies).
				PendingBodies.Emplace(Name, CastChecked<UPrimitiveComponent>(Root), Settings);
			}
			else
			{
				StartBody(Name, CastChecked<UPrimitiveComponent>(Root), Settings);
			}
		}
		if (bHasSpin)
		{
			URotatingMovementComponent* Rotating =
				NewObject<URotatingMovementComponent>(Actor, TEXT("RotatingMovement"));
			Rotating->RotationRate = FRotator(Spin.X, Spin.Y, Spin.Z);
			Rotating->SetUpdatedComponent(Root);
			Rotating->RegisterComponent();
			Rotating->AddTickPrerequisiteActor(this);
		}
		if (bProjectile)
		{
			UProjectileMovementComponent* Movement =
				NewObject<UProjectileMovementComponent>(Actor, TEXT("ProjectileMovement"));
			Movement->InitialSpeed = 0.0f; // keep Velocity exactly as given
			Movement->MaxSpeed = 0.0f;     // no speed limit
			Movement->Velocity = Velocity;
			Movement->ProjectileGravityScale = GravityScale;
			Movement->bShouldBounce = bHasBounce;
			if (bHasBounce)
			{
				Movement->Bounciness = Bounciness;
			}
			for (const TPair<FString, FString>& Prop : ProjectileProps)
			{
				if (!SetProjectileProperty(Movement, Prop.Key, Prop.Value))
				{
					return false;
				}
			}
			Movement->SetUpdatedComponent(Root);
			Movement->RegisterComponent();
			// Record each frame's pose before the projectile moves on.
			Movement->AddTickPrerequisiteActor(this);
		}
	}
	else
	{
		UE_LOG(LogUnrealRs, Error, TEXT("spawn: the recorder supports 'Actor'/'StaticMeshActor' with at most one of box=, capsule=, radius= (optionally vel=, gravity=, bounce=), and 'Pawn' with capsule= collision=block walk="));
		return false;
	}
	if (LifeSpan > 0.0)
	{
		Actor->SetLifeSpan(LifeSpan);
	}
	Actors.Emplace(Name, Actor);
	Actor->OnActorBeginOverlap.AddDynamic(this, &ASceneRecorder::OnBeginOverlap);
	Actor->OnActorEndOverlap.AddDynamic(this, &ASceneRecorder::OnEndOverlap);
	Actor->OnActorHit.AddDynamic(this, &ASceneRecorder::OnHit);
	if (bHitEvents)
	{
		if (UPrimitiveComponent* Root = Cast<UPrimitiveComponent>(Actor->GetRootComponent()))
		{
			Root->SetNotifyRigidBodyCollision(true);
		}
	}
	Actor->SetCanBeDamaged(bDamageable);
	BindDamage(Actor);
	return true;
}

APhysicsVolume* ASceneRecorder::SpawnVolume(const FString& Name, const FTransform& Transform, const FVector& Box,
	const TArray<TPair<FString, FString>>& Props)
{
	// A volume's brush cannot be built while the game runs, so its collision is
	// given directly: a body setup with one box, which is all the brush's
	// collision would be for a box brush.
	FActorSpawnParameters Params;
	Params.Name = FName(*Name);
	Params.SpawnCollisionHandlingOverride = ESpawnActorCollisionHandlingMethod::AlwaysSpawn;
	Params.bDeferConstruction = true;
	APhysicsVolume* Volume = GetWorld()->SpawnActor<APhysicsVolume>(APhysicsVolume::StaticClass(), Transform, Params);
	if (!Volume)
	{
		return nullptr;
	}
	for (const TPair<FString, FString>& Prop : Props)
	{
		FProperty* Property = FindFProperty<FProperty>(APhysicsVolume::StaticClass(), *Prop.Key);
		double V = 0.0;
		bool bOk = false;
		if (FBoolProperty* Bool = CastField<FBoolProperty>(Property))
		{
			bOk = Prop.Value == TEXT("true") || Prop.Value == TEXT("false");
			if (bOk) { Bool->SetPropertyValue_InContainer(Volume, Prop.Value == TEXT("true")); }
		}
		else if (FFloatProperty* Float = CastField<FFloatProperty>(Property))
		{
			bOk = ParseNumber(Prop.Value, V);
			if (bOk) { Float->SetPropertyValue_InContainer(Volume, float(V)); }
		}
		else if (FIntProperty* Int = CastField<FIntProperty>(Property))
		{
			bOk = ParseNumber(Prop.Value, V);
			if (bOk) { Int->SetPropertyValue_InContainer(Volume, int32(V)); }
		}
		if (!bOk)
		{
			UE_LOG(LogUnrealRs, Error, TEXT("spawn: cannot set %s=%s on a PhysicsVolume"), *Prop.Key, *Prop.Value);
			return nullptr;
		}
	}
	UBrushComponent* Brush = Volume->GetBrushComponent();
	UBodySetup* Body = NewObject<UBodySetup>(Brush);
	Body->CollisionTraceFlag = CTF_UseSimpleAsComplex;
	Body->AggGeom.BoxElems.Add(FKBoxElem(2.0 * Box.X, 2.0 * Box.Y, 2.0 * Box.Z));
	Brush->BrushBodySetup = Body;
	Volume->FinishSpawning(Transform);
	Brush->RecreatePhysicsState();
	Brush->UpdateBounds();
	// Its collision came after it was spawned, so its overlaps with what was
	// already there are found now, as a level's volume finds them at the start.
	Brush->UpdateOverlaps();
	UE_LOG(LogUnrealRs, Display, TEXT("volume %s: water=%d bounds %s, profile %s, overlaps %d"), *Name,
		int32(Volume->bWaterVolume), *Brush->Bounds.GetBox().ToString(),
		*Brush->GetCollisionProfileName().ToString(), int32(Brush->GetGenerateOverlapEvents()));
	return Volume;
}

bool ASceneRecorder::ExportWorld()
{
	TSet<const AActor*> Skip;
	Skip.Add(this);
	// The scene's own actors keep their script names.
	TMap<const AActor*, FString> Names;
	for (const TPair<FString, TWeakObjectPtr<AActor>>& Pair : Actors)
	{
		if (const AActor* Actor = Pair.Value.Get())
		{
			Names.Add(Actor, Pair.Key);
		}
	}
	TMap<const AActor*, FString> Exported;
	const FString Text = UnrealRsLevelExporter::Export(GetWorld(), Skip, Names, &Exported);
	// From here on the level's own actors are recorded too, under their exported
	// names, so a whole level can be compared with its export run in unrealrs.
	for (const TPair<const AActor*, FString>& Pair : Exported)
	{
		AActor* Actor = const_cast<AActor*>(Pair.Key);
		if (Names.Contains(Actor) || bDone)
		{
			continue;
		}
		Actors.Emplace(Pair.Value, Actor);
		Actor->OnActorBeginOverlap.AddDynamic(this, &ASceneRecorder::OnBeginOverlap);
		Actor->OnActorEndOverlap.AddDynamic(this, &ASceneRecorder::OnEndOverlap);
		Actor->OnActorHit.AddDynamic(this, &ASceneRecorder::OnHit);
	}
	if (!FFileHelper::SaveStringToFile(Text, *ExportPath, FFileHelper::EEncodingOptions::ForceUTF8WithoutBOM))
	{
		UE_LOG(LogUnrealRs, Error, TEXT("export: cannot write %s"), *ExportPath);
		return false;
	}
	UE_LOG(LogUnrealRs, Display, TEXT("Exported the level to %s"), *ExportPath);
	return true;
}

void ASceneRecorder::AddEvent(const TCHAR* Kind, const AActor* A, const AActor* B)
{
	auto NameOf = [this](const AActor* Actor) -> FString
	{
		for (const TPair<FString, TWeakObjectPtr<AActor>>& Pair : Actors)
		{
			if (Pair.Value.Get() == Actor)
			{
				return Pair.Key;
			}
		}
		return Actor ? Actor->GetName() : TEXT("None");
	};
	PendingEvents.Add(FString::Printf(TEXT("%s %s %s"), Kind, *NameOf(A), *NameOf(B)));
}

void ASceneRecorder::OnBeginOverlap(AActor* Overlapped, AActor* Other)
{
	AddEvent(TEXT("BeginOverlap"), Overlapped, Other);
}

void ASceneRecorder::OnEndOverlap(AActor* Overlapped, AActor* Other)
{
	AddEvent(TEXT("EndOverlap"), Overlapped, Other);
}

void ASceneRecorder::OnHit(AActor* Self, AActor* Other, FVector NormalImpulse, const FHitResult& Hit)
{
	AddEvent(TEXT("Hit"), Self, Other);
	if (Hit.bStartPenetrating)
	{
		UE_LOG(LogUnrealRsMotion, Display, TEXT("penetrating hit %lld %s %s normal %s depth %.6f time %.6f"), Frame,
			*Self->GetName(), Other ? *Other->GetName() : TEXT("-"), *Hit.Normal.ToString(), Hit.PenetrationDepth,
			Hit.Time);
	}
	if (Cast<ACharacter>(Self) || Cast<ACharacter>(Other))
	{
		UE_LOG(LogUnrealRsMotion, Display, TEXT("hit %lld %s %s point %s normal %s impactnormal %s impulse %s"), Frame,
			*Self->GetName(), Other ? *Other->GetName() : TEXT("-"), *Hit.ImpactPoint.ToString(),
			*Hit.Normal.ToString(), *Hit.ImpactNormal.ToString(), *NormalImpulse.ToString());
	}
}

void ASceneRecorder::LogMotion()
{
	if (Walkers.Num() == 0)
	{
		return;
	}
	for (const TPair<FString, FWalker>& Pair : Walkers)
	{
		if (const ACharacter* Character = Pair.Value.Character.Get())
		{
			const UCharacterMovementComponent* Movement = Character->GetCharacterMovement();
			const UPrimitiveComponent* Base = Character->GetBasedMovement().MovementBase;
			UE_LOG(LogUnrealRsMotion, Display, TEXT("vel %lld %s %s mode %d base %s"), Frame, *Pair.Key,
				*Movement->Velocity.ToString(), int32(Movement->MovementMode.GetValue()),
				Base && Base->GetOwner() ? *Base->GetOwner()->GetName() : TEXT("-"));
		}
	}
	for (const TPair<FString, TWeakObjectPtr<AActor>>& Pair : Actors)
	{
		const AActor* Actor = Pair.Value.Get();
		UPrimitiveComponent* Body = Actor ? Cast<UPrimitiveComponent>(Actor->GetRootComponent()) : nullptr;
		if (Body && Body->IsSimulatingPhysics())
		{
			UE_LOG(LogUnrealRsMotion, Display, TEXT("body %lld %s v %s w %s awake %d"), Frame, *Pair.Key,
				*Body->GetPhysicsLinearVelocity().ToString(), *Body->GetPhysicsAngularVelocityInDegrees().ToString(),
				int32(Body->IsAnyRigidBodyAwake()));
		}
	}
}

void ASceneRecorder::StartBody(const FString& Name, UPrimitiveComponent* Body, const FBodySettings& S)
{
	if (S.bHasFriction || S.bHasRestitution)
	{
		UPhysicalMaterial* Material = NewObject<UPhysicalMaterial>(Body->GetOwner());
		if (S.bHasFriction) { Material->Friction = S.Friction; Material->StaticFriction = S.Friction; }
		if (S.bHasRestitution) { Material->Restitution = S.Restitution; }
		Body->SetPhysMaterialOverride(Material);
	}
	if (S.bHasMass) { Body->SetMassOverrideInKg(NAME_None, S.Mass, true); }
	if (S.bHasDamping) { Body->SetLinearDamping(S.Damping); }
	if (S.bHasAngDamping) { Body->SetAngularDamping(S.AngDamping); }
	Body->SetSimulatePhysics(true);
	if (S.bHasVelocity) { Body->SetPhysicsLinearVelocity(S.Velocity); }
	if (S.bHasAngVel) { Body->SetPhysicsAngularVelocityInDegrees(S.AngVel); }
	// The mass properties Unreal worked out (mass in kg; centre of mass and
	// principal frame in the body's space; principal inertia in kg cm^2).
	const FBodyInstance* Instance = Body->GetBodyInstance();
	const FTransform MassSpace = Instance->GetMassSpaceLocal();
	UE_LOG(LogUnrealRs, Display, TEXT("body %s: mass %.6f com %s massrot %s inertia %s"), *Name, Body->GetMass(),
		*MassSpace.GetLocation().ToString(), *MassSpace.Rotator().ToString(),
		*Instance->GetBodyInertiaTensor().ToString());
}

void ASceneRecorder::StartPendingBodies()
{
	for (const auto& Pending : PendingBodies)
	{
		UPrimitiveComponent* Body = Pending.Get<1>().Get();
		if (!Body)
		{
			continue;
		}
		if (UCompoundBodyComponent* Compound = Cast<UCompoundBodyComponent>(Body))
		{
			Compound->Rebuild();
		}
		StartBody(Pending.Get<0>(), Body, Pending.Get<2>());
	}
	for (const auto& Held : JointBodies)
	{
		UPhysicsConstraintComponent* Joint = Held.Get<0>().Get();
		UPrimitiveComponent* Body1 = Held.Get<1>().Get();
		UPrimitiveComponent* Body2 = Held.Get<2>().Get();
		const bool bPending = PendingBodies.ContainsByPredicate([&](const TTuple<FString, TWeakObjectPtr<UPrimitiveComponent>, FBodySettings>& Pending)
		{
			const UPrimitiveComponent* Body = Pending.Get<1>().Get();
			return Body && (Body == Body1 || Body == Body2);
		});
		if (Joint && Body1 && bPending)
		{
			Joint->SetConstrainedComponents(Body1, NAME_None, Body2, NAME_None);
			UE_LOG(LogUnrealRs, Display, TEXT("joint %s bound again once its bodies started"), *Joint->GetOwner()->GetName());
		}
	}
	PendingBodies.Reset();
}

bool ASceneRecorder::Attach(const TArray<FString>& Tokens)
{
	if (Tokens.Num() != 3)
	{
		return false;
	}
	AActor* Child = nullptr;
	AActor* Parent = nullptr;
	for (const TPair<FString, TWeakObjectPtr<AActor>>& Pair : Actors)
	{
		if (Pair.Key == Tokens[1]) { Child = Pair.Value.Get(); }
		if (Pair.Key == Tokens[2]) { Parent = Pair.Value.Get(); }
	}
	if (!Child || !Parent)
	{
		UE_LOG(LogUnrealRs, Error, TEXT("attach: both actors must have been spawned by the script"));
		return false;
	}
	return Child->AttachToActor(Parent, FAttachmentTransformRules::KeepWorldTransform);
}

bool ASceneRecorder::Add(const TArray<FString>& Tokens)
{
	// add <Actor> <Name> box=|radius=|capsule= [loc=] [rot=] [scale=] [collision=] [parent=<Name>]
	if (Tokens.Num() < 4)
	{
		UE_LOG(LogUnrealRs, Error, TEXT("add: expected 'add <Actor> <Name> <shape> ...'"));
		return false;
	}
	AActor* Actor = nullptr;
	for (const TPair<FString, TWeakObjectPtr<AActor>>& Pair : Actors)
	{
		if (Pair.Key == Tokens[1]) { Actor = Pair.Value.Get(); }
	}
	if (!Actor || !Actor->GetRootComponent())
	{
		UE_LOG(LogUnrealRs, Error, TEXT("add: '%s' was not spawned by the script"), *Tokens[1]);
		return false;
	}
	const FString Name = Tokens[2];
	FVector Location = FVector::ZeroVector, Rotation = FVector::ZeroVector, Scale = FVector::OneVector;
	FVector Box = FVector::ZeroVector, Capsule = FVector::ZeroVector;
	double Radius = 0.0;
	TArray<FVector> Hull;
	FString Collision = TEXT("overlap"), ParentName;
	int32 Shapes = 0;
	for (int32 i = 3; i < Tokens.Num(); ++i)
	{
		FString Key, Value;
		if (!SplitPair(Tokens[i], Key, Value))
		{
			return false;
		}
		bool bOk = true;
		if (Key == TEXT("loc")) { bOk = ParseNumbers(Value, 3, Location); }
		else if (Key == TEXT("rot")) { bOk = ParseNumbers(Value, 3, Rotation); }
		else if (Key == TEXT("scale"))
		{
			double S;
			bOk = ParseNumber(Value, S) ? (Scale = FVector(S), true) : ParseNumbers(Value, 3, Scale);
		}
		else if (Key == TEXT("box")) { bOk = ParseNumbers(Value, 3, Box); ++Shapes; }
		else if (Key == TEXT("capsule")) { bOk = ParseNumbers(Value, 2, Capsule); ++Shapes; }
		else if (Key == TEXT("radius")) { bOk = ParseNumber(Value, Radius); ++Shapes; }
		else if (Key == TEXT("convex"))
		{
			TArray<FString> Points;
			Value.ParseIntoArray(Points, TEXT(";"));
			for (const FString& Point : Points)
			{
				FVector P;
				bOk &= ParseNumbers(Point, 3, P);
				Hull.Add(P);
			}
			bOk &= Hull.Num() >= 4;
			++Shapes;
		}
		else if (Key == TEXT("collision")) { Collision = Value; }
		else if (Key == TEXT("parent")) { ParentName = Value; }
		else
		{
			UE_LOG(LogUnrealRs, Error, TEXT("add: '%s' is not supported by the recorder"), *Key);
			return false;
		}
		if (!bOk)
		{
			return false;
		}
	}
	if (Shapes != 1)
	{
		UE_LOG(LogUnrealRs, Error, TEXT("add: give exactly one of box=, capsule=, radius=, convex="));
		return false;
	}
	FName Profile;
	if (Collision == TEXT("block")) { Profile = UCollisionProfile::BlockAll_ProfileName; }
	else if (Collision == TEXT("overlap")) { Profile = TEXT("OverlapAll"); }
	else if (Collision == TEXT("ignore")) { Profile = UCollisionProfile::NoCollision_ProfileName; }
	else { return false; }

	USceneComponent* Parent = Actor->GetRootComponent();
	if (!ParentName.IsEmpty())
	{
		TWeakObjectPtr<USceneComponent>* Found = Components.Find(Tokens[1] + TEXT(".") + ParentName);
		if (!Found || !Found->IsValid())
		{
			UE_LOG(LogUnrealRs, Error, TEXT("add: '%s' has no component '%s'"), *Tokens[1], *ParentName);
			return false;
		}
		Parent = Found->Get();
	}
	if (UCompoundBodyComponent* Compound = Cast<UCompoundBodyComponent>(Actor->GetRootComponent()))
	{
		if (Collision != TEXT("block"))
		{
			UE_LOG(LogUnrealRs, Error, TEXT("add: the shapes of a compound body must have collision=block"));
			return false;
		}
		// A marker at the shape's place, to record it by, and the shape itself
		// in the body's setup, placed relative to the body.
		USceneComponent* Marker = NewObject<USceneComponent>(Actor, FName(*Name));
		Marker->SetMobility(EComponentMobility::Movable);
		Marker->SetupAttachment(Parent);
		Marker->SetRelativeTransform(FTransform(FRotator(Rotation.X, Rotation.Y, Rotation.Z), Location, Scale));
		Marker->RegisterComponent();
		Actor->AddInstanceComponent(Marker);
		const FTransform Local = Marker->GetComponentTransform().GetRelativeTransform(Compound->GetComponentTransform());
		const FVector S = Local.GetScale3D().GetAbs();
		FKAggregateGeom& Geom = Compound->Setup()->AggGeom;
		if (Box != FVector::ZeroVector)
		{
			FKBoxElem E(2.0 * Box.X * S.X, 2.0 * Box.Y * S.Y, 2.0 * Box.Z * S.Z);
			E.Center = Local.GetLocation();
			E.Rotation = Local.Rotator();
			Geom.BoxElems.Add(E);
		}
		else if (Capsule != FVector::ZeroVector)
		{
			FKSphylElem E;
			E.Radius = Capsule.X * FMath::Max(S.X, S.Y);
			E.Length = 2.0 * (Capsule.Y * S.Z - E.Radius);
			E.Center = Local.GetLocation();
			E.Rotation = Local.Rotator();
			Geom.SphylElems.Add(E);
		}
		else if (Hull.Num() > 0)
		{
			FKConvexElem E;
			for (const FVector& P : Hull)
			{
				E.VertexData.Add(P * S);
			}
			E.UpdateElemBox();
			E.SetTransform(FTransform(Local.GetRotation(), Local.GetLocation()));
			Geom.ConvexElems.Add(E);
		}
		else
		{
			FKSphereElem E(Radius * S.X);
			E.Center = Local.GetLocation();
			Geom.SphereElems.Add(E);
		}
		Components.Add(Tokens[1] + TEXT(".") + Name, Marker);
		ComponentOrder.Add(Tokens[1] + TEXT(".") + Name);
		return true;
	}
	if (Hull.Num() > 0)
	{
		UE_LOG(LogUnrealRs, Error, TEXT("add: convex= only on a compound body"));
		return false;
	}
	UShapeComponent* Shape = nullptr;
	if (Box != FVector::ZeroVector)
	{
		UBoxComponent* B = NewObject<UBoxComponent>(Actor, FName(*Name));
		B->SetBoxExtent(Box, false);
		Shape = B;
	}
	else if (Capsule != FVector::ZeroVector)
	{
		UCapsuleComponent* C = NewObject<UCapsuleComponent>(Actor, FName(*Name));
		C->SetCapsuleSize(Capsule.X, Capsule.Y, false);
		Shape = C;
	}
	else
	{
		USphereComponent* S = NewObject<USphereComponent>(Actor, FName(*Name));
		S->SetSphereRadius(Radius, false);
		Shape = S;
	}
	Shape->SetMobility(EComponentMobility::Movable);
	Shape->SetCollisionProfileName(Profile);
	Shape->SetupAttachment(Parent);
	Shape->SetRelativeTransform(FTransform(FRotator(Rotation.X, Rotation.Y, Rotation.Z), Location, Scale));
	Shape->RegisterComponent();
	Actor->AddInstanceComponent(Shape);
	Components.Add(Tokens[1] + TEXT(".") + Name, Shape);
	ComponentOrder.Add(Tokens[1] + TEXT(".") + Name);
	return true;
}

bool ASceneRecorder::Input(const TArray<FString>& Tokens)
{
	if (Tokens.Num() < 2)
	{
		return false;
	}
	FWalker* Walker = Walkers.Find(Tokens[1]);
	if (!Walker)
	{
		UE_LOG(LogUnrealRs, Error, TEXT("input: '%s' is not a character"), *Tokens[1]);
		return false;
	}
	for (int32 i = 2; i < Tokens.Num(); ++i)
	{
		FString Key, Value;
		if (!SplitPair(Tokens[i], Key, Value))
		{
			return false;
		}
		if (Key == TEXT("walk"))
		{
			// x,y, or x,y,z: swimming also takes input up and down.
			if (!ParseNumbers(Value, 2, Walker->WalkInput) && !ParseNumbers(Value, 3, Walker->WalkInput))
			{
				return false;
			}
		}
		else if (Key == TEXT("jump") && (Value == TEXT("true") || Value == TEXT("false")))
		{
			Walker->bJump = Value == TEXT("true");
		}
		else if (Key == TEXT("crouch") && (Value == TEXT("true") || Value == TEXT("false")))
		{
			Walker->bCrouch = Value == TEXT("true");
		}
		else if (Key == TEXT("control"))
		{
			// The controller's control rotation, pitch,yaw,roll (ai=true or player=true).
			FVector R;
			AController* Controller = ControllerOf(Tokens[1]);
			if (!Controller || !ParseNumbers(Value, 3, R))
			{
				return false;
			}
			Controller->SetControlRotation(FRotator(R.X, R.Y, R.Z));
		}
		else if (!HoldInput(Tokens[1], Key, Value))
		{
			return false;
		}
	}
	return true;
}

void ASceneRecorder::RecordFrame()
{
	for (TPair<FString, FWalker>& Pair : Walkers)
	{
		// Movement modes are not compared, but logged where they change.
		const ACharacter* Character = Pair.Value.Character.Get();
		if (!Character)
		{
			continue;
		}
		const UCharacterMovementComponent* Movement = Character->GetCharacterMovement();
		const int32 Mode = int32(Movement->MovementMode.GetValue());
		if (Mode != Pair.Value.LastMode)
		{
			Pair.Value.LastMode = Mode;
			const APhysicsVolume* Volume = Movement->GetPhysicsVolume();
			UE_LOG(LogUnrealRs, Display, TEXT("frame %lld: %s mode %s, volume %s, velocity %s"), Frame, *Pair.Key,
				*UEnum::GetValueAsString(Movement->MovementMode.GetValue()),
				Volume ? *Volume->GetName() : TEXT("none"), *Movement->Velocity.ToString());
		}
	}
	TArray<FString> Poses;
	for (const TPair<FString, TWeakObjectPtr<AActor>>& Pair : Actors)
	{
		const AActor* Actor = Pair.Value.Get();
		if (!IsValid(Actor))
		{
			continue;
		}
		const FVector L = Actor->GetActorLocation();
		const FRotator R = Actor->GetActorRotation();
		Poses.Add(FString::Printf(TEXT("\"%s\":{\"loc\":[%s,%s,%s],\"rot\":[%s,%s,%s]}"), *Pair.Key,
			*Num(L.X), *Num(L.Y), *Num(L.Z), *Num(R.Pitch), *Num(R.Yaw), *Num(R.Roll)));
	}
	for (const FString& Key : ComponentOrder)
	{
		const USceneComponent* Component = Components.FindRef(Key).Get();
		if (!IsValid(Component) || !IsValid(Component->GetOwner()))
		{
			continue;
		}
		const FVector L = Component->GetComponentLocation();
		const FRotator R = Component->GetComponentRotation();
		Poses.Add(FString::Printf(TEXT("\"%s\":{\"loc\":[%s,%s,%s],\"rot\":[%s,%s,%s]}"), *Key,
			*Num(L.X), *Num(L.Y), *Num(L.Z), *Num(R.Pitch), *Num(R.Yaw), *Num(R.Roll)));
	}
	// Each AI's path, when it differs from the one last recorded.
	TArray<FString> Paths;
	for (const TPair<FString, TWeakObjectPtr<AConformanceAIController>>& Pair : AIs)
	{
		const AConformanceAIController* Controller = Pair.Value.Get();
		const UPathFollowingComponent* Following = Controller ? Controller->GetPathFollowingComponent() : nullptr;
		TArray<FVector> Points;
		if (Following && Following->GetPath().IsValid() && Following->GetPath()->IsValid())
		{
			for (const FNavPathPoint& Point : Following->GetPath()->GetPathPoints())
			{
				Points.Add(Point.Location);
			}
		}
		TArray<FVector>& Last = LastPaths.FindOrAdd(Pair.Key);
		if (Points == Last)
		{
			continue;
		}
		Last = Points;
		TArray<FString> Texts;
		for (const FVector& P : Points)
		{
			Texts.Add(FString::Printf(TEXT("[%s,%s,%s]"), *Num(P.X), *Num(P.Y), *Num(P.Z)));
		}
		Paths.Add(FString::Printf(TEXT("\"%s\":[%s]"), *Pair.Key, *FString::Join(Texts, TEXT(","))));
	}
	CollectFrameworkEvents();
	TArray<FString> Events;
	for (const FString& Event : PendingEvents)
	{
		Events.Add(FString::Printf(TEXT("\"%s\""), *Event));
	}
	PendingEvents.Reset();
	const FString PathText = Paths.Num() > 0
		? FString::Printf(TEXT(",\"paths\":{%s}"), *FString::Join(Paths, TEXT(",")))
		: FString();
	Recording.Add(FString::Printf(TEXT("{\"frame\":%lld,\"time\":%s,\"actors\":{%s},\"events\":[%s]%s}"),
		Frame, *Num(Time), *FString::Join(Poses, TEXT(",")), *FString::Join(Events, TEXT(",")), *PathText));
}

void ASceneRecorder::Finish()
{
	bDone = true;
	SetActorTickEnabled(false);
	FString Text = FString::Join(Recording, TEXT("\n"));
	Text += TEXT("\n");
	if (!FFileHelper::SaveStringToFile(Text, *OutPath, FFileHelper::EEncodingOptions::ForceUTF8WithoutBOM))
	{
		Fail(FString::Printf(TEXT("cannot write %s"), *OutPath));
		return;
	}
	UE_LOG(LogUnrealRs, Display, TEXT("Recorded %lld frames to %s"), Frame, *OutPath);
	FPlatformMisc::RequestExitWithStatus(false, 0, TEXT("UnrealRsSceneRecorder"));
}

void ASceneRecorder::Fail(const FString& Message)
{
	bDone = true;
	SetActorTickEnabled(false);
	UE_LOG(LogUnrealRs, Error, TEXT("%s"), *Message);
	FPlatformMisc::RequestExitWithStatus(false, 1, TEXT("UnrealRsSceneRecorder"));
}

AActor* ASceneRecorder::FindActor(const FString& Name) const
{
	for (const TPair<FString, TWeakObjectPtr<AActor>>& Pair : Actors)
	{
		if (Pair.Key == Name)
		{
			return Pair.Value.Get();
		}
	}
	return nullptr;
}

namespace
{
	/** Sets an ARecastNavMesh property by its Unreal name. CellSize, CellHeight and
	 *  AgentMaxStepHeight are set for every resolution. */
	bool SetNavMeshProperty(ARecastNavMesh* NavMesh, const FString& Key, const FString& Value)
	{
		double V = 0.0;
		const bool bNumber = ParseNumber(Value, V);
		for (uint8 R = 0; R < (uint8)ENavigationDataResolution::MAX; ++R)
		{
			const ENavigationDataResolution Resolution = (ENavigationDataResolution)R;
			if (Key == TEXT("CellSize") && bNumber) { NavMesh->SetCellSize(Resolution, float(V)); }
			else if (Key == TEXT("CellHeight") && bNumber) { NavMesh->SetCellHeight(Resolution, float(V)); }
			else if (Key == TEXT("AgentMaxStepHeight") && bNumber) { NavMesh->SetAgentMaxStepHeight(Resolution, float(V)); }
			else { break; }
			if (R + 1 == (uint8)ENavigationDataResolution::MAX) { return true; }
		}
		FProperty* Property = FindFProperty<FProperty>(ARecastNavMesh::StaticClass(), *Key);
		if (FBoolProperty* Bool = CastField<FBoolProperty>(Property))
		{
			if (Value != TEXT("true") && Value != TEXT("false"))
			{
				return false;
			}
			Bool->SetPropertyValue_InContainer(NavMesh, Value == TEXT("true"));
			return true;
		}
		if (!bNumber)
		{
			return false;
		}
		if (FFloatProperty* Float = CastField<FFloatProperty>(Property))
		{
			Float->SetPropertyValue_InContainer(NavMesh, float(V));
			return true;
		}
		if (FDoubleProperty* Double = CastField<FDoubleProperty>(Property))
		{
			Double->SetPropertyValue_InContainer(NavMesh, V);
			return true;
		}
		if (FIntProperty* Int = CastField<FIntProperty>(Property))
		{
			Int->SetPropertyValue_InContainer(NavMesh, int32(V));
			return true;
		}
		return false;
	}
}

bool ASceneRecorder::NavMesh(const TArray<FString>& Tokens)
{
	// navmesh min=x,y,z max=x,y,z [<ARecastNavMesh property>=<value> ...]
	FVector Min = FVector::ZeroVector, Max = FVector::ZeroVector;
	bool bMin = false, bMax = false;
	NavSettings.Reset();
	for (int32 i = 1; i < Tokens.Num(); ++i)
	{
		FString Key, Value;
		if (!SplitPair(Tokens[i], Key, Value))
		{
			return false;
		}
		if (Key == TEXT("min")) { bMin = ParseNumbers(Value, 3, Min); if (!bMin) { return false; } }
		else if (Key == TEXT("max")) { bMax = ParseNumbers(Value, 3, Max); if (!bMax) { return false; } }
		else
		{
			// Checked on the class defaults, which also seed the navmesh when it is created.
			if (!SetNavMeshProperty(GetMutableDefault<ARecastNavMesh>(), Key, Value))
			{
				UE_LOG(LogUnrealRs, Error, TEXT("navmesh: cannot set %s=%s"), *Key, *Value);
				return false;
			}
			NavSettings.Emplace(Key, Value);
		}
	}
	if (!bMin || !bMax)
	{
		UE_LOG(LogUnrealRs, Error, TEXT("navmesh: needs min=x,y,z max=x,y,z"));
		return false;
	}
	UNavigationSystemV1* Nav = Cast<UNavigationSystemV1>(GetWorld()->GetNavigationSystem());
	if (!Nav)
	{
		UE_LOG(LogUnrealRs, Error, TEXT("navmesh: the world has no navigation system"));
		return false;
	}
	FConformanceNavigationBounds::Add(*Nav, FBox(Min, Max));
	bNavPending = true;
	bNavConfigured = false;
	NavWaitTicks = 0;
	return true;
}

bool ASceneRecorder::UpdateNavBuild()
{
	UNavigationSystemV1* Nav = Cast<UNavigationSystemV1>(GetWorld()->GetNavigationSystem());
	if (!Nav)
	{
		Fail(TEXT("navmesh: no navigation system"));
		return false;
	}
	++NavWaitTicks;
	ARecastNavMesh* NavMesh = Cast<ARecastNavMesh>(Nav->GetDefaultNavDataInstance(
		NavWaitTicks > 30 ? FNavigationSystem::Create : FNavigationSystem::DontCreate));
	if (!NavMesh)
	{
		if (NavWaitTicks > 600)
		{
			Fail(TEXT("navmesh: no navmesh was created"));
		}
		return false;
	}
	if (!bNavConfigured)
	{
		for (const TPair<FString, FString>& Setting : NavSettings)
		{
			SetNavMeshProperty(NavMesh, Setting.Key, Setting.Value);
		}
		NavMesh->RebuildAll();
		bNavConfigured = true;
		NavWaitTicks = 0;
		return false;
	}
	if (Nav->IsNavigationBuildInProgress() || NavWaitTicks < 5)
	{
		if (NavWaitTicks % 600 == 0)
		{
			UE_LOG(LogUnrealRs, Display, TEXT("navmesh: still building after %d ticks, %d tasks left, %d running"),
				NavWaitTicks, Nav->GetNumRemainingBuildTasks(), Nav->GetNumRunningBuildTasks());
		}
		if (NavWaitTicks > 3000)
		{
			Fail(TEXT("navmesh: the build did not finish"));
		}
		return false;
	}
	UE_LOG(LogUnrealRs, Display, TEXT("navmesh built after %d ticks: AgentRadius %g AgentHeight %g MaxStep %g MaxSlope %g CellSize %g CellHeight %g"),
		NavWaitTicks, NavMesh->AgentRadius, NavMesh->AgentHeight,
		NavMesh->GetAgentMaxStepHeight(ENavigationDataResolution::Default), NavMesh->AgentMaxSlope,
		NavMesh->GetCellSize(ENavigationDataResolution::Default), NavMesh->GetCellHeight(ENavigationDataResolution::Default));
	DumpNavMesh(false);
	bNavPending = false;
	for (const TWeakObjectPtr<UMovementComponent>& Movement : FrozenMovements)
	{
		if (Movement.IsValid())
		{
			Movement->SetComponentTickEnabled(true);
		}
	}
	FrozenMovements.Reset();
	TArray<FString> Lines2 = MoveTemp(DeferredLines);
	DeferredLines.Reset();
	for (const FString& Line : Lines2)
	{
		if (!RunCommand(Line))
		{
			Fail(FString::Printf(TEXT("cannot replay '%s'"), *Line.TrimStartAndEnd()));
			return false;
		}
	}
	return true;
}

void ASceneRecorder::DumpNavMesh(bool bAppend)
{
	UNavigationSystemV1* Nav = Cast<UNavigationSystemV1>(GetWorld()->GetNavigationSystem());
	const ARecastNavMesh* NavMesh = Nav ? Cast<ARecastNavMesh>(Nav->GetDefaultNavDataInstance(FNavigationSystem::DontCreate)) : nullptr;
	if (!NavMesh)
	{
		return;
	}
	TArray<FString> Out;
	int32 Count = 0;
	TArray<FNavTileRef> Tiles;
	NavMesh->GetAllNavMeshTiles(Tiles);
	for (int32 TileIndex = 0; TileIndex < Tiles.Num(); ++TileIndex)
	{
		const FNavTileRef Tile = Tiles[TileIndex];
		TArray<FNavPoly> Polys;
		if (!NavMesh->GetPolysInTile(Tile, Polys))
		{
			continue;
		}
		for (const FNavPoly& Poly : Polys)
		{
			TArray<FVector> Verts;
			NavMesh->GetPolyVerts(Poly.Ref, Verts);
			TArray<FString> Texts;
			for (const FVector& V : Verts)
			{
				Texts.Add(FString::Printf(TEXT("%s,%s,%s"), *Num(V.X), *Num(V.Y), *Num(V.Z)));
			}
			Out.Add(FString::Printf(TEXT("tile %d poly %s%s"), TileIndex, *FString::Join(Texts, TEXT(" ")),
				*NavPolySuffix(NavMesh, Poly.Ref)));
			++Count;
		}
	}
	DumpNavLinks(NavMesh, Out);
	// `navdump` adds the mesh as it is then, after a `# frame <n>` line.
	FString Text = FString::Join(Out, TEXT("\n")) + TEXT("\n");
	if (bAppend)
	{
		Text = FString::Printf(TEXT("# frame %d%s\n"), int32(Frame),
			Nav->IsNavigationBuildInProgress() ? TEXT(" (building)") : TEXT("")) + Text;
	}
	FFileHelper::SaveStringToFile(Text, *(OutPath + TEXT(".nav")), FFileHelper::EEncodingOptions::AutoDetect,
		&IFileManager::Get(), bAppend ? FILEWRITE_Append : FILEWRITE_None);
	UE_LOG(LogUnrealRs, Display, TEXT("navmesh: %d polygons, written to %s.nav"), Count, *OutPath);
}

bool ASceneRecorder::MoveTo(const TArray<FString>& Tokens)
{
	// moveto <Pawn> <x,y,z | Actor> [acceptance=] [overlap=] [pathfinding=] [project=] [strafe=] [partial=]
	if (Tokens.Num() < 3)
	{
		return false;
	}
	TWeakObjectPtr<AConformanceAIController>* Found = AIs.Find(Tokens[1]);
	AConformanceAIController* Controller = Found ? Found->Get() : nullptr;
	if (!Controller)
	{
		UE_LOG(LogUnrealRs, Error, TEXT("moveto: '%s' is not a character spawned with ai=true"), *Tokens[1]);
		return false;
	}
	FVector Dest;
	AActor* Goal = nullptr;
	if (!ParseNumbers(Tokens[2], 3, Dest))
	{
		Goal = FindActor(Tokens[2]);
		if (!Goal)
		{
			UE_LOG(LogUnrealRs, Error, TEXT("moveto: no location or actor '%s'"), *Tokens[2]);
			return false;
		}
	}
	double Acceptance = -1.0;
	bool bOverlap = true, bPathfinding = true, bProject = false, bStrafe = true, bPartial = true;
	UClass* Filter = nullptr;
	for (int32 i = 3; i < Tokens.Num(); ++i)
	{
		FString Key, Value;
		if (!SplitPair(Tokens[i], Key, Value))
		{
			return false;
		}
		const bool bTrue = Value == TEXT("true");
		const bool bBool = bTrue || Value == TEXT("false");
		if (Key == TEXT("acceptance")) { if (!ParseNumber(Value, Acceptance)) { return false; } }
		else if (Key == TEXT("overlap") && bBool) { bOverlap = bTrue; }
		else if (Key == TEXT("pathfinding") && bBool) { bPathfinding = bTrue; }
		else if (Key == TEXT("project") && bBool) { bProject = bTrue; }
		else if (Key == TEXT("strafe") && bBool) { bStrafe = bTrue; }
		else if (Key == TEXT("partial") && bBool) { bPartial = bTrue; }
		else if (Key == TEXT("filter") && (Filter = FindNavFilter(Value)) != nullptr) {}
		else
		{
			UE_LOG(LogUnrealRs, Error, TEXT("moveto: '%s' is not supported"), *Tokens[i]);
			return false;
		}
	}
	const EPathFollowingRequestResult::Type Result = Goal
		? Controller->MoveToActor(Goal, float(Acceptance), bOverlap, bPathfinding, bStrafe, Filter, bPartial)
		: Controller->MoveToLocation(Dest, float(Acceptance), bOverlap, bPathfinding, bProject, bStrafe, Filter, bPartial);
	const TCHAR* Name = Result == EPathFollowingRequestResult::RequestSuccessful ? TEXT("RequestSuccessful")
		: Result == EPathFollowingRequestResult::AlreadyAtGoal ? TEXT("AlreadyAtGoal") : TEXT("Failed");
	PendingEvents.Add(FString::Printf(TEXT("MoveRequest %s %s"), *Tokens[1], Name));
	static bool bLogged = false;
	if (!bLogged)
	{
		bLogged = true;
		const UConformancePathFollowing* Following = Cast<UConformancePathFollowing>(Controller->GetPathFollowingComponent());
		UE_LOG(LogUnrealRs, Display, TEXT("path following: %s"),
			Following ? *Following->DescribeSettings() : TEXT("(not the conformance component)"));
	}
	return true;
}

bool ASceneRecorder::StopMove(const TArray<FString>& Tokens)
{
	if (Tokens.Num() != 2)
	{
		return false;
	}
	TWeakObjectPtr<AConformanceAIController>* Found = AIs.Find(Tokens[1]);
	AConformanceAIController* Controller = Found ? Found->Get() : nullptr;
	if (!Controller)
	{
		UE_LOG(LogUnrealRs, Error, TEXT("stopmove: '%s' is not a character spawned with ai=true"), *Tokens[1]);
		return false;
	}
	Controller->StopMovement();
	return true;
}
