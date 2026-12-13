// Player input and cameras: `input <Pawn> move= look=` feed a player-controlled
// character as the UE templates' Move and Look actions do (AddMovementInput
// along the control rotation's yaw, AddControllerYawInput and
// AddControllerPitchInput), the pawn flags bUseControllerRotationPitch/Yaw/Roll
// on spawn, and `camera <Actor> [Name] ...` adds a stock USpringArmComponent
// (when any arm setting is given) and UCameraComponent, recorded as
// "Actor.Name". Kept apart from SceneRecorder.cpp so input touches it little.

#include "SceneRecorder.h"

#include "Camera/CameraComponent.h"
#include "Camera/PlayerCameraManager.h"
#include "GameFramework/Character.h"
#include "GameFramework/Controller.h"
#include "GameFramework/PlayerController.h"
#include "GameFramework/SpringArmComponent.h"

DEFINE_LOG_CATEGORY_STATIC(LogUnrealRsInput, Log, All);

namespace
{
	bool ParseInputNumber(const FString& Text, double& Out)
	{
		if (!FCString::IsNumeric(*Text))
		{
			return false;
		}
		Out = FCString::Atod(*Text);
		return true;
	}

	/** "a,b" or "a,b,c" (Count of them). */
	bool ParseInputNumbers(const FString& Text, int32 Count, FVector& Out)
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
			if (!ParseInputNumber(Parts[i], V))
			{
				return false;
			}
			Out[i] = V;
		}
		return true;
	}

	bool ParseFlag(const FString& Value, bool& Out)
	{
		if (Value != TEXT("true") && Value != TEXT("false"))
		{
			return false;
		}
		Out = Value == TEXT("true");
		return true;
	}
}

bool ASceneRecorder::IsPawnProperty(const FString& Key)
{
	return Key == TEXT("bUseControllerRotationPitch") || Key == TEXT("bUseControllerRotationYaw") ||
		Key == TEXT("bUseControllerRotationRoll");
}

bool ASceneRecorder::SetPawnProperty(APawn* Pawn, const FString& Key, const FString& Value)
{
	bool bFlag;
	if (!ParseFlag(Value, bFlag))
	{
		return false;
	}
	if (Key == TEXT("bUseControllerRotationPitch")) { Pawn->bUseControllerRotationPitch = bFlag; }
	else if (Key == TEXT("bUseControllerRotationYaw")) { Pawn->bUseControllerRotationYaw = bFlag; }
	else if (Key == TEXT("bUseControllerRotationRoll")) { Pawn->bUseControllerRotationRoll = bFlag; }
	else { return false; }
	return true;
}

bool ASceneRecorder::HoldInput(const FString& Name, const FString& Key, const FString& Value)
{
	if (Key != TEXT("move") && Key != TEXT("look"))
	{
		return false;
	}
	FVector V;
	if (!ParseInputNumbers(Value, 2, V))
	{
		return false;
	}
	if (!Players.Contains(Name))
	{
		UE_LOG(LogUnrealRsInput, Error, TEXT("input: %s= needs a player=true character, and '%s' is not one"), *Key,
			*Name);
		return false;
	}
	FHeldInput& Held = HeldInputs.FindOrAdd(Name);
	(Key == TEXT("move") ? Held.Move : Held.Look) = FVector2D(V.X, V.Y);
	return true;
}

void ASceneRecorder::ApplyHeldInput(const FString& Name, ACharacter* Character)
{
	const FHeldInput* Held = HeldInputs.Find(Name);
	AController* Controller = Character->GetController();
	if (!Held || !Controller)
	{
		return;
	}
	// As the templates' IA_Move: Y forward and X right along the control yaw.
	if (!Held->Move.IsZero())
	{
		const FRotator Yaw(0.0, Controller->GetControlRotation().Yaw, 0.0);
		const FRotationMatrix Axes(Yaw);
		Character->AddMovementInput(Axes.GetUnitAxis(EAxis::X), Held->Move.Y);
		Character->AddMovementInput(Axes.GetUnitAxis(EAxis::Y), Held->Move.X);
	}
	// As the templates' IA_Look.
	if (!Held->Look.IsZero())
	{
		Character->AddControllerYawInput(Held->Look.X);
		Character->AddControllerPitchInput(Held->Look.Y);
	}
}

