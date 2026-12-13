// The scene recorder's animation commands (see README, "Animation"): sequences with a
// root bone track and notifies, montages with sections, montage playback on characters
// given the engine's SkeletalCube (spawn ... anim=true), and root motion sources.
#include "ConformanceAnim.h"

#include "Animation/AnimBoneCompressionSettings.h"
#include "Animation/AnimCompress_BitwiseCompressOnly.h"
#include "Animation/AnimMontage.h"
#include "Animation/AnimSequence.h"
#include "Animation/AnimData/IAnimationDataController.h"
#include "Animation/AnimData/IAnimationDataModel.h"
#include "Animation/Skeleton.h"
#include "Components/SkeletalMeshComponent.h"
#include "Engine/SkeletalMesh.h"
#include "GameFramework/Character.h"
#include "GameFramework/CharacterMovementComponent.h"
#include "GameFramework/RootMotionSource.h"
#include "SceneRecorder.h"

DEFINE_LOG_CATEGORY_STATIC(LogUnrealRsAnim, Log, All);

namespace
{
	const FName DefaultSlot(TEXT("DefaultSlot"));

	bool AnimNumber(const FString& Text, double& Out)
	{
		if (!FCString::IsNumeric(*Text))
		{
			return false;
		}
		Out = FCString::Atod(*Text);
		return true;
	}

	bool AnimVector(const FString& Text, FVector& Out)
	{
		TArray<FString> Parts;
		Text.ParseIntoArray(Parts, TEXT(","), false);
		double X, Y, Z;
		if (Parts.Num() != 3 || !AnimNumber(Parts[0], X) || !AnimNumber(Parts[1], Y) || !AnimNumber(Parts[2], Z))
		{
			return false;
		}
		Out = FVector(X, Y, Z);
		return true;
	}

	bool AnimFlag(const FString& Text, bool& Out)
	{
		if (Text == TEXT("true")) { Out = true; return true; }
		if (Text == TEXT("false")) { Out = false; return true; }
		return false;
	}

	/** A sequence as the script defines it, built into a UAnimSequence when first used. */
	struct FSeqDef
	{
		double Length = 1.0;
		double Fps = 30.0;
		double Rate = 1.0;
		bool bRootMotion = true;
		/** Root bone keys: time, location, rotation (pitch, yaw, roll). */
		TArray<TTuple<double, FVector, FVector>> Keys;
		/** Notifies: name, time, duration (0: a plain notify). */
		TArray<TTuple<FString, double, double>> Notifies;
		UAnimSequence* Built = nullptr;
	};

	TMap<FString, FSeqDef> GSeqs;
	TMap<FString, UAnimMontage*> GMontages;
	/** The characters given an anim instance, by script name. */
	TMap<FString, TWeakObjectPtr<ACharacter>> GAnimated;

	USkeletalMesh* Cube()
	{
		static USkeletalMesh* Mesh = nullptr;
		if (!Mesh)
		{
			Mesh = LoadObject<USkeletalMesh>(nullptr, TEXT("/Engine/EngineMeshes/SkeletalCube.SkeletalCube"));
			if (Mesh)
			{
				Mesh->AddToRoot();
				const FReferenceSkeleton& Ref = Mesh->GetRefSkeleton();
				UE_LOG(LogUnrealRsAnim, Display, TEXT("SkeletalCube: %d bones, root '%s' ref %s, skeleton %s"),
					Ref.GetNum(), *Ref.GetBoneName(0).ToString(), *Ref.GetRefBonePose()[0].ToString(),
					*GetNameSafe(Mesh->GetSkeleton()));
			}
		}
		return Mesh;
	}

	/** Bone compression that keeps the keys as they are (full floats), so the
	 * root motion is the script's to rounding. */
	UAnimBoneCompressionSettings* Lossless()
	{
		static UAnimBoneCompressionSettings* Settings = nullptr;
		if (!Settings)
		{
			Settings = NewObject<UAnimBoneCompressionSettings>(GetTransientPackage(), TEXT("UnrealRsLossless"));
			Settings->AddToRoot();
			UAnimCompress_BitwiseCompressOnly* Codec = NewObject<UAnimCompress_BitwiseCompressOnly>(Settings);
			Codec->TranslationCompressionFormat = ACF_None;
			Codec->RotationCompressionFormat = ACF_Float96NoW;
			Codec->ScaleCompressionFormat = ACF_None;
			Settings->Codecs.Add(Codec);
		}
		return Settings;
	}

