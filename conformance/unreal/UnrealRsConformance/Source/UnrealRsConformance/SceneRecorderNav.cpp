// Navigation areas, query filters, modifier volumes, dynamic obstacles and
// simple navigation links for the scene recorder. Kept apart from
// SceneRecorder.cpp, which only dispatches to these.
//
//   navarea <Name> [DefaultCost=] [FixedAreaEnteringCost=] [AreaFlags=]
//       a navigation area class (from the pool in ConformanceNav.h); give it
//       before `navmesh`. The stock NavArea_Default, NavArea_Null,
//       NavArea_Obstacle and NavArea_LowHeight are known by those names.
//   navfilter <Name> [cost=<Area>:<x>] [entering=<Area>:<x>] [exclude=<Area>]
//       [IncludeFlags=<n>] [ExcludeFlags=<n>]
//       a query filter class, for `moveto ... filter=<Name>`.
//   spawn NavModifierVolume <Name> loc= [rot=] box= AreaClass=<Area>
//       a stock ANavModifierVolume whose brush is that box.
//   spawn NavLinkProxy <Name> loc= left=x,y,z right=x,y,z [direction=both|lefttoright|righttoleft]
//       [SnapRadius=] [AreaClass=<Area>]
//       a stock ANavLinkProxy with that one simple point link (ends relative to
//       the actor).
//   bDynamicObstacle=true [AreaClassOverride=<Area>] on a spawned shape.

#include "SceneRecorder.h"

#include "Components/BrushComponent.h"
#include "Components/ShapeComponent.h"
#include "ConformanceNav.h"
#include "Engine/World.h"
#include "NavAreas/NavArea_Default.h"
#include "NavAreas/NavArea_LowHeight.h"
#include "NavAreas/NavArea_Null.h"
#include "NavAreas/NavArea_Obstacle.h"
#include "NavMesh/RecastNavMesh.h"
#include "NavModifierComponent.h"
#include "Navigation/NavLinkProxy.h"
#include "NavigationSystem.h"
#include "PhysicsEngine/BodySetup.h"

DEFINE_LOG_CATEGORY_STATIC(LogUnrealRsNav, Log, All);

namespace
{
	bool NavParseNumber(const FString& Text, double& Out)
	{
		if (!FCString::IsNumeric(*Text))
		{
			return false;
		}
		Out = FCString::Atod(*Text);
		return true;
	}

	bool NavParseVector(const FString& Text, FVector& Out)
	{
		TArray<FString> Parts;
		Text.ParseIntoArray(Parts, TEXT(","), false);
		if (Parts.Num() != 3)
		{
			return false;
		}
		for (int32 i = 0; i < 3; ++i)
		{
			double V;
			if (!NavParseNumber(Parts[i], V))
			{
				return false;
			}
			Out[i] = V;
		}
		return true;
	}

	FString NavNum(double V)
	{
		FString S = FString::Printf(TEXT("%.6f"), V);
		while (S.Contains(TEXT(".")) && (S.EndsWith(TEXT("0")) || S.EndsWith(TEXT("."))))
		{
			S.LeftChopInline(1);
		}
		return S == TEXT("-0") ? TEXT("0") : S;
	}

	UClass* const* AreaPool()
	{
		static UClass* const Pool[] = {
			UConformanceNavArea0::StaticClass(), UConformanceNavArea1::StaticClass(),
			UConformanceNavArea2::StaticClass(), UConformanceNavArea3::StaticClass(),
			UConformanceNavArea4::StaticClass(), UConformanceNavArea5::StaticClass()};
		return Pool;
	}

	UClass* const* FilterPool()
	{
		static UClass* const Pool[] = {
			UConformanceNavFilter0::StaticClass(), UConformanceNavFilter1::StaticClass(),
			UConformanceNavFilter2::StaticClass(), UConformanceNavFilter3::StaticClass(),
			UConformanceNavFilter4::StaticClass(), UConformanceNavFilter5::StaticClass()};
		return Pool;
	}
	constexpr int32 PoolSize = 6;

	void LogArea(const FString& Name, UClass* Class)
	{
		const UNavArea* Area = Cast<UNavArea>(Class->GetDefaultObject());
		if (!Area)
		{
			return;
		}
		UNavArea* Mutable = const_cast<UNavArea*>(Area);
		UE_LOG(LogUnrealRsNav, Display, TEXT("area %s (%s): DefaultCost %g FixedAreaEnteringCost %g AreaFlags %d"),
			*Name, *Class->GetName(), Area->DefaultCost, Mutable->GetFixedAreaEnteringCost(),
			int32(Area->GetAreaFlags()));
	}
}

