#!/usr/bin/env bash
# The Mac app's version for a build from this checkout, derived from the
# release tags (D32): prints "<marketing version> <build version>".
#
#   HEAD on tag v1.2.3            → 1.2.3 1.2.3
#   7 commits after v1.2.3        → 1.2.3 1.2.3.7
#
# The base is the highest vX.Y.Z tag in HEAD's history (not the nearest:
# HEAD may contain v0.2.0 and, closer, a merged v0.1.5). Sparkle compares
# the build version (CFBundleVersion) part by part, and a version with one
# more number sorts above the one without it, so 1.2.3.7 sorts above the
# release it builds on and below the next one, 1.2.4. A release whose code
# HEAD already has can't replace such a build, and the next release still
# can. The marketing version stays the tag's three numbers: the core's
# update card reads it as `major.minor.patch` and compares it with the
# offered release (core/crates/aitvaras-viewmodels/src/app_update.rs), so
# 1.2.4 is newer and 1.2.3 isn't.
#
#   --check-origin   the tag must exist on origin as it is here. For builds
#                    with the update key: a tag made only locally (say, to
#                    try a release) would make the build look newer than
#                    the real release of that number.
#
# Fails, printing nothing on stdout, when HEAD has no release tag in its
# history (a shallow clone: git fetch --tags).
set -euo pipefail
check_origin=
for arg in "$@"; do
    case $arg in
        --check-origin) check_origin=1 ;;
        *) echo "usage: $0 [--check-origin]" >&2; exit 2 ;;
    esac
done

number='(0|[1-9][0-9]{0,8})'
tag=$(git tag --merged HEAD --list 'v*' \
    | grep -E "^v$number\.$number\.$number\$" \
    | sed 's/^v//' | sort -t. -k1,1n -k2,2n -k3,3n | tail -n 1 || true)
if [ -z "$tag" ]; then
    echo "No release tag (vX.Y.Z) in this checkout's history, so its version is unknown (git fetch --tags)." >&2
    exit 1
fi
if [ -n "$check_origin" ]; then
    here=$(git rev-parse --verify --quiet "refs/tags/v$tag") || here=
    there=$(git ls-remote --tags origin "refs/tags/v$tag" | awk '$2 == "refs/tags/v'"$tag"'" {print $1}') \
        || { echo "Can't reach origin to check tag v$tag." >&2; exit 1; }
    if [ -z "$there" ] || [ "$there" != "$here" ]; then
        echo "Tag v$tag isn't on origin as it is here: push it, or delete the local tag (git tag -d v$tag)." >&2
        exit 1
    fi
fi
count=$(git rev-list --count "v$tag..HEAD")
if [ "$count" -eq 0 ]; then
    echo "$tag $tag"
else
    echo "$tag $tag.$count"
fi
