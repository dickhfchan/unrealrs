// Gameplay Ability System commands: `attributeset`, `effect`, `ability ... end` and `gas ...`, replayed
// with the stock UAbilitySystemComponent. Effects are UGameplayEffect objects built at runtime (their
// properties and gameplay effect components set from the scene's text); abilities are
// UConformanceAbilityN classes configured through their default objects. Attribute values and owned
// tags are sampled after every frame as `Attr` and `GASTags` events, when they change, and the
// component's delegates report EffectApplied, EffectRemoved, AbilityActivated, AbilityEnded and
// AbilityFailed. The tags a scene uses must be listed in Config/DefaultGameplayTags.ini.

#include "ConformanceGAS.h"

#include "AbilitySystemComponent.h"
#include "Abilities/Tasks/AbilityTask_WaitDelay.h"
#include "Abilities/Tasks/AbilityTask_WaitGameplayEvent.h"
#include "ConformanceFramework.h"
#include "GameplayEffect.h"
#include "GameplayEffectExtension.h"
#include "GameplayEffectComponents/AssetTagsGameplayEffectComponent.h"
#include "GameplayEffectComponents/ImmunityGameplayEffectComponent.h"
#include "GameplayEffectComponents/TargetTagRequirementsGameplayEffectComponent.h"
#include "GameplayEffectComponents/TargetTagsGameplayEffectComponent.h"
#include "SceneRecorder.h"

DEFINE_LOG_CATEGORY_STATIC(LogUnrealRsGAS, Log, All);

TArray<UConformanceAttributeSet::FClamp> UConformanceAttributeSet::Clamps;
TMap<UClass*, FConformanceAbilityConfig> UConformanceAbilityBase::Configs;

namespace
{
	/** Attribute sets: name -> (attribute, starting value) in order. */
	TMap<FString, TArray<TPair<FString, float>>> GSets;
	/** Attributes each actor's component has, in order, for the samples. */
	TMap<FString, TArray<FString>> GActorAttributes;
	TMap<FString, TWeakObjectPtr<AActor>> GActors;
	TMap<FString, TWeakObjectPtr<UAbilitySystemComponent>> GComponents;
	TMap<FString, UGameplayEffect*> GEffects;
	/** Abilities by script name: their class and the handle granted to each actor. */
	TMap<FString, UClass*> GAbilityClasses;
	TMap<FString, TMap<FString, FGameplayAbilitySpecHandle>> GGranted;
	/** The last Attr / GASTags line reported per actor and key. */
	TMap<FString, FString> GReported;
	/** Active effect handles applied to each actor, with the effect's name. */
	TMap<FString, TArray<TPair<FActiveGameplayEffectHandle, FString>>> GHandles;
	/** Objects to keep alive. */
	TArray<UObject*> GKeep;
	/** An `ability` block being read. */
	bool bInAbility = false;
	TArray<FString> GAbilityHeader;
	TArray<FConformanceAbilityStep> GAbilitySteps;

	UClass* AbilityClass(int32 Index)
	{
		switch (Index)
		{
		case 0: return UConformanceAbility0::StaticClass();
		case 1: return UConformanceAbility1::StaticClass();
		case 2: return UConformanceAbility2::StaticClass();
		case 3: return UConformanceAbility3::StaticClass();
		case 4: return UConformanceAbility4::StaticClass();
		case 5: return UConformanceAbility5::StaticClass();
		default: return nullptr;
		}
	}

	FString Fmt(float V)
	{
		FString S = FString::Printf(TEXT("%.3f"), double(V) + 0.0);
		while (S.EndsWith(TEXT("0")))
		{
			S.LeftChopInline(1);
		}
		if (S.EndsWith(TEXT(".")))
		{
			S.LeftChopInline(1);
		}
		return S == TEXT("-0") ? TEXT("0") : S;
	}

	bool ParseTags(const FString& Text, FGameplayTagContainer& Out)
	{
		TArray<FString> Names;
		Text.ParseIntoArray(Names, TEXT(","), true);
		for (const FString& Name : Names)
		{
			if (Name == TEXT("-"))
			{
				continue;
			}
			const FGameplayTag T = FGameplayTag::RequestGameplayTag(FName(*Name), false);
			if (!T.IsValid())
			{
				UE_LOG(LogUnrealRsGAS, Error, TEXT("'%s' is not a gameplay tag (list it in DefaultGameplayTags.ini)"), *Name);
				return false;
			}
			Out.AddTag(T);
		}
		return true;
	}

	bool OneTag(const FString& Text, FGameplayTag& Out)
	{
		FGameplayTagContainer C;
		if (!ParseTags(Text, C) || C.Num() != 1)
		{
			return false;
		}
		Out = C.First();
		return true;
	}

	FString AbilityName(const UGameplayAbility* Ability)
	{
		const UConformanceAbilityBase* A = Cast<UConformanceAbilityBase>(Ability);
		const FConformanceAbilityConfig* C = A ? A->Config() : nullptr;
		return C ? C->Name : (Ability ? Ability->GetName() : FString(TEXT("None")));
	}

	FString EffectName(const UGameplayEffect* Def)
	{
		return Def ? Def->GetName() : FString(TEXT("None"));
	}

	bool Pairs(const TArray<FString>& Tokens, int32 From, TArray<TPair<FString, FString>>& Out)
	{
		for (int32 i = From; i < Tokens.Num(); ++i)
		{
			FString K, V;
			if (!Tokens[i].Split(TEXT("="), &K, &V))
			{
				return false;
			}
			Out.Emplace(K, V);
		}
		return true;
	}