	/** The root bone's pose at Time: keys interpolated linearly, held before the first and after the last. */
	void RootPose(const FSeqDef& Def, double Time, FVector& Loc, FQuat& Rot)
	{
		if (Def.Keys.Num() == 0)
		{
			Loc = FVector::ZeroVector;
			Rot = FQuat::Identity;
			return;
		}
		auto RotOf = [](const FVector& R) { return FRotator(R.X, R.Y, R.Z).Quaternion(); };
		if (Time <= Def.Keys[0].Get<0>())
		{
			Loc = Def.Keys[0].Get<1>();
			Rot = RotOf(Def.Keys[0].Get<2>());
			return;
		}
		for (int32 i = 1; i < Def.Keys.Num(); ++i)
		{
			const double T0 = Def.Keys[i - 1].Get<0>(), T1 = Def.Keys[i].Get<0>();
			if (Time <= T1)
			{
				const double A = T1 > T0 ? (Time - T0) / (T1 - T0) : 1.0;
				Loc = FMath::Lerp(Def.Keys[i - 1].Get<1>(), Def.Keys[i].Get<1>(), A);
				// Rotation keys turn about yaw, pitch and roll linearly, as the
				// rotators interpolate in unrealrs.
				const FVector R = FMath::Lerp(Def.Keys[i - 1].Get<2>(), Def.Keys[i].Get<2>(), A);
				Rot = RotOf(R);
				return;
			}
		}
		Loc = Def.Keys.Last().Get<1>();
		Rot = RotOf(Def.Keys.Last().Get<2>());
	}

	void AddNotify(UAnimSequenceBase* Asset, const FString& Name, double Time, double Duration)
	{
		FAnimNotifyEvent Event;
		Event.NotifyName = FName(*Name);
		Event.Link(Asset, float(Time));
		if (Duration > 0.0)
		{
			Event.NotifyStateClass = NewObject<UConformanceAnimNotifyState>(Asset);
			Event.SetDuration(float(Duration));
			Event.EndLink.Link(Asset, float(Time + Duration));
		}
		else
		{
			Event.Notify = NewObject<UConformanceAnimNotify>(Asset);
		}
		Event.Guid = FGuid::NewGuid();
		Asset->Notifies.Add(Event);
		UE_LOG(LogUnrealRsAnim, Display, TEXT("notify %s on %s at %f (trigger %f) duration %f"), *Name,
			*Asset->GetName(), Time, Event.GetTriggerTime(), Duration);
	}

	UAnimSequence* Build(const FString& Name, FSeqDef& Def)
	{
		if (Def.Built)
		{
			return Def.Built;
		}
		USkeletalMesh* Mesh = Cube();
		if (!Mesh)
		{
			UE_LOG(LogUnrealRsAnim, Error, TEXT("no /Engine/EngineMeshes/SkeletalCube"));
			return nullptr;
		}
		UAnimSequence* Seq = NewObject<UAnimSequence>(GetTransientPackage(), FName(*Name));
		Seq->AddToRoot();
		Seq->SetSkeleton(Mesh->GetSkeleton());
		Seq->SetPreviewMesh(Mesh);
		IAnimationDataController& Controller = Seq->GetController();
		Controller.OpenBracket(FText::FromString(TEXT("unrealrs")), false);
		Controller.InitializeModel();
		const int32 Frames = FMath::Max(1, FMath::RoundToInt(Def.Length * Def.Fps));
		Controller.SetFrameRate(FFrameRate(FMath::RoundToInt(Def.Fps), 1), false);
		Controller.SetNumberOfFrames(FFrameNumber(Frames), false);
		const FName Root = Mesh->GetRefSkeleton().GetBoneName(0);
		Controller.AddBoneCurve(Root, false);
		TArray<FVector> Pos;
		TArray<FQuat> Rot;
		TArray<FVector> Scale;
		// UE 5.8.4 reports the root's motion turned by the root bone's reference
		// rotation (the cube's root is turned (89.9, -180, -90)): the keys are
		// turned back by it, so the root motion is the script's, in the mesh's frame.
		const FQuat Ref = Mesh->GetRefSkeleton().GetRefBonePose()[0].GetRotation();
		for (int32 i = 0; i <= Frames; ++i)
		{
			FVector L;
			FQuat R;
			RootPose(Def, double(i) / Def.Fps, L, R);
			Pos.Add(Ref.Inverse().RotateVector(L));
			Rot.Add(Ref.Inverse() * R * Ref);
			Scale.Add(FVector::OneVector);
		}
		Controller.SetBoneTrackKeys(Root, Pos, Rot, Scale, false);
		Controller.NotifyPopulated();
		Controller.CloseBracket(false);
		Seq->bEnableRootMotion = Def.bRootMotion;
		Seq->RateScale = float(Def.Rate);
		for (const TTuple<FString, double, double>& N : Def.Notifies)
		{
			AddNotify(Seq, N.Get<0>(), N.Get<1>(), N.Get<2>());
		}
		Seq->BoneCompressionSettings = Lossless();
		Seq->RefreshCacheData();
		Seq->CacheDerivedDataForCurrentPlatform();
		Seq->WaitOnExistingCompression(true);
		UE_LOG(LogUnrealRsAnim, Display, TEXT("animseq %s: length %f, %d frames, root '%s', compressed %d, root motion %d"),
			*Name, Seq->GetPlayLength(), Frames, *Root.ToString(), int32(Seq->IsCompressedDataValid()),
			int32(Seq->HasRootMotion()));
		for (int32 i = 0; i <= Frames && i <= 4; ++i)
		{
			const double T = double(i) / Def.Fps;
			UE_LOG(LogUnrealRsAnim, Display, TEXT("animseq %s root motion 0..%f: %s"), *Name, T,
				*Seq->ExtractRootMotionFromRange(0.0, T, FAnimExtractContext()).ToString());
		}
		Def.Built = Seq;
		return Seq;
	}

