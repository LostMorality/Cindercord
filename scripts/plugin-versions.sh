#!/usr/bin/env bash
# Lists the plugins changed here since their version last changed. An installed
# plugin only updates to a newer version, so such a change reaches nobody.
# Sunbird's own commits don't count, since their versions are raised there.
set -euo pipefail
# The first commit here that isn't Sunbird's.
first=33ec9b21
cd "$(dirname "$0")/.."

if [ "$(git rev-parse --is-shallow-repository)" = true ]; then
   echo "plugin versions need the full history" >&2
   exit 2
fi

stale=0
for source in plugins/*/src/lib.rs; do
   plugin=${source%/src/lib.rs}
   raised=$(git log -1 --first-parent --diff-merges=first-parent --no-patch --format=%H \
      -G'^ *version: *"' -- "$source")
   [ -n "$raised" ] || continue
   changes=$(git rev-list --count --first-parent --no-merges HEAD "^$raised" "^$first^" -- "$plugin/src")
   if [ "$changes" -gt 0 ]; then
      echo "${plugin#plugins/}: $changes changes since its version was raised"
      stale=1
   fi
done
exit "$stale"