	UGameplayEffect* BuildEffect(const FString& Name, const TArray<TPair<FString, FString>>& Props)
	{
		UGameplayEffect* GE = NewObject<UGameplayEffect>(GetTransientPackage(), FName(*Name));
		GE->DurationPolicy = EGameplayEffectDurationType::Instant;
		FGameplayTagContainer Asset, Grant, Require, Ignore, OngoingRequire, OngoingIgnore, Immunity;
		for (const TPair<FString, FString>& P : Props)
		{
			const FString& K = P.Key;
			const FString& V = P.Value;
			if (K == TEXT("duration"))
			{
				if (V == TEXT("instant")) { GE->DurationPolicy = EGameplayEffectDurationType::Instant; }
				else if (V == TEXT("infinite")) { GE->DurationPolicy = EGameplayEffectDurationType::Infinite; }
				else
				{
					GE->DurationPolicy = EGameplayEffectDurationType::HasDuration;
					GE->DurationMagnitude = FGameplayEffectModifierMagnitude(FScalableFloat(FCString::Atof(*V)));
				}
			}
			else if (K == TEXT("period")) { GE->Period = FScalableFloat(FCString::Atof(*V)); }
			else if (K == TEXT("periodiconapply")) { GE->bExecutePeriodicEffectOnApplication = V == TEXT("true"); }
			else if (K == TEXT("mod"))
			{
				TArray<FString> Parts;
				V.ParseIntoArray(Parts, TEXT(":"), false);
				if (Parts.Num() != 3)
				{
					return nullptr;
				}
				FGameplayModifierInfo Mod;
				Mod.Attribute = UConformanceAttributeSet::Find(Parts[0]);
				if (!Mod.Attribute.IsValid())
				{
					UE_LOG(LogUnrealRsGAS, Error, TEXT("no attribute '%s' in UConformanceAttributeSet"), *Parts[0]);
					return nullptr;
				}
				const FString Op = Parts[1].ToLower();
				if (Op == TEXT("add")) { Mod.ModifierOp = EGameplayModOp::AddBase; }
				else if (Op == TEXT("multiply") || Op == TEXT("mul")) { Mod.ModifierOp = EGameplayModOp::MultiplyAdditive; }
				else if (Op == TEXT("divide") || Op == TEXT("div")) { Mod.ModifierOp = EGameplayModOp::DivideAdditive; }
				else if (Op == TEXT("multiplycompound")) { Mod.ModifierOp = EGameplayModOp::MultiplyCompound; }
				else if (Op == TEXT("addfinal")) { Mod.ModifierOp = EGameplayModOp::AddFinal; }
				else if (Op == TEXT("override")) { Mod.ModifierOp = EGameplayModOp::Override; }
				else { return nullptr; }
				Mod.ModifierMagnitude = FGameplayEffectModifierMagnitude(FScalableFloat(FCString::Atof(*Parts[2])));
				GE->Modifiers.Add(Mod);
			}
			else if (K == TEXT("tags")) { if (!ParseTags(V, Asset)) { return nullptr; } }
			else if (K == TEXT("grant")) { if (!ParseTags(V, Grant)) { return nullptr; } }
			else if (K == TEXT("require")) { if (!ParseTags(V, Require)) { return nullptr; } }
			else if (K == TEXT("ignore")) { if (!ParseTags(V, Ignore)) { return nullptr; } }
			else if (K == TEXT("ongoingrequire")) { if (!ParseTags(V, OngoingRequire)) { return nullptr; } }
			else if (K == TEXT("ongoingignore")) { if (!ParseTags(V, OngoingIgnore)) { return nullptr; } }
			else if (K == TEXT("immunity")) { if (!ParseTags(V, Immunity)) { return nullptr; } }
			else if (K == TEXT("cue")) { /* cues are logged only by unrealrs */ }
			else if (K == TEXT("stacking"))
			{
				PRAGMA_DISABLE_DEPRECATION_WARNINGS
				GE->StackingType = V == TEXT("source") ? EGameplayEffectStackingType::AggregateBySource
					: V == TEXT("target") ? EGameplayEffectStackingType::AggregateByTarget
					: EGameplayEffectStackingType::None;
				PRAGMA_ENABLE_DEPRECATION_WARNINGS
			}
			else if (K == TEXT("stacklimit")) { GE->StackLimitCount = FCString::Atoi(*V); }
			else if (K == TEXT("stackduration"))
			{
				GE->StackDurationRefreshPolicy = V == TEXT("never") ? EGameplayEffectStackingDurationPolicy::NeverRefresh
					: EGameplayEffectStackingDurationPolicy::RefreshOnSuccessfulApplication;
			}
			else if (K == TEXT("stackperiod"))
			{
				GE->StackPeriodResetPolicy = V == TEXT("never") ? EGameplayEffectStackingPeriodPolicy::NeverReset
					: EGameplayEffectStackingPeriodPolicy::ResetOnSuccessfulApplication;
			}
			else if (K == TEXT("stackexpire"))
			{
				GE->StackExpirationPolicy = V == TEXT("single") ? EGameplayEffectStackingExpirationPolicy::RemoveSingleStackAndRefreshDuration
					: V == TEXT("refresh") ? EGameplayEffectStackingExpirationPolicy::RefreshDuration
					: EGameplayEffectStackingExpirationPolicy::ClearEntireStack;
			}
			else
			{
				UE_LOG(LogUnrealRsGAS, Error, TEXT("unknown effect option '%s'"), *K);
				return nullptr;
			}
		}
		if (Asset.Num())
		{
			FInheritedTagContainer C;
			for (const FGameplayTag& T : Asset) { C.AddTag(T); }
			GE->AddComponent<UAssetTagsGameplayEffectComponent>().SetAndApplyAssetTagChanges(C);
		}
		if (Grant.Num())
		{
			FInheritedTagContainer C;
			for (const FGameplayTag& T : Grant) { C.AddTag(T); }
			GE->AddComponent<UTargetTagsGameplayEffectComponent>().SetAndApplyTargetTagChanges(C);
		}
		if (Require.Num() || Ignore.Num() || OngoingRequire.Num() || OngoingIgnore.Num())
		{
			UTargetTagRequirementsGameplayEffectComponent& R = GE->AddComponent<UTargetTagRequirementsGameplayEffectComponent>();
			R.ApplicationTagRequirements.RequireTags = Require;
			R.ApplicationTagRequirements.IgnoreTags = Ignore;
			R.OngoingTagRequirements.RequireTags = OngoingRequire;
			R.OngoingTagRequirements.IgnoreTags = OngoingIgnore;
		}
		if (Immunity.Num())
		{
			FGameplayEffectQuery Q;
			Q.EffectTagQuery = FGameplayTagQuery::MakeQuery_MatchAnyTags(Immunity);
			GE->AddComponent<UImmunityGameplayEffectComponent>().ImmunityQueries.Add(Q);
		}
		GE->OnGameplayEffectChanged();
		GE->AddToRoot();
		GKeep.Add(GE);
		UE_LOG(LogUnrealRsGAS, Display, TEXT("effect %s: policy %d, period %.3f, %d modifiers, stack limit %d"), *Name,
			int32(GE->DurationPolicy), GE->Period.GetValue(), GE->Modifiers.Num(), GE->StackLimitCount);
		return GE;
	}

