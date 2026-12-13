#!/bin/sh
# Exports an Unreal map as an unrealrs scene script, through the conformance
# project's level exporter (LevelExporter.h), headless.
#
#   conformance/unreal/export/export.sh <map> <out.ues>
#
# <map> is a package path the conformance project can load, such as
# /Engine/Maps/Entry or /Game/Maps/MyLevel (copy or migrate a level into
# conformance/unreal/UnrealRsConformance/Content to export it). The map is
# played with the conformance game mode, so its own game mode does not run.
# Static meshes whose collision is their triangles (complex used as simple, or
# no simple collision at all) are written as `tris=` with every collision
# triangle, so the level keeps its real geometry (LevelExporterMesh.cpp).
# UE_ROOT and UNREALRS_NO_BUILD work as in record.sh.
set -eu

if [ $# -ne 2 ]; then
	echo "usage: $0 <map> <out.ues>" >&2
	exit 2
fi
MAP=$1
OUT=$(cd "$(dirname "$2")" && printf '%s/%s\n' "$(pwd -P)" "$(basename "$2")")
UE_ROOT=${UE_ROOT:-/Volumes/Lexar/Applications/UE_5.8}
HERE=$(cd "$(dirname "$0")/.." && pwd -P)
PROJECT="$HERE/UnrealRsConformance/UnrealRsConformance.uproject"
LOG="${OUT%.ues}.log"

if [ "${UNREALRS_NO_BUILD:-0}" != 1 ]; then
	"$UE_ROOT/Engine/Build/BatchFiles/Mac/Build.sh" UnrealRsConformanceEditor Mac Development \
		-Project="$PROJECT" -WaitMutex >"$LOG.build" 2>&1 || {
		tail -30 "$LOG.build" >&2
		echo "build failed; full log in $LOG.build" >&2
		exit 1
	}
fi

rm -f "$OUT"
"$UE_ROOT/Engine/Binaries/Mac/UnrealEditor-Cmd" "$PROJECT" "$MAP?game=/Script/UnrealRsConformance.ConformanceGameMode" \
	-game -nullrhi -nosound -unattended -nosplash -stdout -FullStdOutLogOutput \
	-UnrealRsExport="$OUT" >"$LOG" 2>&1 || true

grep 'LogUnrealRs' "$LOG" >&2 || true
if [ ! -s "$OUT" ]; then
	echo "nothing exported; see $LOG" >&2
	exit 1
fi
