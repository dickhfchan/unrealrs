// Gameplay damage: `damage`, `pointdamage` and `radialdamage` call the stock
// UGameplayStatics functions, and the damaged actors' OnTakeAnyDamage,
// OnTakePointDamage and OnTakeRadialDamage are recorded as events. Kept apart
// from SceneRecorder.cpp so damage touches it little.

#include "SceneRecorder.h"

#include "AIController.h"
#include "Components/PrimitiveComponent.h"
#include "ConformanceAIController.h"
#include "ConformanceDamageType.h"
#include "Engine/World.h"
#include "GameFramework/Character.h"
#include "GameFramework/CharacterMovementComponent.h"
#include "GameFramework/DamageType.h"
#include "GameFramework/PlayerController.h"
#include "Engine/GameInstance.h"
#include "Engine/LocalPlayer.h"
#include "Kismet/GameplayStatics.h"

DEFINE_LOG_CATEGORY_STATIC(LogUnrealRsDamage, Log, All);

namespace
{
	bool ParseDamageNumber(const FString& Text, double& Out)
	{
		if (!FCString::IsNumeric(*Text))
		{
			return false;
		}
		Out = FCString::Atod(*Text);
		return true;
	}

	bool ParseDamageVector(const FString& Text, FVector& Out)
	{
		TArray<FString> Parts;
		Text.ParseIntoArray(Parts, TEXT(","), false);
		if (Parts.Num() != 3)
		{
			return false;
		}
		for (int32 i = 0; i < 3; ++i)
		{
			double V;
			if (!ParseDamageNumber(Parts[i], V))
			{
				return false;
			}
			Out[i] = V;
		}
		return true;
	}

	/** A damage amount as events list it: two decimals, trailing zeros dropped. */
	FString Amount(double V)
	{
		// Nudged up by 1e-4 so that a value on a rounding tie (37.125) rounds
		// the same way in unrealrs whatever its last bits.
		FString S = FString::Printf(TEXT("%.2f"), V + 1e-4);
		while (S.Contains(TEXT(".")) && (S.EndsWith(TEXT("0")) || S.EndsWith(TEXT("."))))
		{
			S.LeftChopInline(1);
		}
		return S == TEXT("-0") ? TEXT("0") : S;
	}

	/** A point as events list it: x,y,z to 0.1 cm (nudged as Amount is). */
	FString Point(const FVector& P)
	{
		auto One = [](double V)
		{
			FString S = FString::Printf(TEXT("%.1f"), V + 1e-4);
			return S == TEXT("-0.0") ? FString(TEXT("0.0")) : S;
		};
		return One(P.X) + TEXT(",") + One(P.Y) + TEXT(",") + One(P.Z);
	}

	bool ChannelByName(const FString& Name, ECollisionChannel& Out)
	{
		if (Name == TEXT("visibility")) { Out = ECC_Visibility; }
		else if (Name == TEXT("camera")) { Out = ECC_Camera; }
		else if (Name == TEXT("worldstatic")) { Out = ECC_WorldStatic; }
		else if (Name == TEXT("worlddynamic")) { Out = ECC_WorldDynamic; }
		else if (Name == TEXT("pawn")) { Out = ECC_Pawn; }
		else if (Name == TEXT("physicsbody")) { Out = ECC_PhysicsBody; }
		else { return false; }
		return true;
	}
}

AController* ASceneRecorder::ControllerOf(const FString& Name) const
{
	if (const TWeakObjectPtr<AConformanceAIController>* AI = AIs.Find(Name))
	{
		return AI->Get();
	}
	if (const TWeakObjectPtr<APlayerController>* Player = Players.Find(Name))
	{
		return Player->Get();
	}
	return nullptr;
}

void ASceneRecorder::LogControllers()
{
	for (const TPair<FString, FWalker>& Pair : Walkers)
	{
		const AController* Controller = ControllerOf(Pair.Key);
		if (Controller)
		{
			UE_LOG(LogUnrealRsDamage, Display, TEXT("control %lld %s %s"), Frame, *Pair.Key,
				*Controller->GetControlRotation().ToString());
		}
	}
}

