#!/bin/sh
# Records an unrealrs scene script in real Unreal Engine, headless, in the JSONL
# format `unrealrs compare` reads.
#
#   conformance/unreal/record.sh <scene.ues> <out.jsonl>
#
# UE_ROOT defaults to /Volumes/Lexar/Applications/UE_5.8. The project is built
# first if needed (needs Xcode selected with xcode-select). Set UNREALRS_NO_BUILD=1
# to skip the build step. Set UNREALRS_EXPORT=<out.ues> for the scene's `export` command,
# and UNREALRS_MAP=<map> to replay the scene in that map (such as
# /Engine/Maps/Templates/VR-Basic) instead of the project's default one.
set -eu

if [ $# -ne 2 ]; then
	echo "usage: $0 <scene.ues> <out.jsonl>" >&2
	exit 2
fi
# Physical paths (pwd -P): the build tool can corrupt its cache if it sees the same
# project under two paths, such as through a symlinked home folder.
abs() { (cd "$(dirname "$1")" && printf '%s/%s\n' "$(pwd -P)" "$(basename "$1")"); }
SCENE=$(abs "$1")
OUT=$(abs "$2")

UE_ROOT=${UE_ROOT:-/Volumes/Lexar/Applications/UE_5.8}
HERE=$(cd "$(dirname "$0")" && pwd -P)
PROJECT="$HERE/UnrealRsConformance/UnrealRsConformance.uproject"
LOG="${OUT%.jsonl}.log"

if [ "${UNREALRS_NO_BUILD:-0}" != 1 ]; then
	"$UE_ROOT/Engine/Build/BatchFiles/Mac/Build.sh" UnrealRsConformanceEditor Mac Development \
		-Project="$PROJECT" -WaitMutex >"$LOG.build" 2>&1 || {
		tail -30 "$LOG.build" >&2
		echo "build failed; full log in $LOG.build" >&2
		exit 1
	}
fi

rm -f "$OUT"
# `gamemode GameMode` replays the scene under AConformanceMatchGameMode, an AGameMode with match flow.
GAME=/Script/UnrealRsConformance.ConformanceGameMode
if grep -Eq '^gamemode GameMode( |$)' "$SCENE"; then
	GAME=/Script/UnrealRsConformance.ConformanceMatchGameMode
	UNREALRS_MAP=${UNREALRS_MAP:-/Engine/Maps/Entry}
fi
# -benchmark -fps=60 gives every frame the script's fixed 1/60 s step.
"$UE_ROOT/Engine/Binaries/Mac/UnrealEditor-Cmd" "$PROJECT" \
	${UNREALRS_MAP:+"$UNREALRS_MAP?game=$GAME"} -game -nullrhi -nosound -unattended -nosplash \
	-benchmark -fps=60 -deterministic -stdout -FullStdOutLogOutput \
	-UnrealRsScene="$SCENE" -UnrealRsOut="$OUT" ${UNREALRS_EXPORT:+-UnrealRsExport="$UNREALRS_EXPORT"} \
	>"$LOG" 2>&1 || true

grep 'LogUnrealRs' "$LOG" >&2 || true
if [ ! -s "$OUT" ]; then
	echo "no recording written; see $LOG" >&2
	exit 1
fi
