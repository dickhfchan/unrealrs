#include "LevelExporter.h"

#include "Components/BoxComponent.h"
#include "Components/BrushComponent.h"
#include "Components/CapsuleComponent.h"
#include "Components/SphereComponent.h"
#include "Components/StaticMeshComponent.h"
#include "Engine/StaticMesh.h"
#include "Engine/World.h"
#include "EngineUtils.h"
#include "GameFramework/Character.h"
#include "GameFramework/CharacterMovementComponent.h"
#include "GameFramework/DefaultPhysicsVolume.h"
#include "GameFramework/PhysicsVolume.h"
#include "GameFramework/PlayerStart.h"
#include "GameFramework/WorldSettings.h"
#include "PhysicsEngine/AggregateGeom.h"
#include "PhysicsEngine/BodySetup.h"

namespace
{
	FString Num(double V)
	{
		FString S = FString::Printf(TEXT("%.6f"), V);
		while (S.Contains(TEXT(".")) && (S.EndsWith(TEXT("0")) || S.EndsWith(TEXT("."))))
		{
			S.LeftChopInline(1);
		}
		return S == TEXT("-0") ? TEXT("0") : S;
	}

	FString Vec(const FVector& V)
	{
		return FString::Printf(TEXT("%s,%s,%s"), *Num(V.X), *Num(V.Y), *Num(V.Z));
	}

	/** loc= rot= scale= for a transform, leaving out what is the default. */
	FString TransformArgs(const FTransform& T)
	{
		FString Out = FString::Printf(TEXT(" loc=%s"), *Vec(T.GetLocation()));
		const FRotator R = T.Rotator();
		if (!R.IsNearlyZero(1e-6))
		{
			Out += FString::Printf(TEXT(" rot=%s,%s,%s"), *Num(R.Pitch), *Num(R.Yaw), *Num(R.Roll));
		}
		const FVector S = T.GetScale3D();
		if (!S.Equals(FVector::OneVector, 1e-6))
		{
			Out += S.AllComponentsEqual(1e-6) ? FString::Printf(TEXT(" scale=%s"), *Num(S.X))
											  : FString::Printf(TEXT(" scale=%s"), *Vec(S));
		}
		return Out;
	}

	/** A name the scene script accepts: letters, digits and underscores. */
	FString CleanName(const FString& Name)
	{
		FString Out;
		for (TCHAR C : Name)
		{
			Out.AppendChar(FChar::IsAlnum(C) || C == TEXT('_') ? C : TEXT('_'));
		}
		return Out.IsEmpty() ? TEXT("Actor") : Out;
	}

	/** block, overlap or ignore: how the component treats a walking character. */
	FString CollisionOf(const UPrimitiveComponent* Component)
	{
		if (Component->GetCollisionEnabled() == ECollisionEnabled::NoCollision)
		{
			return TEXT("ignore");
		}
		switch (Component->GetCollisionResponseToChannel(ECC_Pawn))
		{
		case ECR_Block:
			return TEXT("block");
		case ECR_Overlap:
			return TEXT("overlap");
		default:
			return TEXT("ignore");
		}
	}

	/** One collision shape: its unrealrs shape argument and its transform in the component's space. */
	struct FShape
	{
		FString Arg;
		FTransform Local;
		bool bApproximated = false;
		/** A comment to put after it, if any. */
		FString Note;
	};

