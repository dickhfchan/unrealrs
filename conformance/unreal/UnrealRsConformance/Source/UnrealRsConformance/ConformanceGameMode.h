#pragma once

#include "CoreMinimal.h"
#include "GameFramework/GameModeBase.h"
#include "ConformanceGameMode.generated.h"

/**
 * Spawns no player pawn; once play starts it spawns an ASceneRecorder, which
 * replays the scene script named on the command line and records it.
 */
UCLASS()
class AConformanceGameMode : public AGameModeBase
{
	GENERATED_BODY()

public:
	AConformanceGameMode();

	virtual void StartPlay() override;
};