	UAnimInstance* AnimOf(const FString& Pawn)
	{
		const TWeakObjectPtr<ACharacter>* Character = GAnimated.Find(Pawn);
		return Character && Character->Get() ? (*Character)->GetMesh()->GetAnimInstance() : nullptr;
	}

	/** The montage= argument, or none (all montages). */
	bool MontageArg(const TArray<FString>& Tokens, int32 First, UAnimMontage*& Out)
	{
		Out = nullptr;
		for (int32 i = First; i < Tokens.Num(); ++i)
		{
			FString K, V;
			if (Tokens[i].Split(TEXT("="), &K, &V) && K == TEXT("montage"))
			{
				UAnimMontage** M = GMontages.Find(V);
				if (!M)
				{
					return false;
				}
				Out = *M;
			}
		}
		return true;
	}

	bool FinishArgs(const FString& K, const FString& V, FRootMotionFinishVelocitySettings& Finish, bool& bOk)
	{
		if (K == TEXT("finish"))
		{
			if (V == TEXT("maintain")) { Finish.Mode = ERootMotionFinishVelocityMode::MaintainLastRootMotionVelocity; }
			else if (V == TEXT("set")) { Finish.Mode = ERootMotionFinishVelocityMode::SetVelocity; }
			else if (V == TEXT("clamp")) { Finish.Mode = ERootMotionFinishVelocityMode::ClampVelocity; }
			else { bOk = false; }
			return true;
		}
		if (K == TEXT("finishvel")) { bOk = AnimVector(V, Finish.SetVelocity); return true; }
		if (K == TEXT("clamp"))
		{
			double C;
			bOk = AnimNumber(V, C);
			Finish.ClampVelocity = float(C);
			return true;
		}
		return false;
	}
}

void FConformanceAnimInstanceProxy::Initialize(UAnimInstance* InAnimInstance)
{
	FAnimInstanceProxy::Initialize(InAnimInstance);
	RegisterSlotNodeWithAnimInstance(DefaultSlot);
}

void FConformanceAnimInstanceProxy::Update(float DeltaSeconds)
{
	FAnimInstanceProxy::Update(DeltaSeconds);
	// What a DefaultSlot node at full weight in the graph reports each update.
	UpdateSlotNodeWeight(DefaultSlot, CalcSlotMontageLocalWeight(DefaultSlot), 1.0f);
}

void UConformanceAnimInstance::NativeInitializeAnimation()
{
	Super::NativeInitializeAnimation();
	OnMontageStarted.AddUniqueDynamic(this, &UConformanceAnimInstance::HandleStarted);
	OnMontageBlendedIn.AddUniqueDynamic(this, &UConformanceAnimInstance::HandleBlendedIn);
	OnMontageBlendingOut.AddUniqueDynamic(this, &UConformanceAnimInstance::HandleBlendingOut);
	OnMontageEnded.AddUniqueDynamic(this, &UConformanceAnimInstance::HandleEnded);
}

FAnimInstanceProxy* UConformanceAnimInstance::CreateAnimInstanceProxy()
{
	return new FConformanceAnimInstanceProxy(this);
}

void UConformanceAnimInstance::DestroyAnimInstanceProxy(FAnimInstanceProxy* InProxy)
{
	delete static_cast<FConformanceAnimInstanceProxy*>(InProxy);
}

void UConformanceAnimInstance::Report(const FString& Event)
{
	UE_LOG(LogUnrealRsAnim, Display, TEXT("event frame %llu: %s"), GFrameCounter, *Event);
	if (Sink)
	{
		Sink(Event);
	}
}

FString UConformanceAnimInstance::NameOf(const UAnimMontage* Montage) const
{
	const FString* Name = MontageNames.Find(Montage);
	return Name ? *Name : GetNameSafe(Montage);
}

