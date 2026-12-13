#pragma once

#include "CoreMinimal.h"
#include "NavigationSystem.h"

/**
 * Gives the stock navigation system navigation bounds without a
 * ANavMeshBoundsVolume: a volume's brush cannot be built at runtime, so the scene
 * recorder hands the system the box of a script's `navmesh` command instead,
 * through the system's own (protected) bounds update request. Never instantiated.
 */
class FConformanceNavigationBounds : public UNavigationSystemV1
{
public:
	/** Adds Box as navigable bounds of Nav (as a bounds volume of that size would). */
	static void Add(UNavigationSystemV1& Nav, const FBox& Box);
};