void ASceneRecorder::BindDamage(AActor* Actor)
{
	Actor->OnTakeAnyDamage.AddDynamic(this, &ASceneRecorder::OnTakeAnyDamage);
	Actor->OnTakePointDamage.AddDynamic(this, &ASceneRecorder::OnTakePointDamage);
	Actor->OnTakeRadialDamage.AddDynamic(this, &ASceneRecorder::OnTakeRadialDamage);
}

namespace
{
	FString ScriptName(const TArray<TPair<FString, TWeakObjectPtr<AActor>>>& Actors, const AActor* Actor)
	{
		if (!Actor)
		{
			return TEXT("None");
		}
		for (const TPair<FString, TWeakObjectPtr<AActor>>& Pair : Actors)
		{
			if (Pair.Value.Get() == Actor)
			{
				return Pair.Key;
			}
		}
		return Actor->GetName();
	}

	FString InstigatorName(const TArray<TPair<FString, TWeakObjectPtr<AActor>>>& Actors, const AController* Controller)
	{
		return Controller ? ScriptName(Actors, Controller->GetPawn()) : FString(TEXT("None"));
	}
}

void ASceneRecorder::OnTakeAnyDamage(AActor* DamagedActor, float Damage, const UDamageType* DamageType,
	AController* InstigatedBy, AActor* DamageCauser)
{
	PendingEvents.Add(FString::Printf(TEXT("TakeAnyDamage %s %s %s %s"), *ScriptName(Actors, DamagedActor),
		*Amount(Damage), *ScriptName(Actors, DamageCauser), *InstigatorName(Actors, InstigatedBy)));
	UE_LOG(LogUnrealRsDamage, Display, TEXT("frame %lld: TakeAnyDamage %s %.6f type %s causer %s instigator %s"), Frame,
		*ScriptName(Actors, DamagedActor), Damage, DamageType ? *DamageType->GetClass()->GetName() : TEXT("-"),
		*ScriptName(Actors, DamageCauser), *InstigatorName(Actors, InstigatedBy));
}

void ASceneRecorder::OnTakePointDamage(AActor* DamagedActor, float Damage, AController* InstigatedBy,
	FVector HitLocation, UPrimitiveComponent* FHitComponent, FName BoneName, FVector ShotFromDirection,
	const UDamageType* DamageType, AActor* DamageCauser)
{
	PendingEvents.Add(FString::Printf(TEXT("TakePointDamage %s %s %s %s %s"), *ScriptName(Actors, DamagedActor),
		*Amount(Damage), *ScriptName(Actors, DamageCauser), *InstigatorName(Actors, InstigatedBy),
		*Point(HitLocation)));
	UE_LOG(LogUnrealRsDamage, Display, TEXT("frame %lld: TakePointDamage %s %.6f at %s component %s bone %s from %s"),
		Frame, *ScriptName(Actors, DamagedActor), Damage, *HitLocation.ToString(),
		FHitComponent ? *FHitComponent->GetName() : TEXT("-"), *BoneName.ToString(), *ShotFromDirection.ToString());
}

void ASceneRecorder::OnTakeRadialDamage(AActor* DamagedActor, float Damage, const UDamageType* DamageType,
	FVector Origin, const FHitResult& HitInfo, AController* InstigatedBy, AActor* DamageCauser)
{
	PendingEvents.Add(FString::Printf(TEXT("TakeRadialDamage %s %s %s %s %s"), *ScriptName(Actors, DamagedActor),
		*Amount(Damage), *ScriptName(Actors, DamageCauser), *InstigatorName(Actors, InstigatedBy),
		*Point(HitInfo.ImpactPoint)));
	UE_LOG(LogUnrealRsDamage, Display,
		TEXT("frame %lld: TakeRadialDamage %s %.6f origin %s location %s impact %s normal %s impactnormal %s ")
		TEXT("component %s distance %.4f time %.4f trace %s..%s blocking %d penetrating %d"),
		Frame, *ScriptName(Actors, DamagedActor), Damage, *Origin.ToString(), *HitInfo.Location.ToString(),
		*HitInfo.ImpactPoint.ToString(), *HitInfo.Normal.ToString(), *HitInfo.ImpactNormal.ToString(),
		HitInfo.GetComponent() ? *HitInfo.GetComponent()->GetName() : TEXT("-"), HitInfo.Distance, HitInfo.Time,
		*HitInfo.TraceStart.ToString(), *HitInfo.TraceEnd.ToString(), int32(HitInfo.bBlockingHit),
		int32(HitInfo.bStartPenetrating));
}

