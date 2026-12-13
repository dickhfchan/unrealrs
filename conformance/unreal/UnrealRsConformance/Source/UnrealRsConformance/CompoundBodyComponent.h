#pragma once

#include "CoreMinimal.h"
#include "Components/PrimitiveComponent.h"
#include "CompoundBodyComponent.generated.h"

class UBodySetup;

/**
 * A primitive component whose collision is a body setup of several simple
 * shapes (boxes, spheres, capsules, convex hulls), as a static mesh's simple
 * collision is: one body, whose mass, centre of mass and inertia Unreal works
 * out from all its shapes. The recorder makes one for `spawn Actor <Name>
 * physics=true` with no shape of its own; each blocking `add` on it becomes one
 * of its shapes.
 */
UCLASS()
class UCompoundBodyComponent : public UPrimitiveComponent
{
	GENERATED_BODY()

public:
	UCompoundBodyComponent();

	virtual UBodySetup* GetBodySetup() override;
	virtual FBoxSphereBounds CalcBounds(const FTransform& LocalToWorld) const override;

	/** The body setup the shapes go in, made on first use. */
	UBodySetup* Setup();

	/** Cooks the shapes and rebuilds the body from them. */
	void Rebuild();

private:
	UPROPERTY(Transient)
	TObjectPtr<UBodySetup> CompoundSetup;
};
