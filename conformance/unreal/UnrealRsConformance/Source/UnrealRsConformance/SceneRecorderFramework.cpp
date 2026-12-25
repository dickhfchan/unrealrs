// Game framework probes: match flow, player starts, possession, player states and tick order.
// See ConformanceFramework.h and the README's "Game framework" section.

#include "ConformanceFramework.h"

#include "EngineUtils.h"
#include "Engine/World.h"
#include "GameFramework/GameState.h"
#include "GameFramework/PlayerController.h"
#include "GameFramework/PlayerStart.h"
#include "GameFramework/PlayerState.h"
#include "HAL/FileManager.h"
#include "Misc/CommandLine.h"
#include "Misc/FileHelper.h"
#include "Misc/Parse.h"
#include "SceneRecorder.h"

DEFINE_LOG_CATEGORY_STATIC(LogUnrealRsFramework, Log, All);

namespace
{
	TArray<TPair<uint64, FString>> GEvents;
	TArray<TPair<FString, TWeakObjectPtr<AActor>>> GRegistered;
	TArray<TPair<TWeakObjectPtr<const AActor>, FString>> GNames;
	int32 GControllers = 0;
	int32 GPawns = 0;
	uint64 GSeqFrame = ~uint64(0);
	int32 GSeq = 0;

	ASceneRecorder* RecorderIn(const UWorld* World)
	{
		if (!World)
		{
			return nullptr;
		}
		TActorIterator<ASceneRecorder> It(const_cast<UWorld*>(World));
		return It ? *It : nullptr;
	}

	bool GroupOf(const FString& Name, ETickingGroup& Out)
	{
		if (Name == TEXT("PrePhysics")) { Out = TG_PrePhysics; }
		else if (Name == TEXT("DuringPhysics")) { Out = TG_DuringPhysics; }
		else if (Name == TEXT("PostPhysics")) { Out = TG_PostPhysics; }
		else if (Name == TEXT("PostUpdateWork")) { Out = TG_PostUpdateWork; }
		else { return false; }
		return true;
	}

	bool ParseVec(const FString& Text, FVector& Out)
	{
		TArray<FString> Parts;
		Text.ParseIntoArray(Parts, TEXT(","), false);
		if (Parts.Num() != 3)
		{
			return false;
		}
		for (int32 i = 0; i < 3; ++i)
		{
			if (!FCString::IsNumeric(*Parts[i]))
			{
				return false;
			}
			Out[i] = FCString::Atod(*Parts[i]);
		}
		return true;
	}

	AConformanceTickProbe* SpawnProbe(UWorld* World, const FString& Name, const FString& Group, const FVector& Location)
	{
		ETickingGroup TickGroup;
		if (!GroupOf(Group, TickGroup))
		{
			UE_LOG(LogUnrealRsFramework, Error, TEXT("unknown tick group '%s'"), *Group);
			return nullptr;
		}
		AConformanceTickProbe* Probe = World->SpawnActorDeferred<AConformanceTickProbe>(
			AConformanceTickProbe::StaticClass(), FTransform(Location));
		if (!Probe)
		{
			return nullptr;
		}
		Probe->PrimaryActorTick.TickGroup = TickGroup;
		Probe->GroupName = Group;
		if (ASceneRecorder* Recorder = RecorderIn(World))
		{
			Recorder->AddFrameworkActor(Name, Probe);
		}
		Probe->FinishSpawning(FTransform(Location));
		return Probe;
	}

