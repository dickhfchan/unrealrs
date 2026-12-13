// Projectile settings on spawn: a key that names a UProjectileMovementComponent property exactly
// (case-sensitive, so lower-case `friction=` stays a rigid body's material friction), such as
// `Friction=0.5`, `bBounceAngleAffectsFriction=true`, `MinFrictionFraction=0.1` or
// `BounceVelocityStopSimulatingThreshold=20`, is set by reflection on the actor's stock
// projectile movement after its spawn settings. Kept apart from SceneRecorder.cpp.

#include "SceneRecorder.h"

#include "GameFramework/ProjectileMovementComponent.h"

DEFINE_LOG_CATEGORY_STATIC(LogUnrealRsProjectile, Log, All);

bool ASceneRecorder::IsProjectileProperty(const FString& Key)
{
	const FProperty* Property = FindFProperty<FProperty>(UProjectileMovementComponent::StaticClass(), *Key);
	return Property && Key.Equals(Property->GetName(), ESearchCase::CaseSensitive) &&
		(CastField<FBoolProperty>(Property) || CastField<FFloatProperty>(Property) ||
			CastField<FDoubleProperty>(Property));
}

bool ASceneRecorder::SetProjectileProperty(UProjectileMovementComponent* Movement, const FString& Key,
	const FString& Value)
{
	FProperty* Property = FindFProperty<FProperty>(UProjectileMovementComponent::StaticClass(), *Key);
	if (FBoolProperty* Bool = CastField<FBoolProperty>(Property))
	{
		if (Value != TEXT("true") && Value != TEXT("false"))
		{
			return false;
		}
		Bool->SetPropertyValue_InContainer(Movement, Value == TEXT("true"));
	}
	else
	{
		double V = 0.0;
		if (!LexTryParseString(V, *Value))
		{
			return false;
		}
		if (FFloatProperty* Float = CastField<FFloatProperty>(Property))
		{
			Float->SetPropertyValue_InContainer(Movement, float(V));
		}
		else if (FDoubleProperty* Double = CastField<FDoubleProperty>(Property))
		{
			Double->SetPropertyValue_InContainer(Movement, V);
		}
		else
		{
			return false;
		}
	}
	// The settings it now has, defaults included.
	UE_LOG(LogUnrealRsProjectile, Display,
		TEXT("%s: %s=%s (Friction=%g bBounceAngleAffectsFriction=%d MinFrictionFraction=%g BounceVelocityStopSimulatingThreshold=%g)"),
		*Movement->GetOwner()->GetName(), *Key, *Value, Movement->Friction, int32(Movement->bBounceAngleAffectsFriction),
		Movement->MinFrictionFraction, Movement->BounceVelocityStopSimulatingThreshold);
	return true;
}