bool ASceneRecorder::Damage(const TArray<FString>& Tokens)
{
	// damage <Target> <amount> [causer=] [instigator=] [type props]
	// pointdamage <Target> <amount> from=x,y,z [to=x,y,z] [causer=] [instigator=] [type props]
	// radialdamage origin=x,y,z base= (radius= [full=true] | outer= [inner=] [falloff=] [min=])
	//     [prevent=<channel>] [ignore=A,B] [causer=] [instigator=] [type props]
	const FString Command = Tokens[0];
	if (Command == TEXT("impulse") || Command == TEXT("radialimpulse"))
	{
		return Impulse(Tokens);
	}
	const bool bRadial = Command == TEXT("radialdamage");
	int32 First = 1;
	AActor* Target = nullptr;
	double BaseDamage = 0.0;
	if (!bRadial)
	{
		if (Tokens.Num() < 3 || !ParseDamageNumber(Tokens[2], BaseDamage))
		{
			UE_LOG(LogUnrealRsDamage, Error, TEXT("%s: expected '%s <Target> <amount> ...'"), *Command, *Command);
			return false;
		}
		Target = FindActor(Tokens[1]);
		if (!Target)
		{
			UE_LOG(LogUnrealRsDamage, Error, TEXT("%s: no actor '%s'"), *Command, *Tokens[1]);
			return false;
		}
		First = 3;
	}
	static bool bLoggedDefaults = false;
	if (!bLoggedDefaults)
	{
		bLoggedDefaults = true;
		const UDamageType* Stock = GetDefault<UDamageType>();
		UE_LOG(LogUnrealRsDamage, Display, TEXT("UDamageType defaults: bCausedByWorld %d bScaleMomentumByMass %d ")
			TEXT("bRadialDamageVelChange %d DamageImpulse %g DestructibleImpulse %g DestructibleDamageSpreadScale %g ")
			TEXT("DamageFalloff %g"), int32(Stock->bCausedByWorld), int32(Stock->bScaleMomentumByMass),
			int32(Stock->bRadialDamageVelChange), Stock->DamageImpulse, Stock->DestructibleImpulse,
			Stock->DestructibleDamageSpreadScale, Stock->DamageFalloff);
	}

	AActor* Causer = nullptr;
	AController* Instigator = nullptr;
	FVector From = FVector::ZeroVector, To = FVector::ZeroVector, Origin = FVector::ZeroVector;
	bool bFrom = false, bTo = false, bOrigin = false, bFull = false;
	double Radius = -1.0, Inner = 0.0, Outer = -1.0, Falloff = 1.0, MinDamage = 0.0;
	bool bFalloffForm = false;
	ECollisionChannel Prevent = ECC_Visibility;
	TArray<AActor*> Ignore;
	TArray<TPair<FString, FString>> TypeProps;
	for (int32 i = First; i < Tokens.Num(); ++i)
	{
		FString Key, Value;
		if (!Tokens[i].Split(TEXT("="), &Key, &Value))
		{
			return false;
		}
		bool bOk = true;
		if (Key == TEXT("causer"))
		{
			Causer = FindActor(Value);
			bOk = Causer != nullptr;
		}
		else if (Key == TEXT("instigator"))
		{
			Instigator = ControllerOf(Value);
			bOk = Instigator != nullptr;
		}
		else if (Key == TEXT("from") && !bRadial) { bOk = bFrom = ParseDamageVector(Value, From); }
		else if (Key == TEXT("to") && !bRadial) { bOk = bTo = ParseDamageVector(Value, To); }
		else if (Key == TEXT("origin") && bRadial) { bOk = bOrigin = ParseDamageVector(Value, Origin); }
		else if (Key == TEXT("base") && bRadial) { bOk = ParseDamageNumber(Value, BaseDamage); }
		else if (Key == TEXT("radius") && bRadial) { bOk = ParseDamageNumber(Value, Radius); }
		else if (Key == TEXT("full") && bRadial) { bFull = Value == TEXT("true"); bOk = bFull || Value == TEXT("false"); }
		else if (Key == TEXT("outer") && bRadial) { bFalloffForm = true; bOk = ParseDamageNumber(Value, Outer); }
		else if (Key == TEXT("inner") && bRadial) { bFalloffForm = true; bOk = ParseDamageNumber(Value, Inner); }
		else if (Key == TEXT("falloff") && bRadial) { bFalloffForm = true; bOk = ParseDamageNumber(Value, Falloff); }
		else if (Key == TEXT("min") && bRadial) { bFalloffForm = true; bOk = ParseDamageNumber(Value, MinDamage); }
		else if (Key == TEXT("prevent") && bRadial) { bOk = ChannelByName(Value, Prevent); }
		else if (Key == TEXT("ignore") && bRadial)
		{
			TArray<FString> Names;
			Value.ParseIntoArray(Names, TEXT(","));
			for (const FString& N : Names)
			{
				AActor* A = FindActor(N);
				bOk = bOk && A != nullptr;
				Ignore.Add(A);
			}
		}
		else if (FindFProperty<FProperty>(UDamageType::StaticClass(), *Key))
		{
			TypeProps.Emplace(Key, Value);
		}
		else
		{
			UE_LOG(LogUnrealRsDamage, Error, TEXT("%s: '%s' is not supported"), *Command, *Key);
			return false;
		}
		if (!bOk)
		{
			UE_LOG(LogUnrealRsDamage, Error, TEXT("%s: bad %s=%s"), *Command, *Key, *Value);
			return false;
		}
	}

	// The damage type: the stock one, or the conformance one set to the stock
	// defaults and then to the properties given.
	TSubclassOf<UDamageType> TypeClass = UDamageType::StaticClass();
	if (TypeProps.Num() > 0)
	{
		UConformanceDamageType* Type = GetMutableDefault<UConformanceDamageType>();
		const UDamageType* Stock = GetDefault<UDamageType>();
		Type->bCausedByWorld = Stock->bCausedByWorld;
		Type->bScaleMomentumByMass = Stock->bScaleMomentumByMass;
		Type->bRadialDamageVelChange = Stock->bRadialDamageVelChange;
		Type->DamageImpulse = Stock->DamageImpulse;
		Type->DestructibleImpulse = Stock->DestructibleImpulse;
		Type->DestructibleDamageSpreadScale = Stock->DestructibleDamageSpreadScale;
		Type->DamageFalloff = Stock->DamageFalloff;
		for (const TPair<FString, FString>& Prop : TypeProps)
		{
			FProperty* P = FindFProperty<FProperty>(UDamageType::StaticClass(), *Prop.Key);
			if (FBoolProperty* Bool = CastField<FBoolProperty>(P))
			{
				if (Prop.Value != TEXT("true") && Prop.Value != TEXT("false"))
				{
					return false;
				}
				Bool->SetPropertyValue_InContainer(Type, Prop.Value == TEXT("true"));
			}
			else if (!P->ImportText_InContainer(*Prop.Value, Type, Type, PPF_None))
			{
				UE_LOG(LogUnrealRsDamage, Error, TEXT("%s: cannot set %s=%s"), *Command, *Prop.Key, *Prop.Value);
				return false;
			}
		}
		TypeClass = UConformanceDamageType::StaticClass();
	}

	if (Command == TEXT("damage"))
	{
		const float Applied = UGameplayStatics::ApplyDamage(Target, BaseDamage, Instigator, Causer, TypeClass);
		UE_LOG(LogUnrealRsDamage, Display, TEXT("frame %lld: ApplyDamage %s %g -> %g"), Frame, *Tokens[1], BaseDamage, Applied);
		return true;
	}
	if (Command == TEXT("pointdamage"))
	{
		if (!bFrom)
		{
			UE_LOG(LogUnrealRsDamage, Error, TEXT("pointdamage: needs from=x,y,z"));
			return false;
		}
		if (!bTo)
		{
			To = Target->GetActorLocation();
		}
		UPrimitiveComponent* Root = Cast<UPrimitiveComponent>(Target->GetRootComponent());
		FHitResult Hit;
		FCollisionQueryParams Params(TEXT("PointDamage"), false);
		if (!Root || !Root->LineTraceComponent(Hit, From, To, Params))
		{
			UE_LOG(LogUnrealRsDamage, Error, TEXT("pointdamage: the shot from %s to %s misses '%s'"), *From.ToString(),
				*To.ToString(), *Tokens[1]);
			return false;
		}
		const FVector Direction = (To - From).GetSafeNormal();
		UE_LOG(LogUnrealRsDamage, Display, TEXT("frame %lld: point hit %s impact %s normal %s"), Frame,
			*Hit.Location.ToString(), *Hit.ImpactPoint.ToString(), *Hit.ImpactNormal.ToString());
		const float Applied = UGameplayStatics::ApplyPointDamage(Target, BaseDamage, Direction, Hit, Instigator, Causer,
			TypeClass);
		UE_LOG(LogUnrealRsDamage, Display, TEXT("frame %lld: ApplyPointDamage %s %g -> %g"), Frame, *Tokens[1], BaseDamage,
			Applied);
		return true;
	}
	if (!bOrigin || (Radius < 0.0) == (Outer < 0.0) || (bFalloffForm && bFull))
	{
		UE_LOG(LogUnrealRsDamage, Error, TEXT("radialdamage: needs origin= and one of radius= [full=] or outer= [inner= falloff= min=]"));
		return false;
	}
	bool bAny;
	if (Radius >= 0.0)
	{
		bAny = UGameplayStatics::ApplyRadialDamage(this, BaseDamage, Origin, Radius, TypeClass, Ignore, Causer, Instigator,
			bFull, Prevent);
	}
	else
	{
		bAny = UGameplayStatics::ApplyRadialDamageWithFalloff(this, BaseDamage, MinDamage, Origin, Inner, Outer, Falloff,
			TypeClass, Ignore, Causer, Instigator, Prevent);
	}
	UE_LOG(LogUnrealRsDamage, Display, TEXT("frame %lld: radial damage at %s -> %d"), Frame, *Origin.ToString(),
		int32(bAny));
	return true;
}

