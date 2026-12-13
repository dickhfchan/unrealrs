#pragma once

#include "CoreMinimal.h"
#include "Animation/AnimInstance.h"
#include "Animation/AnimInstanceProxy.h"
#include "Animation/AnimNotifies/AnimNotify.h"
#include "Animation/AnimNotifies/AnimNotifyState.h"
#include "ConformanceAnim.generated.h"

/**
 * The anim instance proxy of a graph that is only a `DefaultSlot` node over the
 * reference pose, as in the usual character Animation Blueprint ("Locomotion ->
 * DefaultSlot -> Output Pose"): it registers the slot and gives it full weight,
 * so montages in that slot play, fire their notifies and give root motion.
 */
struct FConformanceAnimInstanceProxy : public FAnimInstanceProxy
{
	FConformanceAnimInstanceProxy() = default;
	explicit FConformanceAnimInstanceProxy(UAnimInstance* Instance) : FAnimInstanceProxy(Instance) {}

protected:
	virtual void Initialize(UAnimInstance* InAnimInstance) override;
	virtual void Update(float DeltaSeconds) override;
};

/**
 * The scene recorder's anim instance (SceneRecorderAnim.cpp): reports montage
 * events and notifies, by its owner's name, to Sink.
 */
UCLASS(Transient, NotBlueprintable)
class UConformanceAnimInstance : public UAnimInstance
{
	GENERATED_BODY()

public:
	/** Receives "MontageStarted <Pawn> <Montage>" and the like. */
	TFunction<void(const FString&)> Sink;
	/** The script names of the montages, by object. */
	TMap<TWeakObjectPtr<const UAnimMontage>, FString> MontageNames;

	void Report(const FString& Event);
	FString NameOf(const UAnimMontage* Montage) const;

	UFUNCTION()
	void HandleStarted(UAnimMontage* Montage);
	UFUNCTION()
	void HandleBlendedIn(UAnimMontage* Montage);
	UFUNCTION()
	void HandleBlendingOut(UAnimMontage* Montage, bool bInterrupted);
	UFUNCTION()
	void HandleEnded(UAnimMontage* Montage, bool bInterrupted);

protected:
	virtual void NativeInitializeAnimation() override;
	virtual FAnimInstanceProxy* CreateAnimInstanceProxy() override;
	virtual void DestroyAnimInstanceProxy(FAnimInstanceProxy* InProxy) override;
};

/** A notify that reports "AnimNotify <Pawn> <Name>". */
UCLASS(Transient, NotBlueprintable)
class UConformanceAnimNotify : public UAnimNotify
{
	GENERATED_BODY()

public:
	virtual void Notify(USkeletalMeshComponent* MeshComp, UAnimSequenceBase* Animation,
		const FAnimNotifyEventReference& EventReference) override;
};

/** A notify state that reports "AnimNotifyBegin <Pawn> <Name>" and "AnimNotifyEnd <Pawn> <Name>". */
UCLASS(Transient, NotBlueprintable)
class UConformanceAnimNotifyState : public UAnimNotifyState
{
	GENERATED_BODY()

public:
	virtual void NotifyBegin(USkeletalMeshComponent* MeshComp, UAnimSequenceBase* Animation, float TotalDuration,
		const FAnimNotifyEventReference& EventReference) override;
	virtual void NotifyEnd(USkeletalMeshComponent* MeshComp, UAnimSequenceBase* Animation,
		const FAnimNotifyEventReference& EventReference) override;
};
