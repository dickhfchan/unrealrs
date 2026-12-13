#include "ConformanceAIController.h"

FString UConformancePathFollowing::DescribeSettings() const
{
	return FString::Printf(TEXT("DefaultAcceptanceRadius %g MinAgentRadiusPct %g MinAgentHalfHeightPct %g ")
		TEXT("BlockDetection %d distance %g interval %g samples %d WaitingTimeout %g bStopMovementOnFinish %d ")
		TEXT("bMoveToGoalOnLastSegment %d bMoveToGoalClampedToNavigation %d"),
		MyDefaultAcceptanceRadius, MinAgentRadiusPct, MinAgentHalfHeightPct, int32(bUseBlockDetection),
		BlockDetectionDistance, BlockDetectionInterval, BlockDetectionSampleCount, WaitingTimeout,
		int32(bStopMovementOnFinish), int32(bMoveToGoalOnLastSegment), int32(bMoveToGoalClampedToNavigation));
}

AConformanceAIController::AConformanceAIController(const FObjectInitializer& ObjectInitializer)
	: Super(ObjectInitializer.SetDefaultSubobjectClass<UConformancePathFollowing>(TEXT("PathFollowingComponent")))
{
}

void AConformanceAIController::OnMoveCompleted(FAIRequestID RequestID, const FPathFollowingResult& Result)
{
	Super::OnMoveCompleted(RequestID, Result);
	if (!OnMoveFinished)
	{
		return;
	}
	switch (Result.Code)
	{
	case EPathFollowingResult::Success: OnMoveFinished(TEXT("Success")); break;
	case EPathFollowingResult::Blocked: OnMoveFinished(TEXT("Blocked")); break;
	case EPathFollowingResult::OffPath: OnMoveFinished(TEXT("OffPath")); break;
	case EPathFollowingResult::Aborted: OnMoveFinished(TEXT("Aborted")); break;
	default: OnMoveFinished(TEXT("Invalid")); break;
	}
}
