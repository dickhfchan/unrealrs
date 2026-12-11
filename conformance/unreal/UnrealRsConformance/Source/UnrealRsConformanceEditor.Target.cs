using UnrealBuildTool;

public class UnrealRsConformanceEditorTarget : TargetRules
{
	public UnrealRsConformanceEditorTarget(TargetInfo Target) : base(Target)
	{
		Type = TargetType.Editor;
		DefaultBuildSettings = BuildSettingsVersion.Latest;
		IncludeOrderVersion = EngineIncludeOrderVersion.Latest;
		ExtraModuleNames.Add("UnrealRsConformance");
	}
}