	/** Spawns or registers the scene's `spawn PlayerStart <Name> [loc=] [rot=] [PlayerStartTag=]`. */
	APlayerStart* SpawnPlayerStart(UWorld* World, const TArray<FString>& Tokens)
	{
		if (Tokens.Num() < 3)
		{
			return nullptr;
		}
		FVector Location = FVector::ZeroVector, Rotation = FVector::ZeroVector;
		FString Tag;
		for (int32 i = 3; i < Tokens.Num(); ++i)
		{
			FString Key, Value;
			if (!Tokens[i].Split(TEXT("="), &Key, &Value))
			{
				return nullptr;
			}
			if (Key == TEXT("loc")) { if (!ParseVec(Value, Location)) { return nullptr; } }
			else if (Key == TEXT("rot")) { if (!ParseVec(Value, Rotation)) { return nullptr; } }
			else if (Key == TEXT("PlayerStartTag")) { Tag = Value; }
			else
			{
				UE_LOG(LogUnrealRsFramework, Error, TEXT("PlayerStart: '%s' is not supported"), *Key);
				return nullptr;
			}
		}
		FActorSpawnParameters Params;
		Params.Name = FName(*Tokens[2]);
		Params.SpawnCollisionHandlingOverride = ESpawnActorCollisionHandlingMethod::AlwaysSpawn;
		APlayerStart* Start = World->SpawnActor<APlayerStart>(APlayerStart::StaticClass(),
			FTransform(FRotator(Rotation.X, Rotation.Y, Rotation.Z), Location), Params);
		if (Start)
		{
			Start->PlayerStartTag = FName(*Tag);
			UnrealRsFramework::Register(Start, Tokens[2]);
			UE_LOG(LogUnrealRsFramework, Display, TEXT("PlayerStart %s at %s rot %s tag '%s'"), *Tokens[2],
				*Start->GetActorLocation().ToString(), *Start->GetActorRotation().ToString(), *Tag);
		}
		return Start;
	}
}

void UnrealRsFramework::AddEvent(const FString& Event)
{
	GEvents.Emplace(GFrameCounter, Event);
	UE_LOG(LogUnrealRsFramework, Display, TEXT("[counter %llu] %s"), GFrameCounter, *Event);
}

void UnrealRsFramework::TakeEvents(uint64 Counter, TArray<FString>& Out)
{
	int32 Kept = 0;
	for (int32 i = 0; i < GEvents.Num(); ++i)
	{
		if (GEvents[i].Key <= Counter)
		{
			Out.Add(GEvents[i].Value);
		}
		else
		{
			GEvents[Kept++] = GEvents[i];
		}
	}
	GEvents.SetNum(Kept);
}

void UnrealRsFramework::Register(AActor* Actor, const FString& Name)
{
	GRegistered.Emplace(Name, Actor);
	GNames.Emplace(Actor, Name);
}

AActor* UnrealRsFramework::FindRegistered(const FString& Name)
{
	for (const TPair<FString, TWeakObjectPtr<AActor>>& Pair : GRegistered)
	{
		if (Pair.Key == Name)
		{
			return Pair.Value.Get();
		}
	}
	return nullptr;
}

FString UnrealRsFramework::NameOf(const AActor* Actor)
{
	if (!Actor)
	{
		return TEXT("None");
	}
	if (const ASceneRecorder* Recorder = RecorderIn(Actor->GetWorld()))
	{
		const FString Name = Recorder->ScriptNameOf(Actor);
		if (!Name.IsEmpty())
		{
			return Name;
		}
	}
	for (const TPair<TWeakObjectPtr<const AActor>, FString>& Pair : GNames)
	{
		if (Pair.Key.Get() == Actor)
		{
			return Pair.Value;
		}
	}
	// The names unrealrs gives the framework actors it spawns.
	FString Name;
	if (Actor->IsA<APlayerController>()) { Name = FString::Printf(TEXT("PlayerController_%d"), GControllers++); }
	else if (Actor->IsA<AConformancePawn>()) { Name = FString::Printf(TEXT("Pawn_%d"), GPawns++); }
	else { return Actor->GetName(); }
	GNames.Emplace(Actor, Name);
	UE_LOG(LogUnrealRsFramework, Display, TEXT("%s is %s"), *Actor->GetName(), *Name);
	return Name;
}

// ---- AConformancePawn ---------------------------------------------------------------------

AConformancePawn::AConformancePawn()
{
	RootComponent = CreateDefaultSubobject<USceneComponent>(TEXT("Root"));
}

void AConformancePawn::BeginPlay()
{
	Super::BeginPlay();
	const FString Name = UnrealRsFramework::NameOf(this);
	UE_LOG(LogUnrealRsFramework, Display, TEXT("[counter %llu] BeginPlay %s at %s rot %s"), GFrameCounter, *Name,
		*GetActorLocation().ToString(), *GetActorRotation().ToString());
}

void AConformancePawn::EndPlay(const EEndPlayReason::Type Reason)
{
	UE_LOG(LogUnrealRsFramework, Display, TEXT("[counter %llu] EndPlay %s"), GFrameCounter, *UnrealRsFramework::NameOf(this));
	Super::EndPlay(Reason);
}