bool ASceneRecorder::Camera(const TArray<FString>& Tokens)
{
	if (Tokens.Num() < 2)
	{
		return false;
	}
	AActor* Actor = FindActor(Tokens[1]);
	if (!Actor || !Actor->GetRootComponent())
	{
		UE_LOG(LogUnrealRsInput, Error, TEXT("camera: no actor '%s'"), *Tokens[1]);
		return false;
	}
	int32 First = 2;
	FString Name = TEXT("Camera");
	if (Tokens.Num() > 2 && !Tokens[2].Contains(TEXT("=")))
	{
		Name = Tokens[2];
		First = 3;
	}
	// Any arm setting gives the camera an arm; loc=, rot= and pawncontrol= then
	// place the arm.
	bool bArm = false;
	for (int32 i = First; i < Tokens.Num(); ++i)
	{
		FString Key, Value;
		Tokens[i].Split(TEXT("="), &Key, &Value);
		bArm |= Key == TEXT("arm") || Key == TEXT("socket") || Key == TEXT("target") || Key == TEXT("probe") ||
			Key == TEXT("collision") || Key == TEXT("lag") || Key == TEXT("inherit");
	}
	USpringArmComponent* Arm = nullptr;
	if (bArm)
	{
		Arm = NewObject<USpringArmComponent>(Actor, *(Name + TEXT("Arm")));
		Arm->SetupAttachment(Actor->GetRootComponent());
	}
	UCameraComponent* Camera = NewObject<UCameraComponent>(Actor, *Name);
	if (Arm)
	{
		Camera->SetupAttachment(Arm, USpringArmComponent::SocketName);
	}
	else
	{
		Camera->SetupAttachment(Actor->GetRootComponent());
	}
	USceneComponent* Placed = Arm ? static_cast<USceneComponent*>(Arm) : Camera;
	for (int32 i = First; i < Tokens.Num(); ++i)
	{
		FString Key, Value;
		if (!Tokens[i].Split(TEXT("="), &Key, &Value))
		{
			return false;
		}
		FVector V;
		double D;
		bool bFlag;
		bool bOk = true;
		if (Key == TEXT("loc")) { bOk = ParseInputNumbers(Value, 3, V); Placed->SetRelativeLocation(V); }
		else if (Key == TEXT("rot")) { bOk = ParseInputNumbers(Value, 3, V); Placed->SetRelativeRotation(FRotator(V.X, V.Y, V.Z)); }
		else if (Key == TEXT("fov")) { bOk = ParseInputNumber(Value, D); Camera->SetFieldOfView(float(D)); }
		else if (Key == TEXT("pawncontrol"))
		{
			bOk = ParseFlag(Value, bFlag);
			if (Arm) { Arm->bUsePawnControlRotation = bFlag; } else { Camera->bUsePawnControlRotation = bFlag; }
		}
		else if (Key == TEXT("arm")) { bOk = ParseInputNumber(Value, D); Arm->TargetArmLength = float(D); }
		else if (Key == TEXT("socket")) { bOk = ParseInputNumbers(Value, 3, V); Arm->SocketOffset = V; }
		else if (Key == TEXT("target")) { bOk = ParseInputNumbers(Value, 3, V); Arm->TargetOffset = V; }
		else if (Key == TEXT("probe")) { bOk = ParseInputNumber(Value, D); Arm->ProbeSize = float(D); }
		else if (Key == TEXT("collision")) { bOk = ParseFlag(Value, bFlag); Arm->bDoCollisionTest = bFlag; }
		else if (Key == TEXT("lag"))
		{
			bOk = ParseInputNumber(Value, D);
			Arm->bEnableCameraLag = D > 0.0;
			Arm->CameraLagSpeed = float(D);
		}
		else if (Key == TEXT("inherit"))
		{
			Arm->bInheritPitch = Value.Contains(TEXT("p"));
			Arm->bInheritYaw = Value.Contains(TEXT("y"));
			Arm->bInheritRoll = Value.Contains(TEXT("r"));
		}
		else
		{
			UE_LOG(LogUnrealRsInput, Error, TEXT("camera: '%s' is not supported by the recorder"), *Key);
			return false;
		}
		if (!bOk)
		{
			return false;
		}
	}
	if (Arm)
	{
		Arm->RegisterComponent();
		Actor->AddInstanceComponent(Arm);
	}
	Camera->RegisterComponent();
	Actor->AddInstanceComponent(Camera);
	const FString Key = Tokens[1] + TEXT(".") + Name;
	Components.Add(Key, Camera);
	ComponentOrder.Add(Key);
	return true;
}

void ASceneRecorder::LogViews()
{
	for (const TPair<FString, TWeakObjectPtr<APlayerController>>& Pair : Players)
	{
		const APlayerController* Controller = Pair.Value.Get();
		if (Controller && Controller->PlayerCameraManager)
		{
			const FMinimalViewInfo& View = Controller->PlayerCameraManager->GetCameraCacheView();
			UE_LOG(LogUnrealRsInput, Display, TEXT("view %lld %s loc=%s rot=%s fov=%f"), Frame, *Pair.Key,
				*View.Location.ToString(), *View.Rotation.ToString(), View.FOV);
		}
	}
}
