// The scene recorder's AI commands: focus, perception and noise (see README, "AI").
#include "SceneRecorderAI.h"

#include "ConformanceAIController.h"
#include "BehaviorTree/BehaviorTree.h"
#include "BehaviorTree/BehaviorTreeComponent.h"
#include "BehaviorTree/BlackboardComponent.h"
#include "BehaviorTree/BlackboardData.h"
#include "BehaviorTree/Blackboard/BlackboardKeyAllTypes.h"
#include "BehaviorTree/Composites/BTComposite_Selector.h"
#include "BehaviorTree/Composites/BTComposite_Sequence.h"
#include "BehaviorTree/Composites/BTComposite_SimpleParallel.h"
#include "BehaviorTree/Decorators/BTDecorator_Blackboard.h"
#include "BehaviorTree/Decorators/BTDecorator_CompareBBEntries.h"
#include "BehaviorTree/Decorators/BTDecorator_Cooldown.h"
#include "BehaviorTree/Decorators/BTDecorator_ForceSuccess.h"
#include "BehaviorTree/Decorators/BTDecorator_IsAtLocation.h"
#include "BehaviorTree/Decorators/BTDecorator_Loop.h"
#include "BehaviorTree/Decorators/BTDecorator_TimeLimit.h"
#include "BehaviorTree/Services/BTService_DefaultFocus.h"
#include "BehaviorTree/Tasks/BTTask_FinishWithResult.h"
#include "BehaviorTree/Tasks/BTTask_MoveTo.h"
#include "BehaviorTree/Tasks/BTTask_RotateToFaceBBEntry.h"
#include "BehaviorTree/Tasks/BTTask_RunBehavior.h"
#include "BehaviorTree/Tasks/BTTask_Wait.h"
#include "BehaviorTree/Tasks/BTTask_WaitBlackboardTime.h"
#include "GameFramework/Character.h"
#include "Perception/AIPerceptionComponent.h"
#include "Perception/AISense_Damage.h"
#include "Perception/AISense_Hearing.h"
#include "Perception/AISense_Sight.h"
#include "Perception/AISense_Touch.h"
#include "Perception/AISenseConfig_Damage.h"
#include "Perception/AISenseConfig_Hearing.h"
#include "Perception/AISenseConfig_Sight.h"
#include "Perception/AISenseConfig_Touch.h"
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

namespace
{
	TFunction<void(const FString&)> GAIEvent;
	TFunction<FString(const AActor*)> GAIName;
	/** Blackboard assets and their keys' types, and trees, by script name. */
	TMap<FString, TWeakObjectPtr<UBlackboardData>> GBlackboards;
	TMap<FString, TMap<FString, FString>> GKeyTypes;
	TMap<FString, TWeakObjectPtr<UBehaviorTree>> GTrees;
	/** A `tree` being read. */
	bool bGInTree = false;
	FString GTreeName, GTreeBlackboard;
	TArray<FString> GTreeLines;
	/** The active node last recorded for each pawn. */
	TMap<FString, FString> GLastActive;

	/** A node line's words: positional ones, and key=value pairs (but not ==, <=, >=, !=). */
	void SplitWords(const FString& Text, TArray<FString>& Positional, TMap<FString, FString>& Pairs)
	{
		TArray<FString> Words;
		Text.ParseIntoArrayWS(Words);
		for (const FString& Word : Words)
		{
			FString Key, Value;
			if (Word.Split(TEXT("="), &Key, &Value) && !Key.IsEmpty() && !Value.IsEmpty() &&
				!Key.Contains(TEXT("<")) && !Key.Contains(TEXT(">")) && !Key.Contains(TEXT("!")))
			{
				Pairs.Add(Key, Value);
			}
			else
			{
				Positional.Add(Word);
			}
		}
	}

	/** Sets a property by its Unreal name from text (ImportText; bools by value). */
	bool SetProp(UObject* Object, const TCHAR* Name, const FString& Text)
	{
		FProperty* Property = FindFProperty<FProperty>(Object->GetClass(), Name);
		if (!Property)
		{
			UE_LOG(LogUnrealRsAI, Error, TEXT("%s has no property %s"), *Object->GetClass()->GetName(), Name);
			return false;
		}
		if (FBoolProperty* Bool = CastField<FBoolProperty>(Property))
		{
			Bool->SetPropertyValue_InContainer(Object, Text == TEXT("true") || Text == TEXT("True"));
			return true;
		}
		if (!Property->ImportText_Direct(*Text, Property->ContainerPtrToValuePtr<void>(Object), Object, PPF_None))
		{
			UE_LOG(LogUnrealRsAI, Error, TEXT("%s.%s: cannot import '%s'"), *Object->GetClass()->GetName(), Name, *Text);
			return false;
		}
		return true;
	}

	FString PropText(UObject* Object, const TCHAR* Name)
	{
		FString Text;
		if (FProperty* Property = FindFProperty<FProperty>(Object->GetClass(), Name))
		{
			Property->ExportTextItem_Direct(Text, Property->ContainerPtrToValuePtr<void>(Object), nullptr, Object, PPF_None);
		}
		return Text;
	}

