#pragma once

#include "CoreMinimal.h"
#include "GameFramework/Character.h"
#include "GenericTeamAgentInterface.h"
#include "ConformanceTeam.generated.h"

/**
 * A stock ACharacter that is also an IGenericTeamAgentInterface with a fixed team
 * (`spawn Pawn ... team=<id>`), as a game's character class with a team would be.
 */
UCLASS()
class AConformanceTeamCharacter : public ACharacter, public IGenericTeamAgentInterface
{
	GENERATED_BODY()

public:
	virtual void SetGenericTeamId(const FGenericTeamId& NewTeamID) override { Team = NewTeamID; }
	virtual FGenericTeamId GetGenericTeamId() const override { return Team; }

private:
	FGenericTeamId Team;
};