	void BindDelegates(const FString& Name, UAbilitySystemComponent* ASC)
	{
		ASC->OnGameplayEffectAppliedDelegateToSelf.AddLambda(
			[Name](UAbilitySystemComponent*, const FGameplayEffectSpec& Spec, FActiveGameplayEffectHandle Handle)
			{
				if (Handle.IsValid())
				{
					GHandles.FindOrAdd(Name).AddUnique(TPair<FActiveGameplayEffectHandle, FString>(Handle, EffectName(Spec.Def)));
				}
				UnrealRsFramework::AddEvent(FString::Printf(TEXT("EffectApplied %s %s"), *Name, *EffectName(Spec.Def)));
			});
		ASC->OnPeriodicGameplayEffectExecuteDelegateOnSelf.AddLambda(
			[Name](UAbilitySystemComponent*, const FGameplayEffectSpec& Spec, FActiveGameplayEffectHandle)
			{
				UE_LOG(LogUnrealRsGAS, Display, TEXT("[counter %llu] periodic %s %s"), GFrameCounter, *Name, *EffectName(Spec.Def));
			});
		ASC->OnAnyGameplayEffectRemovedDelegate().AddLambda(
			[Name](const FActiveGameplayEffect& Effect)
			{
				UnrealRsFramework::AddEvent(FString::Printf(TEXT("EffectRemoved %s %s"), *Name, *EffectName(Effect.Spec.Def)));
			});
		ASC->AbilityActivatedCallbacks.AddLambda(
			[Name](UGameplayAbility* Ability)
			{
				UnrealRsFramework::AddEvent(FString::Printf(TEXT("AbilityActivated %s %s"), *Name, *AbilityName(Ability)));
			});
		ASC->OnAbilityEnded.AddLambda(
			[Name](const FAbilityEndedData& Data)
			{
				UnrealRsFramework::AddEvent(FString::Printf(TEXT("AbilityEnded %s %s %s"), *Name,
					*AbilityName(Data.AbilityThatEnded), Data.bWasCancelled ? TEXT("cancelled") : TEXT("ended")));
			});
		ASC->AbilityFailedCallbacks.AddLambda(
			[Name](const UGameplayAbility* Ability, const FGameplayTagContainer& Reasons)
			{
				UnrealRsFramework::AddEvent(FString::Printf(TEXT("AbilityFailed %s %s"), *Name, *AbilityName(Ability)));
				UE_LOG(LogUnrealRsGAS, Display, TEXT("[counter %llu] failed %s %s: %s"), GFrameCounter, *Name,
					*AbilityName(Ability), *Reasons.ToStringSimple());
			});
	}

	UAbilitySystemComponent* Component(const FString& Name)
	{
		TWeakObjectPtr<UAbilitySystemComponent>* C = GComponents.Find(Name);
		if (!C || !C->IsValid())
		{
			UE_LOG(LogUnrealRsGAS, Error, TEXT("'%s' has no ability system (gas init)"), *Name);
			return nullptr;
		}
		return C->Get();
	}

	FString NameOfActor(const AActor* Actor)
	{
		for (const TPair<FString, TWeakObjectPtr<AActor>>& P : GActors)
		{
			if (P.Value.Get() == Actor)
			{
				return P.Key;
			}
		}
		return Actor ? Actor->GetName() : FString(TEXT("None"));
	}