UClass* ASceneRecorder::FindNavArea(const FString& Name) const
{
	if (UClass* const* Found = NavAreas.Find(Name))
	{
		return *Found;
	}
	if (Name == TEXT("NavArea_Default")) { return UNavArea_Default::StaticClass(); }
	if (Name == TEXT("NavArea_Null")) { return UNavArea_Null::StaticClass(); }
	if (Name == TEXT("NavArea_Obstacle")) { return UNavArea_Obstacle::StaticClass(); }
	if (Name == TEXT("NavArea_LowHeight")) { return UNavArea_LowHeight::StaticClass(); }
	UE_LOG(LogUnrealRsNav, Error, TEXT("no navigation area '%s'"), *Name);
	return nullptr;
}

UClass* ASceneRecorder::FindNavFilter(const FString& Name) const
{
	if (UClass* const* Found = NavFilters.Find(Name))
	{
		return *Found;
	}
	UE_LOG(LogUnrealRsNav, Error, TEXT("no navigation filter '%s'"), *Name);
	return nullptr;
}

bool ASceneRecorder::NavDefinition(const TArray<FString>& Tokens)
{
	if (Tokens.Num() < 2 || Tokens[1].Contains(TEXT("=")))
	{
		UE_LOG(LogUnrealRsNav, Error, TEXT("%s: give a name"), *Tokens[0]);
		return false;
	}
	const FString& Name = Tokens[1];
	if (Tokens[0] == TEXT("navarea"))
	{
		if (NavAreas.Num() >= PoolSize || NavAreas.Contains(Name))
		{
			UE_LOG(LogUnrealRsNav, Error, TEXT("navarea: '%s' is defined twice, or too many areas"), *Name);
			return false;
		}
		UClass* Class = AreaPool()[NavAreas.Num()];
		UConformanceNavArea* Area = CastChecked<UConformanceNavArea>(Class->GetDefaultObject());
		double Cost = 1.0, Entering = 0.0, Flags = 1.0;
		for (int32 i = 2; i < Tokens.Num(); ++i)
		{
			FString Key, Value;
			double V;
			if (!Tokens[i].Split(TEXT("="), &Key, &Value) || !NavParseNumber(Value, V))
			{
				return false;
			}
			if (Key == TEXT("DefaultCost")) { Cost = V; }
			else if (Key == TEXT("FixedAreaEnteringCost")) { Entering = V; }
			else if (Key == TEXT("AreaFlags")) { Flags = V; }
			else
			{
				UE_LOG(LogUnrealRsNav, Error, TEXT("navarea: '%s' is not supported"), *Key);
				return false;
			}
		}
		Area->Configure(float(Cost), float(Entering), uint16(Flags));
		NavAreas.Add(Name, Class);
		LogArea(Name, Class);
		LogArea(TEXT("NavArea_Default"), UNavArea_Default::StaticClass());
		LogArea(TEXT("NavArea_Obstacle"), UNavArea_Obstacle::StaticClass());
		LogArea(TEXT("NavArea_Null"), UNavArea_Null::StaticClass());
		return true;
	}
	// navfilter
	if (NavFilters.Num() >= PoolSize || NavFilters.Contains(Name))
	{
		UE_LOG(LogUnrealRsNav, Error, TEXT("navfilter: '%s' is defined twice, or too many filters"), *Name);
		return false;
	}
	UClass* Class = FilterPool()[NavFilters.Num()];
	UConformanceNavFilter* Filter = CastChecked<UConformanceNavFilter>(Class->GetDefaultObject());
	for (int32 i = 2; i < Tokens.Num(); ++i)
	{
		FString Key, Value;
		if (!Tokens[i].Split(TEXT("="), &Key, &Value))
		{
			return false;
		}
		double V = 0.0;
		if (Key == TEXT("IncludeFlags") || Key == TEXT("ExcludeFlags"))
		{
			if (!NavParseNumber(Value, V))
			{
				return false;
			}
			(Key == TEXT("IncludeFlags") ? Filter->IncludeFlags : Filter->ExcludeFlags).Packed = uint16(V);
			continue;
		}
		FString AreaName = Value, Amount;
		if (Key != TEXT("exclude") && (!Value.Split(TEXT(":"), &AreaName, &Amount) || !NavParseNumber(Amount, V)))
		{
			UE_LOG(LogUnrealRsNav, Error, TEXT("navfilter: '%s' needs <Area>:<number>"), *Key);
			return false;
		}
		UClass* Area = FindNavArea(AreaName);
		if (!Area)
		{
			return false;
		}
		if (Key == TEXT("exclude")) { Filter->Exclude(Area); }
		else if (Key == TEXT("cost")) { Filter->TravelCost(Area, float(V)); }
		else if (Key == TEXT("entering")) { Filter->EnteringCost(Area, float(V)); }
		else
		{
			UE_LOG(LogUnrealRsNav, Error, TEXT("navfilter: '%s' is not supported"), *Key);
			return false;
		}
	}
	NavFilters.Add(Name, Class);
	UE_LOG(LogUnrealRsNav, Display, TEXT("filter %s (%s): %d area overrides, include %d exclude %d"), *Name,
		*Class->GetName(), Filter->Areas.Num(), int32(Filter->IncludeFlags.Packed), int32(Filter->ExcludeFlags.Packed));
	return true;
}

