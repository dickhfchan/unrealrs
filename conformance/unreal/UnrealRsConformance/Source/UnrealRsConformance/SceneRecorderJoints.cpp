// `spawn PhysicsConstraint <Name> ...`: an actor whose root is a stock
// UPhysicsConstraintComponent joining two simulated actors' root shapes, or one
// to the world. Kept apart from SceneRecorder.cpp so joints touch it little.

#include "SceneRecorder.h"

#include "Components/PrimitiveComponent.h"
#include "Engine/World.h"
#include "PhysicsEngine/PhysicsConstraintComponent.h"

DEFINE_LOG_CATEGORY_STATIC(LogUnrealRsJoints, Log, All);

namespace
{
	bool ParseJointNumber(const FString& Text, double& Out)
	{
		if (!FCString::IsNumeric(*Text))
		{
			return false;
		}
		Out = FCString::Atod(*Text);
		return true;
	}

	bool ParseJointNumbers(const FString& Text, int32 Count, FVector& Out)
	{
		TArray<FString> Parts;
		Text.ParseIntoArray(Parts, TEXT(","), false);
		if (Parts.Num() != Count)
		{
			return false;
		}
		Out = FVector::ZeroVector;
		for (int32 i = 0; i < Count; ++i)
		{
			double V;
			if (!ParseJointNumber(Parts[i], V))
			{
				return false;
			}
			Out[i] = V;
		}
		return true;
	}

	bool ParseLinearMotion(const FString& Text, ELinearConstraintMotion& Out)
	{
		if (Text == TEXT("free")) { Out = LCM_Free; return true; }
		if (Text == TEXT("limited")) { Out = LCM_Limited; return true; }
		if (Text == TEXT("locked")) { Out = LCM_Locked; return true; }
		return false;
	}

	bool ParseAngularMotion(const FString& Text, EAngularConstraintMotion& Out)
	{
		if (Text == TEXT("free")) { Out = ACM_Free; return true; }
		if (Text == TEXT("limited")) { Out = ACM_Limited; return true; }
		if (Text == TEXT("locked")) { Out = ACM_Locked; return true; }
		return false;
	}

	bool ParseBool(const FString& Text, bool& Out)
	{
		if (Text == TEXT("true")) { Out = true; return true; }
		if (Text == TEXT("false")) { Out = false; return true; }
		return false;
	}

	/** The stock profile of a new constraint, logged once so its defaults are known. */
	void LogProfile(const FString& Name, const FConstraintInstance& C)
	{
		const FConstraintProfileProperties& P = C.ProfileInstance;
		UE_LOG(LogUnrealRsJoints, Display,
			TEXT("joint %s: linear %d/%d/%d limit %.3f soft %d (%.3f, %.3f); swing %d/%d %.3f/%.3f soft %d (%.3f, %.3f); ")
			TEXT("twist %d %.3f soft %d (%.3f, %.3f); disablecollision %d; projection %d lin %.3f ang %.3f tol %.3f/%.3f; ")
			TEXT("shock %d %.3f; massconditioning %d; linearsolver %d; parentdominates %d; ")
			TEXT("break lin %d %.3f ang %d %.3f; drive mode %d accel %d; contacttransfer %.3f"),
			*Name,
			int32(P.LinearLimit.XMotion), int32(P.LinearLimit.YMotion), int32(P.LinearLimit.ZMotion),
			P.LinearLimit.Limit, int32(P.LinearLimit.bSoftConstraint), P.LinearLimit.Stiffness, P.LinearLimit.Damping,
			int32(P.ConeLimit.Swing1Motion), int32(P.ConeLimit.Swing2Motion), P.ConeLimit.Swing1LimitDegrees,
			P.ConeLimit.Swing2LimitDegrees, int32(P.ConeLimit.bSoftConstraint), P.ConeLimit.Stiffness, P.ConeLimit.Damping,
			int32(P.TwistLimit.TwistMotion), P.TwistLimit.TwistLimitDegrees, int32(P.TwistLimit.bSoftConstraint),
			P.TwistLimit.Stiffness, P.TwistLimit.Damping,
			int32(P.bDisableCollision), int32(P.bEnableProjection), P.ProjectionLinearAlpha, P.ProjectionAngularAlpha,
			P.ProjectionLinearTolerance, P.ProjectionAngularTolerance,
			int32(P.bEnableShockPropagation), P.ShockPropagationAlpha, int32(P.bEnableMassConditioning),
			int32(P.bUseLinearJointSolver), int32(P.bParentDominates),
			int32(P.bLinearBreakable), P.LinearBreakThreshold, int32(P.bAngularBreakable), P.AngularBreakThreshold,
			int32(P.AngularDrive.AngularDriveMode), int32(P.AngularDrive.bAccelerationMode), P.ContactTransferScale);
	}
}

