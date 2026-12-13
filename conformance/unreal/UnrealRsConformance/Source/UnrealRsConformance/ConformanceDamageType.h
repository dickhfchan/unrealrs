#pragma once

#include "CoreMinimal.h"
#include "GameFramework/DamageType.h"
#include "ConformanceDamageType.generated.h"

/**
 * A plain UDamageType subclass whose class default object the recorder sets
 * before each damage command that gives damage type properties
 * (`DamageImpulse=`, `bScaleMomentumByMass=`, ...). Commands without any use
 * the stock UDamageType.
 */
UCLASS()
class UConformanceDamageType : public UDamageType
{
	GENERATED_BODY()
};
