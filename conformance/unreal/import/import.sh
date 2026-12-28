#!/bin/sh
# Imports model files with Unreal's own importers, headless, and writes what it
# made (each static mesh's triangles in Unreal units and its materials) as JSON lines.
#
#   conformance/unreal/import/import.sh <out.jsonl> <file>...
#
# UE_ROOT defaults to /Volumes/Lexar/Applications/UE_5.8. A content-only project,
# so there is nothing to build.
set -eu
if [ $# -lt 2 ]; then
	echo "usage: $0 <out.jsonl> <file>..." >&2
	exit 2
fi
abs() { (cd "$(dirname "$1")" && printf '%s/%s\n' "$(pwd -P)" "$(basename "$1")"); }
OUT=$(abs "$1"); shift
FILES=""
for f in "$@"; do FILES="$FILES$(abs "$f");"; done
UE_ROOT=${UE_ROOT:-/Volumes/Lexar/Applications/UE_5.8}
HERE=$(cd "$(dirname "$0")" && pwd -P)
rm -f "$OUT"
UNREALRS_IMPORT="$FILES" UNREALRS_IMPORT_OUT="$OUT" \
	"$UE_ROOT/Engine/Binaries/Mac/UnrealEditor-Cmd" "$HERE/UnrealRsImport.uproject" \
	-run=pythonscript -script="$HERE/dump_import.py" -unattended -nosplash -nullrhi -stdout \
	>"${OUT%.jsonl}.log" 2>&1 || true
grep -E 'Error|LogPython' "${OUT%.jsonl}.log" | grep -v '^.*Display: ' | tail -20 >&2 || true
[ -s "$OUT" ] || { echo "nothing written; see ${OUT%.jsonl}.log" >&2; exit 1; }