void AConformancePawn::PossessedBy(AController* NewController)
{
	Super::PossessedBy(NewController);
	const FString Name = UnrealRsFramework::NameOf(this);
	if (ASceneRecorder* Recorder = RecorderIn(GetWorld()))
	{
		if (Recorder->ScriptNameOf(this).IsEmpty())
		{
			Recorder->AddFrameworkActor(Name, this);
		}
	}
	const APlayerState* State = GetPlayerState();
	UE_LOG(LogUnrealRsFramework, Display, TEXT("[counter %llu] %s possessed by %s (%s), player state %s at %s rot %s"),
		GFrameCounter, *Name, *NewController->GetName(), *UnrealRsFramework::NameOf(NewController),
		State ? *State->GetName() : TEXT("none"), *GetActorLocation().ToString(), *GetActorRotation().ToString());
	UnrealRsFramework::AddEvent(FString::Printf(TEXT("Possess %s %s"), *UnrealRsFramework::NameOf(NewController), *Name));
}

void AConformancePawn::UnPossessed()
{
	AController* Old = GetController();
	UnrealRsFramework::AddEvent(FString::Printf(TEXT("UnPossess %s %s"), *UnrealRsFramework::NameOf(Old),
		*UnrealRsFramework::NameOf(this)));
	Super::UnPossessed();
}

// ---- AConformanceMatchGameMode ------------------------------------------------------------

AConformanceMatchGameMode::AConformanceMatchGameMode()
{
	DefaultPawnClass = AConformancePawn::StaticClass();
}

void AConformanceMatchGameMode::InitGame(const FString& MapName, const FString& Options, FString& ErrorMessage)
{
	Super::InitGame(MapName, Options, ErrorMessage);
	// The map's own player starts are removed, and the scene's spawned before the player logs
	// in (Login already looks for a start).
	for (TActorIterator<APlayerStart> It(GetWorld()); It; ++It)
	{
		UE_LOG(LogUnrealRsFramework, Display, TEXT("removing the map's %s"), *It->GetName());
		It->Destroy();
	}
	FString ScenePath, Source;
	TArray<FString> Lines;
	if (FParse::Value(FCommandLine::Get(), TEXT("UnrealRsScene="), ScenePath) &&
		FFileHelper::LoadFileToString(Source, *ScenePath))
	{
		Source.ParseIntoArrayLines(Lines, false);
	}
	for (FString Line : Lines)
	{
		int32 Hash;
		if (Line.FindChar(TEXT('#'), Hash))
		{
			Line.LeftInline(Hash);
		}
		TArray<FString> Tokens;
		Line.ParseIntoArrayWS(Tokens);
		if (Tokens.Num() >= 1 && Tokens[0] == TEXT("run"))
		{
			// Player starts spawned later in the script are spawned by the recorder then.
			break;
		}
		if (Tokens.Num() >= 2 && Tokens[0] == TEXT("gamemode"))
		{
			for (const FString& Token : Tokens)
			{
				if (Token == TEXT("delayedstart=true"))
				{
					bDelayedStart = true;
				}
			}
		}
		else if (Tokens.Num() >= 3 && Tokens[0] == TEXT("spawn") && Tokens[1] == TEXT("PlayerStart"))
		{
			SpawnPlayerStart(GetWorld(), Tokens);
		}
	}
}

void AConformanceMatchGameMode::StartPlay()
{
	UE_LOG(LogUnrealRsFramework, Display, TEXT("[counter %llu] StartPlay: bDelayedStart %d, state %s, game state %s, players %d"),
		GFrameCounter, int32(bDelayedStart), *GetMatchState().ToString(),
		GameState ? *GameState->GetName() : TEXT("none"), GetNumPlayers());
	FActorSpawnParameters Params;
	Params.Name = TEXT("UnrealRsSceneRecorder");
	GetWorld()->SpawnActor<ASceneRecorder>(ASceneRecorder::StaticClass(), FTransform::Identity, Params);
	Super::StartPlay();
	LogState(TEXT("after StartPlay"));
	FWorldDelegates::OnWorldPostActorTick.AddWeakLambda(this, [this](UWorld* World, ELevelTick, float)
	{
		if (World == GetWorld())
		{
			LogState(TEXT("post actor tick"));
		}
	});
}