	FString KeyText(const FString& Key)
	{
		return FString::Printf(TEXT("(SelectedKeyName=\"%s\")"), *Key);
	}

	FString Wrapped(const FString& Value)
	{
		return FString::Printf(TEXT("(DefaultValue=%s)"), *Value);
	}

	struct FNodeSpec
	{
		FString Kind;
		TArray<FString> Positional;
		TMap<FString, FString> Pairs;
		TArray<FString> Decorators;
		TArray<FString> Services;
		TArray<int32> Children;
		FString Name;
	};

	FString KindLabel(const FString& Kind)
	{
		if (Kind == TEXT("selector")) { return TEXT("Selector"); }
		if (Kind == TEXT("sequence")) { return TEXT("Sequence"); }
		if (Kind == TEXT("parallel")) { return TEXT("Parallel"); }
		if (Kind == TEXT("run")) { return TEXT("RunBehavior"); }
		if (Kind == TEXT("moveto")) { return TEXT("MoveTo"); }
		if (Kind == TEXT("wait")) { return TEXT("Wait"); }
		if (Kind == TEXT("waitbb")) { return TEXT("WaitBlackboardTime"); }
		if (Kind == TEXT("rotate")) { return TEXT("RotateToFaceBBEntry"); }
		if (Kind == TEXT("finish")) { return TEXT("FinishWithResult"); }
		if (Kind == TEXT("log")) { return TEXT("Log"); }
		return Kind;
	}

	/** A decorator from its line (without the @). */
	UBTDecorator* MakeDecorator(UBehaviorTree* Tree, const FString& Text, const TMap<FString, FString>& KeyTypes)
	{
		TArray<FString> Pos;
		TMap<FString, FString> Pairs;
		SplitWords(Text, Pos, Pairs);
		if (Pos.Num() == 0)
		{
			return nullptr;
		}
		const FString Kind = Pos[0].ToLower();
		UBTDecorator* Decorator = nullptr;
		if (Kind == TEXT("blackboard") && Pos.Num() >= 3)
		{
			UBTDecorator_Blackboard* D = NewObject<UBTDecorator_Blackboard>(Tree);
			SetProp(D, TEXT("BlackboardKey"), KeyText(Pos[1]));
			const FString Type = KeyTypes.FindRef(Pos[1]);
			const FString Op = Pos[2];
			const FString Value = Pos.Num() > 3 ? Pos[3] : FString();
			int32 Operation = 0;
			if (Op == TEXT("isset") || Op == TEXT("notset"))
			{
				Operation = Op == TEXT("isset") ? 0 : 1;
				SetProp(D, TEXT("BasicOperation"), Op == TEXT("isset") ? TEXT("Set") : TEXT("NotSet"));
			}
			else if (Type == TEXT("name") || Type == TEXT("string"))
			{
				static const TCHAR* const Ops[] = {TEXT("=="), TEXT("!="), TEXT("contains"), TEXT("notcontains")};
				static const TCHAR* const Names[] = {TEXT("Equal"), TEXT("NotEqual"), TEXT("Contain"), TEXT("NotContain")};
				for (int32 i = 0; i < 4; ++i) { if (Op == Ops[i]) { Operation = i; SetProp(D, TEXT("TextOperation"), Names[i]); } }
				SetProp(D, TEXT("StringValue"), Value);
			}
			else
			{
				static const TCHAR* const Ops[] = {TEXT("=="), TEXT("!="), TEXT("<"), TEXT("<="), TEXT(">"), TEXT(">=")};
				static const TCHAR* const Names[] = {TEXT("Equal"), TEXT("NotEqual"), TEXT("Less"), TEXT("LessOrEqual"), TEXT("Greater"), TEXT("GreaterOrEqual")};
				for (int32 i = 0; i < 6; ++i) { if (Op == Ops[i]) { Operation = i; SetProp(D, TEXT("ArithmeticOperation"), Names[i]); } }
				SetProp(D, TEXT("IntValue"), FString::FromInt(FCString::Atoi(*Value)));
				SetProp(D, TEXT("FloatValue"), Value.IsEmpty() ? TEXT("0") : Value);
			}
			SetProp(D, TEXT("OperationType"), FString::FromInt(Operation));
			const FString* Notify = Pairs.Find(TEXT("notify"));
			SetProp(D, TEXT("NotifyObserver"), Notify && *Notify == TEXT("value") ? TEXT("ValueChange") : TEXT("ResultChange"));
			Decorator = D;
		}
		else if (Kind == TEXT("compare") && Pos.Num() == 4 && (Pos[2] == TEXT("==") || Pos[2] == TEXT("!=")))
		{
			// @compare <KeyA> ==|!= <KeyB>: UBTDecorator_CompareBBEntries.
			Decorator = NewObject<UBTDecorator_CompareBBEntries>(Tree);
			SetProp(Decorator, TEXT("BlackboardKeyA"), KeyText(Pos[1]));
			SetProp(Decorator, TEXT("BlackboardKeyB"), KeyText(Pos[3]));
			SetProp(Decorator, TEXT("Operator"), Pos[2] == TEXT("==") ? TEXT("Equal") : TEXT("NotEqual"));
		}
		else if (Kind == TEXT("cooldown") && Pos.Num() == 2)
		{
			Decorator = NewObject<UBTDecorator_Cooldown>(Tree);
			SetProp(Decorator, TEXT("CoolDownTime"), Wrapped(Pos[1]));
		}
		else if (Kind == TEXT("loop") && Pos.Num() == 2)
		{
			Decorator = NewObject<UBTDecorator_Loop>(Tree);
			if (Pos[1] == TEXT("forever"))
			{
				SetProp(Decorator, TEXT("bInfiniteLoop"), TEXT("true"));
				if (const FString* Timeout = Pairs.Find(TEXT("timeout")))
				{
					SetProp(Decorator, TEXT("InfiniteLoopTimeoutTime"), Wrapped(*Timeout));
				}
			}
			else
			{
				SetProp(Decorator, TEXT("NumLoops"), Wrapped(Pos[1]));
			}
		}
		else if (Kind == TEXT("timelimit") && Pos.Num() == 2)
		{
			Decorator = NewObject<UBTDecorator_TimeLimit>(Tree);
			SetProp(Decorator, TEXT("TimeLimit"), Wrapped(Pos[1]));
		}
		else if (Kind == TEXT("forcesuccess"))
		{
			Decorator = NewObject<UBTDecorator_ForceSuccess>(Tree);
		}
		else if (Kind == TEXT("atlocation") && Pos.Num() == 2)
		{
			Decorator = NewObject<UBTDecorator_IsAtLocation>(Tree);
			SetProp(Decorator, TEXT("BlackboardKey"), KeyText(Pos[1]));
			if (const FString* Radius = Pairs.Find(TEXT("radius")))
			{
				SetProp(Decorator, TEXT("AcceptableRadius"), *Radius);
			}
		}
		if (!Decorator)
		{
			UE_LOG(LogUnrealRsAI, Error, TEXT("tree: cannot make decorator '@%s'"), *Text);
			return nullptr;
		}
		if (const FString* Abort = Pairs.Find(TEXT("abort")))
		{
			const FString Mode = *Abort == TEXT("self") ? TEXT("Self") : *Abort == TEXT("lower") ? TEXT("LowerPriority")
				: *Abort == TEXT("both") ? TEXT("Both") : TEXT("None");
			SetProp(Decorator, TEXT("FlowAbortMode"), Mode);
		}
		if (const FString* Inverse = Pairs.Find(TEXT("inverse")))
		{
			SetProp(Decorator, TEXT("bInverseCondition"), *Inverse);
		}
		return Decorator;
	}

