#!/bin/sh
# Checks a whole level: plays <map> in Unreal for <frames> frames recording every
# actor the exporter writes, runs the export for as long in unrealrs, and compares.
#
#   conformance/unreal/export/level_check.sh /Engine/Maps/Templates/VR-Basic 180 <workdir>
#
# Extra lines for the scene (inputs, spawns) can follow the export in $EXTRA.
set -eu
MAP=$1
FRAMES=$2
WORK=$3
HERE=$(cd "$(dirname "$0")/.." && pwd -P)
mkdir -p "$WORK"
NAME=$(basename "$MAP")
printf 'export\n%s\nrun %s\n' "${EXTRA:-}" "$FRAMES" >"$WORK/$NAME.scene.ues"
UNREALRS_MAP="$MAP" UNREALRS_EXPORT="$WORK/$NAME.exported.ues" \
	"$HERE/record.sh" "$WORK/$NAME.scene.ues" "$WORK/$NAME.ue.jsonl"
{ cat "$WORK/$NAME.exported.ues"; printf '%s\nrun %s\n' "${EXTRA:-}" "$FRAMES"; } >"$WORK/$NAME.check.ues"
cargo run -q --release -p unrealrs-cli -- run "$WORK/$NAME.check.ues" --frames "$WORK/$NAME.rs.jsonl" >/dev/null
IGNORE=$(sed -n 's/^spawn PlayerStart \([^ ]*\).*/\1/p' "$WORK/$NAME.exported.ues" | paste -sd, -)
cargo run -q --release -p unrealrs-cli -- compare "$WORK/$NAME.rs.jsonl" "$WORK/$NAME.ue.jsonl" 0.01 \
	${IGNORE:+--ignore "$IGNORE"}