APlayerController* ASceneRecorder::PlayerControllerFor(int32 Index)
{
	UGameInstance* Game = GetWorld()->GetGameInstance();
	if (!Game)
	{
		return nullptr;
	}
	while (Game->GetNumLocalPlayers() <= Index)
	{
		FString Error;
		if (!Game->CreateLocalPlayer(Game->GetNumLocalPlayers(), Error, true))
		{
			UE_LOG(LogUnrealRsDamage, Error, TEXT("cannot create local player %d: %s"), Game->GetNumLocalPlayers(), *Error);
			return nullptr;
		}
	}
	ULocalPlayer* Player = Game->GetLocalPlayerByIndex(Index);
	APlayerController* Controller = Player ? Player->GetPlayerController(GetWorld()) : nullptr;
	UE_LOG(LogUnrealRsDamage, Display, TEXT("local player %d: controller %s, local %d"), Index,
		Controller ? *Controller->GetName() : TEXT("none"), Controller ? int32(Controller->IsLocalController()) : -1);
	return Controller;
}

bool ASceneRecorder::SetObjectType(UPrimitiveComponent* Shape, const FString& Name)
{
	ECollisionChannel Channel;
	if (Name == TEXT("worldstatic")) { Channel = ECC_WorldStatic; }
	else if (Name == TEXT("worlddynamic")) { Channel = ECC_WorldDynamic; }
	else if (Name == TEXT("physicsbody")) { Channel = ECC_PhysicsBody; }
	else if (Name == TEXT("pawn")) { Channel = ECC_Pawn; }
	else
	{
		UE_LOG(LogUnrealRsDamage, Error, TEXT("object: unknown object type '%s'"), *Name);
		return false;
	}
	Shape->SetCollisionObjectType(Channel);
	return true;
}

