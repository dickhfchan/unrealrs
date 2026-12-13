#include "ConformanceNavigationSystem.h"

#include "Engine/World.h"

void FConformanceNavigationBounds::Add(UNavigationSystemV1& Nav, const FBox& Box)
{
	FNavigationBoundsUpdateRequest Request;
	Request.NavBounds.UniqueID = 1;
	Request.NavBounds.AreaBox = Box;
	Request.NavBounds.Level = Nav.GetWorld() ? Nav.GetWorld()->PersistentLevel : nullptr;
	Request.UpdateRequest = FNavigationBoundsUpdateRequest::Added;
	// Named through this class, the protected member may be called on any navigation system.
	(Nav.*(&FConformanceNavigationBounds::AddNavigationBoundsUpdateRequest))(Request);
}
