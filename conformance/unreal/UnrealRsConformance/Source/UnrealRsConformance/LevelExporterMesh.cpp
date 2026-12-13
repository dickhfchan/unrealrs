// Triangle-mesh collision for the level exporter: a static mesh or procedural
// mesh whose collision is its triangles (complex collision used as simple), or
// a static mesh with no simple collision at all, is written as `tris=` with
// every collision triangle, so an exported level keeps its real geometry.
// Kept apart from LevelExporter.cpp. Public API only: the mesh's own
// IInterface_CollisionDataProvider::GetPhysicsTriMeshData, the triangles
// Unreal cooks its collision from.

#include "LevelExporter.h"

#include "Components/StaticMeshComponent.h"
#include "Engine/StaticMesh.h"
#include "Interface_CollisionDataProviderCore.h"
#include "PhysicsEngine/BodySetup.h"
#include "ProceduralMeshComponent.h"

namespace
{
	FString MeshNum(double V)
	{
		FString S = FString::Printf(TEXT("%.6f"), V);
		while (S.Contains(TEXT(".")) && (S.EndsWith(TEXT("0")) || S.EndsWith(TEXT("."))))
		{
			S.LeftChopInline(1);
		}
		return S == TEXT("-0") ? TEXT("0") : S;
	}

	/** `tris=` with the provider's collision triangles, in its own space; empty if it has none. */
	FString TrisOf(IInterface_CollisionDataProvider* Provider)
	{
		FTriMeshCollisionData Data;
		if (!Provider || !Provider->ContainsPhysicsTriMeshData(false) || !Provider->GetPhysicsTriMeshData(&Data, false))
		{
			return FString();
		}
		TArray<FString> Corners;
		Corners.Reserve(Data.Indices.Num() * 3);
		auto Corner = [&](int32 I)
		{
			const FVector3f P = Data.Vertices.IsValidIndex(I) ? Data.Vertices[I] : FVector3f::ZeroVector;
			Corners.Add(FString::Printf(TEXT("%s,%s,%s"), *MeshNum(P.X), *MeshNum(P.Y), *MeshNum(P.Z)));
		};
		for (const FTriIndices& T : Data.Indices)
		{
			// unrealrs's triangle a, b, c faces along (c - a) x (b - a), the
			// ImpactNormal Unreal reports for a procedural mesh section given
			// a, b, c. The collision data lists the same triangle as v0, v2, v1
			// (observed: export/trimesh.ues matched only with the corners
			// swapped back), so they are swapped, unless its normals are flipped.
			Corner(T.v0);
			Corner(Data.bFlipNormals ? T.v1 : T.v2);
			Corner(Data.bFlipNormals ? T.v2 : T.v1);
		}
		return Corners.Num() >= 3 ? TEXT("tris=") + FString::Join(Corners, TEXT(";")) : FString();
	}
}

FString UnrealRsLevelExporter::MeshTriangles(const UPrimitiveComponent* Component, bool bHasSimple, FString& OutNote)
{
	OutNote.Reset();
	if (const UProceduralMeshComponent* Proc = Cast<UProceduralMeshComponent>(Component))
	{
		// Its triangles are its collision when it uses complex as simple (the default).
		if (!Proc->bUseComplexAsSimpleCollision && bHasSimple)
		{
			return FString();
		}
		if (!Proc->bUseComplexAsSimpleCollision)
		{
			OutNote = TEXT("complex collision only: in Unreal only complex traces meet it");
		}
		return TrisOf(const_cast<UProceduralMeshComponent*>(Proc));
	}
	const UStaticMeshComponent* MeshComponent = Cast<UStaticMeshComponent>(Component);
	UStaticMesh* Mesh = MeshComponent ? MeshComponent->GetStaticMesh() : nullptr;
	const UBodySetup* Body = Mesh ? Mesh->GetBodySetup() : nullptr;
	if (!Body)
	{
		return FString();
	}
	const bool bComplexAsSimple = Body->GetCollisionTraceFlag() == CTF_UseComplexAsSimple;
	if (!bComplexAsSimple && bHasSimple)
	{
		return FString();
	}
	if (!bComplexAsSimple)
	{
		// With no simple collision Unreal's simple queries (character and
		// projectile sweeps) pass through it; it is exported anyway, so the
		// level keeps the geometry it was built with.
		OutNote = TEXT("complex collision only: in Unreal only complex traces meet it");
	}
	return TrisOf(Mesh);
}
