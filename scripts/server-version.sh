#!/usr/bin/env bash
# aitvarasd's version for a build from this checkout that isn't a release
# (D32), from the same release tags and commit count as the Mac app's
# (scripts/mac-version.sh, which also explains the choice of tag):
#
#   HEAD on tag v1.2.3            → 1.2.3
#   7 commits after v1.2.3        → 1.2.3+7
#
# The server compares versions as Semantic Versioning, which has no fourth
# number, so the count is build metadata. The `semver` crate sorts 1.2.3+7
# above 1.2.3 and below 1.2.4: such a build is never offered the release it
# builds on, and takes the next one.
#
# Fails, printing nothing on stdout, without a release tag in the history.
set -euo pipefail
out=$("$(dirname "$0")/mac-version.sh")
read -r release build <<< "$out"
if [ "$build" = "$release" ]; then
    echo "$release"
else
    echo "$release+${build##*.}"
fi