bool ASceneRecorder::ApplyNavShape(UPrimitiveComponent* Shape, const TArray<TPair<FString, FString>>& Props)
{
	UShapeComponent* ShapeComp = Cast<UShapeComponent>(Shape);
	if (!ShapeComp)
	{
		UE_LOG(LogUnrealRsNav, Error, TEXT("bDynamicObstacle: needs a box, capsule or sphere"));
		return false;
	}
	for (const TPair<FString, FString>& Prop : Props)
	{
		if (Prop.Key == TEXT("bDynamicObstacle"))
		{
			if (Prop.Value != TEXT("true") && Prop.Value != TEXT("false"))
			{
				return false;
			}
			ShapeComp->bDynamicObstacle = Prop.Value == TEXT("true");
		}
		else
		{
			UClass* Area = FindNavArea(Prop.Value);
			if (!Area)
			{
				return false;
			}
			ShapeComp->SetAreaClassOverride(Area);
		}
	}
	const UClass* Desired = ShapeComp->GetDesiredAreaClass();
	UE_LOG(LogUnrealRsNav, Display, TEXT("shape %s: bDynamicObstacle %d, area %s"), *ShapeComp->GetOwner()->GetName(),
		int32(ShapeComp->bDynamicObstacle), Desired ? *Desired->GetName() : TEXT("none"));
	return true;
}

