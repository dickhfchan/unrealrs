#pragma once

#include "CoreMinimal.h"
#include "UObject/Object.h"
#include "Perception/AIPerceptionTypes.h"
#include "BehaviorTree/BTTaskNode.h"
#include "BehaviorTree/BTService.h"
#include "SceneRecorderAI.generated.h"

/** Adds an event to the frame being recorded (set by the scene recorder). */
void ConformanceAIEvent(const FString& Event);
/** The script name of a behaviour tree's pawn. */
FString ConformanceAIPawnName(const class UBehaviorTreeComponent& OwnerComp);

/** A task that logs "BTLog <Pawn> <NodeName>" and succeeds (`log` in a scene's tree). */
UCLASS()
class UConformanceBTTask_Log : public UBTTaskNode
{
	GENERATED_BODY()

public:
	virtual EBTNodeResult::Type ExecuteTask(UBehaviorTreeComponent& OwnerComp, uint8* NodeMemory) override;
};

/** A service that logs "ServiceTick <Pawn> <NodeName>" each tick (`+log` in a scene's tree). */
UCLASS()
class UConformanceBTService_Log : public UBTService
{
	GENERATED_BODY()

public:
	UConformanceBTService_Log();

protected:
	virtual void TickNode(UBehaviorTreeComponent& OwnerComp, uint8* NodeMemory, float DeltaSeconds) override;
};

/**
 * Hears an AI's UAIPerceptionComponent::OnTargetPerceptionUpdated for the scene recorder
 * (`perception` in a scene, SceneRecorderAI.cpp).
 */
UCLASS()
class UConformancePerceptionListener : public UObject
{
	GENERATED_BODY()

public:
	/** The listening pawn's script name. */
	FString ListenerName;
	/** Called with "TargetPerceptionUpdated <Listener> <Target> <Sense> Sensed|Lost". */
	TFunction<void(const FString&)> OnEvent;
	/** The script name of an actor ("None" if it has none). */
	TFunction<FString(const AActor*)> NameOf;

	UFUNCTION()
	void OnTargetPerceptionUpdated(AActor* Actor, FAIStimulus Stimulus);
};