void AConformanceMatchGameMode::LogState(const TCHAR* Where)
{
	const AGameState* State = GetGameState<AGameState>();
	TArray<FString> Players;
	if (State)
	{
		for (const APlayerState* Player : State->PlayerArray)
		{
			Players.Add(FString::Printf(TEXT("%s(name '%s' id %d score %g pawn %s)"), *Player->GetName(),
				*Player->GetPlayerName(), Player->GetPlayerId(), Player->GetScore(),
				Player->GetPawn() ? *UnrealRsFramework::NameOf(Player->GetPawn()) : TEXT("none")));
		}
	}
	UE_LOG(LogUnrealRsFramework, Display,
		TEXT("[counter %llu] %s: time %.6f server time %.6f elapsed %d state %s/%s begun %d started %d players [%s] num %d"),
		GFrameCounter, Where, GetWorld()->GetTimeSeconds(), State ? State->GetServerWorldTimeSeconds() : -1.0,
		State ? State->ElapsedTime : -1, *GetMatchState().ToString(), State ? *State->GetMatchState().ToString() : TEXT("-"),
		State ? int32(State->HasBegunPlay()) : -1, State ? int32(State->HasMatchStarted()) : -1,
		*FString::Join(Players, TEXT(", ")), GetNumPlayers());
	if (State && State->ElapsedTime != LastElapsed)
	{
		LastElapsed = State->ElapsedTime;
		UnrealRsFramework::AddEvent(FString::Printf(TEXT("ElapsedTime %d"), LastElapsed));
	}
}

void AConformanceMatchGameMode::Tick(float DeltaSeconds)
{
	LogState(TEXT("tick"));
	Super::Tick(DeltaSeconds);
}

void AConformanceMatchGameMode::OnMatchStateSet()
{
	UnrealRsFramework::AddEvent(FString::Printf(TEXT("MatchState %s"), *GetMatchState().ToString()));
	Super::OnMatchStateSet();
}

void AConformanceMatchGameMode::HandleMatchHasStarted()
{
	UE_LOG(LogUnrealRsFramework, Display, TEXT("[counter %llu] HandleMatchHasStarted"), GFrameCounter);
	Super::HandleMatchHasStarted();
	LogState(TEXT("after HandleMatchHasStarted"));
}

bool AConformanceMatchGameMode::ReadyToStartMatch_Implementation()
{
	const bool bReady = Super::ReadyToStartMatch_Implementation();
	if (int32(bReady) != LastReady)
	{
		LastReady = bReady;
		UE_LOG(LogUnrealRsFramework, Display, TEXT("[counter %llu] ReadyToStartMatch %d (players %d)"), GFrameCounter,
			int32(bReady), GetNumPlayers());
	}
	return bReady;
}

void AConformanceMatchGameMode::RestartPlayer(AController* NewPlayer)
{
	UE_LOG(LogUnrealRsFramework, Display, TEXT("[counter %llu] RestartPlayer %s (pawn %s, can restart %d)"), GFrameCounter,
		*UnrealRsFramework::NameOf(NewPlayer), NewPlayer && NewPlayer->GetPawn() ? *NewPlayer->GetPawn()->GetName() : TEXT("none"),
		Cast<APlayerController>(NewPlayer) ? int32(PlayerCanRestart(Cast<APlayerController>(NewPlayer))) : -1);
	Super::RestartPlayer(NewPlayer);
}

void AConformanceMatchGameMode::RestartPlayerAtPlayerStart(AController* NewPlayer, AActor* StartSpot)
{
	UE_LOG(LogUnrealRsFramework, Display, TEXT("[counter %llu] RestartPlayerAtPlayerStart %s at %s"), GFrameCounter,
		*UnrealRsFramework::NameOf(NewPlayer), *UnrealRsFramework::NameOf(StartSpot));
	Super::RestartPlayerAtPlayerStart(NewPlayer, StartSpot);
}

AActor* AConformanceMatchGameMode::ChoosePlayerStart_Implementation(AController* Player)
{
	AActor* Start = Super::ChoosePlayerStart_Implementation(Player);
	UE_LOG(LogUnrealRsFramework, Display, TEXT("[counter %llu] ChoosePlayerStart %s -> %s"), GFrameCounter,
		*UnrealRsFramework::NameOf(Player), *UnrealRsFramework::NameOf(Start));
	return Start;
}

