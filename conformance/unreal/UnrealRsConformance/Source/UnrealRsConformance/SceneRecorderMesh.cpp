// Static triangle meshes: `spawn Actor|StaticMeshActor <Name> mesh=<file.obj> | tris=x,y,z;...
// [loc=] [rot=] [scale=] [collision=] [object=]` becomes an actor whose root is a stock
// UProceduralMeshComponent holding those triangles, with collision made from them and
// used as its simple collision (bUseComplexAsSimpleCollision, the component's default),
// so characters, projectiles and bodies meet the triangles themselves, as unrealrs does.
// The OBJ file is read relative to the scene script's folder: `v` and `f` lines, faces
// cut into fans from their first corner, coordinates as Unreal's (cm, z up). Kept apart
// from SceneRecorder.cpp so meshes touch it little.

#include "SceneRecorder.h"

#include "Engine/CollisionProfile.h"
#include "Engine/World.h"
#include "Misc/CommandLine.h"
#include "Misc/FileHelper.h"
#include "Misc/Parse.h"
#include "Misc/Paths.h"
#include "ProceduralMeshComponent.h"

DEFINE_LOG_CATEGORY_STATIC(LogUnrealRsMesh, Log, All);

namespace
{
	bool ParseMeshNumbers(const FString& Text, FVector& Out)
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

	/** Points and triangle corners from Wavefront OBJ text. */
	bool ParseObj(const FString& Text, TArray<FVector>& Points, TArray<int32>& Triangles)
	{
		TArray<FString> Lines;
		Text.ParseIntoArrayLines(Lines);
		for (const FString& Raw : Lines)
		{
			FString Line = Raw;
			int32 Hash;
			if (Line.FindChar(TEXT('#'), Hash))
			{
				Line.LeftInline(Hash);
			}
			TArray<FString> Words;
			Line.ParseIntoArrayWS(Words);
			if (Words.Num() == 0)
			{
				continue;
			}
			if (Words[0] == TEXT("v"))
			{
				if (Words.Num() < 4)
				{
					return false;
				}
				Points.Add(FVector(FCString::Atod(*Words[1]), FCString::Atod(*Words[2]), FCString::Atod(*Words[3])));
			}
			else if (Words[0] == TEXT("f"))
			{
				TArray<int32> Corners;
				for (int32 i = 1; i < Words.Num(); ++i)
				{
					FString Index = Words[i];
					int32 Slash;
					if (Index.FindChar(TEXT('/'), Slash))
					{
						Index.LeftInline(Slash);
					}
					const int32 I = FCString::Atoi(*Index);
					const int32 Resolved = I > 0 ? I - 1 : Points.Num() + I;
					if (I == 0 || !Points.IsValidIndex(Resolved))
					{
						return false;
					}
					Corners.Add(Resolved);
				}
				if (Corners.Num() < 3)
				{
					return false;
				}
				for (int32 i = 1; i + 1 < Corners.Num(); ++i)
				{
					Triangles.Append({Corners[0], Corners[i], Corners[i + 1]});
				}
			}
		}
		return Triangles.Num() > 0;
	}
}

bool ASceneRecorder::IsTriangleMeshSpawn(const TArray<FString>& Tokens)
{
	for (const FString& Token : Tokens)
	{
		if (Token.StartsWith(TEXT("tris=")) || (Token.StartsWith(TEXT("mesh=")) && Token.EndsWith(TEXT(".obj"))))
		{
			return true;
		}
	}
	return false;
}

