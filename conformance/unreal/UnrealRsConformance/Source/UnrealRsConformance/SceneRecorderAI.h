#pragma once

#include "CoreMinimal.h"
#include "UObject/Object.h"
#include "Perception/AIPerceptionTypes.h"
#include "SceneRecorderAI.generated.h"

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
