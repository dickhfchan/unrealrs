#!/bin/sh
# Replays every recorded scene in unrealrs and compares it with its Unreal Engine 5.8.4
# recording in recordings/, against the errors in recordings/baseline.tsv.
#
#   conformance/unreal/check_recordings.sh            check; exit 1 if any scene got worse
#   conformance/unreal/check_recordings.sh --update   write the current errors as the baseline
#
# A scene gets worse when its largest location error grows by more than 0.0001 cm, or more of
# its frames' events differ. Scenes that get better are listed, so the baseline can be updated.
# No Unreal is needed: the recordings are stored (gzipped), so this runs anywhere unrealrs builds.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd -P)
ROOT=$(cd "$HERE/../.." && pwd -P)
REC="$HERE/recordings"
BASE="$REC/baseline.tsv"
UPDATE=0
[ "${1:-}" = "--update" ] && UPDATE=1

cd "$ROOT"
cargo build --release -q -p unrealrs-cli
BIN="$ROOT/target/release/unrealrs"
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT INT TERM

# Prints "<max location error> <differing event frames>" for a scene and its recording.
measure() { # <scene.ues> <recording.jsonl.gz> [ignore list]
	gunzip -c "$2" >"$TMP/ue.jsonl"
	"$BIN" run "$1" --frames "$TMP/rs.jsonl" >/dev/null
	if [ -n "${3:-}" ]; then
		"$BIN" compare "$TMP/rs.jsonl" "$TMP/ue.jsonl" 0.01 --ignore "$3" >"$TMP/out" 2>&1 || true
	else
		"$BIN" compare "$TMP/rs.jsonl" "$TMP/ue.jsonl" 0.01 >"$TMP/out" 2>&1 || true
	fi
	err=$(sed -n 's/^max location error: \([0-9.]*\).*/\1/p' "$TMP/out" | head -1)
	ev=$(sed -n 's/^event frames compared: [0-9]*, differing: \([0-9]*\).*/\1/p' "$TMP/out" | head -1)
	echo "${err:-0} ${ev:-0}"
}

: >"$TMP/now.tsv"
for s in examples/walk.ues examples/lob.ues conformance/unreal/probes/*.ues; do
	name=$(basename "$s" .ues)
	rec="$REC/probes/$name.jsonl.gz"
	[ -f "$rec" ] || { echo "$name: no recording"; continue; }
	ignore=""
	# lob.ues spawns the game framework, which Unreal records under other names.
	[ "$name" = lob ] && ignore="GameModeBase_0,PlayerController_0,Pawn_0"
	printf 'probe/%s\t%s\n' "$name" "$(measure "$s" "$rec" "$ignore" | tr ' ' '\t')" >>"$TMP/now.tsv"
done
for scene in "$REC"/levels/*.ues; do
	name=$(basename "$scene" .ues)
	# Player starts are exported but never recorded by Unreal (see export/level_check.sh).
	ignore=$(sed -n 's/^spawn PlayerStart \([^ ]*\).*/\1/p' "$scene" | paste -sd, -)
	printf 'level/%s\t%s\n' "$name" "$(measure "$scene" "$REC/levels/$name.jsonl.gz" "$ignore" | tr ' ' '\t')" >>"$TMP/now.tsv"
done

if [ "$UPDATE" = 1 ]; then
	{
		printf '# scene\tmax location error (cm)\tdiffering event frames\n'
		cat "$TMP/now.tsv"
	} >"$BASE"
	echo "wrote $(wc -l <"$TMP/now.tsv" | tr -d ' ') scenes to $BASE"
	exit 0
fi

[ -f "$BASE" ] || { echo "no baseline: run with --update first"; exit 1; }
awk -F'\t' '
	FNR == NR { if ($1 !~ /^#/) { berr[$1] = $2; bev[$1] = $3 } next }
	{
		n++
		if (!($1 in berr)) { printf "NEW     %-32s %10.4f cm %4d event frames\n", $1, $2, $3; next }
		seen[$1] = 1
		if ($2 > berr[$1] + 0.0001 || $3 > bev[$1]) {
			worse++
			printf "WORSE   %-32s %10.4f cm (was %.4f), %d event frames (was %d)\n", $1, $2, berr[$1], $3, bev[$1]
		} else if ($2 < berr[$1] - 0.0001 || $3 < bev[$1]) {
			better++
			printf "better  %-32s %10.4f cm (was %.4f), %d event frames (was %d)\n", $1, $2, berr[$1], $3, bev[$1]
		}
	}
	END {
		for (s in berr) if (!(s in seen)) printf "GONE    %s\n", s
		printf "%d scenes: %d worse, %d better\n", n, worse, better
		exit worse > 0
	}' "$BASE" "$TMP/now.tsv"