	/** The shapes a primitive component collides with, or none if it has no simple shape. */
	TArray<FShape> ShapesOf(const UPrimitiveComponent* Component)
	{
		TArray<FShape> Shapes;
		// A static or procedural mesh whose collision is its triangles.
		auto AddTriangles = [&Shapes, Component]()
		{
			FShape Mesh;
			Mesh.Arg = UnrealRsLevelExporter::MeshTriangles(Component, Shapes.Num() > 0, Mesh.Note);
			if (!Mesh.Arg.IsEmpty())
			{
				Shapes.Reset();
				Shapes.Add(Mesh);
			}
		};
		if (const UBoxComponent* Box = Cast<UBoxComponent>(Component))
		{
			Shapes.Add({FString::Printf(TEXT("box=%s"), *Vec(Box->GetUnscaledBoxExtent())), FTransform::Identity});
		}
		else if (const USphereComponent* Sphere = Cast<USphereComponent>(Component))
		{
			Shapes.Add({FString::Printf(TEXT("radius=%s"), *Num(Sphere->GetUnscaledSphereRadius())), FTransform::Identity});
		}
		else if (const UCapsuleComponent* Capsule = Cast<UCapsuleComponent>(Component))
		{
			Shapes.Add({FString::Printf(TEXT("capsule=%s,%s"), *Num(Capsule->GetUnscaledCapsuleRadius()),
							*Num(Capsule->GetUnscaledCapsuleHalfHeight())),
				FTransform::Identity});
		}
		else if (const UStaticMeshComponent* Mesh = Cast<UStaticMeshComponent>(Component))
		{
			const UStaticMesh* StaticMesh = Mesh->GetStaticMesh();
			const UBodySetup* Body = StaticMesh ? StaticMesh->GetBodySetup() : nullptr;
			if (!Body)
			{
				return Shapes;
			}
			if (Body->GetCollisionTraceFlag() == CTF_UseComplexAsSimple)
			{
				AddTriangles();
				return Shapes;
			}
			const FKAggregateGeom& Geom = Body->AggGeom;
			for (const FKBoxElem& E : Geom.BoxElems)
			{
				Shapes.Add({FString::Printf(TEXT("box=%s"), *Vec(FVector(E.X, E.Y, E.Z) * 0.5)),
					FTransform(E.Rotation, E.Center)});
			}
			for (const FKSphereElem& E : Geom.SphereElems)
			{
				Shapes.Add({FString::Printf(TEXT("radius=%s"), *Num(E.Radius)), FTransform(E.Center)});
			}
			for (const FKSphylElem& E : Geom.SphylElems)
			{
				Shapes.Add({FString::Printf(TEXT("capsule=%s,%s"), *Num(E.Radius), *Num(E.Length * 0.5 + E.Radius)),
					FTransform(E.Rotation, E.Center)});
			}
			for (const FKConvexElem& E : Geom.ConvexElems)
			{
				// The hull's points, in the element's own space.
				if (E.VertexData.Num() >= 4)
				{
					TArray<FString> Points;
					for (const FVector& P : E.VertexData)
					{
						Points.Add(Vec(P));
					}
					Shapes.Add({TEXT("convex=") + FString::Join(Points, TEXT(";")), E.GetTransform()});
					continue;
				}
				const FBox Bounds = E.ElemBox;
				if (!Bounds.IsValid)
				{
					continue;
				}
				FShape Shape{FString::Printf(TEXT("box=%s"), *Vec(Bounds.GetExtent())),
					FTransform(Bounds.GetCenter()) * E.GetTransform()};
				Shape.bApproximated = true;
				Shapes.Add(Shape);
			}
			AddTriangles();
		}
		else
		{
			AddTriangles();
		}
		return Shapes;
	}

	/** physics=true and a simulated body's velocities, damping, and its mass if it is not worked out from its shapes. */
	FString BodyArgs(const UPrimitiveComponent* Body)
	{
		FString Out = FString::Printf(TEXT(" physics=true vel=%s angvel=%s damping=%s angdamping=%s"),
			*Vec(Body->GetPhysicsLinearVelocity()), *Vec(Body->GetPhysicsAngularVelocityInDegrees()),
			*Num(Body->GetLinearDamping()), *Num(Body->GetAngularDamping()));
		const FBodyInstance* Instance = Body->GetBodyInstance();
		if (Instance && (Instance->bOverrideMass || Instance->MassScale != 1.0f))
		{
			Out += FString::Printf(TEXT(" mass=%s"), *Num(Body->GetMass()));
		}
		return Out;
	}

