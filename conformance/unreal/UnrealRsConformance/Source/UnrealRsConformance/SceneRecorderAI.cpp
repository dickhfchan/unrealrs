// The scene recorder's AI commands: focus, perception and noise (see README, "AI").
#include "SceneRecorderAI.h"

#include "ConformanceAIController.h"
#include "GameFramework/Character.h"
#include "Perception/AIPerceptionComponent.h"
#include "Perception/AISense_Hearing.h"
#include "Perception/AISense_Sight.h"
#include "Perception/AISenseConfig_Hearing.h"
#include "Perception/AISenseConfig_Sight.h"
#include "SceneRecorder.h"

DEFINE_LOG_CATEGORY_STATIC(LogUnrealRsAI, Log, All);

namespace
{
	bool ParseAINumber(const FString& Text, double& Out)
	{
		if (!FCString::IsNumeric(*Text))
		{
			return false;
		}
		Out = FCString::Atod(*Text);
		return true;
	}

	bool ParseAIVector(const FString& Text, FVector& Out)
	{
		TArray<FString> Parts;
		Text.ParseIntoArray(Parts, TEXT(","), false);
		double X, Y, Z;
		if (Parts.Num() != 3 || !ParseAINumber(Parts[0], X) || !ParseAINumber(Parts[1], Y) ||
			!ParseAINumber(Parts[2], Z))
		{
			return false;
		}
		Out = FVector(X, Y, Z);
		return true;
	}

	bool ParsePriority(const FString& Text, EAIFocusPriority::Type& Out)
	{
		if (Text == TEXT("default")) { Out = EAIFocusPriority::Default; return true; }
		if (Text == TEXT("move")) { Out = EAIFocusPriority::Move; return true; }
		if (Text == TEXT("gameplay")) { Out = EAIFocusPriority::Gameplay; return true; }
		return false;
	}

	/** Sets a float, double or bool property of a sense config by its Unreal name. */
	bool SetConfigProperty(UObject* Config, const FString& Key, const FString& Value)
	{
		FProperty* Property = FindFProperty<FProperty>(Config->GetClass(), *Key);
		if (FBoolProperty* Bool = CastField<FBoolProperty>(Property))
		{
			if (Value != TEXT("true") && Value != TEXT("false"))
			{
				return false;
			}
			Bool->SetPropertyValue_InContainer(Config, Value == TEXT("true"));
			return true;
		}
		double V;
		if (!ParseAINumber(Value, V))
		{
			return false;
		}
		if (FFloatProperty* Float = CastField<FFloatProperty>(Property))
		{
			Float->SetPropertyValue_InContainer(Config, float(V));
			return true;
		}
		if (FDoubleProperty* Double = CastField<FDoubleProperty>(Property))
		{
			Double->SetPropertyValue_InContainer(Config, V);
			return true;
		}
		return false;
	}
}

void UConformancePerceptionListener::OnTargetPerceptionUpdated(AActor* Actor, FAIStimulus Stimulus)
{
	const FString Target = NameOf ? NameOf(Actor) : TEXT("None");
	FString Sense = TEXT("Other");
	if (Stimulus.Type == UAISense::GetSenseID<UAISense_Sight>())
	{
		Sense = TEXT("Sight");
	}
	else if (Stimulus.Type == UAISense::GetSenseID<UAISense_Hearing>())
	{
		Sense = TEXT("Hearing");
	}
	const TCHAR* What = Stimulus.WasSuccessfullySensed() ? TEXT("Sensed") : TEXT("Lost");
	UE_LOG(LogUnrealRsAI, Display, TEXT("perception %s %s %s %s: at %s from %s strength %g age %g expired %d tag %s"),
		*ListenerName, *Target, *Sense, What, *Stimulus.StimulusLocation.ToString(),
		*Stimulus.ReceiverLocation.ToString(), Stimulus.Strength, Stimulus.GetAge(), int32(Stimulus.IsExpired()),
		*Stimulus.Tag.ToString());
	if (OnEvent)
	{
		OnEvent(FString::Printf(TEXT("TargetPerceptionUpdated %s %s %s %s"), *ListenerName, *Target, *Sense, What));
	}
}