void UConformanceAnimInstance::HandleStarted(UAnimMontage* Montage)
{
	Report(FString::Printf(TEXT("MontageStarted %s %s"), *GetNameSafe(GetOwningActor()), *NameOf(Montage)));
}

void UConformanceAnimInstance::HandleBlendedIn(UAnimMontage* Montage)
{
	Report(FString::Printf(TEXT("MontageBlendedIn %s %s"), *GetNameSafe(GetOwningActor()), *NameOf(Montage)));
}

void UConformanceAnimInstance::HandleBlendingOut(UAnimMontage* Montage, bool bInterrupted)
{
	Report(FString::Printf(TEXT("MontageBlendingOut %s %s %s"), *GetNameSafe(GetOwningActor()), *NameOf(Montage),
		bInterrupted ? TEXT("Interrupted") : TEXT("Completed")));
}

void UConformanceAnimInstance::HandleEnded(UAnimMontage* Montage, bool bInterrupted)
{
	Report(FString::Printf(TEXT("MontageEnded %s %s %s"), *GetNameSafe(GetOwningActor()), *NameOf(Montage),
		bInterrupted ? TEXT("Interrupted") : TEXT("Completed")));
}

namespace
{
	void ReportNotify(USkeletalMeshComponent* MeshComp, const FAnimNotifyEventReference& Ref, const TCHAR* Kind)
	{
		UConformanceAnimInstance* Instance =
			MeshComp ? Cast<UConformanceAnimInstance>(MeshComp->GetAnimInstance()) : nullptr;
		const FAnimNotifyEvent* Event = Ref.GetNotify();
		if (Instance && Event)
		{
			Instance->Report(FString::Printf(TEXT("%s %s %s"), Kind, *GetNameSafe(MeshComp->GetOwner()),
				*Event->NotifyName.ToString()));
		}
	}
}

void UConformanceAnimNotify::Notify(USkeletalMeshComponent* MeshComp, UAnimSequenceBase* Animation,
	const FAnimNotifyEventReference& EventReference)
{
	ReportNotify(MeshComp, EventReference, TEXT("AnimNotify"));
}

void UConformanceAnimNotifyState::NotifyBegin(USkeletalMeshComponent* MeshComp, UAnimSequenceBase* Animation,
	float TotalDuration, const FAnimNotifyEventReference& EventReference)
{
	ReportNotify(MeshComp, EventReference, TEXT("AnimNotifyBegin"));
}

void UConformanceAnimNotifyState::NotifyEnd(USkeletalMeshComponent* MeshComp, UAnimSequenceBase* Animation,
	const FAnimNotifyEventReference& EventReference)
{
	ReportNotify(MeshComp, EventReference, TEXT("AnimNotifyEnd"));
}

bool ASceneRecorder::IsAnimSpawnKey(const FString& Key)
{
	return Key == TEXT("anim") || Key == TEXT("RootMotionMode");
}

bool ASceneRecorder::SetupAnim(const FString& Name, ACharacter* Character, const TArray<TPair<FString, FString>>& Props)
{
	bool bAnim = false;
	FString Mode;
	for (const TPair<FString, FString>& P : Props)
	{
		if (P.Key == TEXT("anim") && !AnimFlag(P.Value, bAnim)) { return false; }
		if (P.Key == TEXT("RootMotionMode")) { Mode = P.Value; }
	}
	if (!bAnim)
	{
		return Mode.IsEmpty();
	}
	USkeletalMesh* Mesh = Cube();
	if (!Mesh)
	{
		return false;
	}
	USkeletalMeshComponent* SkelMesh = Character->GetMesh();
	SkelMesh->VisibilityBasedAnimTickOption = EVisibilityBasedAnimTickOption::AlwaysTickPoseAndRefreshBones;
	SkelMesh->SetSkeletalMeshAsset(Mesh);
	SkelMesh->SetCollisionEnabled(ECollisionEnabled::NoCollision);
	SkelMesh->SetAnimInstanceClass(UConformanceAnimInstance::StaticClass());
	// Montages played by the script take effect before the mesh ticks.
	SkelMesh->AddTickPrerequisiteActor(this);
	UConformanceAnimInstance* Instance = Cast<UConformanceAnimInstance>(SkelMesh->GetAnimInstance());
	if (!Instance)
	{
		UE_LOG(LogUnrealRsAnim, Error, TEXT("%s: no anim instance"), *Name);
		return false;
	}
	if (!Mode.IsEmpty())
	{
		const int64 Value = StaticEnum<ERootMotionMode::Type>()->GetValueByNameString(Mode);
		if (Value == INDEX_NONE)
		{
			UE_LOG(LogUnrealRsAnim, Error, TEXT("unknown RootMotionMode '%s'"), *Mode);
			return false;
		}
		Instance->RootMotionMode = ERootMotionMode::Type(Value);
	}
	Instance->Sink = [this](const FString& Event) { PendingEvents.Add(Event); };
	for (const TPair<FString, UAnimMontage*>& M : GMontages)
	{
		Instance->MontageNames.Add(M.Value, M.Key);
	}
	GAnimated.Add(Name, Character);
	UE_LOG(LogUnrealRsAnim, Display, TEXT("%s: anim instance %s, root motion mode %d, mesh tick group %d"), *Name,
		*Instance->GetName(), int32(Instance->RootMotionMode.GetValue()),
		int32(SkelMesh->PrimaryComponentTick.TickGroup.GetValue()));
	return true;
}