	void SendEvent(const FString& Target, const FGameplayTag& Tag, AActor* Instigator, float Magnitude)
	{
		UAbilitySystemComponent* ASC = Component(Target);
		if (!ASC)
		{
			return;
		}
		UnrealRsFramework::AddEvent(FString::Printf(TEXT("GameplayEvent %s %s"), *Target, *Tag.ToString()));
		FGameplayEventData Payload;
		Payload.EventTag = Tag;
		Payload.Instigator = Instigator;
		Payload.Target = GActors.FindRef(Target).Get();
		Payload.EventMagnitude = Magnitude;
		ASC->HandleGameplayEvent(Tag, &Payload);
	}

	/** Applies an effect to Target from Source (or no source). */
	FActiveGameplayEffectHandle Apply(const FString& Target, UGameplayEffect* GE, AActor* Source)
	{
		UAbilitySystemComponent* ASC = Component(Target);
		if (!ASC)
		{
			return FActiveGameplayEffectHandle();
		}
		UAbilitySystemComponent* SourceASC = Source ? GComponents.FindRef(NameOfActor(Source)).Get() : nullptr;
		FGameplayEffectContextHandle Context = (SourceASC ? SourceASC : ASC)->MakeEffectContext();
		if (Source)
		{
			Context.AddInstigator(Source, Source);
		}
		const FGameplayEffectSpec Spec(GE, Context, 1.0f);
		if (SourceASC)
		{
			return SourceASC->ApplyGameplayEffectSpecToTarget(Spec, ASC);
		}
		return ASC->ApplyGameplayEffectSpecToSelf(Spec);
	}

	void RemoveNamed(const FString& Target, const FString& Effect, int32 Stacks)
	{
		UAbilitySystemComponent* ASC = Component(Target);
		if (!ASC)
		{
			return;
		}
		for (const TPair<FActiveGameplayEffectHandle, FString>& P : GHandles.FindOrAdd(Target))
		{
			if (P.Value == Effect && ASC->GetCurrentStackCount(P.Key) > 0)
			{
				ASC->RemoveActiveGameplayEffect(P.Key, Stacks);
			}
		}
	}
}

// ---- the attribute set ----------------------------------------------------

FGameplayAttribute UConformanceAttributeSet::Find(const FString& Name)
{
	for (TFieldIterator<FProperty> It(UConformanceAttributeSet::StaticClass()); It; ++It)
	{
		if (It->GetName().Equals(Name, ESearchCase::IgnoreCase))
		{
			return FGameplayAttribute(*It);
		}
	}
	return FGameplayAttribute();
}

float UConformanceAttributeSet::Clamped(const FGameplayAttribute& Attribute, float Value) const
{
	const UAbilitySystemComponent* ASC = GetOwningAbilitySystemComponent();
	auto Bound = [ASC](const FString& B, float& Out) -> bool
	{
		if (B.IsEmpty())
		{
			return false;
		}
		if (FCString::IsNumeric(*B))
		{
			Out = FCString::Atof(*B);
			return true;
		}
		const FGameplayAttribute A = Find(B);
		if (!A.IsValid() || !ASC)
		{
			return false;
		}
		Out = ASC->GetNumericAttribute(A);
		return true;
	};
	for (const FClamp& C : Clamps)
	{
		if (!Attribute.GetName().Equals(C.Attribute, ESearchCase::IgnoreCase))
		{
			continue;
		}
		float B;
		if (Bound(C.Max, B)) { Value = FMath::Min(Value, B); }
		if (Bound(C.Min, B)) { Value = FMath::Max(Value, B); }
	}
	return Value;
}

void UConformanceAttributeSet::PreAttributeChange(const FGameplayAttribute& Attribute, float& NewValue)
{
	NewValue = Clamped(Attribute, NewValue);
}

void UConformanceAttributeSet::PostGameplayEffectExecute(const FGameplayEffectModCallbackData& Data)
{
	const FGameplayAttribute& A = Data.EvaluatedData.Attribute;
	FGameplayAttributeData* D = A.GetUProperty() ? A.GetUProperty()->ContainerPtrToValuePtr<FGameplayAttributeData>(this) : nullptr;
	if (!D)
	{
		return;
	}
	const float Base = D->GetBaseValue();
	const float C = Clamped(A, Base);
	if (C != Base)
	{
		GetOwningAbilitySystemComponent()->SetNumericAttributeBase(A, C);
	}
}

// ---- abilities ------------------------------------------------------------

UConformanceAbilityBase::UConformanceAbilityBase(const FObjectInitializer& ObjectInitializer)
	: Super(ObjectInitializer)
{
	Configure();
}

void UConformanceAbilityBase::PostInitProperties()
{
	Super::PostInitProperties();
	Configure();
}

void UConformanceAbilityBase::Configure()
{
	const FConformanceAbilityConfig* C = Config();
	if (!C)
	{
		return;
	}
	PRAGMA_DISABLE_DEPRECATION_WARNINGS
	AbilityTags = C->AssetTags;
	PRAGMA_ENABLE_DEPRECATION_WARNINGS
	ActivationOwnedTags = C->Owned;
	ActivationRequiredTags = C->Required;
	ActivationBlockedTags = C->Blocked;
	BlockAbilitiesWithTag = C->BlockAbilities;
	CancelAbilitiesWithTag = C->CancelAbilities;
	InstancingPolicy = C->bPerExecution ? EGameplayAbilityInstancingPolicy::InstancedPerExecution
		: EGameplayAbilityInstancingPolicy::InstancedPerActor;
	bRetriggerInstancedAbility = C->bRetrigger;
	AbilityTriggers.Reset();
	for (const FGameplayTag& T : C->Triggers)
	{
		FAbilityTriggerData D;
		D.TriggerTag = T;
		D.TriggerSource = EGameplayAbilityTriggerSource::GameplayEvent;
		AbilityTriggers.Add(D);
	}
}