	UBTService* MakeService(UBehaviorTree* Tree, const FString& Text)
	{
		TArray<FString> Pos;
		TMap<FString, FString> Pairs;
		SplitWords(Text, Pos, Pairs);
		UBTService* Service = nullptr;
		FString Label;
		if (Pos.Num() == 2 && Pos[0] == TEXT("focus"))
		{
			Service = NewObject<UBTService_DefaultFocus>(Tree);
			SetProp(Service, TEXT("BlackboardKey"), KeyText(Pos[1]));
			Label = TEXT("DefaultFocus");
		}
		else if (Pos.Num() == 1 && Pos[0] == TEXT("log"))
		{
			Service = NewObject<UConformanceBTService_Log>(Tree);
			Label = TEXT("Log");
		}
		if (!Service)
		{
			UE_LOG(LogUnrealRsAI, Error, TEXT("tree: cannot make service '+%s'"), *Text);
			return nullptr;
		}
		UE_LOG(LogUnrealRsAI, Display, TEXT("service %s defaults: Interval %s RandomDeviation %s bCallTickOnSearchStart %s bRestartTimerOnEachActivation %s"),
			*Label, *PropText(Service, TEXT("Interval")), *PropText(Service, TEXT("RandomDeviation")),
			*PropText(Service, TEXT("bCallTickOnSearchStart")), *PropText(Service, TEXT("bRestartTimerOnEachActivation")));
		SetProp(Service, TEXT("Interval"), Pairs.Contains(TEXT("interval")) ? Pairs[TEXT("interval")] : TEXT("0.5"));
		SetProp(Service, TEXT("RandomDeviation"), Pairs.Contains(TEXT("deviation")) ? Pairs[TEXT("deviation")] : TEXT("0.1"));
		if (const FString* OnStart = Pairs.Find(TEXT("onstart")))
		{
			SetProp(Service, TEXT("bCallTickOnSearchStart"), *OnStart);
		}
		Service->NodeName = Pairs.Contains(TEXT("name")) ? Pairs[TEXT("name")] : Label;
		return Service;
	}

