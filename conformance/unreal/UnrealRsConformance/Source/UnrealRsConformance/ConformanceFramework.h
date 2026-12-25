#pragma once

#include "CoreMinimal.h"
#include "GameFramework/GameMode.h"
#include "GameFramework/Pawn.h"
#include "ConformanceFramework.generated.h"

/**
 * Game framework probes (SceneRecorderFramework.cpp): a pawn and an AGameMode that report
 * possession and match flow, and an actor that reports when it ticks. Events are stamped
 * with GFrameCounter and filed into the recorded frame of that engine frame.
 */
namespace UnrealRsFramework
{
	/** Adds an event to the frame being simulated now. */
	void AddEvent(const FString& Event);
	/** The script name of an actor: the recorder's name for it, or the name unrealrs gives a
	 * framework actor (PlayerController_0, Pawn_0, ...). */
	FString NameOf(const AActor* Actor);
	/** Moves events of engine frames up to Counter to Out. */
	void TakeEvents(uint64 Counter, TArray<FString>& Out);
	/** Remembers a name for an actor spawned before the recorder (a PlayerStart). */
	void Register(AActor* Actor, const FString& Name);
	AActor* FindRegistered(const FString& Name);
}

/** `tags ...` (SceneRecorderTags.cpp). */
bool UnrealRsTagsCommand(const TArray<FString>& Tokens);

/** `bpcall ...` and `bplist ...` (SceneRecorderBlueprint.cpp). */
bool UnrealRsBlueprintCommand(const TArray<FString>& Tokens);

/** A pawn with a scene component for its root (unrealrs's `Pawn`), reporting possession. */
UCLASS()
class AConformancePawn : public APawn
{
	GENERATED_BODY()

public:
	AConformancePawn();
	virtual void PossessedBy(AController* NewController) override;
	virtual void UnPossessed() override;
	virtual void BeginPlay() override;
	virtual void EndPlay(const EEndPlayReason::Type Reason) override;
};

/**
 * The stock AGameMode with AConformancePawn as its default pawn. Before play starts it spawns
 * the scene's PlayerStarts (in InitGame, before the player logs in, in place of the map's own) and
 * reads `gamemode GameMode [delayedstart=true]`; it spawns the recorder in StartPlay.
 * It reports match state changes as `MatchState <State>` events, and logs its hooks.
 */
UCLASS()
class AConformanceMatchGameMode : public AGameMode
{
	GENERATED_BODY()

public:
	AConformanceMatchGameMode();
	virtual void InitGame(const FString& MapName, const FString& Options, FString& ErrorMessage) override;
	virtual void StartPlay() override;
	virtual void Tick(float DeltaSeconds) override;
	virtual void RestartPlayer(AController* NewPlayer) override;
	virtual void RestartPlayerAtPlayerStart(AController* NewPlayer, AActor* StartSpot) override;
	virtual AActor* ChoosePlayerStart_Implementation(AController* Player) override;
	virtual AActor* FindPlayerStart_Implementation(AController* Player, const FString& IncomingName) override;
	virtual bool ReadyToStartMatch_Implementation() override;

protected:
	virtual void OnMatchStateSet() override;
	virtual void HandleMatchHasStarted() override;

private:
	void LogState(const TCHAR* Where);
	int32 LastElapsed = 0;
	int32 LastReady = -1;
};

/** An actor that reports `Tick <Name> <Group> <n>` each time it ticks (n counts the frame's probe ticks). */
UCLASS()
class AConformanceTickProbe : public AActor
{
	GENERATED_BODY()

public:
	AConformanceTickProbe();
	virtual void BeginPlay() override;
	virtual void Tick(float DeltaSeconds) override;

	FString GroupName;
	/** On its SpawnOn-th tick, spawns a probe named SpawnName ticking in SpawnGroup. */
	int32 SpawnOn = 0;
	FString SpawnName;
	FString SpawnGroup;
	/** On its PrereqOn-th tick, calls AddTickPrerequisiteActor on the probe named PrereqName. */
	int32 PrereqOn = 0;
	FString PrereqName;
	int32 Ticks = 0;
};
