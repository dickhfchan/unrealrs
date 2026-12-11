#include "SceneRecorder.h"

#include "Components/BoxComponent.h"
#include "Components/CapsuleComponent.h"
#include "Engine/CollisionProfile.h"
#include "Engine/World.h"
#include "GameFramework/Character.h"
#include "GameFramework/CharacterMovementComponent.h"
#include "GameFramework/WorldSettings.h"
#include "HAL/PlatformMisc.h"
#include "Misc/CommandLine.h"
#include "Misc/FileHelper.h"
#include "Misc/Parse.h"

DEFINE_LOG_CATEGORY_STATIC(LogUnrealRs, Log, All);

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
	FString ScenePath;
	if (!FParse::Value(CommandLine, TEXT("UnrealRsScene="), ScenePath) ||
		!FParse::Value(CommandLine, TEXT("UnrealRsOut="), OutPath))
	{
		Fail(TEXT("pass -UnrealRsScene=<scene.ues> and -UnrealRsOut=<out.jsonl>"));
		return;
	}
	bInstantAccel = FParse::Param(CommandLine, TEXT("UnrealRsInstantAccel"));

	FString Source;
	if (!FFileHelper::LoadFileToString(Source, *ScenePath))
	{
		Fail(FString::Printf(TEXT("cannot read %s"), *ScenePath));
		return;
	}
	Source.ParseIntoArrayLines(Lines, false);
	UE_LOG(LogUnrealRs, Display, TEXT("Replaying %s (%d lines)%s"), *ScenePath, Lines.Num(),
		bInstantAccel ? TEXT(" with instant acceleration") : TEXT(""));

	// Build the scene now, so everything it spawns ticks from the first frame on.
	if (!RunCommandsUntilFrames() && !bDone)
	{
		Finish();
	}
}

void ASceneRecorder::Tick(float DeltaSeconds)
{
	Super::Tick(DeltaSeconds);
	if (bDone)
	{
		return;
	}
	if (Frame > 0)
	{
		RecordFrame();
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
	if (Command == TEXT("run"))
	{
		if (Tokens.Num() != 2 || !Tokens[1].IsNumeric())
		{
			UE_LOG(LogUnrealRs, Error, TEXT("run: only 'run <frames>' at the default dt is supported"));
			return false;
		}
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
		else
		{
			return false;
		}
	}
	return true;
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

	FVector Location = FVector::ZeroVector;
	FVector Rotation = FVector::ZeroVector;
	FVector Box = FVector::ZeroVector;
	FVector Capsule = FVector::ZeroVector;
	FVector Walk = FVector::ZeroVector;
	bool bHasBox = false, bHasCapsule = false, bHasWalk = false;
	FString Collision = TEXT("overlap");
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
		else if (Key == TEXT("box")) { bOk = bHasBox = ParseNumbers(Value, 3, Box); }
		else if (Key == TEXT("capsule")) { bOk = bHasCapsule = ParseNumbers(Value, 2, Capsule); }
		else if (Key == TEXT("walk")) { bOk = bHasWalk = ParseNumbers(Value, 2, Walk); }
		else if (Key == TEXT("collision")) { Collision = Value; }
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

	const FTransform Transform(FRotator(Rotation.X, Rotation.Y, Rotation.Z), Location);
	FActorSpawnParameters Params;
	Params.Name = FName(*Name);
	Params.SpawnCollisionHandlingOverride = ESpawnActorCollisionHandlingMethod::AlwaysSpawn;

	AActor* Actor = nullptr;
	if (Class == TEXT("Pawn") && bHasCapsule && bHasWalk && Collision == TEXT("block"))
	{
		// Deferred, so the settings below are in place when the character initializes:
		// ACharacter only picks its default movement mode during spawn, and only for a
		// controller-less character if bRunPhysicsWithNoController is already set.
		ACharacter* Character = GetWorld()->SpawnActorDeferred<ACharacter>(ACharacter::StaticClass(), Transform,
			nullptr, nullptr, ESpawnActorCollisionHandlingMethod::AlwaysSpawn);
		if (!Character)
		{
			return false;
		}
		Character->AutoPossessAI = EAutoPossessAI::Disabled;
		Character->GetCapsuleComponent()->SetCapsuleSize(Capsule.X, Capsule.Y);
		UCharacterMovementComponent* Movement = Character->GetCharacterMovement();
		// The script's characters have no controller; move them anyway.
		Movement->bRunPhysicsWithNoController = true;
		if (bInstantAccel)
		{
			Movement->MaxAcceleration = 1.0e7f;
			Movement->GroundFriction = 1.0e3f;
		}
		Character->FinishSpawning(Transform);
		if (Movement->MovementMode == MOVE_None)
		{
			UE_LOG(LogUnrealRs, Error, TEXT("spawn: '%s' has no movement mode, so it would never move"), *Name);
			return false;
		}
		// Input must be applied before the movement component consumes it.
		Movement->AddTickPrerequisiteActor(this);
		Character->AddTickPrerequisiteActor(this);
		Walkers.Add(Name, FWalker{Character, Walk, false});
		Actor = Character;
	}
	else if (Class == TEXT("Actor") && bHasBox && !bHasCapsule && !bHasWalk)
	{
		Actor = GetWorld()->SpawnActor<AActor>(AActor::StaticClass(), Transform, Params);
		if (!Actor)
		{
			return false;
		}
		UBoxComponent* Shape = NewObject<UBoxComponent>(Actor, TEXT("Box"));
		Shape->SetBoxExtent(Box, false);
		Shape->SetCollisionProfileName(Profile);
		Actor->SetRootComponent(Shape);
		Shape->RegisterComponent();
		Actor->SetActorTransform(Transform);
	}
	else
	{
		UE_LOG(LogUnrealRs, Error, TEXT("spawn: the recorder supports 'Actor' with box= and 'Pawn' with capsule= collision=block walk="));
		return false;
	}
	Actors.Emplace(Name, Actor);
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
			if (!ParseNumbers(Value, 2, Walker->WalkInput))
			{
				return false;
			}
		}
		else if (Key == TEXT("jump") && (Value == TEXT("true") || Value == TEXT("false")))
		{
			Walker->bJump = Value == TEXT("true");
		}
		else
		{
			return false;
		}
	}
	return true;
}

void ASceneRecorder::RecordFrame()
{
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
	Recording.Add(FString::Printf(TEXT("{\"frame\":%lld,\"time\":%s,\"actors\":{%s}}"),
		Frame, *Num(Time), *FString::Join(Poses, TEXT(","))));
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