bool ASceneRecorder::AnimCommand(const TArray<FString>& Tokens, bool& bHandled)
{
	const FString& Command = Tokens[0];
	bHandled = true;
	TArray<TPair<FString, FString>> Pairs;
	TArray<FString> Words;
	for (int32 i = 1; i < Tokens.Num(); ++i)
	{
		FString K, V;
		if (Tokens[i].Split(TEXT("="), &K, &V)) { Pairs.Emplace(K, V); }
		else { Words.Add(Tokens[i]); }
	}
	auto Bad = [&Tokens](const TCHAR* Why)
	{
		UE_LOG(LogUnrealRsAnim, Error, TEXT("%s: %s"), *FString::Join(Tokens, TEXT(" ")), Why);
		return false;
	};

	if (Command == TEXT("animseq"))
	{
		if (Words.Num() != 1) { return Bad(TEXT("animseq <Name> length= ...")); }
		FSeqDef Def;
		for (const TPair<FString, FString>& P : Pairs)
		{
			bool bOk = true;
			if (P.Key == TEXT("length")) { bOk = AnimNumber(P.Value, Def.Length); }
			else if (P.Key == TEXT("fps")) { bOk = AnimNumber(P.Value, Def.Fps); }
			else if (P.Key == TEXT("rate")) { bOk = AnimNumber(P.Value, Def.Rate); }
			else if (P.Key == TEXT("rootmotion")) { bOk = AnimFlag(P.Value, Def.bRootMotion); }
			else { bOk = false; }
			if (!bOk) { return Bad(TEXT("bad setting")); }
		}
		GSeqs.Add(Words[0], Def);
		return true;
	}
	if (Command == TEXT("animkey"))
	{
		FSeqDef* Def = Words.Num() == 2 ? GSeqs.Find(Words[0]) : nullptr;
		double T;
		if (!Def || Def->Built || !AnimNumber(Words[1], T)) { return Bad(TEXT("animkey <Seq> <time> [loc=] [rot=], before the sequence is used")); }
		FVector L = FVector::ZeroVector, R = FVector::ZeroVector;
		for (const TPair<FString, FString>& P : Pairs)
		{
			bool bOk = true;
			if (P.Key == TEXT("loc")) { bOk = AnimVector(P.Value, L); }
			else if (P.Key == TEXT("rot")) { bOk = AnimVector(P.Value, R); }
			else { bOk = false; }
			if (!bOk) { return Bad(TEXT("bad key")); }
		}
		Def->Keys.Emplace(T, L, R);
		Def->Keys.Sort([](const auto& A, const auto& B) { return A.template Get<0>() < B.template Get<0>(); });
		return true;
	}
	if (Command == TEXT("animnotify"))
	{
		double T, D = 0.0;
		if (Words.Num() != 3 || !AnimNumber(Words[2], T)) { return Bad(TEXT("animnotify <Asset> <Name> <time> [duration=]")); }
		for (const TPair<FString, FString>& P : Pairs)
		{
			if (P.Key != TEXT("duration") || !AnimNumber(P.Value, D)) { return Bad(TEXT("bad setting")); }
		}
		if (FSeqDef* Def = GSeqs.Find(Words[0]))
		{
			if (Def->Built) { return Bad(TEXT("the sequence is already in use")); }
			Def->Notifies.Emplace(Words[1], T, D);
			return true;
		}
		if (UAnimMontage** M = GMontages.Find(Words[0]))
		{
			AddNotify(*M, Words[1], T, D);
			(*M)->RefreshCacheData();
			return true;
		}
		return Bad(TEXT("no such sequence or montage"));
	}
	if (Command == TEXT("montage"))
	{
		FSeqDef* Def = Words.Num() == 2 ? GSeqs.Find(Words[1]) : nullptr;
		if (!Def) { return Bad(TEXT("montage <Name> <Seq> ...")); }
		UAnimSequence* Seq = Build(Words[1], *Def);
		if (!Seq) { return false; }
		double BlendIn = 0.25, BlendOut = 0.25, Rate = 1.0, Trigger = -1.0;
		bool bAuto = true;
		for (const TPair<FString, FString>& P : Pairs)
		{
			bool bOk = true;
			if (P.Key == TEXT("blendin")) { bOk = AnimNumber(P.Value, BlendIn); }
			else if (P.Key == TEXT("blendout")) { bOk = AnimNumber(P.Value, BlendOut); }
			else if (P.Key == TEXT("rate")) { bOk = AnimNumber(P.Value, Rate); }
			else if (P.Key == TEXT("blendouttrigger")) { bOk = AnimNumber(P.Value, Trigger); }
			else if (P.Key == TEXT("autoblendout")) { bOk = AnimFlag(P.Value, bAuto); }
			else { bOk = false; }
			if (!bOk) { return Bad(TEXT("bad setting")); }
		}
		UAnimMontage* Montage = UAnimMontage::CreateSlotAnimationAsDynamicMontage(Seq, DefaultSlot, float(BlendIn),
			float(BlendOut), 1.0f, 1, float(Trigger), 0.0f);
		if (!Montage) { return Bad(TEXT("could not make the montage")); }
		Montage->AddToRoot();
		Montage->Rename(*Words[0], GetTransientPackage());
		Montage->RateScale = float(Rate);
		Montage->bEnableAutoBlendOut = bAuto;
		Montage->BlendOutTriggerTime = float(Trigger);
		Montage->BlendIn.SetBlendTime(float(BlendIn));
		Montage->BlendOut.SetBlendTime(float(BlendOut));
		GMontages.Add(Words[0], Montage);
		for (const TPair<FString, TWeakObjectPtr<ACharacter>>& A : GAnimated)
		{
			if (UConformanceAnimInstance* I = Cast<UConformanceAnimInstance>(AnimOf(A.Key)))
			{
				I->MontageNames.Add(Montage, Words[0]);
			}
		}
		UE_LOG(LogUnrealRsAnim, Display, TEXT("montage %s: length %f, sections %d, blend %f/%f, rate %f, root motion %d"),
			*Words[0], Montage->GetPlayLength(), Montage->CompositeSections.Num(), Montage->BlendIn.GetBlendTime(),
			Montage->BlendOut.GetBlendTime(), Montage->RateScale, int32(Montage->HasRootMotion()));
		return true;
	}
	if (Command == TEXT("section"))
	{
		UAnimMontage** M = Words.Num() == 3 ? GMontages.Find(Words[0]) : nullptr;
		double T;
		if (!M || !AnimNumber(Words[2], T)) { return Bad(TEXT("section <Montage> <Name> <time> [next=]")); }
		UAnimMontage* Montage = *M;
		// The montage's own first section ("Default" at 0) gives way to the script's.
		if (Montage->CompositeSections.Num() == 1 && Montage->CompositeSections[0].SectionName == FName(TEXT("Default")))
		{
			Montage->CompositeSections.Empty();
		}
		const int32 Index = Montage->AddAnimCompositeSection(FName(*Words[1]), float(T));
		if (Index == INDEX_NONE) { return Bad(TEXT("could not add the section")); }
		for (const TPair<FString, FString>& P : Pairs)
		{
			if (P.Key != TEXT("next")) { return Bad(TEXT("bad setting")); }
			Montage->CompositeSections[Index].NextSectionName = FName(*P.Value);
		}
		FString List;
		for (const FCompositeSection& S : Montage->CompositeSections)
		{
			List += FString::Printf(TEXT(" %s@%f->%s"), *S.SectionName.ToString(), S.GetTime(), *S.NextSectionName.ToString());
		}
		UE_LOG(LogUnrealRsAnim, Display, TEXT("montage %s sections:%s"), *Words[0], *List);
		return true;
	}
	if (Command == TEXT("playmontage"))
	{
		UAnimInstance* Instance = Words.Num() == 2 ? AnimOf(Words[0]) : nullptr;
		UAnimMontage** M = Words.Num() == 2 ? GMontages.Find(Words[1]) : nullptr;
		if (!Instance || !M) { return Bad(TEXT("playmontage <Pawn with anim=true> <Montage> ...")); }
		double Rate = 1.0, Start = 0.0;
		FString Section;
		for (const TPair<FString, FString>& P : Pairs)
		{
			bool bOk = true;
			if (P.Key == TEXT("rate")) { bOk = AnimNumber(P.Value, Rate); }
			else if (P.Key == TEXT("start")) { bOk = AnimNumber(P.Value, Start); }
			else if (P.Key == TEXT("section")) { Section = P.Value; }
			else { bOk = false; }
			if (!bOk) { return Bad(TEXT("bad setting")); }
		}
		const float Length = Instance->Montage_Play(*M, float(Rate), EMontagePlayReturnType::MontageLength, float(Start));
		if (!Section.IsEmpty())
		{
			Instance->Montage_JumpToSection(FName(*Section), *M);
		}
		UE_LOG(LogUnrealRsAnim, Display, TEXT("frame %lld: %s plays %s (%f), position %f"), Frame, *Words[0], *Words[1],
			Length, Instance->Montage_GetPosition(*M));
		return true;
	}
	if (Command == TEXT("stopmontage"))
	{
		UAnimInstance* Instance = Words.Num() == 1 ? AnimOf(Words[0]) : nullptr;
		UAnimMontage* Montage;
		if (!Instance || !MontageArg(Tokens, 2, Montage)) { return Bad(TEXT("stopmontage <Pawn> [blendout=] [montage=]")); }
		double BlendOut = -1.0;
		for (const TPair<FString, FString>& P : Pairs)
		{
			if (P.Key == TEXT("blendout") && !AnimNumber(P.Value, BlendOut)) { return Bad(TEXT("bad blendout")); }
		}
		if (BlendOut < 0.0)
		{
			// Each montage's own blend out.
			UAnimMontage* Active = Montage ? Montage : Instance->GetCurrentActiveMontage();
			Instance->Montage_StopWithBlendOut(Active ? Active->GetBlendOutArgs() : FAlphaBlendArgs(), Montage);
		}
		else
		{
			Instance->Montage_Stop(float(BlendOut), Montage);
		}
		return true;
	}
	if (Command == TEXT("jumpsection") || Command == TEXT("nextsection"))
	{
		const bool bJump = Command == TEXT("jumpsection");
		UAnimInstance* Instance = Words.Num() == (bJump ? 2 : 3) ? AnimOf(Words[0]) : nullptr;
		UAnimMontage* Montage;
		if (!Instance || !MontageArg(Tokens, 2, Montage)) { return Bad(TEXT("jumpsection <Pawn> <Section> | nextsection <Pawn> <Section> <Next>")); }
		if (bJump) { Instance->Montage_JumpToSection(FName(*Words[1]), Montage); }
		else { Instance->Montage_SetNextSection(FName(*Words[1]), FName(*Words[2]), Montage); }
		return true;
	}
	if (Command == TEXT("montagerate"))
	{
		UAnimInstance* Instance = Words.Num() == 2 ? AnimOf(Words[0]) : nullptr;
		UAnimMontage* Montage;
		double Rate;
		if (!Instance || !AnimNumber(Words[1], Rate) || !MontageArg(Tokens, 2, Montage)) { return Bad(TEXT("montagerate <Pawn> <rate> [montage=]")); }
		Instance->Montage_SetPlayRate(Montage, float(Rate));
		return true;
	}
	if (Command == TEXT("rootmotion"))
	{
		AActor* Actor = Words.Num() == 2 ? FindActor(Words[0]) : nullptr;
		ACharacter* Character = Cast<ACharacter>(Actor);
		if (!Character) { return Bad(TEXT("rootmotion <Pawn> constantforce|movetoforce|jumpforce ...")); }
		UCharacterMovementComponent* Movement = Character->GetCharacterMovement();
		FRootMotionFinishVelocitySettings Finish;
		bool bOk = true;
		const FString& Kind = Words[1];
		FString InstanceName = Kind;
		double Duration = 1.0;
		int32 Priority = 0;
		bool bAdditive = false, bIgnoreZ = false, bSensitive = false, bPartial = true;
		auto Common = [&](const FString& K, const FString& V)
		{
			if (FinishArgs(K, V, Finish, bOk)) { return true; }
			double N;
			if (K == TEXT("duration")) { bOk = AnimNumber(V, Duration); return true; }
			if (K == TEXT("name")) { InstanceName = V; return true; }
			if (K == TEXT("priority")) { bOk = AnimNumber(V, N); Priority = int32(N); return true; }
			if (K == TEXT("additive")) { bOk = AnimFlag(V, bAdditive); return true; }
			if (K == TEXT("ignorez")) { bOk = AnimFlag(V, bIgnoreZ); return true; }
			if (K == TEXT("liftoff")) { bOk = AnimFlag(V, bSensitive); return true; }
			if (K == TEXT("partialend")) { bOk = AnimFlag(V, bPartial); return true; }
			return false;
		};
		TSharedPtr<FRootMotionSource> Source;
		if (Kind == TEXT("constantforce"))
		{
			TSharedPtr<FRootMotionSource_ConstantForce> S = MakeShared<FRootMotionSource_ConstantForce>();
			for (const TPair<FString, FString>& P : Pairs)
			{
				if (P.Key == TEXT("force")) { bOk = AnimVector(P.Value, S->Force) && bOk; }
				else if (!Common(P.Key, P.Value)) { bOk = false; }
			}
			Source = S;
		}
		else if (Kind == TEXT("movetoforce"))
		{
			TSharedPtr<FRootMotionSource_MoveToForce> S = MakeShared<FRootMotionSource_MoveToForce>();
			S->StartLocation = Character->GetActorLocation();
			bool bTarget = false;
			for (const TPair<FString, FString>& P : Pairs)
			{
				if (P.Key == TEXT("target")) { bOk = (bTarget = AnimVector(P.Value, S->TargetLocation)) && bOk; }
				else if (P.Key == TEXT("restrict")) { bOk = AnimFlag(P.Value, S->bRestrictSpeedToExpected) && bOk; }
				else if (!Common(P.Key, P.Value)) { bOk = false; }
			}
			bOk = bOk && bTarget;
			Source = S;
		}
		else if (Kind == TEXT("jumpforce"))
		{
			TSharedPtr<FRootMotionSource_JumpForce> S = MakeShared<FRootMotionSource_JumpForce>();
			for (const TPair<FString, FString>& P : Pairs)
			{
				FVector R;
				double N;
				if (P.Key == TEXT("rot")) { bOk = AnimVector(P.Value, R) && bOk; S->Rotation = FRotator(R.X, R.Y, R.Z); }
				else if (P.Key == TEXT("distance")) { bOk = AnimNumber(P.Value, N) && bOk; S->Distance = float(N); }
				else if (P.Key == TEXT("height")) { bOk = AnimNumber(P.Value, N) && bOk; S->Height = float(N); }
				else if (P.Key == TEXT("notimeout")) { bOk = AnimFlag(P.Value, S->bDisableTimeout) && bOk; }
				else if (!Common(P.Key, P.Value)) { bOk = false; }
			}
			Source = S;
		}
		if (!Source || !bOk) { return Bad(TEXT("bad root motion source")); }
		Source->InstanceName = FName(*InstanceName);
		Source->Duration = float(Duration);
		Source->Priority = uint16(Priority);
		Source->AccumulateMode = bAdditive ? ERootMotionAccumulateMode::Additive : ERootMotionAccumulateMode::Override;
		Source->FinishVelocityParams = Finish;
		if (bIgnoreZ) { Source->Settings.SetFlag(ERootMotionSourceSettingsFlags::IgnoreZAccumulate); }
		if (bSensitive) { Source->Settings.SetFlag(ERootMotionSourceSettingsFlags::UseSensitiveLiftoffCheck); }
		if (!bPartial) { Source->Settings.SetFlag(ERootMotionSourceSettingsFlags::DisablePartialEndTick); }
		const uint16 ID = Movement->ApplyRootMotionSource(Source);
		UE_LOG(LogUnrealRsAnim, Display, TEXT("frame %lld: %s root motion source %s id %d"), Frame, *Words[0], *Source->ToSimpleString(), int32(ID));
		return true;
	}
	bHandled = false;
	return true;
}