bool ASceneRecorder::SpawnConstraint(const FString& Name, const TArray<FString>& Tokens)
{
	FVector Location = FVector::ZeroVector, Rotation = FVector::ZeroVector;
	FString Actor1Name, Actor2Name;
	ELinearConstraintMotion Linear[3] = {LCM_Locked, LCM_Locked, LCM_Locked};
	bool bHasLinear[3] = {false, false, false};
	EAngularConstraintMotion Angular[3] = {ACM_Free, ACM_Free, ACM_Free}; // swing1, swing2, twist
	bool bHasAngular[3] = {false, false, false};
	double LinearLimit = 0.0, AngularLimit[3] = {0.0, 0.0, 0.0};
	bool bHasLinearLimit = false, bHasAngularLimit[3] = {false, false, false};
	double LinearBreak = 0.0, AngularBreak = 0.0;
	bool bHasLinearBreak = false, bHasAngularBreak = false;
	bool bDisableCollision = false, bHasDisableCollision = false, bProjection = false, bHasProjection = false;
	FVector AngVelTarget = FVector::ZeroVector, OrientTarget = FVector::ZeroVector, AngDrive = FVector::ZeroVector;
	bool bHasAngVelTarget = false, bHasOrientTarget = false, bHasAngDrive = false;
	FString DriveMode = TEXT("twistswing");
	// Linear drives: lindrive=position strength,velocity strength,force limit;
	// linpostarget= and linveltarget= (cm, cm/s, in the joint's frame);
	// lindriveaxes= the axes driven (any of x, y, z; default xyz).
	FVector LinDrive = FVector::ZeroVector, LinPosTarget = FVector::ZeroVector, LinVelTarget = FVector::ZeroVector;
	bool bHasLinDrive = false, bHasLinPosTarget = false, bHasLinVelTarget = false;
	FString LinDriveAxes = TEXT("xyz");
	// Soft limits: softlinear=, softswing=, softtwist= stiffness,damping (the
	// limit's bSoftConstraint on, with those).
	FVector2D SoftLinear(0, 0), SoftSwing(0, 0), SoftTwist(0, 0);
	bool bSoftLinear = false, bSoftSwing = false, bSoftTwist = false;
	// parentdominates=true: bParentDominates (the second body, the parent,
	// is not moved by the joint).
	int32 ParentDominates = -1;
	static const TCHAR* LinearKeys[3] = {TEXT("x"), TEXT("y"), TEXT("z")};
	static const TCHAR* AngularKeys[3] = {TEXT("swing1"), TEXT("swing2"), TEXT("twist")};
	for (int32 i = 3; i < Tokens.Num(); ++i)
	{
		FString Key, Value;
		if (!Tokens[i].Split(TEXT("="), &Key, &Value))
		{
			return false;
		}
		bool bOk = true, bKnown = false;
		for (int32 Axis = 0; Axis < 3; ++Axis)
		{
			if (Key == LinearKeys[Axis])
			{
				bKnown = true;
				bOk = bHasLinear[Axis] = ParseLinearMotion(Value, Linear[Axis]);
			}
			else if (Key == AngularKeys[Axis])
			{
				bKnown = true;
				bOk = bHasAngular[Axis] = ParseAngularMotion(Value, Angular[Axis]);
			}
			else if (Key == FString(AngularKeys[Axis]) + TEXT("limit"))
			{
				bKnown = true;
				bOk = bHasAngularLimit[Axis] = ParseJointNumber(Value, AngularLimit[Axis]);
			}
		}
		if (bKnown) {}
		else if (Key == TEXT("loc")) { bOk = ParseJointNumbers(Value, 3, Location); }
		else if (Key == TEXT("rot")) { bOk = ParseJointNumbers(Value, 3, Rotation); }
		else if (Key == TEXT("actor1")) { Actor1Name = Value; }
		else if (Key == TEXT("actor2")) { Actor2Name = Value; }
		else if (Key == TEXT("limit")) { bOk = bHasLinearLimit = ParseJointNumber(Value, LinearLimit); }
		else if (Key == TEXT("linearbreak")) { bOk = bHasLinearBreak = ParseJointNumber(Value, LinearBreak); }
		else if (Key == TEXT("angularbreak")) { bOk = bHasAngularBreak = ParseJointNumber(Value, AngularBreak); }
		else if (Key == TEXT("disablecollision")) { bOk = bHasDisableCollision = ParseBool(Value, bDisableCollision); }
		else if (Key == TEXT("projection")) { bOk = bHasProjection = ParseBool(Value, bProjection); }
		else if (Key == TEXT("angveltarget")) { bOk = bHasAngVelTarget = ParseJointNumbers(Value, 3, AngVelTarget); }
		else if (Key == TEXT("orienttarget")) { bOk = bHasOrientTarget = ParseJointNumbers(Value, 3, OrientTarget); }
		else if (Key == TEXT("angdrive")) { bOk = bHasAngDrive = ParseJointNumbers(Value, 3, AngDrive); }
		else if (Key == TEXT("lindrive")) { bOk = bHasLinDrive = ParseJointNumbers(Value, 3, LinDrive); }
		else if (Key == TEXT("linpostarget")) { bOk = bHasLinPosTarget = ParseJointNumbers(Value, 3, LinPosTarget); }
		else if (Key == TEXT("linveltarget")) { bOk = bHasLinVelTarget = ParseJointNumbers(Value, 3, LinVelTarget); }
		else if (Key == TEXT("lindriveaxes")) { LinDriveAxes = Value; }
		else if (Key == TEXT("parentdominates")) { bOk = Value == TEXT("true") || Value == TEXT("false"); ParentDominates = Value == TEXT("true") ? 1 : 0; }
		else if (Key == TEXT("softlinear") || Key == TEXT("softswing") || Key == TEXT("softtwist"))
		{
			FVector V;
			TArray<FString> Parts;
			Value.ParseIntoArray(Parts, TEXT(","));
			bOk = Parts.Num() == 2;
			if (bOk)
			{
				const FVector2D P(FCString::Atod(*Parts[0]), FCString::Atod(*Parts[1]));
				if (Key == TEXT("softlinear")) { SoftLinear = P; bSoftLinear = true; }
				else if (Key == TEXT("softswing")) { SoftSwing = P; bSoftSwing = true; }
				else { SoftTwist = P; bSoftTwist = true; }
			}
		}
		else if (Key == TEXT("drivemode")) { DriveMode = Value; bOk = Value == TEXT("twistswing") || Value == TEXT("slerp") || Value == TEXT("twist") || Value == TEXT("swing"); }
		else
		{
			UE_LOG(LogUnrealRsJoints, Error, TEXT("spawn PhysicsConstraint: '%s' is not supported"), *Key);
			return false;
		}
		if (!bOk)
		{
			return false;
		}
	}
	auto Find = [this](const FString& ActorName) -> UPrimitiveComponent*
	{
		for (const TPair<FString, TWeakObjectPtr<AActor>>& Pair : Actors)
		{
			if (Pair.Key == ActorName && Pair.Value.IsValid())
			{
				return Cast<UPrimitiveComponent>(Pair.Value->GetRootComponent());
			}
		}
		return nullptr;
	};
	UPrimitiveComponent* Body1 = Find(Actor1Name);
	UPrimitiveComponent* Body2 = Actor2Name.IsEmpty() ? nullptr : Find(Actor2Name);
	if (!Body1 || (!Actor2Name.IsEmpty() && !Body2))
	{
		UE_LOG(LogUnrealRsJoints, Error, TEXT("spawn PhysicsConstraint: actor1= (and actor2=, if given) must name a spawned shape"));
		return false;
	}

	FActorSpawnParameters Params;
	Params.Name = FName(*Name);
	Params.SpawnCollisionHandlingOverride = ESpawnActorCollisionHandlingMethod::AlwaysSpawn;
	const FTransform Transform(FRotator(Rotation.X, Rotation.Y, Rotation.Z), Location);
	AActor* Actor = GetWorld()->SpawnActor<AActor>(AActor::StaticClass(), Transform, Params);
	if (!Actor)
	{
		return false;
	}
	UPhysicsConstraintComponent* Joint = NewObject<UPhysicsConstraintComponent>(Actor, TEXT("Constraint"));
	Joint->SetMobility(EComponentMobility::Movable);
	Actor->SetRootComponent(Joint);
	Joint->RegisterComponent();
	Actor->SetActorTransform(Transform);
	LogProfile(Name, Joint->ConstraintInstance);

	const float Limit = float(LinearLimit);
	if (bHasLinear[0] || bHasLinearLimit) { Joint->SetLinearXLimit(Linear[0], Limit); }
	if (bHasLinear[1] || bHasLinearLimit) { Joint->SetLinearYLimit(Linear[1], Limit); }
	if (bHasLinear[2] || bHasLinearLimit) { Joint->SetLinearZLimit(Linear[2], Limit); }
	if (bHasAngular[0] || bHasAngularLimit[0]) { Joint->SetAngularSwing1Limit(Angular[0], float(AngularLimit[0])); }
	if (bHasAngular[1] || bHasAngularLimit[1]) { Joint->SetAngularSwing2Limit(Angular[1], float(AngularLimit[1])); }
	if (bHasAngular[2] || bHasAngularLimit[2]) { Joint->SetAngularTwistLimit(Angular[2], float(AngularLimit[2])); }
	if (bHasLinearBreak) { Joint->SetLinearBreakable(true, float(LinearBreak)); }
	if (bHasAngularBreak) { Joint->SetAngularBreakable(true, float(AngularBreak)); }
	if (bHasDisableCollision) { Joint->SetDisableCollision(bDisableCollision); }
	if (bHasProjection) { Joint->SetProjectionEnabled(bProjection); }
	if (bHasAngVelTarget || bHasOrientTarget || bHasAngDrive)
	{
		const bool bTwist = DriveMode == TEXT("twistswing") || DriveMode == TEXT("twist");
		const bool bSwing = DriveMode == TEXT("twistswing") || DriveMode == TEXT("swing");
		const bool bSlerp = DriveMode == TEXT("slerp");
		Joint->SetAngularDriveMode(bSlerp ? EAngularDriveMode::SLERP : EAngularDriveMode::TwistAndSwing);
		Joint->SetAngularDriveParams(float(AngDrive.X), float(AngDrive.Y), float(AngDrive.Z));
		if (bHasAngVelTarget)
		{
			// Revolutions per second, as SetAngularVelocityTarget takes them.
			Joint->SetAngularVelocityTarget(AngVelTarget);
			if (bSlerp) { Joint->SetAngularVelocityDriveSLERP(true); }
			else { Joint->SetAngularVelocityDriveTwistAndSwing(bTwist, bSwing); }
		}
		if (bHasOrientTarget)
		{
			Joint->SetAngularOrientationTarget(FRotator(OrientTarget.X, OrientTarget.Y, OrientTarget.Z));
			if (bSlerp) { Joint->SetOrientationDriveSLERP(true); }
			else { Joint->SetOrientationDriveTwistAndSwing(bTwist, bSwing); }
		}
	}
	{
		FConstraintProfileProperties& Profile = Joint->ConstraintInstance.ProfileInstance;
		if (ParentDominates >= 0)
		{
			Profile.bParentDominates = ParentDominates == 1;
			UE_LOG(LogUnrealRsJoints, Display, TEXT("parentdominates %s %d"), *Name, int32(Profile.bParentDominates));
		}
		if (bSoftLinear) { Profile.LinearLimit.bSoftConstraint = true; Profile.LinearLimit.Stiffness = SoftLinear.X; Profile.LinearLimit.Damping = SoftLinear.Y; }
		if (bSoftSwing) { Profile.ConeLimit.bSoftConstraint = true; Profile.ConeLimit.Stiffness = SoftSwing.X; Profile.ConeLimit.Damping = SoftSwing.Y; }
		if (bSoftTwist) { Profile.TwistLimit.bSoftConstraint = true; Profile.TwistLimit.Stiffness = SoftTwist.X; Profile.TwistLimit.Damping = SoftTwist.Y; }
		if (bSoftLinear || bSoftSwing || bSoftTwist)
		{
			UE_LOG(LogUnrealRsJoints, Display, TEXT("softlimits %s linear %d %.3f %.3f cone %d %.3f %.3f twist %d %.3f %.3f"), *Name,
				int32(Profile.LinearLimit.bSoftConstraint), Profile.LinearLimit.Stiffness, Profile.LinearLimit.Damping,
				int32(Profile.ConeLimit.bSoftConstraint), Profile.ConeLimit.Stiffness, Profile.ConeLimit.Damping,
				int32(Profile.TwistLimit.bSoftConstraint), Profile.TwistLimit.Stiffness, Profile.TwistLimit.Damping);
		}
	}
	if (bHasLinDrive || bHasLinPosTarget || bHasLinVelTarget)
	{
		const bool bX = LinDriveAxes.Contains(TEXT("x")), bY = LinDriveAxes.Contains(TEXT("y")), bZ = LinDriveAxes.Contains(TEXT("z"));
		Joint->SetLinearDriveParams(float(LinDrive.X), float(LinDrive.Y), float(LinDrive.Z));
		if (bHasLinPosTarget)
		{
			Joint->SetLinearPositionTarget(LinPosTarget);
			Joint->SetLinearPositionDrive(bX, bY, bZ);
		}
		if (bHasLinVelTarget)
		{
			Joint->SetLinearVelocityTarget(LinVelTarget);
			Joint->SetLinearVelocityDrive(bX, bY, bZ);
		}
		FString Text;
		FLinearDriveConstraint::StaticStruct()->ExportText(Text, &Joint->ConstraintInstance.ProfileInstance.LinearDrive, nullptr, nullptr, PPF_None, nullptr);
		UE_LOG(LogUnrealRsJoints, Display, TEXT("lineardrive %s %s"), *Name, *Text);
	}
	// Frames from where the joint and the bodies are now.
	Joint->SetConstrainedComponents(Body1, NAME_None, Body2, NAME_None);
	JointBodies.Emplace(Joint, Body1, Body2);
	Actors.Emplace(Name, Actor);
	Joints.Emplace(Name, Joint);
	return true;
}

void ASceneRecorder::PollConstraints()
{
	for (int32 i = 0; i < Joints.Num(); ++i)
	{
		UPhysicsConstraintComponent* Joint = Joints[i].Value.Get();
		if (Joint && !BrokenJoints.Contains(Joints[i].Key) && Joint->IsBroken())
		{
			BrokenJoints.Add(Joints[i].Key);
			PendingEvents.Add(FString::Printf(TEXT("ConstraintBroken %s"), *Joints[i].Key));
		}
		if (Joint)
		{
			// The force the joint last held, to find what breaks it.
			FVector LinearForce, AngularForce;
			Joint->GetConstraintForce(LinearForce, AngularForce);
			UE_LOG(LogUnrealRsJoints, Display, TEXT("jointforce %s %lld %s %s"), *Joints[i].Key, Frame,
				*LinearForce.ToString(), *AngularForce.ToString());
		}
	}
}
