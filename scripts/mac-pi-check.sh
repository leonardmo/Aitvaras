#!/usr/bin/env bash
# Fails unless a Mac app holds the pinned Pi (scripts/pi-bundle.sh), signed
# with the hardened runtime and no entitlement at all, and it starts like
# that. scripts/mac-sign-check.sh checks who signed it.
#
# Usage: scripts/mac-pi-check.sh <app>
set -euo pipefail
app=${1:?app}
root=$(cd "$(dirname "$0")/.." && pwd)
folder="$app/Contents/Resources/pi"
fail() { echo "✗ Pi in $app: $*" >&2; exit 1; }

version=$("$root/scripts/pi-bundle.sh" --version)
[ -f "$folder/pi" ] && [ -x "$folder/pi" ] || fail "missing"
grep -Fqx "Pi $version" "$folder/NOTICES.txt" || fail "no notices for $version"
info=$(codesign -dvv "$folder/pi" 2>&1) || fail "not signed"
grep -Eq '^CodeDirectory .*flags=0x[0-9a-f]+\([^)]*runtime' <<< "$info" || fail "no hardened runtime"
[ -z "$(codesign -d --entitlements - --xml "$folder/pi" 2>/dev/null)" ] || fail "it has entitlements"
# An empty home, so nothing of the user's own Pi is read.
home=$(mktemp -d "${TMPDIR:-/tmp}/aitvaras-pi-check.XXXXXX")
trap 'rm -rf "$home"' EXIT
got=$(env -i HOME="$home" PATH=/usr/bin:/bin "$folder/pi" --version 2>&1) || fail "it doesn't start: $got"
[ "$got" = "$version" ] || fail "it reports $got, not $version"
echo "✓ Pi $version: hardened runtime, no entitlement, starts"