void ASceneRecorder::PollAnim()
{
	for (const TPair<FString, TWeakObjectPtr<ACharacter>>& Pair : GAnimated)
	{
		ACharacter* Character = Pair.Value.Get();
		UAnimInstance* Instance = Character ? Character->GetMesh()->GetAnimInstance() : nullptr;
		if (!Instance)
		{
			continue;
		}
		for (const FAnimMontageInstance* MI : Instance->MontageInstances)
		{
			if (!MI || !MI->Montage)
			{
				continue;
			}
			const FAlphaBlend& Blend = MI->GetBlend();
			UE_LOG(LogUnrealRsAnim, Display,
				TEXT("anim %lld %s %s pos %.9g weight %.9g desired %g blendtime %.9g remaining %.9g section %s next %s playing %d rate %g"),
				Frame, *Pair.Key, *GetNameSafe(MI->Montage), MI->GetPosition(), Blend.GetBlendedValue(),
				Blend.GetDesiredValue(), Blend.GetBlendTime(), Blend.GetBlendTimeRemaining(),
				*MI->GetCurrentSection().ToString(), *MI->GetNextSection().ToString(), int32(MI->IsPlaying()),
				MI->GetPlayRate());
		}
	}
	for (const TPair<FString, TWeakObjectPtr<AActor>>& Pair : Actors)
	{
		const ACharacter* Character = Cast<ACharacter>(Pair.Value.Get());
		if (!Character)
		{
			continue;
		}
		const UCharacterMovementComponent* Movement = Character->GetCharacterMovement();
		for (const TSharedPtr<FRootMotionSource>& S : Movement->CurrentRootMotion.RootMotionSources)
		{
			UE_LOG(LogUnrealRsAnim, Display, TEXT("rms %lld %s %s time %f finished %d"), Frame, *Pair.Key,
				*S->InstanceName.ToString(), S->GetTime(),
				int32(S->Status.HasFlag(ERootMotionSourceStatusFlags::Finished)));
		}
	}
}
