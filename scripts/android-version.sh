#!/usr/bin/env bash
# The Android app's version (D32): prints "<versionName> <versionCode>".
#
#   scripts/android-version.sh 1.2.3            a release's, from its tag
#   scripts/android-version.sh [--check-origin] a build from this checkout's,
#                                               as the Mac app's: the last
#                                               release tag plus the commits
#                                               since (scripts/mac-version.sh)
#
# versionName is the release's three numbers. Android itself only compares
# versionCode, a whole number up to 2100000000, and refuses a lower one:
#
#   code = (major * 10000 + minor * 100 + patch) * 10000 + commits since
#
#   1.2.3                      → 102030000
#   1.2.3 and 7 commits        → 102030007
#   1.2.4                      → 102040000
#
# So a build from a checkout is newer than the release it builds on and older
# than the next one. That holds up to version 20.99.99 and 9999 commits after
# a release; beyond, this fails rather than print a number that isn't higher.
set -euo pipefail
commits=0
case ${1:-} in
    "" | --check-origin)
        out=$("$(dirname "$0")/mac-version.sh" "$@")
        read -r version build <<< "$out"
        [ "$build" = "$version" ] || commits=${build##*.}
        ;;
    *) version=$1 ;;
esac
number='(0|[1-9][0-9]?)'
if ! [[ "$version" =~ ^$number\.$number\.$number$ ]] || [ "${version%%.*}" -gt 20 ] || [ "$commits" -gt 9999 ]; then
    echo "::error::no Android version code for $version with $commits commits since (scripts/android-version.sh)" >&2
    exit 1
fi
IFS=. read -r major minor patch <<< "$version"
echo "$version $(((major * 10000 + minor * 100 + patch) * 10000 + commits))"
