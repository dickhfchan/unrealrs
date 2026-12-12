#pragma once

#include "CoreMinimal.h"

class UWorld;

/**
 * Writes the actors of a running Unreal world as an unrealrs scene script
 * (.ues), through Unreal's public API only, so a real level can run in
 * unrealrs without reading .uasset files (see docs/uasset.md).
 *
 * What is exported:
 * - `set kill_z=` and `set gravity_z=` from the world settings;
 * - each `APlayerStart` as `spawn PlayerStart`;
 * - each `ACharacter` as `spawn Pawn ... capsule= collision=block walk=0,0` with its
 *   character movement settings by their Unreal names;
 * - every other actor with colliding primitive components: box, sphere and capsule
 *   components as `box=`, `radius=` and `capsule=`, and static meshes as the
 *   boxes, spheres and capsules of their simple collision (convex pieces as
 *   their bounding boxes, marked approximated). An actor whose collision is
 *   one shape at its root becomes one `spawn`; otherwise a bare `spawn` plus one
 *   `add` per shape. Simulated bodies get `physics=true` with their velocities
 *   and damping when they are one shape.
 * Collision is the response to the Pawn channel: block, overlap or ignore.
 * Anything left out (BSP brushes, landscapes, complex-only meshes, ...) is
 * listed as a comment at the end.
 */
namespace UnrealRsLevelExporter
{
	/**
	 * The scene script for `World`, leaving out the actors in `Skip` and naming
	 * those in `Names` as given (others by their object names).
	 */
	FString Export(UWorld* World, const TSet<const AActor*>& Skip, const TMap<const AActor*, FString>& Names);
}