bool ASceneRecorder::SpawnTriangleMesh(const TArray<FString>& Tokens)
{
	if (Tokens.Num() < 3 || Tokens[2].Contains(TEXT("=")) ||
		!(Tokens[1] == TEXT("Actor") || Tokens[1] == TEXT("StaticMeshActor")))
	{
		UE_LOG(LogUnrealRsMesh, Error, TEXT("spawn: a triangle mesh needs 'spawn Actor <Name> mesh=<file.obj>|tris=...'"));
		return false;
	}
	const FString Name = Tokens[2];
	FVector Location = FVector::ZeroVector, Rotation = FVector::ZeroVector, Scale = FVector::OneVector;
	FString Collision = TEXT("overlap"), ObjectType;
	TArray<FVector> Points;
	TArray<int32> Triangles;
	for (int32 i = 3; i < Tokens.Num(); ++i)
	{
		FString Key, Value;
		if (!Tokens[i].Split(TEXT("="), &Key, &Value))
		{
			return false;
		}
		bool bOk = true;
		if (Key == TEXT("loc")) { bOk = ParseMeshNumbers(Value, Location); }
		else if (Key == TEXT("rot")) { bOk = ParseMeshNumbers(Value, Rotation); }
		else if (Key == TEXT("scale"))
		{
			bOk = FCString::IsNumeric(*Value) ? (Scale = FVector(FCString::Atod(*Value)), true)
											  : ParseMeshNumbers(Value, Scale);
		}
		else if (Key == TEXT("collision")) { Collision = Value; }
		else if (Key == TEXT("object")) { ObjectType = Value; }
		else if (Key == TEXT("mesh"))
		{
			// Relative to the scene script's folder, as unrealrs reads it.
			FString ScenePath;
			FParse::Value(FCommandLine::Get(), TEXT("UnrealRsScene="), ScenePath);
			const FString Path = FPaths::IsRelative(Value)
				? FPaths::Combine(FPaths::GetPath(ScenePath), Value)
				: Value;
			FString Text;
			if (!FFileHelper::LoadFileToString(Text, *Path) || !ParseObj(Text, Points, Triangles))
			{
				UE_LOG(LogUnrealRsMesh, Error, TEXT("spawn: cannot read the OBJ mesh '%s'"), *Path);
				return false;
			}
		}
		else if (Key == TEXT("tris"))
		{
			TArray<FString> Corners;
			Value.ParseIntoArray(Corners, TEXT(";"), true);
			if (Corners.Num() == 0 || Corners.Num() % 3 != 0)
			{
				bOk = false;
			}
			for (const FString& C : Corners)
			{
				FVector P;
				bOk = bOk && ParseMeshNumbers(C, P);
				Triangles.Add(Points.Add(P));
			}
		}
		else
		{
			UE_LOG(LogUnrealRsMesh, Error, TEXT("spawn: '%s' is not supported on a triangle mesh (it is static)"), *Key);
			return false;
		}
		if (!bOk)
		{
			UE_LOG(LogUnrealRsMesh, Error, TEXT("spawn: bad %s=%s"), *Key, *Value);
			return false;
		}
	}
	FName Profile;
	if (Collision == TEXT("block")) { Profile = UCollisionProfile::BlockAll_ProfileName; }
	else if (Collision == TEXT("overlap")) { Profile = TEXT("OverlapAll"); }
	else if (Collision == TEXT("ignore")) { Profile = UCollisionProfile::NoCollision_ProfileName; }
	else { return false; }

	const FTransform Transform(FRotator(Rotation.X, Rotation.Y, Rotation.Z), Location, Scale);
	FActorSpawnParameters Params;
	Params.Name = FName(*Name);
	Params.SpawnCollisionHandlingOverride = ESpawnActorCollisionHandlingMethod::AlwaysSpawn;
	AActor* Actor = GetWorld()->SpawnActor<AActor>(AActor::StaticClass(), Transform, Params);
	if (!Actor)
	{
		return false;
	}
	UProceduralMeshComponent* Mesh = NewObject<UProceduralMeshComponent>(Actor, TEXT("Mesh"));
	Mesh->bUseComplexAsSimpleCollision = true;
	Mesh->bUseAsyncCooking = false;
	Mesh->SetMobility(EComponentMobility::Movable);
	Mesh->SetCollisionProfileName(Profile);
	if (!ObjectType.IsEmpty() && !SetObjectType(Mesh, ObjectType))
	{
		return false;
	}
	Mesh->SetGenerateOverlapEvents(true);
	Actor->SetRootComponent(Mesh);
	Mesh->RegisterComponent();
	Mesh->CreateMeshSection(0, Points, Triangles, TArray<FVector>(), TArray<FVector2D>(), TArray<FColor>(),
		TArray<FProcMeshTangent>(), /*bCreateCollision=*/true);
	Actor->SetActorTransform(Transform);
	UE_LOG(LogUnrealRsMesh, Display, TEXT("mesh %s: %d points, %d triangles, collision %s"), *Name, Points.Num(),
		Triangles.Num() / 3, Mesh->GetBodySetup() ? TEXT("made") : TEXT("missing"));

	Actors.Emplace(Name, Actor);
	Actor->OnActorBeginOverlap.AddDynamic(this, &ASceneRecorder::OnBeginOverlap);
	Actor->OnActorEndOverlap.AddDynamic(this, &ASceneRecorder::OnEndOverlap);
	Actor->OnActorHit.AddDynamic(this, &ASceneRecorder::OnHit);
	BindDamage(Actor);
	return true;
}
