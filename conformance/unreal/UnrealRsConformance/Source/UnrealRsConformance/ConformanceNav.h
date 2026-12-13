#pragma once

#include "CoreMinimal.h"
#include "NavAreas/NavArea.h"
#include "NavFilters/NavigationQueryFilter.h"
#include "ConformanceNav.generated.h"

/**
 * Navigation area classes a scene defines with `navarea <Name> ...` are taken from
 * this pool, in order, and set up on their class defaults (before the navmesh
 * exists, which reads them when it is made). UHT needs each class declared, so
 * there is a fixed number of them.
 */
UCLASS(Abstract)
class UConformanceNavArea : public UNavArea
{
	GENERATED_BODY()

public:
	/** Sets the protected entering cost and area flags. */
	void Configure(float InDefaultCost, float InEnteringCost, uint16 InAreaFlags)
	{
		DefaultCost = InDefaultCost;
		FixedAreaEnteringCost = InEnteringCost;
		AreaFlags = InAreaFlags;
	}
	float GetEnteringCost() const { return FixedAreaEnteringCost; }
};

UCLASS() class UConformanceNavArea0 : public UConformanceNavArea { GENERATED_BODY() };
UCLASS() class UConformanceNavArea1 : public UConformanceNavArea { GENERATED_BODY() };
UCLASS() class UConformanceNavArea2 : public UConformanceNavArea { GENERATED_BODY() };
UCLASS() class UConformanceNavArea3 : public UConformanceNavArea { GENERATED_BODY() };
UCLASS() class UConformanceNavArea4 : public UConformanceNavArea { GENERATED_BODY() };
UCLASS() class UConformanceNavArea5 : public UConformanceNavArea { GENERATED_BODY() };

/** Query filters a scene defines with `navfilter <Name> ...`, likewise from a pool. */
UCLASS(Abstract)
class UConformanceNavFilter : public UNavigationQueryFilter
{
	GENERATED_BODY()

public:
	/** The protected overrides, for the recorder. */
	void Exclude(TSubclassOf<UNavArea> Area) { AddExcludedArea(Area); }
	void TravelCost(TSubclassOf<UNavArea> Area, float Cost) { AddTravelCostOverride(Area, Cost); }
	void EnteringCost(TSubclassOf<UNavArea> Area, float Cost) { AddEnteringCostOverride(Area, Cost); }
};

UCLASS() class UConformanceNavFilter0 : public UConformanceNavFilter { GENERATED_BODY() };
UCLASS() class UConformanceNavFilter1 : public UConformanceNavFilter { GENERATED_BODY() };
UCLASS() class UConformanceNavFilter2 : public UConformanceNavFilter { GENERATED_BODY() };
UCLASS() class UConformanceNavFilter3 : public UConformanceNavFilter { GENERATED_BODY() };
UCLASS() class UConformanceNavFilter4 : public UConformanceNavFilter { GENERATED_BODY() };
UCLASS() class UConformanceNavFilter5 : public UConformanceNavFilter { GENERATED_BODY() };