bool ASceneRecorder::Impulse(const TArray<FString>& Tokens)
{
	// impulse <Actor> x,y,z [velchange=true]
	// radialimpulse <Actor> origin=x,y,z radius= strength= [falloff=linear|constant] [velchange=true]
	const bool bRadial = Tokens[0] == TEXT("radialimpulse");
	const int32 First = bRadial ? 2 : 3;
	if (Tokens.Num() < First)
	{
		return false;
	}
	AActor* Target = FindActor(Tokens[1]);
	if (!Target)
	{
		UE_LOG(LogUnrealRsDamage, Error, TEXT("%s: no actor '%s'"), *Tokens[0], *Tokens[1]);
		return false;
	}
	FVector Impulse = FVector::ZeroVector, Origin = FVector::ZeroVector;
	if (!bRadial && !ParseDamageVector(Tokens[2], Impulse))
	{
		return false;
	}
	double Radius = 0.0, Strength = 0.0;
	bool bVelChange = false, bLinear = true, bOrigin = false, bAt = false;
	FVector At = FVector::ZeroVector;
	for (int32 i = First; i < Tokens.Num(); ++i)
	{
		FString Key, Value;
		if (!Tokens[i].Split(TEXT("="), &Key, &Value))
		{
			return false;
		}
		bool bOk = true;
		if (Key == TEXT("velchange")) { bVelChange = Value == TEXT("true"); bOk = bVelChange || Value == TEXT("false"); }
		else if (Key == TEXT("origin") && bRadial) { bOk = bOrigin = ParseDamageVector(Value, Origin); }
		else if (Key == TEXT("radius") && bRadial) { bOk = ParseDamageNumber(Value, Radius); }
		else if (Key == TEXT("strength") && bRadial) { bOk = ParseDamageNumber(Value, Strength); }
		else if (Key == TEXT("falloff") && bRadial) { bLinear = Value == TEXT("linear"); bOk = bLinear || Value == TEXT("constant"); }
		else if (Key == TEXT("at") && !bRadial) { bOk = bAt = ParseDamageVector(Value, At); }
		else { bOk = false; }
		if (!bOk)
		{
			UE_LOG(LogUnrealRsDamage, Error, TEXT("%s: bad argument '%s'"), *Tokens[0], *Tokens[i]);
			return false;
		}
	}
	if ((bRadial && !bOrigin) || (bAt && bVelChange))
	{
		return false;
	}
	const ERadialImpulseFalloff Falloff = bLinear ? RIF_Linear : RIF_Constant;
	if (ACharacter* Character = Cast<ACharacter>(Target))
	{
		if (bAt)
		{
			return false;
		}
		UCharacterMovementComponent* Movement = Character->GetCharacterMovement();
		if (bRadial) { Movement->AddRadialImpulse(Origin, Radius, Strength, Falloff, bVelChange); }
		else { Movement->AddImpulse(Impulse, bVelChange); }
		return true;
	}
	UPrimitiveComponent* Body = Cast<UPrimitiveComponent>(Target->GetRootComponent());
	if (!Body || !Body->IsSimulatingPhysics())
	{
		UE_LOG(LogUnrealRsDamage, Error, TEXT("%s: '%s' is neither a character nor a simulated body"), *Tokens[0], *Tokens[1]);
		return false;
	}
	if (bRadial) { Body->AddRadialImpulse(Origin, Radius, Strength, Falloff, bVelChange); }
	else if (bAt) { Body->AddImpulseAtLocation(Impulse, At); }
	else { Body->AddImpulse(Impulse, NAME_None, bVelChange); }
	return true;
}
