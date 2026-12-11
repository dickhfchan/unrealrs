#include "ConformanceGameMode.h"

#include "Engine/World.h"
#include "SceneRecorder.h"

AConformanceGameMode::AConformanceGameMode()
{
	DefaultPawnClass = nullptr;
}

void AConformanceGameMode::StartPlay()
{
	Super::StartPlay();
	FActorSpawnParameters Params;
	Params.Name = TEXT("UnrealRsSceneRecorder");
	GetWorld()->SpawnActor<ASceneRecorder>(ASceneRecorder::StaticClass(), FTransform::Identity, Params);
}
