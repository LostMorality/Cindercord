#!/usr/bin/env bash
# Writes the Sunbird version Cindercord is merged up to, which the debug
# commands show. With --check, fails when the file is behind the last merge.
set -euo pipefail
cd "$(dirname "$0")/.."
file=crates/runtime/assets/sunbird.txt

if [ "$(git rev-parse --is-shallow-repository)" = true ]; then
   echo "the Sunbird version needs the full history" >&2
   exit 2
fi

merge=$(git log -1 --first-parent --merges --grep='^Update from Sunbird$' --format=%H)
if [ -z "$merge" ]; then
   echo "no merge from Sunbird found" >&2
   exit 2
fi
base=$(git rev-parse "$merge^2")
version=$(git show "$base:Cargo.toml" | sed -n 's/^version *= *"\([^"]*\)".*/\1/p' | sed -n 1p)
day=$(TZ=UTC git log -1 --date=format-local:%Y%m%d --format=%cd "$base")
line="$version $day-${base:0:8}"

if [ "${1:-}" != --check ]; then
   echo "$line" > "$file"
elif [ "$(tr -d '\r' < "$file")" != "$line" ]; then
   echo "$file is behind, run scripts/sunbird-base.sh: $line" >&2
   exit 1
fi