AActor* AConformanceMatchGameMode::FindPlayerStart_Implementation(AController* Player, const FString& IncomingName)
{
	AActor* Start = Super::FindPlayerStart_Implementation(Player, IncomingName);
	UE_LOG(LogUnrealRsFramework, Display, TEXT("[counter %llu] FindPlayerStart %s '%s' -> %s"), GFrameCounter,
		*UnrealRsFramework::NameOf(Player), *IncomingName, *UnrealRsFramework::NameOf(Start));
	return Start;
}

// ---- AConformanceTickProbe ----------------------------------------------------------------

AConformanceTickProbe::AConformanceTickProbe()
{
	PrimaryActorTick.bCanEverTick = true;
	PrimaryActorTick.bStartWithTickEnabled = true;
	RootComponent = CreateDefaultSubobject<USceneComponent>(TEXT("Root"));
}

void AConformanceTickProbe::BeginPlay()
{
	Super::BeginPlay();
	UnrealRsFramework::AddEvent(FString::Printf(TEXT("BeginPlay %s"), *UnrealRsFramework::NameOf(this)));
}

void AConformanceTickProbe::Tick(float DeltaSeconds)
{
	Super::Tick(DeltaSeconds);
	if (GSeqFrame != GFrameCounter)
	{
		GSeqFrame = GFrameCounter;
		GSeq = 0;
	}
	++Ticks;
	UnrealRsFramework::AddEvent(FString::Printf(TEXT("Tick %s %s %d"), *UnrealRsFramework::NameOf(this), *GroupName, GSeq++));
	if (SpawnOn > 0 && Ticks == SpawnOn)
	{
		SpawnProbe(GetWorld(), SpawnName, SpawnGroup, GetActorLocation());
	}
	if (PrereqOn > 0 && Ticks == PrereqOn)
	{
		if (AActor* Prerequisite = UnrealRsFramework::FindRegistered(PrereqName))
		{
			AddTickPrerequisiteActor(Prerequisite);
		}
	}
}

// ---- ASceneRecorder: framework commands ---------------------------------------------------

FString ASceneRecorder::ScriptNameOf(const AActor* Actor) const
{
	for (const TPair<FString, TWeakObjectPtr<AActor>>& Pair : Actors)
	{
		if (Pair.Value.Get() == Actor)
		{
			return Pair.Key;
		}
	}
	return FString();
}

void ASceneRecorder::AddFrameworkActor(const FString& Name, AActor* Actor)
{
	Actors.Emplace(Name, Actor);
	UnrealRsFramework::Register(Actor, Name);
}

void ASceneRecorder::CollectFrameworkEvents()
{
	if (const uint64* Counter = FrameCounters.Find(Frame))
	{
		UnrealRsFramework::TakeEvents(*Counter, PendingEvents);
	}
}

