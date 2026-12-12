#!/bin/sh
# Checks the level exporter end to end: records <scene.ues> (which builds a level
# and runs `export`) in Unreal, runs the exported scene plus the lines after
# `export` in unrealrs, and compares the two.
#
#   conformance/unreal/export/check.sh conformance/unreal/export/meshes.ues <workdir>
set -eu
SCENE=$1
WORK=$2
HERE=$(cd "$(dirname "$0")/.." && pwd -P)
mkdir -p "$WORK"
NAME=$(basename "$SCENE" .ues)
UNREALRS_EXPORT="$WORK/$NAME.exported.ues" "$HERE/record.sh" "$SCENE" "$WORK/$NAME.ue.jsonl"
{ cat "$WORK/$NAME.exported.ues"; sed -n '/^export/,$p' "$SCENE" | sed 1d; } >"$WORK/$NAME.check.ues"
cargo run -q --release -p unrealrs-cli -- run "$WORK/$NAME.check.ues" --frames "$WORK/$NAME.rs.jsonl" >/dev/null
# The recorder does not place PlayerStarts, so leave the map's out of the comparison.
IGNORE=$(sed -n 's/^spawn PlayerStart \([^ ]*\).*/\1/p' "$WORK/$NAME.exported.ues" | paste -sd, -)
cargo run -q --release -p unrealrs-cli -- compare "$WORK/$NAME.rs.jsonl" "$WORK/$NAME.ue.jsonl" 0.01 \
	${IGNORE:+--ignore "$IGNORE"}
