#!/usr/bin/env bash
# Checks that an Android package has the speech engine (D40) and that a phone
# can start it: a program for arm64, unpacked at the installation.
#
#   scripts/android-dictate-check.sh <apk>
set -euo pipefail

apk=${1:?usage: $0 <apk>}
name=lib/arm64-v8a/libaitvaras-dictate.so
die() { echo "✗ $apk: $*" >&2; exit 1; }

work=$(mktemp -d "${TMPDIR:-/tmp}/aitvaras-apk.XXXXXX")
trap 'rm -rf "$work"' EXIT
unzip -q -o "$apk" "$name" -d "$work" 2>/dev/null || die "without the speech engine (make dictate-android)"

# 0x7f ELF, 64 bit; then the machine, 183 for arm64.
head=$(od -An -tx1 -N20 "$work/$name" | tr -d ' \n')
[ "${head:0:10}" = 7f454c4602 ] || die "the speech engine isn't a 64-bit program"
[ "${head:36:4}" = b700 ] || die "the speech engine isn't for arm64"

# Gradle stores libraries uncompressed when they stay inside the package.
unzip -v "$apk" "$name" | awk -v name="$name" '$NF == name { print $2 }' | grep -q '^Defl' \
    || die "the speech engine stays inside the package, where Android can't start it (useLegacyPackaging)"
echo "The speech engine is in $apk"