bool ASceneRecorder::FrameworkCommand(const TArray<FString>& Tokens, bool& bHandled)
{
	bHandled = true;
	const FString& Command = Tokens[0];
	AGameModeBase* Mode = GetWorld()->GetAuthGameMode();
	AGameMode* Match = Cast<AGameMode>(Mode);
	auto Controller = [this](const FString& Name) -> AController*
	{
		for (TActorIterator<AController> It(GetWorld()); It; ++It)
		{
			if (UnrealRsFramework::NameOf(*It) == Name)
			{
				return *It;
			}
		}
		UE_LOG(LogUnrealRsFramework, Error, TEXT("no controller '%s'"), *Name);
		return nullptr;
	};
	if (Command == TEXT("gamemode"))
	{
		// Read by AConformanceMatchGameMode before play starts (record.sh picks it); with the
		// stock conformance game mode it is skipped as before.
		bHandled = Match != nullptr;
		return bHandled;
	}
	if (Command == TEXT("spawn") && Tokens.Num() >= 3 && Tokens[1] == TEXT("PlayerStart"))
	{
		AActor* Start = UnrealRsFramework::FindRegistered(Tokens[2]);
		if (!Start)
		{
			Start = SpawnPlayerStart(GetWorld(), Tokens);
		}
		if (!Start)
		{
			return false;
		}
		AddFrameworkActor(Tokens[2], Start);
		return true;
	}
	if (Command == TEXT("spawn") && Tokens.Num() >= 3 && Tokens[1] == TEXT("TickProbe"))
	{
		FString Group = TEXT("PrePhysics");
		FVector Location = FVector::ZeroVector;
		int32 SpawnOn = 0, PrereqOn = 0;
		FString SpawnName, SpawnGroup = TEXT("PrePhysics"), PrereqName;
		for (int32 i = 3; i < Tokens.Num(); ++i)
		{
			FString Key, Value;
			if (!Tokens[i].Split(TEXT("="), &Key, &Value))
			{
				return false;
			}
			if (Key == TEXT("tickgroup")) { Group = Value; }
			else if (Key == TEXT("loc")) { if (!ParseVec(Value, Location)) { return false; } }
			else if (Key == TEXT("spawnon")) { SpawnOn = FCString::Atoi(*Value); }
			else if (Key == TEXT("spawnname")) { SpawnName = Value; }
			else if (Key == TEXT("spawngroup")) { SpawnGroup = Value; }
			else if (Key == TEXT("prereqon")) { PrereqOn = FCString::Atoi(*Value); }
			else if (Key == TEXT("prereqname")) { PrereqName = Value; }
			else { return false; }
		}
		AConformanceTickProbe* Probe = SpawnProbe(GetWorld(), Tokens[2], Group, Location);
		if (!Probe)
		{
			return false;
		}
		Probe->SpawnOn = SpawnOn;
		Probe->SpawnName = SpawnName;
		Probe->SpawnGroup = SpawnGroup;
		Probe->PrereqOn = PrereqOn;
		Probe->PrereqName = PrereqName;
		return true;
	}
	if (Command == TEXT("tags"))
	{
		return UnrealRsTagsCommand(Tokens);
	}
	if (Command == TEXT("bpcall") || Command == TEXT("bplist"))
	{
		return UnrealRsBlueprintCommand(Tokens);
	}
	if (Command == TEXT("prereq") && Tokens.Num() == 3)
	{
		AActor* A = FindActor(Tokens[1]);
		AActor* B = FindActor(Tokens[2]);
		if (!A || !B)
		{
			return false;
		}
		A->AddTickPrerequisiteActor(B);
		return true;
	}
	if (Command == TEXT("startmatch") || Command == TEXT("endmatch") || Command == TEXT("abortmatch"))
	{
		if (!Match)
		{
			return false;
		}
		UE_LOG(LogUnrealRsFramework, Display, TEXT("[counter %llu] frame %lld: %s"), GFrameCounter, Frame + 1, *Command);
		if (Command == TEXT("startmatch")) { Match->StartMatch(); }
		else if (Command == TEXT("endmatch")) { Match->EndMatch(); }
		else { Match->AbortMatch(); }
		return true;
	}
	if (Command == TEXT("restartplayer") && Tokens.Num() >= 2)
	{
		AController* PC = Controller(Tokens[1]);
		if (!PC || !Mode)
		{
			return false;
		}
		UE_LOG(LogUnrealRsFramework, Display, TEXT("[counter %llu] frame %lld: %s"), GFrameCounter, Frame + 1,
			*FString::Join(Tokens, TEXT(" ")));
		if (Tokens.Num() == 2)
		{
			Mode->RestartPlayer(PC);
			return true;
		}
		FString Key, Value;
		if (Tokens.Num() != 3 || !Tokens[2].Split(TEXT("="), &Key, &Value))
		{
			return false;
		}
		AActor* Start = Key == TEXT("start") ? FindActor(Value)
			: Key == TEXT("tag") ? Mode->FindPlayerStart(PC, Value) : nullptr;
		if (!Start)
		{
			return false;
		}
		Mode->RestartPlayerAtPlayerStart(PC, Start);
		return true;
	}
	if (Command == TEXT("findplayerstart") && Tokens.Num() >= 2)
	{
		AController* PC = Controller(Tokens[1]);
		FString Tag;
		if (Tokens.Num() == 3)
		{
			FString Key;
			Tokens[2].Split(TEXT("="), &Key, &Tag);
		}
		if (!PC || !Mode)
		{
			return false;
		}
		AActor* Start = Mode->FindPlayerStart(PC, Tag);
		UnrealRsFramework::AddEvent(FString::Printf(TEXT("FindPlayerStart %s %s"), *Tokens[1], *UnrealRsFramework::NameOf(Start)));
		return true;
	}
	if (Command == TEXT("setscore") && Tokens.Num() == 3)
	{
		AController* PC = Controller(Tokens[1]);
		if (!PC || !PC->PlayerState)
		{
			return false;
		}
		PC->PlayerState->SetScore(FCString::Atof(*Tokens[2]));
		return true;
	}
	bHandled = false;
	return false;
}
