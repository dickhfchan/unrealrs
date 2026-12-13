#pragma once

#include "CoreMinimal.h"
#include "Abilities/GameplayAbility.h"
#include "AttributeSet.h"
#include "ConformanceGAS.generated.h"

class UGameplayEffect;

/**
 * Gameplay Ability System probes (SceneRecorderGAS.cpp). Scenes define attribute sets, effects and
 * abilities in unrealrs's text format; the recorder builds UGameplayEffect objects at runtime, gives
 * every scene attribute set's attributes to one UConformanceAttributeSet (its attributes are fixed:
 * Health, MaxHealth, Mana, MaxMana, Strength, Armor), and runs each scene ability as one of four
 * ability classes configured through their class default objects before they are granted.
 */
UCLASS()
class UConformanceAttributeSet : public UAttributeSet
{
	GENERATED_BODY()

public:
	UPROPERTY() FGameplayAttributeData Health;
	UPROPERTY() FGameplayAttributeData MaxHealth;
	UPROPERTY() FGameplayAttributeData Mana;
	UPROPERTY() FGameplayAttributeData MaxMana;
	UPROPERTY() FGameplayAttributeData Strength;
	UPROPERTY() FGameplayAttributeData Armor;

	/** A scene clamp: Attribute within [Min, Max], each a number or another attribute's current value. */
	struct FClamp
	{
		FString Attribute;
		FString Min;
		FString Max;
	};
	static TArray<FClamp> Clamps;

	/** The attribute named Name, or an invalid one. */
	static FGameplayAttribute Find(const FString& Name);

	virtual void PreAttributeChange(const FGameplayAttribute& Attribute, float& NewValue) override;
	virtual void PostGameplayEffectExecute(const struct FGameplayEffectModCallbackData& Data) override;

private:
	float Clamped(const FGameplayAttribute& Attribute, float Value) const;
};

/** One step of a scene ability (the same steps as unrealrs's `ability ... end`). */
struct FConformanceAbilityStep
{
	FString Verb;
	FString Arg;
	FString Target;
	double Seconds = 0.0;
};

/** The settings of a scene ability, read by its class's default object and instances. */
struct FConformanceAbilityConfig
{
	FString Name;
	FGameplayTagContainer AssetTags, Owned, Required, Blocked, BlockAbilities, CancelAbilities;
	bool bPerExecution = false;
	bool bRetrigger = false;
	TArray<FGameplayTag> Triggers;
	TArray<FConformanceAbilityStep> Steps;
	UGameplayEffect* Cost = nullptr;
	UGameplayEffect* Cooldown = nullptr;
	FGameplayTagContainer CooldownTags;
};

/** Runs a scene ability's steps: commit, wait, waitevent, apply, remove, event, endability, cancelability. */
UCLASS(Abstract)
class UConformanceAbilityBase : public UGameplayAbility
{
	GENERATED_BODY()

public:
	UConformanceAbilityBase(const FObjectInitializer& ObjectInitializer = FObjectInitializer::Get());
	virtual void PostInitProperties() override;

	/** Sets this object's tags, instancing, retrigger and triggers from its class's config. */
	void Configure();

	/** The config of the scene ability run by this ability's class. */
	const FConformanceAbilityConfig* Config() const;
	static TMap<UClass*, FConformanceAbilityConfig> Configs;

	virtual void ActivateAbility(const FGameplayAbilitySpecHandle Handle, const FGameplayAbilityActorInfo* ActorInfo,
		const FGameplayAbilityActivationInfo ActivationInfo, const FGameplayEventData* TriggerEventData) override;
	virtual UGameplayEffect* GetCooldownGameplayEffect() const override;
	virtual UGameplayEffect* GetCostGameplayEffect() const override;
	virtual const FGameplayTagContainer* GetCooldownTags() const override;
	virtual void ApplyCooldown(const FGameplayAbilitySpecHandle Handle, const FGameplayAbilityActorInfo* ActorInfo,
		const FGameplayAbilityActivationInfo ActivationInfo) const override;
	virtual void ApplyCost(const FGameplayAbilitySpecHandle Handle, const FGameplayAbilityActorInfo* ActorInfo,
		const FGameplayAbilityActivationInfo ActivationInfo) const override;

private:
	void Run();
	UFUNCTION()
	void OnDelay();
	UFUNCTION()
	void OnEvent(FGameplayEventData Payload);

	int32 Pc = 0;
	TWeakObjectPtr<AActor> Instigator;
};

UCLASS() class UConformanceAbility0 : public UConformanceAbilityBase { GENERATED_BODY() };
UCLASS() class UConformanceAbility1 : public UConformanceAbilityBase { GENERATED_BODY() };
UCLASS() class UConformanceAbility2 : public UConformanceAbilityBase { GENERATED_BODY() };
UCLASS() class UConformanceAbility3 : public UConformanceAbilityBase { GENERATED_BODY() };
UCLASS() class UConformanceAbility4 : public UConformanceAbilityBase { GENERATED_BODY() };
UCLASS() class UConformanceAbility5 : public UConformanceAbilityBase { GENERATED_BODY() };