	void AddMovement(FString& Line, const UCharacterMovementComponent* M)
	{
		auto Add = [&Line](const TCHAR* Name, double V) { Line += FString::Printf(TEXT(" %s=%s"), Name, *Num(V)); };
		Add(TEXT("MaxWalkSpeed"), M->MaxWalkSpeed);
		Add(TEXT("MaxAcceleration"), M->MaxAcceleration);
		Add(TEXT("GroundFriction"), M->GroundFriction);
		Add(TEXT("BrakingDecelerationWalking"), M->BrakingDecelerationWalking);
		Add(TEXT("BrakingFrictionFactor"), M->BrakingFrictionFactor);
		Add(TEXT("MaxStepHeight"), M->MaxStepHeight);
		Add(TEXT("JumpZVelocity"), M->JumpZVelocity);
		Add(TEXT("AirControl"), M->AirControl);
		Add(TEXT("GravityScale"), M->GravityScale);
		Add(TEXT("MaxWalkSpeedCrouched"), M->MaxWalkSpeedCrouched);
		Add(TEXT("CrouchedHalfHeight"), M->GetCrouchedHalfHeight());
		Add(TEXT("MaxSwimSpeed"), M->MaxSwimSpeed);
		Add(TEXT("Buoyancy"), M->Buoyancy);
		Add(TEXT("BrakingDecelerationSwimming"), M->BrakingDecelerationSwimming);
		Add(TEXT("JumpOutOfWaterPitch"), M->JumpOutOfWaterPitch);
		Add(TEXT("OutofWaterZ"), M->OutofWaterZ);
		if (M->bOrientRotationToMovement)
		{
			const FRotator R = M->RotationRate;
			Line += FString::Printf(TEXT(" bOrientRotationToMovement=true RotationRate=%s,%s,%s"), *Num(R.Pitch),
				*Num(R.Yaw), *Num(R.Roll));
		}
	}
}