const FConformanceAbilityConfig* UConformanceAbilityBase::Config() const
{
	return Configs.Find(GetClass());
}

UGameplayEffect* UConformanceAbilityBase::GetCooldownGameplayEffect() const
{
	const FConformanceAbilityConfig* C = Config();
	return C ? C->Cooldown : nullptr;
}

UGameplayEffect* UConformanceAbilityBase::GetCostGameplayEffect() const
{
	const FConformanceAbilityConfig* C = Config();
	return C ? C->Cost : nullptr;
}

const FGameplayTagContainer* UConformanceAbilityBase::GetCooldownTags() const
{
	const FConformanceAbilityConfig* C = Config();
	return C && C->Cooldown ? &C->CooldownTags : nullptr;
}

void UConformanceAbilityBase::ApplyCooldown(const FGameplayAbilitySpecHandle Handle, const FGameplayAbilityActorInfo* ActorInfo,
	const FGameplayAbilityActivationInfo ActivationInfo) const
{
	if (UGameplayEffect* GE = GetCooldownGameplayEffect())
	{
		Apply(NameOfActor(GetAvatarActorFromActorInfo()), GE, GetAvatarActorFromActorInfo());
	}
}

void UConformanceAbilityBase::ApplyCost(const FGameplayAbilitySpecHandle Handle, const FGameplayAbilityActorInfo* ActorInfo,
	const FGameplayAbilityActivationInfo ActivationInfo) const
{
	if (UGameplayEffect* GE = GetCostGameplayEffect())
	{
		Apply(NameOfActor(GetAvatarActorFromActorInfo()), GE, GetAvatarActorFromActorInfo());
	}
}

void UConformanceAbilityBase::ActivateAbility(const FGameplayAbilitySpecHandle Handle, const FGameplayAbilityActorInfo* ActorInfo,
	const FGameplayAbilityActivationInfo ActivationInfo, const FGameplayEventData* TriggerEventData)
{
	{
		const UAbilitySystemComponent* ASC = GetAbilitySystemComponentFromActorInfo();
		UE_LOG(LogUnrealRsGAS, Display, TEXT("[counter %llu] ActivateAbility %s (%s) cdo %d policy %d owned [%s] asc tags [%s] archetype %s"),
			GFrameCounter, *GetName(), Config() ? *Config()->Name : TEXT("?"), int32(HasAnyFlags(RF_ClassDefaultObject)),
			int32(GetInstancingPolicy()), *ActivationOwnedTags.ToStringSimple(),
			ASC ? *ASC->GetOwnedGameplayTags().ToStringSimple() : TEXT("-"), *GetArchetype()->GetName());
	}
	Pc = 0;
	Instigator = TriggerEventData ? const_cast<AActor*>(TriggerEventData->Instigator.Get()) : nullptr;
	Run();
}

void UConformanceAbilityBase::OnDelay()
{
	Run();
}

void UConformanceAbilityBase::OnEvent(FGameplayEventData Payload)
{
	Run();
}

void UConformanceAbilityBase::Run()
{
	const FConformanceAbilityConfig* C = Config();
	AActor* Owner = GetAvatarActorFromActorInfo();
	const FString OwnerName = NameOfActor(Owner);
	auto TargetName = [this, &OwnerName](const FString& T) -> FString
	{
		if (T.IsEmpty() || T == TEXT("owner") || T == TEXT("self"))
		{
			return OwnerName;
		}
		if (T == TEXT("instigator"))
		{
			return Instigator.IsValid() ? NameOfActor(Instigator.Get()) : OwnerName;
		}
		return T;
	};
	while (C && Pc < C->Steps.Num())
	{
		const FConformanceAbilityStep& S = C->Steps[Pc++];
		if (S.Verb == TEXT("commit"))
		{
			if (!CommitAbility(CurrentSpecHandle, CurrentActorInfo, CurrentActivationInfo))
			{
				EndAbility(CurrentSpecHandle, CurrentActorInfo, CurrentActivationInfo, true, false);
				return;
			}
		}
		else if (S.Verb == TEXT("wait"))
		{
			UAbilityTask_WaitDelay* Task = UAbilityTask_WaitDelay::WaitDelay(this, float(S.Seconds));
			Task->OnFinish.AddDynamic(this, &UConformanceAbilityBase::OnDelay);
			Task->ReadyForActivation();
			return;
		}
		else if (S.Verb == TEXT("waitevent"))
		{
			FGameplayTag T;
			OneTag(S.Arg, T);
			UAbilityTask_WaitGameplayEvent* Task = UAbilityTask_WaitGameplayEvent::WaitGameplayEvent(this, T, nullptr, true, true);
			Task->EventReceived.AddDynamic(this, &UConformanceAbilityBase::OnEvent);
			Task->ReadyForActivation();
			return;
		}
		else if (S.Verb == TEXT("apply"))
		{
			if (UGameplayEffect* GE = GEffects.FindRef(S.Arg))
			{
				Apply(TargetName(S.Target), GE, Owner);
			}
		}
		else if (S.Verb == TEXT("remove"))
		{
			RemoveNamed(OwnerName, S.Arg, -1);
		}
		else if (S.Verb == TEXT("event"))
		{
			FGameplayTag T;
			OneTag(S.Arg, T);
			SendEvent(TargetName(S.Target), T, Owner, 0.0f);
		}
		else if (S.Verb == TEXT("endability"))
		{
			EndAbility(CurrentSpecHandle, CurrentActorInfo, CurrentActivationInfo, true, false);
			return;
		}
		else if (S.Verb == TEXT("cancelability"))
		{
			CancelAbility(CurrentSpecHandle, CurrentActorInfo, CurrentActivationInfo, true);
			return;
		}
		// cue and log are unrealrs's logs only.
		if (!IsActive())
		{
			return;
		}
	}
	EndAbility(CurrentSpecHandle, CurrentActorInfo, CurrentActivationInfo, true, false);
}