bool ASceneRecorder::SpawnNavActor(const FString& Class, const FString& Name, const TArray<FString>& Tokens)
{
	FVector Location = FVector::ZeroVector, Rotation = FVector::ZeroVector, Box = FVector::ZeroVector;
	FVector Left(0, -50, 0), Right(0, 50, 0);
	bool bBox = false;
	UClass* Area = nullptr;
	double SnapRadius = -1.0;
	ENavLinkDirection::Type Direction = ENavLinkDirection::BothWays;
	const bool bLink = Class == TEXT("NavLinkProxy");
	for (int32 i = 3; i < Tokens.Num(); ++i)
	{
		FString Key, Value;
		if (!Tokens[i].Split(TEXT("="), &Key, &Value))
		{
			return false;
		}
		bool bOk = true;
		if (Key == TEXT("loc")) { bOk = NavParseVector(Value, Location); }
		else if (Key == TEXT("rot")) { bOk = NavParseVector(Value, Rotation); }
		else if (Key == TEXT("box") && !bLink) { bOk = bBox = NavParseVector(Value, Box); }
		else if (Key == TEXT("AreaClass")) { Area = FindNavArea(Value); bOk = Area != nullptr; }
		else if (Key == TEXT("left") && bLink) { bOk = NavParseVector(Value, Left); }
		else if (Key == TEXT("right") && bLink) { bOk = NavParseVector(Value, Right); }
		else if (Key == TEXT("SnapRadius") && bLink) { bOk = NavParseNumber(Value, SnapRadius); }
		else if (Key == TEXT("direction") && bLink)
		{
			if (Value == TEXT("both")) { Direction = ENavLinkDirection::BothWays; }
			else if (Value == TEXT("lefttoright")) { Direction = ENavLinkDirection::LeftToRight; }
			else if (Value == TEXT("righttoleft")) { Direction = ENavLinkDirection::RightToLeft; }
			else { bOk = false; }
		}
		else
		{
			UE_LOG(LogUnrealRsNav, Error, TEXT("spawn %s: '%s' is not supported"), *Class, *Key);
			return false;
		}
		if (!bOk)
		{
			UE_LOG(LogUnrealRsNav, Error, TEXT("spawn %s: bad '%s'"), *Class, *Tokens[i]);
			return false;
		}
	}
	const FTransform Transform(FRotator(Rotation.X, Rotation.Y, Rotation.Z), Location);
	FActorSpawnParameters Params;
	Params.Name = FName(*Name);
	Params.SpawnCollisionHandlingOverride = ESpawnActorCollisionHandlingMethod::AlwaysSpawn;
	Params.bDeferConstruction = true;
	AActor* Actor = nullptr;
	if (bLink)
	{
		ANavLinkProxy* Proxy = GetWorld()->SpawnActor<ANavLinkProxy>(ANavLinkProxy::StaticClass(), Transform, Params);
		if (!Proxy)
		{
			return false;
		}
		if (Proxy->PointLinks.Num() == 0)
		{
			Proxy->PointLinks.AddDefaulted();
		}
		FNavigationLink& Link = Proxy->PointLinks[0];
		Link.Left = Left;
		Link.Right = Right;
		Link.Direction = Direction;
		if (SnapRadius > 0.0)
		{
			Link.SnapRadius = float(SnapRadius);
		}
		if (Area)
		{
			Link.SetAreaClass(Area);
		}
		Proxy->FinishSpawning(Transform);
		UE_LOG(LogUnrealRsNav, Display, TEXT("link %s: %d point links, left %s right %s direction %d SnapRadius %g SnapHeight %g bUseSnapHeight %d LeftProjectHeight %g MaxFallDownLength %g area %s, %d segment links, smart link relevant %d"),
			*Name, Proxy->PointLinks.Num(), *Link.Left.ToString(), *Link.Right.ToString(), int32(Link.Direction),
			Link.SnapRadius, Link.SnapHeight, int32(Link.bUseSnapHeight), Link.LeftProjectHeight, Link.MaxFallDownLength,
			Link.GetAreaClass() ? *Link.GetAreaClass()->GetName() : TEXT("none"), Proxy->SegmentLinks.Num(),
			int32(Proxy->bSmartLinkIsRelevant));
		Actor = Proxy;
	}
	else
	{
		if (!bBox || !Area)
		{
			UE_LOG(LogUnrealRsNav, Error, TEXT("spawn NavModifierVolume: needs box= and AreaClass="));
			return false;
		}
		// A volume's brush cannot be built at runtime (and ANavModifierVolume
		// takes its shape from the brush), so the volume is an actor with a stock
		// UNavModifierComponent, whose FailsafeExtent is its box when the actor
		// has no collision: the same area over the same box.
		AActor* Volume = GetWorld()->SpawnActor<AActor>(AActor::StaticClass(), Transform, Params);
		if (!Volume)
		{
			return false;
		}
		USceneComponent* Root = NewObject<USceneComponent>(Volume, TEXT("Root"));
		Volume->SetRootComponent(Root);
		UNavModifierComponent* Modifier = NewObject<UNavModifierComponent>(Volume, TEXT("NavModifier"));
		Modifier->FailsafeExtent = Box;
		Modifier->SetAreaClass(Area);
		Volume->AddInstanceComponent(Modifier);
		Volume->FinishSpawning(Transform);
		Root->RegisterComponent();
		Volume->SetActorTransform(Transform);
		Modifier->RegisterComponent();
		Modifier->CalcAndCacheBounds();
		UE_LOG(LogUnrealRsNav, Display, TEXT("modifier %s: area %s, bounds %s, bIncludeAgentHeight %d"), *Name,
			*Area->GetName(), *Modifier->GetNavigationBounds().ToString(), int32(Modifier->bIncludeAgentHeight));
		Actor = Volume;
	}
	UNavigationSystemV1::UpdateActorInNavOctree(*Actor);
	Actors.Emplace(Name, Actor);
	return true;
}

FString ASceneRecorder::NavPolySuffix(const ARecastNavMesh* NavMesh, uint64 PolyRef) const
{
	const UClass* Area = NavMesh->GetAreaClass(int32(NavMesh->GetPolyAreaID(PolyRef)));
	if (!Area || Area == UNavArea_Default::StaticClass())
	{
		return FString();
	}
	for (const TPair<FString, UClass*>& Pair : NavAreas)
	{
		if (Pair.Value == Area)
		{
			return TEXT(" area ") + Pair.Key;
		}
	}
	return TEXT(" area ") + Area->GetName();
}

void ASceneRecorder::DumpNavLinks(const ARecastNavMesh* NavMesh, TArray<FString>& Out) const
{
	const int32 Count = NavMesh->GetNavMeshTilesCount();
	for (int32 TileIndex = 0; TileIndex < Count; ++TileIndex)
	{
		TArray<FNavPoly> Links;
		if (!NavMesh->GetNavLinksInTile(TileIndex, Links, false))
		{
			continue;
		}
		for (const FNavPoly& Link : Links)
		{
			FVector A, B;
			if (NavMesh->GetLinkEndPoints(Link.Ref, A, B))
			{
				Out.Add(FString::Printf(TEXT("link %s,%s,%s %s,%s,%s%s"), *NavNum(A.X), *NavNum(A.Y), *NavNum(A.Z),
					*NavNum(B.X), *NavNum(B.Y), *NavNum(B.Z), *NavPolySuffix(NavMesh, Link.Ref)));
			}
		}
	}
}