FString UnrealRsLevelExporter::Export(UWorld* World, const TSet<const AActor*>& Skip,
	const TMap<const AActor*, FString>& Names, TMap<const AActor*, FString>* OutNames)
{
	TArray<FString> Lines;
	TArray<FString> Left;
	Lines.Add(FString::Printf(TEXT("# Exported from %s by the UnrealRsConformance level exporter."),
		*World->GetMapName()));
	if (const AWorldSettings* Settings = World->GetWorldSettings())
	{
		Lines.Add(FString::Printf(TEXT("set kill_z=%s"), *Num(Settings->KillZ)));
	}
	Lines.Add(FString::Printf(TEXT("set gravity_z=%s"), *Num(World->GetGravityZ())));

	TSet<FString> Used;
	auto UniqueName = [&Used, &Names, OutNames](const AActor* Actor)
	{
		const FString* Given = Names.Find(Actor);
		const FString Wanted = Given ? *Given : Actor->GetName();
		FString Name = CleanName(Wanted);
		for (int32 i = 1; Used.Contains(Name); ++i)
		{
			Name = FString::Printf(TEXT("%s_%d"), *CleanName(Wanted), i);
		}
		Used.Add(Name);
		if (OutNames && !Actor->IsA<APlayerStart>())
		{
			OutNames->Add(Actor, Name);
		}
		return Name;
	};

	for (TActorIterator<AActor> It(World); It; ++It)
	{
		AActor* Actor = *It;
		if (!IsValid(Actor) || Skip.Contains(Actor))
		{
			continue;
		}
		if (APlayerStart* Start = Cast<APlayerStart>(Actor))
		{
			const FString Name = UniqueName(Start);
			const FRotator R = Start->GetActorRotation();
			Lines.Add(FString::Printf(TEXT("spawn PlayerStart %s loc=%s rot=%s,%s,%s"), *Name,
				*Vec(Start->GetActorLocation()), *Num(R.Pitch), *Num(R.Yaw), *Num(R.Roll)));
			continue;
		}
		if (APhysicsVolume* Volume = Cast<APhysicsVolume>(Actor))
		{
			// The world's default volume is made by the world itself.
			if (Volume->IsA<ADefaultPhysicsVolume>())
			{
				continue;
			}
			// Only plain physics volumes: their subclasses (kill, pain) act
			// in ways unrealrs does not have.
			const UBrushComponent* Brush = Volume->GetBrushComponent();
			const UBodySetup* Body = Brush ? Brush->BrushBodySetup.Get() : nullptr;
			FBox Local(ForceInit);
			if (Body)
			{
				for (const FKBoxElem& Box : Body->AggGeom.BoxElems)
				{
					const FVector Half(0.5 * Box.X, 0.5 * Box.Y, 0.5 * Box.Z);
					Local += FBox(Box.Center - Half, Box.Center + Half);
				}
				for (const FKConvexElem& Convex : Body->AggGeom.ConvexElems)
				{
					Local += Convex.ElemBox.TransformBy(Convex.GetTransform());
				}
			}
			if (Volume->GetClass() != APhysicsVolume::StaticClass() || !Local.IsValid)
			{
				Left.Add(FString::Printf(TEXT("%s (%s): a volume unrealrs does not have, or with no collision"),
					*Volume->GetName(), *Volume->GetClass()->GetName()));
				continue;
			}
			// Its collision's bounding box, in its own space, as a box: what a
			// volume made with the box brush builder is.
			const FTransform T = Volume->GetActorTransform();
			const FVector Scale = T.GetScale3D().GetAbs();
			const FTransform Placed(T.GetRotation(), T.TransformPosition(Local.GetCenter()));
			Lines.Add(FString::Printf(TEXT("spawn PhysicsVolume %s%s box=%s bWaterVolume=%s FluidFriction=%s TerminalVelocity=%s Priority=%d"),
				*UniqueName(Volume), *TransformArgs(Placed), *Vec(Local.GetExtent() * Scale),
				Volume->bWaterVolume ? TEXT("true") : TEXT("false"), *Num(Volume->FluidFriction),
				*Num(Volume->TerminalVelocity), Volume->Priority));
			continue;
		}
		if (ACharacter* Character = Cast<ACharacter>(Actor))
		{
			const UCapsuleComponent* Capsule = Character->GetCapsuleComponent();
			FString Line = FString::Printf(TEXT("spawn Pawn %s%s capsule=%s,%s collision=block walk=0,0"),
				*UniqueName(Character), *TransformArgs(Character->GetActorTransform()),
				*Num(Capsule->GetUnscaledCapsuleRadius()), *Num(Capsule->GetUnscaledCapsuleHalfHeight()));
			if (const UCharacterMovementComponent* Movement = Character->GetCharacterMovement())
			{
				AddMovement(Line, Movement);
			}
			Lines.Add(Line);
			continue;
		}

		USceneComponent* Root = Actor->GetRootComponent();
		if (!Root)
		{
			continue;
		}
		TArray<UPrimitiveComponent*> Primitives;
		Actor->GetComponents<UPrimitiveComponent>(Primitives);
		struct FPlaced
		{
			FShape Shape;
			FString Collision;
			FTransform ToRoot;
			const UPrimitiveComponent* Component;
		};
		TArray<FPlaced> Placed;
		bool bSkippedAny = false;
		for (const UPrimitiveComponent* Component : Primitives)
		{
			const FString Collision = CollisionOf(Component);
			if (Collision == TEXT("ignore"))
			{
				continue;
			}
			const TArray<FShape> Shapes = ShapesOf(Component);
			if (Shapes.Num() == 0)
			{
				// Worth a note only for level geometry: meshes without simple
				// collision, BSP brushes and landscapes.
				const FString Class = Component->GetClass()->GetName();
				bSkippedAny |= Component->IsA<UStaticMeshComponent>() || Class.Contains(TEXT("Brush")) ||
					Class.Contains(TEXT("Landscape"));
				continue;
			}
			// The component's transform relative to the actor's root, scale included.
			const FTransform ToRoot = Component == Root
				? FTransform::Identity
				: Component->GetComponentTransform().GetRelativeTransform(Root->GetComponentTransform());
			for (const FShape& Shape : Shapes)
			{
				Placed.Add({Shape, Collision, ToRoot, Component});
			}
		}
		if (bSkippedAny)
		{
			Left.Add(FString::Printf(TEXT("%s (%s): colliding geometry with no simple collision"),
				*Actor->GetName(), *Actor->GetClass()->GetName()));
		}
		if (Placed.Num() == 0)
		{
			continue;
		}
		const FString Name = UniqueName(Actor);
		const FTransform ActorTransform = Root->GetComponentTransform();
		const FPlaced& First = Placed[0];
		const bool bOneRootShape = Placed.Num() == 1 && First.Component == Root &&
			First.Shape.Local.Equals(FTransform::Identity, 1e-3);
		if (bOneRootShape)
		{
			FString Line = FString::Printf(TEXT("spawn Actor %s%s %s collision=%s"), *Name,
				*TransformArgs(ActorTransform), *First.Shape.Arg, *First.Collision);
			if (Root == First.Component && First.Component->IsSimulatingPhysics() && First.Collision == TEXT("block"))
			{
				Line += BodyArgs(First.Component);
			}
			if (First.Shape.bApproximated)
			{
				Line += TEXT("  # convex collision as its bounding box");
			}
			if (!First.Shape.Note.IsEmpty())
			{
				Line += TEXT("  # ") + First.Shape.Note;
			}
			Lines.Add(Line);
			continue;
		}
		// A simulated root of several shapes, or of one off its centre, is one
		// body of all its blocking shapes: a bare `spawn ... physics=true` and an
		// `add` per shape. Shapes of other components would join that body in
		// unrealrs but are bodies of their own in Unreal, so such an actor is
		// left static.
		const UPrimitiveComponent* RootBody = Cast<UPrimitiveComponent>(Root);
		bool bBody = RootBody && RootBody->IsSimulatingPhysics() && CollisionOf(RootBody) == TEXT("block");
		for (const FPlaced& P : Placed)
		{
			bBody &= P.Component == Root || P.Collision != TEXT("block");
		}
		if (bBody)
		{
			Lines.Add(FString::Printf(TEXT("spawn Actor %s%s%s"), *Name, *TransformArgs(ActorTransform), *BodyArgs(RootBody)));
		}
		else
		{
			Lines.Add(FString::Printf(TEXT("spawn Actor %s%s"), *Name, *TransformArgs(ActorTransform)));
		}
		if (Root->IsSimulatingPhysics() && !bBody)
		{
			Left.Add(FString::Printf(TEXT("%s: simulates physics with blocking shapes on other components than its root; exported as static"), *Name));
		}
		for (int32 i = 0; i < Placed.Num(); ++i)
		{
			const FPlaced& P = Placed[i];
			FString Line = FString::Printf(TEXT("add %s S%d %s%s collision=%s"), *Name, i, *P.Shape.Arg,
				*TransformArgs(P.Shape.Local * P.ToRoot), *P.Collision);
			if (P.Shape.bApproximated)
			{
				Line += TEXT("  # convex collision as its bounding box");
			}
			if (!P.Shape.Note.IsEmpty())
			{
				Line += TEXT("  # ") + P.Shape.Note;
			}
			Lines.Add(Line);
		}
	}
	if (Left.Num() > 0)
	{
		Lines.Add(TEXT("# Left out:"));
		for (const FString& Why : Left)
		{
			Lines.Add(FString::Printf(TEXT("#   %s"), *Why));
		}
	}
	return FString::Join(Lines, TEXT("\n")) + TEXT("\n");
}