// ---- commands ------------------------------------------------------------

bool ASceneRecorder::GASCommand(const FString& Line, const TArray<FString>& Tokens, bool& bHandled)
{
	bHandled = true;
	const FString& Command = Tokens[0];
	if (bInAbility)
	{
		if (Command != TEXT("end"))
		{
			FConformanceAbilityStep S;
			S.Verb = Command;
			for (int32 i = 1; i < Tokens.Num(); ++i)
			{
				FString K, V;
				if (Tokens[i].Split(TEXT("="), &K, &V))
				{
					if (K == TEXT("target")) { S.Target = V; }
				}
				else if (S.Arg.IsEmpty())
				{
					S.Arg = Tokens[i];
				}
			}
			if (S.Verb == TEXT("wait"))
			{
				S.Seconds = FCString::Atod(*S.Arg);
			}
			GAbilitySteps.Add(S);
			return true;
		}
		bInAbility = false;
		const int32 Index = GAbilityClasses.Num();
		UClass* Class = AbilityClass(Index);
		if (!Class)
		{
			UE_LOG(LogUnrealRsGAS, Error, TEXT("at most 6 abilities per scene"));
			return false;
		}
		const FString Name = GAbilityHeader[1];
		TArray<TPair<FString, FString>> Props;
		if (!Pairs(GAbilityHeader, 2, Props))
		{
			return false;
		}
		FConformanceAbilityConfig Config;
		FGameplayTagContainer& AssetTags = Config.AssetTags;
		FGameplayTagContainer& Owned = Config.Owned;
		FGameplayTagContainer& Required = Config.Required;
		FGameplayTagContainer& Blocked = Config.Blocked;
		FGameplayTagContainer& BlockAbilities = Config.BlockAbilities;
		FGameplayTagContainer& CancelAbilities = Config.CancelAbilities;
		bool& bPerExecution = Config.bPerExecution;
		bool& bRetrigger = Config.bRetrigger;
		TArray<FGameplayTag>& Triggers = Config.Triggers;
		Config.Name = Name;
		Config.Steps = GAbilitySteps;
		for (const TPair<FString, FString>& P : Props)
		{
			const FString& K = P.Key;
			const FString& V = P.Value;
			bool bOk = true;
			if (K == TEXT("tags")) { bOk = ParseTags(V, AssetTags); }
			else if (K == TEXT("ownedtags")) { bOk = ParseTags(V, Owned); }
			else if (K == TEXT("required")) { bOk = ParseTags(V, Required); }
			else if (K == TEXT("blocked")) { bOk = ParseTags(V, Blocked); }
			else if (K == TEXT("blockabilities")) { bOk = ParseTags(V, BlockAbilities); }
			else if (K == TEXT("cancelabilities")) { bOk = ParseTags(V, CancelAbilities); }
			else if (K == TEXT("cost")) { Config.Cost = GEffects.FindRef(V); bOk = Config.Cost != nullptr; }
			else if (K == TEXT("cooldown"))
			{
				Config.Cooldown = GEffects.FindRef(V);
				bOk = Config.Cooldown != nullptr;
				if (bOk)
				{
					Config.CooldownTags = Config.Cooldown->GetGrantedTags();
				}
			}
			else if (K == TEXT("instancing")) { bPerExecution = V == TEXT("perexecution"); }
			else if (K == TEXT("retrigger")) { bRetrigger = V == TEXT("true"); }
			else if (K == TEXT("trigger")) { FGameplayTag T; bOk = OneTag(V, T); Triggers.Add(T); }
			else { bOk = false; }
			if (!bOk)
			{
				UE_LOG(LogUnrealRsGAS, Error, TEXT("ability %s: bad option %s=%s"), *Name, *K, *V);
				return false;
			}
		}
		UConformanceAbilityBase::Configs.Add(Class, Config);
		UConformanceAbilityBase* CDO = Class->GetDefaultObject<UConformanceAbilityBase>();
		CDO->Configure();
		UE_LOG(LogUnrealRsGAS, Display, TEXT("configured %s: policy %d owned [%s] tags [%s]"), *CDO->GetName(),
			int32(CDO->GetInstancingPolicy()), *Owned.ToStringSimple(), *CDO->GetAssetTags().ToStringSimple());
		GAbilityClasses.Add(Name, Class);
		UE_LOG(LogUnrealRsGAS, Display, TEXT("ability %s as %s, %d steps, cooldown tags %s"), *Name, *Class->GetName(),
			Config.Steps.Num(), *Config.CooldownTags.ToStringSimple());
		return true;
	}
	if (Command == TEXT("attributeset") && Tokens.Num() >= 2)
	{
		TArray<TPair<FString, FString>> Props;
		if (!Pairs(Tokens, 2, Props))
		{
			return false;
		}
		TArray<TPair<FString, float>>& Set = GSets.FindOrAdd(Tokens[1]);
		for (const TPair<FString, FString>& P : Props)
		{
			if (P.Key == TEXT("clamp"))
			{
				TArray<FString> Parts;
				P.Value.ParseIntoArray(Parts, TEXT(":"), false);
				if (Parts.Num() != 3)
				{
					return false;
				}
				UConformanceAttributeSet::Clamps.Add({Parts[0], Parts[1], Parts[2]});
			}
			else if (!UConformanceAttributeSet::Find(P.Key).IsValid())
			{
				UE_LOG(LogUnrealRsGAS, Error, TEXT("no attribute '%s' in UConformanceAttributeSet"), *P.Key);
				return false;
			}
			else
			{
				Set.Emplace(P.Key, FCString::Atof(*P.Value));
			}
		}
		return true;
	}
	if (Command == TEXT("effect") && Tokens.Num() >= 2)
	{
		TArray<TPair<FString, FString>> Props;
		if (!Pairs(Tokens, 2, Props))
		{
			return false;
		}
		UGameplayEffect* GE = BuildEffect(Tokens[1], Props);
		if (!GE)
		{
			return false;
		}
		GEffects.Add(Tokens[1], GE);
		return true;
	}
	if (Command == TEXT("ability") && Tokens.Num() >= 2)
	{
		bInAbility = true;
		GAbilityHeader = Tokens;
		GAbilitySteps.Reset();
		return true;
	}
	if (Command != TEXT("gas") || Tokens.Num() < 2)
	{
		bHandled = false;
		return false;
	}
	const FString& Sub = Tokens[1];
	UE_LOG(LogUnrealRsGAS, Display, TEXT("[counter %llu] frame %lld: %s"), GFrameCounter, Frame + 1, *Line.TrimStartAndEnd());
	if (Sub == TEXT("init") && Tokens.Num() >= 3)
	{
		AActor* Actor = FindActor(Tokens[2]);
		if (!Actor)
		{
			return false;
		}
		UAbilitySystemComponent* ASC = Actor->FindComponentByClass<UAbilitySystemComponent>();
		UConformanceAttributeSet* Set = nullptr;
		if (!ASC)
		{
			ASC = NewObject<UAbilitySystemComponent>(Actor, TEXT("AbilitySystem"));
			ASC->RegisterComponent();
			ASC->InitAbilityActorInfo(Actor, Actor);
			Set = NewObject<UConformanceAttributeSet>(Actor);
			GKeep.Add(Set);
			GActors.Add(Tokens[2], Actor);
			GComponents.Add(Tokens[2], ASC);
			BindDelegates(Tokens[2], ASC);
		}
		TArray<TPair<FString, FString>> Props;
		if (!Pairs(Tokens, 3, Props))
		{
			return false;
		}
		TArray<FString>& Attributes = GActorAttributes.FindOrAdd(Tokens[2]);
		for (const TPair<FString, FString>& P : Props)
		{
			if (P.Key != TEXT("sets"))
			{
				return false;
			}
			TArray<FString> Names;
			P.Value.ParseIntoArray(Names, TEXT(","), true);
			for (const FString& SetName : Names)
			{
				const TArray<TPair<FString, float>>* Values = GSets.Find(SetName);
				if (!Values)
				{
					UE_LOG(LogUnrealRsGAS, Error, TEXT("no attribute set '%s'"), *SetName);
					return false;
				}
				for (const TPair<FString, float>& V : *Values)
				{
					const FGameplayAttribute A = UConformanceAttributeSet::Find(V.Key);
					if (Set)
					{
						FGameplayAttributeData* D = A.GetUProperty()->ContainerPtrToValuePtr<FGameplayAttributeData>(Set);
						D->SetBaseValue(V.Value);
						D->SetCurrentValue(V.Value);
					}
					else
					{
						ASC->SetNumericAttributeBase(A, V.Value);
					}
					Attributes.AddUnique(A.GetName());
				}
			}
		}
		if (Set)
		{
			ASC->AddSpawnedAttribute(Set);
		}
		return true;
	}
	if (Sub == TEXT("apply") && Tokens.Num() >= 4)
	{
		UGameplayEffect* GE = GEffects.FindRef(Tokens[3]);
		AActor* Source = nullptr;
		for (int32 i = 4; i < Tokens.Num(); ++i)
		{
			FString K, V;
			if (Tokens[i].Split(TEXT("="), &K, &V) && K == TEXT("source"))
			{
				Source = FindActor(V);
			}
			else
			{
				return false;
			}
		}
		if (!GE)
		{
			return false;
		}
		Apply(Tokens[2], GE, Source);
		return true;
	}
	if (Sub == TEXT("remove") && Tokens.Num() >= 4)
	{
		int32 Stacks = -1;
		if (Tokens.Num() == 5 && Tokens[4].StartsWith(TEXT("stacks=")))
		{
			Stacks = FCString::Atoi(*Tokens[4].RightChop(7));
		}
		RemoveNamed(Tokens[2], Tokens[3], Stacks);
		return true;
	}
	if (Sub == TEXT("grant") && Tokens.Num() == 4)
	{
		UAbilitySystemComponent* ASC = Component(Tokens[2]);
		UClass* Class = GAbilityClasses.FindRef(Tokens[3]);
		if (!ASC || !Class)
		{
			return false;
		}
		const FGameplayAbilitySpecHandle H = ASC->GiveAbility(FGameplayAbilitySpec(Class, 1));
		GGranted.FindOrAdd(Tokens[2]).Add(Tokens[3], H);
		return true;
	}
	if (Sub == TEXT("activate") && Tokens.Num() == 4)
	{
		UAbilitySystemComponent* ASC = Component(Tokens[2]);
		if (!ASC)
		{
			return false;
		}
		FString K, V;
		if (Tokens[3].Split(TEXT("="), &K, &V))
		{
			FGameplayTagContainer T;
			if (K != TEXT("tag") || !ParseTags(V, T))
			{
				return false;
			}
			ASC->TryActivateAbilitiesByTag(T);
			return true;
		}
		const FGameplayAbilitySpecHandle* H = GGranted.FindOrAdd(Tokens[2]).Find(Tokens[3]);
		if (!H)
		{
			return false;
		}
		const bool bOk = ASC->TryActivateAbility(*H);
		UE_LOG(LogUnrealRsGAS, Display, TEXT("activate %s %s: %d"), *Tokens[2], *Tokens[3], int32(bOk));
		return true;
	}
	if (Sub == TEXT("cancel") && Tokens.Num() == 4)
	{
		UAbilitySystemComponent* ASC = Component(Tokens[2]);
		if (!ASC)
		{
			return false;
		}
		FString K, V;
		if (Tokens[3].Split(TEXT("="), &K, &V))
		{
			FGameplayTagContainer T;
			if (K != TEXT("tags") || !ParseTags(V, T))
			{
				return false;
			}
			ASC->CancelAbilities(&T);
			return true;
		}
		const FGameplayAbilitySpecHandle* H = GGranted.FindOrAdd(Tokens[2]).Find(Tokens[3]);
		if (!H)
		{
			return false;
		}
		ASC->CancelAbilityHandle(*H);
		return true;
	}
	if (Sub == TEXT("event") && Tokens.Num() >= 4)
	{
		FGameplayTag T;
		if (!OneTag(Tokens[3], T))
		{
			return false;
		}
		AActor* Instigator = nullptr;
		float Magnitude = 0.0f;
		for (int32 i = 4; i < Tokens.Num(); ++i)
		{
			FString K, V;
			if (!Tokens[i].Split(TEXT("="), &K, &V))
			{
				return false;
			}
			if (K == TEXT("instigator")) { Instigator = FindActor(V); }
			else if (K == TEXT("magnitude")) { Magnitude = FCString::Atof(*V); }
			else { return false; }
		}
		SendEvent(Tokens[2], T, Instigator, Magnitude);
		return true;
	}
	if (Sub == TEXT("tag") && Tokens.Num() == 5)
	{
		UAbilitySystemComponent* ASC = Component(Tokens[3]);
		FGameplayTag T;
		if (!ASC || !OneTag(Tokens[4], T))
		{
			return false;
		}
		if (Tokens[2] == TEXT("add")) { ASC->AddLooseGameplayTag(T); }
		else if (Tokens[2] == TEXT("remove")) { ASC->RemoveLooseGameplayTag(T); }
		else { return false; }
		return true;
	}
	if (Sub == TEXT("setbase") && Tokens.Num() == 5)
	{
		UAbilitySystemComponent* ASC = Component(Tokens[2]);
		const FGameplayAttribute A = UConformanceAttributeSet::Find(Tokens[3]);
		if (!ASC || !A.IsValid())
		{
			return false;
		}
		ASC->SetNumericAttributeBase(A, FCString::Atof(*Tokens[4]));
		return true;
	}
	if (Sub == TEXT("dump"))
	{
		return true;
	}
	return false;
}