bool ASceneRecorder::AICommand(const FString& Line, const TArray<FString>& Tokens, bool& bHandled)
{
	const FString& Command = Tokens[0];
	bHandled = Command == TEXT("focus") || Command == TEXT("clearfocus") || Command == TEXT("perception") ||
		Command == TEXT("noise");
	if (!bHandled)
	{
		return false;
	}
	if (bNavPending)
	{
		DeferredLines.Add(Line);
		return true;
	}
	if (Tokens.Num() < 2)
	{
		return false;
	}
	TWeakObjectPtr<AConformanceAIController>* Found = AIs.Find(Tokens[1]);
	AConformanceAIController* Controller = Found ? Found->Get() : nullptr;
	if (Command == TEXT("noise"))
	{
		// noise <Instigator> [loc=x,y,z] [loudness=] [range=] [tag=]: UAISense_Hearing::ReportNoiseEvent.
		AActor* Instigator = FindActor(Tokens[1]);
		if (!Instigator)
		{
			return false;
		}
		FVector Location = Instigator->GetActorLocation();
		double Loudness = 1.0, Range = 0.0;
		FName Tag = NAME_None;
		for (int32 i = 2; i < Tokens.Num(); ++i)
		{
			FString Key, Value;
			if (!Tokens[i].Split(TEXT("="), &Key, &Value))
			{
				return false;
			}
			bool bOk = true;
			if (Key == TEXT("loc")) { bOk = ParseAIVector(Value, Location); }
			else if (Key == TEXT("loudness")) { bOk = ParseAINumber(Value, Loudness); }
			else if (Key == TEXT("range")) { bOk = ParseAINumber(Value, Range); }
			else if (Key == TEXT("tag")) { Tag = FName(*Value); }
			else { bOk = false; }
			if (!bOk)
			{
				return false;
			}
		}
		UE_LOG(LogUnrealRsAI, Display, TEXT("frame %lld: noise by %s at %s"), Frame, *Tokens[1], *Location.ToString());
		UAISense_Hearing::ReportNoiseEvent(this, Location, float(Loudness), Instigator, float(Range), Tag);
		return true;
	}
	if (!Controller)
	{
		UE_LOG(LogUnrealRsAI, Error, TEXT("%s: '%s' is not a character spawned with ai=true"), *Command, *Tokens[1]);
		return false;
	}
	if (Command == TEXT("focus"))
	{
		// focus <Pawn> <Actor | x,y,z> [priority=default|move|gameplay]
		if (Tokens.Num() < 3)
		{
			return false;
		}
		EAIFocusPriority::Type Priority = EAIFocusPriority::Gameplay;
		for (int32 i = 3; i < Tokens.Num(); ++i)
		{
			FString Key, Value;
			if (!Tokens[i].Split(TEXT("="), &Key, &Value) || Key != TEXT("priority") || !ParsePriority(Value, Priority))
			{
				return false;
			}
		}
		FVector Point;
		if (ParseAIVector(Tokens[2], Point))
		{
			Controller->SetFocalPoint(Point, Priority);
		}
		else if (AActor* Target = FindActor(Tokens[2]))
		{
			Controller->SetFocus(Target, Priority);
		}
		else
		{
			return false;
		}
		return true;
	}
	if (Command == TEXT("clearfocus"))
	{
		EAIFocusPriority::Type Priority = EAIFocusPriority::Gameplay;
		for (int32 i = 2; i < Tokens.Num(); ++i)
		{
			FString Key, Value;
			if (!Tokens[i].Split(TEXT("="), &Key, &Value) || Key != TEXT("priority") || !ParsePriority(Value, Priority))
			{
				return false;
			}
		}
		Controller->ClearFocus(Priority);
		return true;
	}
	// perception <Pawn> sight|hearing [MaxAge=] [<sense config property>=...]
	if (Tokens.Num() < 3 || (Tokens[2] != TEXT("sight") && Tokens[2] != TEXT("hearing")))
	{
		return false;
	}
	UAIPerceptionComponent* Perception = Controller->GetAIPerceptionComponent();
	const bool bNew = Perception == nullptr;
	if (bNew)
	{
		Perception = NewObject<UAIPerceptionComponent>(Controller, TEXT("Perception"));
		UConformancePerceptionListener* Listener = NewObject<UConformancePerceptionListener>(this);
		Listener->ListenerName = Tokens[1];
		Listener->OnEvent = [this](const FString& Event) { PendingEvents.Add(Event); };
		Listener->NameOf = [this](const AActor* Actor)
		{
			for (const TPair<FString, TWeakObjectPtr<AActor>>& Pair : Actors)
			{
				if (Pair.Value.Get() == Actor)
				{
					return Pair.Key;
				}
			}
			return Actor ? Actor->GetName() : FString(TEXT("None"));
		};
		AIObjects.Add(Listener);
		Perception->OnTargetPerceptionUpdated.AddDynamic(Listener, &UConformancePerceptionListener::OnTargetPerceptionUpdated);
	}
	UAISenseConfig* Config = nullptr;
	FAISenseAffiliationFilter* Affiliation = nullptr;
	if (Tokens[2] == TEXT("sight"))
	{
		UAISenseConfig_Sight* Sight = NewObject<UAISenseConfig_Sight>(Perception);
		Affiliation = &Sight->DetectionByAffiliation;
		Config = Sight;
	}
	else
	{
		UAISenseConfig_Hearing* Hearing = NewObject<UAISenseConfig_Hearing>(Perception);
		Affiliation = &Hearing->DetectionByAffiliation;
		Config = Hearing;
	}
	// No teams: everything is neutral, so detect every affiliation.
	Affiliation->bDetectEnemies = true;
	Affiliation->bDetectNeutrals = true;
	Affiliation->bDetectFriendlies = true;
	for (int32 i = 3; i < Tokens.Num(); ++i)
	{
		FString Key, Value;
		double V;
		if (!Tokens[i].Split(TEXT("="), &Key, &Value))
		{
			return false;
		}
		if (Key == TEXT("MaxAge") && ParseAINumber(Value, V))
		{
			Config->SetMaxAge(float(V));
		}
		else if (!SetConfigProperty(Config, Key, Value))
		{
			UE_LOG(LogUnrealRsAI, Error, TEXT("perception: cannot set %s"), *Tokens[i]);
			return false;
		}
	}
	Perception->ConfigureSense(*Config);
	if (bNew)
	{
		Perception->RegisterComponent();
		Controller->SetPerceptionComponent(*Perception);
	}
	Perception->RequestStimuliListenerUpdate();
	return true;
}

void ASceneRecorder::PollAI()
{
}
