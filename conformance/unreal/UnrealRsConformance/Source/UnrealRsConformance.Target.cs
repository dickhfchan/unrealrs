using UnrealBuildTool;

public class UnrealRsConformanceTarget : TargetRules
{
	public UnrealRsConformanceTarget(TargetInfo Target) : base(Target)
	{
		Type = TargetType.Game;
		DefaultBuildSettings = BuildSettingsVersion.Latest;
		IncludeOrderVersion = EngineIncludeOrderVersion.Latest;
		ExtraModuleNames.Add("UnrealRsConformance");
	}
}
