using UnrealBuildTool;

public class UnrealRsConformance : ModuleRules
{
	public UnrealRsConformance(ReadOnlyTargetRules Target) : base(Target)
	{
		PCHUsage = PCHUsageMode.UseExplicitOrSharedPCHs;
		PublicDependencyModuleNames.AddRange(new string[] { "Core", "CoreUObject", "Engine", "PhysicsCore", "NavigationSystem", "AIModule", "GameplayTasks", "ProceduralMeshComponent", "GameplayTags", "GameplayAbilities" });
	}
}