void ASceneRecorder::PollGAS()
{
	TArray<FString> Names;
	GComponents.GetKeys(Names);
	for (const FString& Name : Names)
	{
		const UAbilitySystemComponent* ASC = GComponents[Name].Get();
		if (!ASC)
		{
			continue;
		}
		TArray<TPair<FString, FString>> Now;
		for (const FString& AttrName : GActorAttributes.FindRef(Name))
		{
			const FGameplayAttribute A = UConformanceAttributeSet::Find(AttrName);
			Now.Emplace(TEXT("attr:") + AttrName, FString::Printf(TEXT("Attr %s %s %s %s"), *Name, *AttrName,
				*Fmt(ASC->GetNumericAttribute(A)), *Fmt(ASC->GetNumericAttributeBase(A))));
		}
		TArray<FString> TagNames;
		for (const FGameplayTag& T : ASC->GetOwnedGameplayTags())
		{
			TagNames.Add(T.ToString());
		}
		TagNames.Sort();
		Now.Emplace(TEXT("tags"), FString::Printf(TEXT("GASTags %s %s"), *Name,
			TagNames.Num() ? *FString::Join(TagNames, TEXT(",")) : TEXT("-")));
		for (const TPair<FString, FString>& P : Now)
		{
			const FString Key = Name + TEXT("|") + P.Key;
			const FString* Last = GReported.Find(Key);
			if (!Last || *Last != P.Value)
			{
				GReported.Add(Key, P.Value);
				PendingEvents.Add(P.Value);
				UE_LOG(LogUnrealRsGAS, Display, TEXT("frame %lld: %s"), Frame, *P.Value);
			}
		}
	}
}