	/** Builds a tree from the lines of a `tree` block, as unrealrs reads them (bt.rs). */
	UBehaviorTree* BuildTree(UObject* Outer, const FString& Name, UBlackboardData* Blackboard,
		const TMap<FString, FString>& KeyTypes, const TArray<FString>& Lines)
	{
		TArray<FNodeSpec> Specs;
		TArray<TPair<int32, int32>> Open;
		TArray<FString> PendingDecorators, PendingServices;
		for (const FString& Raw : Lines)
		{
			int32 Indent = 0;
			while (Indent < Raw.Len() && FChar::IsWhitespace(Raw[Indent])) { ++Indent; }
			const FString Body = Raw.TrimStartAndEnd();
			if (Body.IsEmpty())
			{
				continue;
			}
			if (Body.StartsWith(TEXT("@"))) { PendingDecorators.Add(Body.Mid(1)); continue; }
			if (Body.StartsWith(TEXT("+"))) { PendingServices.Add(Body.Mid(1)); continue; }
			FNodeSpec Spec;
			SplitWords(Body, Spec.Positional, Spec.Pairs);
			Spec.Kind = Spec.Positional[0].ToLower();
			Spec.Positional.RemoveAt(0);
			Spec.Decorators = MoveTemp(PendingDecorators);
			Spec.Services = MoveTemp(PendingServices);
			PendingDecorators.Reset();
			PendingServices.Reset();
			const int32 Index = Specs.Num();
			Spec.Name = Spec.Pairs.Contains(TEXT("name")) ? Spec.Pairs[TEXT("name")]
				: FString::Printf(TEXT("%s%d"), *KindLabel(Spec.Kind), Index);
			while (Open.Num() > 0 && Open.Last().Key >= Indent) { Open.Pop(); }
			if (Open.Num() > 0)
			{
				Specs[Open.Last().Value].Children.Add(Index);
			}
			Specs.Add(Spec);
			Open.Emplace(Indent, Index);
		}
		if (Specs.Num() == 0)
		{
			return nullptr;
		}
		UBehaviorTree* Tree = NewObject<UBehaviorTree>(Outer, FName(*Name));
		Tree->BlackboardAsset = Blackboard;
		TFunction<UBTNode*(int32)> Make = [&](int32 Index) -> UBTNode*
		{
			const FNodeSpec& Spec = Specs[Index];
			const FString& K = Spec.Kind;
			auto Pair = [&](const TCHAR* Key) { return Spec.Pairs.Find(Key); };
			UBTNode* Node = nullptr;
			if (K == TEXT("selector")) { Node = NewObject<UBTComposite_Selector>(Tree); }
			else if (K == TEXT("sequence")) { Node = NewObject<UBTComposite_Sequence>(Tree); }
			else if (K == TEXT("parallel"))
			{
				Node = NewObject<UBTComposite_SimpleParallel>(Tree);
				const FString* Finish = Pair(TEXT("finish"));
				SetProp(Node, TEXT("FinishMode"), Finish && *Finish == TEXT("delayed") ? TEXT("WaitForBackground") : TEXT("AbortBackground"));
			}
			else if (K == TEXT("moveto") && Spec.Positional.Num() == 1)
			{
				Node = NewObject<UBTTask_MoveTo>(Tree);
				UE_LOG(LogUnrealRsAI, Display, TEXT("MoveTo defaults: AcceptableRadius %s bAllowStrafe %s bAllowPartialPath %s bObserveBlackboardValue %s bReachTestIncludesAgentRadius %s bReachTestIncludesGoalRadius %s ObservedBlackboardValueTolerance %s bTrackMovingGoal %s bProjectGoalLocation %s"),
					*PropText(Node, TEXT("AcceptableRadius")), *PropText(Node, TEXT("bAllowStrafe")), *PropText(Node, TEXT("bAllowPartialPath")),
					*PropText(Node, TEXT("bObserveBlackboardValue")), *PropText(Node, TEXT("bReachTestIncludesAgentRadius")),
					*PropText(Node, TEXT("bReachTestIncludesGoalRadius")), *PropText(Node, TEXT("ObservedBlackboardValueTolerance")),
					*PropText(Node, TEXT("bTrackMovingGoal")), *PropText(Node, TEXT("bProjectGoalLocation")));
				SetProp(Node, TEXT("BlackboardKey"), KeyText(Spec.Positional[0]));
				if (const FString* A = Pair(TEXT("acceptance"))) { SetProp(Node, TEXT("AcceptableRadius"), Wrapped(*A)); }
				SetProp(Node, TEXT("bAllowStrafe"), Wrapped(Pair(TEXT("strafe")) && *Pair(TEXT("strafe")) == TEXT("true") ? TEXT("True") : TEXT("False")));
				if (const FString* P = Pair(TEXT("partial"))) { SetProp(Node, TEXT("bAllowPartialPath"), Wrapped(*P == TEXT("true") ? TEXT("True") : TEXT("False"))); }
				if (const FString* O = Pair(TEXT("observe"))) { SetProp(Node, TEXT("bObserveBlackboardValue"), *O); }
			}
			else if (K == TEXT("wait") && Spec.Positional.Num() == 1)
			{
				Node = NewObject<UBTTask_Wait>(Tree);
				SetProp(Node, TEXT("WaitTime"), Wrapped(Spec.Positional[0]));
				SetProp(Node, TEXT("RandomDeviation"), Wrapped(Pair(TEXT("deviation")) ? *Pair(TEXT("deviation")) : TEXT("0")));
			}
			else if (K == TEXT("waitbb") && Spec.Positional.Num() == 1)
			{
				Node = NewObject<UBTTask_WaitBlackboardTime>(Tree);
				SetProp(Node, TEXT("BlackboardKey"), KeyText(Spec.Positional[0]));
			}
			else if (K == TEXT("rotate") && Spec.Positional.Num() == 1)
			{
				Node = NewObject<UBTTask_RotateToFaceBBEntry>(Tree);
				UE_LOG(LogUnrealRsAI, Display, TEXT("RotateToFaceBBEntry defaults: Precision %s"), *PropText(Node, TEXT("Precision")));
				SetProp(Node, TEXT("BlackboardKey"), KeyText(Spec.Positional[0]));
				SetProp(Node, TEXT("Precision"), Wrapped(Pair(TEXT("precision")) ? *Pair(TEXT("precision")) : TEXT("10")));
			}
			else if (K == TEXT("run") && Spec.Positional.Num() == 1)
			{
				UBehaviorTree* Sub = GTrees.FindRef(Spec.Positional[0]).Get();
				if (Sub)
				{
					Node = NewObject<UBTTask_RunBehavior>(Tree);
					FObjectProperty* P = FindFProperty<FObjectProperty>(UBTTask_RunBehavior::StaticClass(), TEXT("BehaviorAsset"));
					P->SetObjectPropertyValue_InContainer(Node, Sub);
				}
			}
			else if (K == TEXT("finish") && Spec.Positional.Num() == 1)
			{
				Node = NewObject<UBTTask_FinishWithResult>(Tree);
				SetProp(Node, TEXT("Result"), Wrapped(Spec.Positional[0] == TEXT("failed") ? TEXT("1") : TEXT("0")));
				UE_LOG(LogUnrealRsAI, Display, TEXT("FinishWithResult: Result %s"), *PropText(Node, TEXT("Result")));
			}
			else if (K == TEXT("log"))
			{
				Node = NewObject<UConformanceBTTask_Log>(Tree);
			}
			if (!Node)
			{
				UE_LOG(LogUnrealRsAI, Error, TEXT("tree %s: cannot make node '%s'"), *Name, *K);
				return nullptr;
			}
			Node->NodeName = Spec.Name;
			TArray<TObjectPtr<UBTService>> Services;
			for (const FString& S : Spec.Services)
			{
				if (UBTService* Service = MakeService(Tree, S)) { Services.Add(Service); } else { return nullptr; }
			}
			if (UBTCompositeNode* Composite = Cast<UBTCompositeNode>(Node))
			{
				Composite->Services = Services;
				for (int32 ChildIndex : Spec.Children)
				{
					UBTNode* Child = Make(ChildIndex);
					if (!Child)
					{
						return nullptr;
					}
					FBTCompositeChild Link;
					Link.ChildComposite = Cast<UBTCompositeNode>(Child);
					Link.ChildTask = Cast<UBTTaskNode>(Child);
					for (const FString& D : Specs[ChildIndex].Decorators)
					{
						if (UBTDecorator* Decorator = MakeDecorator(Tree, D, KeyTypes)) { Link.Decorators.Add(Decorator); } else { return nullptr; }
					}
					Composite->Children.Add(Link);
				}
			}
			else if (UBTTaskNode* Task = Cast<UBTTaskNode>(Node))
			{
				Task->Services = Services;
			}
			return Node;
		};
		UBTCompositeNode* Root = Cast<UBTCompositeNode>(Make(0));
		if (!Root)
		{
			return nullptr;
		}
		Tree->RootNode = Root;
		return Tree;
	}
}

