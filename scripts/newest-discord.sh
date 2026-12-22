#!/bin/sh
# Asks Discord's updater for the newest build of each channel and runs
# scripts/check-discord.sh on it, so a build that moves something Cindercord
# hooks shows up before people are on it.
#
#   sh scripts/newest-discord.sh versions
#   sh scripts/newest-discord.sh check <sigscan> [<cache>]
#
# `versions` prints one "<channel> <platform> <version>" line per build.
# `check` scans each build and exits 1 when a locator misses on stable or PTB.
# A miss on Canary is only a warning, since most Canary builds never ship.
# In a workflow it also sets the output `complete` to whether every build was
# scanned, so one that couldn't be is tried again.
# Needs what check-discord.sh needs.
set -eu

mode=${1:?usage: $0 versions | check <sigscan> [<cache>]}
here=$(cd "$(dirname "$0")/.." && pwd)
channels='stable ptb canary'
# Many locators have no arm64 version yet, so an arm64 scan always misses and
# would hide a new miss.
platforms=windows-x86_64
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

manifest() {
   case $2 in
      windows-x86_64) query='platform=win&arch=x64' ;;
      *)
         echo "no updater query for $2" >&2
         return 1
         ;;
   esac
   curl -fsSL --proto =https --retry 3 -o "$work/$1-$2.json" \
      "https://discord.com/api/updates/distributions/phoenix/manifests/latest?channel=$1&$query"
   jq -e '.full | (.host_version | length > 0) and (.url | type == "string") and
      (.package_sha256 | type == "string")' "$work/$1-$2.json" >/dev/null ||
      { echo "$1 $2: Discord's updater answered without a build" >&2; return 1; }
}

version() {
   jq -r '.full.host_version | map(tostring) | join(".")' "$work/$1-$2.json"
}

case $mode in
   versions)
      for channel in $channels; do
         for platform in $platforms; do
            manifest "$channel" "$platform"
            echo "$channel $platform $(version "$channel" "$platform")"
         done
      done
      exit 0
      ;;
   check) ;;
   *)
      echo "unknown mode $mode" >&2
      exit 2
      ;;
esac

sigscan=${2:?usage: $0 check <sigscan> [<cache>]}
cache=${3:-distro}
summary=${GITHUB_STEP_SUMMARY:-/dev/null}
printf '| Channel | Platform | Discord | Missed |\n|---|---|---|---|\n' >>"$summary"
failed=0
complete=true
for channel in $channels; do
   for platform in $platforms; do
      manifest "$channel" "$platform"
      found=$(version "$channel" "$platform")
      url=$(jq -r .full.url "$work/$channel-$platform.json")
      size=$(curl -fsSI --proto =https --retry 3 "$url" | tr -d '\r' |
         awk 'tolower($1) == "content-length:" { size = $2 } END { print size }')
      jq --arg platform "$platform" --arg version "$found" --arg size "$size" \
         '{distros: {($platform): {version: $version, url: .full.url,
            sha256: .full.package_sha256, size: ($size | tonumber)}}}' \
         "$work/$channel-$platform.json" >"$work/pins.json"
      log=$work/log.txt
      status=0
      DISCORD_PINS=$work/pins.json sh "$here/scripts/check-discord.sh" \
         "$platform" "$sigscan" "$cache" >"$log" 2>&1 || status=$?
      # On Canary a miss is expected now and then, so it can't read as an error.
      if [ "$channel" = canary ]; then
         sed 's/^::error::/::warning::/' "$log"
      else
         cat "$log"
      fi
      missed=$(grep -c '^MISS' "$log" || true)
      if [ "$status" = 0 ]; then
         missed=none
      elif [ "$missed" = 0 ]; then
         missed='not checked'
         complete=false
      fi
      echo "| $channel | $platform | $found | $missed |" >>"$summary"
      if [ "$status" != 0 ] && [ "$channel" != canary ]; then
         failed=1
      fi
      rm -f "$cache"/*.distro
   done
done
echo "complete=$complete" >>"${GITHUB_OUTPUT:-/dev/null}"
exit $failed
