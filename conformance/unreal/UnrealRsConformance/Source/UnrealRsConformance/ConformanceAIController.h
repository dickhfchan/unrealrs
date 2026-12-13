#pragma once

#include "CoreMinimal.h"
#include "AIController.h"
#include "Navigation/PathFollowingComponent.h"
#include "ConformanceAIController.generated.h"

/** The stock path following component, which can describe its settings for the log. */
UCLASS()
class UConformancePathFollowing : public UPathFollowingComponent
{
	GENERATED_BODY()

public:
	/** The settings that decide when a move or a segment of it is finished, or blocked. */
	FString DescribeSettings() const;
};

/** A stock AAIController that reports each finished move to the scene recorder. */
UCLASS()
class AConformanceAIController : public AAIController
{
	GENERATED_BODY()

public:
	AConformanceAIController(const FObjectInitializer& ObjectInitializer = FObjectInitializer::Get());

	/** Called with the result's name (Success, Blocked, OffPath, Aborted, Invalid). */
	TFunction<void(const FString&)> OnMoveFinished;

	virtual void OnMoveCompleted(FAIRequestID RequestID, const FPathFollowingResult& Result) override;
};
