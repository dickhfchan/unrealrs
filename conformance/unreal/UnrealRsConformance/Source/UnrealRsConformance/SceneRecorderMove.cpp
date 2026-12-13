// `move <Name> dx,dy,dz [rot=dpitch,dyaw,droll] [sweep=true]`: moves an actor by an
// offset (and turns it by a rotation offset) with SetActorLocationAndRotation,
// swept or teleported, and logs the hit a swept move returns. Kept apart from
// SceneRecorder.cpp so moves touch it little.

#include "SceneRecorder.h"

#include "GameFramework/Actor.h"

DEFINE_LOG_CATEGORY_STATIC(LogUnrealRsMove, Log, All);

namespace
{
	bool ParseMoveNumbers(const FString& Text, FVector& Out)
	{
		TArray<FString> Parts;
		Text.ParseIntoArray(Parts, TEXT(","), false);
		if (Parts.Num() != 3)
		{
			return false;
		}
		for (int32 i = 0; i < 3; ++i)
		{
			if (!FCString::IsNumeric(*Parts[i]))
			{
				return false;
			}
			Out[i] = FCString::Atod(*Parts[i]);
		}
		return true;
	}
}

bool ASceneRecorder::MoveActor(AActor* Actor, const TArray<FString>& Tokens)
{
	FVector Offset;
	if (Tokens.Num() < 3 || !ParseMoveNumbers(Tokens[2], Offset))
	{
		UE_LOG(LogUnrealRsMove, Error, TEXT("move: 'move <Name> dx,dy,dz [rot=p,y,r] [sweep=true]'"));
		return false;
	}
	bool bSweep = false;
	FVector Turn = FVector::ZeroVector;
	for (int32 i = 3; i < Tokens.Num(); ++i)
	{
		FString Key, Value;
		if (!Tokens[i].Split(TEXT("="), &Key, &Value))
		{
			return false;
		}
		if (Key == TEXT("sweep") && (Value == TEXT("true") || Value == TEXT("false")))
		{
			bSweep = Value == TEXT("true");
		}
		else if (Key == TEXT("rot") && ParseMoveNumbers(Value, Turn))
		{
		}
		else
		{
			UE_LOG(LogUnrealRsMove, Error, TEXT("move: unknown option '%s'"), *Tokens[i]);
			return false;
		}
	}
	const FVector Target = Actor->GetActorLocation() + Offset;
	const FRotator From = Actor->GetActorRotation();
	const FRotator To(From.Pitch + Turn.X, From.Yaw + Turn.Y, From.Roll + Turn.Z);
	UE_LOG(LogUnrealRsMove, Display, TEXT("frame %d: moving %s by %s turn %s sweep %d"), int32(Frame), *Tokens[1],
		*Offset.ToString(), *Turn.ToString(), int32(bSweep));
	FHitResult Hit;
	if (Turn.IsZero())
	{
		Actor->SetActorLocation(Target, bSweep, &Hit, ETeleportType::TeleportPhysics);
	}
	else
	{
		Actor->SetActorLocationAndRotation(Target, To, bSweep, &Hit, ETeleportType::TeleportPhysics);
	}
	UE_LOG(LogUnrealRsMove, Display,
		TEXT("move %d %s: blocking %d startpen %d time %.6f dist %.6f loc %s normal %s impactnormal %s depth %.6f other %s now %s rot %s"),
		int32(Frame), *Tokens[1], int32(Hit.bBlockingHit), int32(Hit.bStartPenetrating), Hit.Time, Hit.Distance,
		*Hit.Location.ToString(), *Hit.Normal.ToString(), *Hit.ImpactNormal.ToString(), Hit.PenetrationDepth,
		Hit.GetActor() ? *Hit.GetActor()->GetName() : TEXT("-"), *Actor->GetActorLocation().ToString(),
		*Actor->GetActorRotation().ToString());
	return true;
}