void ConformanceAIEvent(const FString& Event)
{
	if (GAIEvent)
	{
		GAIEvent(Event);
	}
}

FString ConformanceAIPawnName(const UBehaviorTreeComponent& OwnerComp)
{
	const AAIController* Controller = OwnerComp.GetAIOwner();
	const APawn* Pawn = Controller ? Controller->GetPawn() : nullptr;
	return GAIName ? GAIName(Pawn) : (Pawn ? Pawn->GetName() : FString(TEXT("None")));
}

EBTNodeResult::Type UConformanceBTTask_Log::ExecuteTask(UBehaviorTreeComponent& OwnerComp, uint8* NodeMemory)
{
	ConformanceAIEvent(FString::Printf(TEXT("BTLog %s %s"), *ConformanceAIPawnName(OwnerComp), *NodeName));
	return EBTNodeResult::Succeeded;
}

UConformanceBTService_Log::UConformanceBTService_Log()
{
	bNotifyTick = true;
}

void UConformanceBTService_Log::TickNode(UBehaviorTreeComponent& OwnerComp, uint8* NodeMemory, float DeltaSeconds)
{
	Super::TickNode(OwnerComp, NodeMemory, DeltaSeconds);
	UE_LOG(LogUnrealRsAI, Display, TEXT("service %s tick, dt %g"), *NodeName, DeltaSeconds);
	ConformanceAIEvent(FString::Printf(TEXT("ServiceTick %s %s"), *ConformanceAIPawnName(OwnerComp), *NodeName));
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
	else if (Stimulus.Type == UAISense::GetSenseID<UAISense_Damage>())
	{
		Sense = TEXT("Damage");
	}
	else if (Stimulus.Type == UAISense::GetSenseID<UAISense_Touch>())
	{
		Sense = TEXT("Touch");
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
	GAIEvent = [this](const FString& Event) { PendingEvents.Add(Event); };
	GAIName = [this](const AActor* Actor)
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
	if (bGInTree)
	{
		bHandled = true;
		if (Command != TEXT("end") || Tokens.Num() != 1)
		{
			GTreeLines.Add(Line);
			return true;
		}
		bGInTree = false;
		UBlackboardData* Blackboard = GBlackboards.FindRef(GTreeBlackboard).Get();
		UBehaviorTree* Tree = BuildTree(this, GTreeName, Blackboard, GKeyTypes.FindRef(GTreeBlackboard), GTreeLines);
		if (!Tree)
		{
			return false;
		}
		AIObjects.Add(Tree);
		GTrees.Add(GTreeName, Tree);
		UE_LOG(LogUnrealRsAI, Display, TEXT("tree %s built"), *GTreeName);
		return true;
	}
	if (Command == TEXT("blackboard") && Tokens.Num() >= 2)
	{
		// blackboard <Name> Key:type ...
		bHandled = true;
		UBlackboardData* Data = NewObject<UBlackboardData>(this, FName(*Tokens[1]));
		TMap<FString, FString>& Types = GKeyTypes.FindOrAdd(Tokens[1]);
		for (int32 i = 2; i < Tokens.Num(); ++i)
		{
			FString Key, Type;
			if (!Tokens[i].Split(TEXT(":"), &Key, &Type))
			{
				return false;
			}
			Type = Type.ToLower();
			const FName KeyName(*Key);
			if (Type == TEXT("bool")) { Data->UpdatePersistentKey<UBlackboardKeyType_Bool>(KeyName); }
			else if (Type == TEXT("int")) { Data->UpdatePersistentKey<UBlackboardKeyType_Int>(KeyName); }
			else if (Type == TEXT("float")) { Data->UpdatePersistentKey<UBlackboardKeyType_Float>(KeyName); }
			else if (Type == TEXT("vector")) { Data->UpdatePersistentKey<UBlackboardKeyType_Vector>(KeyName); }
			else if (Type == TEXT("rotator")) { Data->UpdatePersistentKey<UBlackboardKeyType_Rotator>(KeyName); }
			else if (Type == TEXT("object") || Type == TEXT("actor")) { Data->UpdatePersistentKey<UBlackboardKeyType_Object>(KeyName); }
			else if (Type == TEXT("name")) { Data->UpdatePersistentKey<UBlackboardKeyType_Name>(KeyName); }
			else if (Type == TEXT("string")) { Data->UpdatePersistentKey<UBlackboardKeyType_String>(KeyName); }
			else
			{
				UE_LOG(LogUnrealRsAI, Error, TEXT("blackboard: key type '%s' is not supported by the recorder"), *Type);
				return false;
			}
			Types.Add(Key, Type);
		}
		Data->UpdateParentKeys();
		Data->UpdateKeyIDs();
		AIObjects.Add(Data);
		GBlackboards.Add(Tokens[1], Data);
		return true;
	}
	if (Command == TEXT("tree") && Tokens.Num() >= 2)
	{
		bHandled = true;
		bGInTree = true;
		GTreeName = Tokens[1];
		GTreeBlackboard.Reset();
		GTreeLines.Reset();
		for (int32 i = 2; i < Tokens.Num(); ++i)
		{
			FString Key, Value;
			if (!Tokens[i].Split(TEXT("="), &Key, &Value) || Key != TEXT("blackboard"))
			{
				return false;
			}
			GTreeBlackboard = Value;
		}
		return true;
	}
	bHandled = Command == TEXT("focus") || Command == TEXT("clearfocus") || Command == TEXT("perception") ||
		Command == TEXT("noise") || Command == TEXT("runtree") || Command == TEXT("stoptree") ||
		Command == TEXT("bbset") || Command == TEXT("bbclear") || Command == TEXT("team") ||
		Command == TEXT("reportdamage") || Command == TEXT("reporttouch");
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
	if (Command == TEXT("reportdamage") || Command == TEXT("reporttouch"))
	{
		// reportdamage <Damaged> <Instigator> [amount=] [loc=] [hit=] [tag=]: UAISense_Damage::ReportDamageEvent
		// (loc, the event's location, defaults to the instigator's, hit to the damaged actor's).
		// reporttouch <Receiver> <Other> [loc=]: UAISense_Touch::ReportTouchEvent (loc defaults to Other's).
		AActor* First = FindActor(Tokens[1]);
		AActor* Second = Tokens.Num() >= 3 ? FindActor(Tokens[2]) : nullptr;
		if (!First || !Second)
		{
			return false;
		}
		double Amount = 1.0;
		FVector Location = Second->GetActorLocation();
		FVector Hit = First->GetActorLocation();
		FName Tag = NAME_None;
		for (int32 i = 3; i < Tokens.Num(); ++i)
		{
			FString Key, Value;
			if (!Tokens[i].Split(TEXT("="), &Key, &Value))
			{
				return false;
			}
			bool bOk = true;
			if (Key == TEXT("loc")) { bOk = ParseAIVector(Value, Location); }
			else if (Key == TEXT("hit") && Command == TEXT("reportdamage")) { bOk = ParseAIVector(Value, Hit); }
			else if (Key == TEXT("amount") && Command == TEXT("reportdamage")) { bOk = ParseAINumber(Value, Amount); }
			else if (Key == TEXT("tag") && Command == TEXT("reportdamage")) { Tag = FName(*Value); }
			else { bOk = false; }
			if (!bOk)
			{
				return false;
			}
		}
		UE_LOG(LogUnrealRsAI, Display, TEXT("frame %lld: %s"), Frame, *Line.TrimStartAndEnd());
		if (Command == TEXT("reportdamage"))
		{
			UAISense_Damage::ReportDamageEvent(this, First, Second, float(Amount), Location, Hit, Tag);
		}
		else
		{
			UAISense_Touch::ReportTouchEvent(this, First, Second, Location);
		}
		return true;
	}
	if (!Controller)
	{
		UE_LOG(LogUnrealRsAI, Error, TEXT("%s: '%s' is not a character spawned with ai=true"), *Command, *Tokens[1]);
		return false;
	}
	if (Command == TEXT("runtree") && Tokens.Num() >= 3)
	{
		UBehaviorTree* Tree = GTrees.FindRef(Tokens[2]).Get();
		if (!Tree)
		{
			return false;
		}
		UE_LOG(LogUnrealRsAI, Display, TEXT("frame %lld: runtree %s %s"), Frame, *Tokens[1], *Tokens[2]);
		return Controller->RunBehaviorTree(Tree);
	}
	if (Command == TEXT("team") && Tokens.Num() == 3)
	{
		// team <Pawn> <id>: the AI controller's SetGenericTeamId (255 is FGenericTeamId::NoTeam).
		double Id;
		if (!ParseAINumber(Tokens[2], Id) || Id < 0 || Id > 255)
		{
			return false;
		}
		Controller->SetGenericTeamId(FGenericTeamId(uint8(Id)));
		UE_LOG(LogUnrealRsAI, Display, TEXT("frame %lld: team %s %d"), Frame, *Tokens[1], int32(Controller->GetGenericTeamId().GetId()));
		if (UAIPerceptionComponent* P = Controller->GetAIPerceptionComponent())
		{
			P->RequestStimuliListenerUpdate();
		}
		return true;
	}
	if (Command == TEXT("stoptree"))
	{
		if (UBehaviorTreeComponent* BT = Cast<UBehaviorTreeComponent>(Controller->GetBrainComponent()))
		{
			BT->StopTree();
		}
		return true;
	}
	if ((Command == TEXT("bbset") && Tokens.Num() == 4) || (Command == TEXT("bbclear") && Tokens.Num() == 3))
	{
		UBlackboardComponent* BB = Controller->GetBlackboardComponent();
		if (!BB)
		{
			return false;
		}
		const FName Key(*Tokens[2]);
		UE_LOG(LogUnrealRsAI, Display, TEXT("frame %lld: %s"), Frame, *Line.TrimStartAndEnd());
		if (Command == TEXT("bbclear"))
		{
			BB->ClearValue(Key);
			return true;
		}
		const FString& V = Tokens[3];
		const TSubclassOf<UBlackboardKeyType> Type = BB->GetKeyType(BB->GetKeyID(Key));
		FVector Vec;
		if (Type == UBlackboardKeyType_Bool::StaticClass()) { BB->SetValueAsBool(Key, V == TEXT("true")); }
		else if (Type == UBlackboardKeyType_Int::StaticClass()) { BB->SetValueAsInt(Key, FCString::Atoi(*V)); }
		else if (Type == UBlackboardKeyType_Float::StaticClass()) { BB->SetValueAsFloat(Key, FCString::Atof(*V)); }
		else if (Type == UBlackboardKeyType_Name::StaticClass()) { BB->SetValueAsName(Key, FName(*V)); }
		else if (Type == UBlackboardKeyType_String::StaticClass()) { BB->SetValueAsString(Key, V); }
		else if (Type == UBlackboardKeyType_Vector::StaticClass() && V == TEXT("none")) { BB->ClearValue(Key); }
		else if (Type == UBlackboardKeyType_Vector::StaticClass() && ParseAIVector(V, Vec)) { BB->SetValueAsVector(Key, Vec); }
		else if (Type == UBlackboardKeyType_Object::StaticClass()) { BB->SetValueAsObject(Key, V == TEXT("none") ? nullptr : FindActor(V)); }
		else
		{
			return false;
		}
		return true;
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
	// perception <Pawn> sight|hearing|damage|touch [MaxAge=] [enemies= neutrals= friendlies=]
	// [<sense config property>=...]
	if (Tokens.Num() < 3 || (Tokens[2] != TEXT("sight") && Tokens[2] != TEXT("hearing") &&
		Tokens[2] != TEXT("damage") && Tokens[2] != TEXT("touch")))
	{
		return false;
	}
	static bool bLoggedSight = false;
	if (!bLoggedSight && Tokens[2] == TEXT("sight"))
	{
		bLoggedSight = true;
		UObject* Sense = const_cast<UAISense_Sight*>(GetDefault<UAISense_Sight>());
		FString Text;
		for (const TCHAR* Name : {TEXT("MaxTracesPerTick"), TEXT("MaxAsyncTracesPerTick"), TEXT("MinQueriesPerTimeSliceCheck"),
			TEXT("MaxTimeSlicePerTick"), TEXT("HighImportanceQueryDistanceThreshold"), TEXT("MaxQueryImportance"),
			TEXT("SightLimitQueryImportance"), TEXT("PendingQueriesBudgetReductionRatio"),
			TEXT("bUseAsynchronousTraceForDefaultSightQueries")})
		{
			Text += FString::Printf(TEXT(" %s %s"), Name, *PropText(Sense, Name));
		}
		UE_LOG(LogUnrealRsAI, Display, TEXT("AISense_Sight settings:%s"), *Text);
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
	else if (Tokens[2] == TEXT("hearing"))
	{
		UAISenseConfig_Hearing* Hearing = NewObject<UAISenseConfig_Hearing>(Perception);
		Affiliation = &Hearing->DetectionByAffiliation;
		Config = Hearing;
	}
	else if (Tokens[2] == TEXT("touch"))
	{
		UAISenseConfig_Touch* Touch = NewObject<UAISenseConfig_Touch>(Perception);
		Affiliation = &Touch->DetectionByAffiliation;
		Config = Touch;
	}
	else
	{
		Config = NewObject<UAISenseConfig_Damage>(Perception);
	}
	// Every affiliation is detected unless the scene says otherwise (enemies=, neutrals=, friendlies=).
	if (Affiliation)
	{
		Affiliation->bDetectEnemies = true;
		Affiliation->bDetectNeutrals = true;
		Affiliation->bDetectFriendlies = true;
	}
	for (int32 i = 3; i < Tokens.Num(); ++i)
	{
		FString Key, Value;
		double V;
		if (!Tokens[i].Split(TEXT("="), &Key, &Value))
		{
			return false;
		}
		if (Affiliation && (Key == TEXT("enemies") || Key == TEXT("neutrals") || Key == TEXT("friendlies")))
		{
			if (Value != TEXT("true") && Value != TEXT("false"))
			{
				return false;
			}
			const bool bOn = Value == TEXT("true");
			if (Key == TEXT("enemies")) { Affiliation->bDetectEnemies = bOn; }
			else if (Key == TEXT("neutrals")) { Affiliation->bDetectNeutrals = bOn; }
			else { Affiliation->bDetectFriendlies = bOn; }
			continue;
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
	// Every sight stimulus whose location changed since the last frame was refreshed by a
	// successful trace this frame (the targets move): logged as "sighttrace <frame> <Listener>
	// <Target>", to see how Unreal spreads its sight traces over frames.
	static TMap<FString, FVector> GLastSeenAt;
	const FAISenseID SightID = UAISense::GetSenseID<UAISense_Sight>();
	for (const TPair<FString, TWeakObjectPtr<AConformanceAIController>>& Pair : AIs)
	{
		const AConformanceAIController* Controller = Pair.Value.Get();
		const UAIPerceptionComponent* Perception = Controller ? Controller->GetAIPerceptionComponent() : nullptr;
		if (!Perception)
		{
			continue;
		}
		for (auto It = Perception->GetPerceptualDataConstIterator(); It; ++It)
		{
			const AActor* Target = It->Value.Target.Get();
			for (const FAIStimulus& Stimulus : It->Value.LastSensedStimuli)
			{
				if (Stimulus.Type != SightID || !Target)
				{
					continue;
				}
				const FString Name = GAIName ? GAIName(Target) : Target->GetName();
				const FString Key = Pair.Key + TEXT(" ") + Name;
				const FVector* Last = GLastSeenAt.Find(Key);
				if (!Last || !Last->Equals(Stimulus.StimulusLocation, 1e-3))
				{
					GLastSeenAt.Add(Key, Stimulus.StimulusLocation);
					UE_LOG(LogUnrealRsAI, Display, TEXT("sighttrace %lld %s %s sensed %d"), Frame, *Pair.Key, *Name,
						int32(Stimulus.WasSuccessfullySensed()));
				}
			}
		}
	}
	for (const TPair<FString, TWeakObjectPtr<AConformanceAIController>>& Pair : AIs)
	{
		const AConformanceAIController* Controller = Pair.Value.Get();
		const UBehaviorTreeComponent* BT = Controller ? Cast<UBehaviorTreeComponent>(Controller->GetBrainComponent()) : nullptr;
		if (!BT)
		{
			continue;
		}
		const UBTNode* Active = BT->GetActiveNode();
		const FString Name = Active ? Active->NodeName : FString(TEXT("None"));
		FString* Last = GLastActive.Find(Pair.Key);
		if (!Last || *Last != Name)
		{
			GLastActive.Add(Pair.Key, Name);
			PendingEvents.Add(FString::Printf(TEXT("BTActive %s %s"), *Pair.Key, *Name));
		}
	}
}
