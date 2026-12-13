#include "CompoundBodyComponent.h"

#include "PhysicsEngine/BodySetup.h"

UCompoundBodyComponent::UCompoundBodyComponent()
{
	SetMobility(EComponentMobility::Movable);
}

UBodySetup* UCompoundBodyComponent::Setup()
{
	if (!CompoundSetup)
	{
		CompoundSetup = NewObject<UBodySetup>(this, TEXT("CompoundSetup"), RF_Transient);
		CompoundSetup->CollisionTraceFlag = CTF_UseSimpleAsComplex;
		CompoundSetup->bGenerateMirroredCollision = false;
	}
	return CompoundSetup;
}

UBodySetup* UCompoundBodyComponent::GetBodySetup()
{
	return Setup();
}

FBoxSphereBounds UCompoundBodyComponent::CalcBounds(const FTransform& LocalToWorld) const
{
	if (CompoundSetup && CompoundSetup->AggGeom.GetElementCount() > 0)
	{
		return FBoxSphereBounds(CompoundSetup->AggGeom.CalcAABB(LocalToWorld));
	}
	return FBoxSphereBounds(LocalToWorld.GetLocation(), FVector::ZeroVector, 0.0);
}

void UCompoundBodyComponent::Rebuild()
{
	UBodySetup* Body = Setup();
	Body->InvalidatePhysicsData();
	Body->CreatePhysicsMeshes();
	UpdateBounds();
	RecreatePhysicsState();
}
