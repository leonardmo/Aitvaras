#!/usr/bin/env bash
# Puts one platform's files on the tag's GitHub Release, and publishes the
# release only once every platform's files are there (#369). Every Mac, phone
# and server reads its update feed from the latest release, so a release that
# lacks one of them must never become latest.
#
#   TAG=v1.2.3 COMMIT=<sha> REPOSITORY=<owner/name> GH_TOKEN=… \
#       scripts/publish-release.sh <file>...
#
# mac-release.yml, android-release.yml and server-release.yml run this. The first one makes
# a draft, which nobody else sees; whichever finds the release complete after
# its own upload publishes it. If one platform fails or is skipped, the
# release stays a draft: rerun the failed jobs and that run publishes it.
#
# The jobs must not run at the same time (GitHub allows two drafts for
# one tag), so all are in the concurrency group `publish-release-<tag>`.
#
# A draft this script made names its commit. Any other draft for the tag
# (made by hand, or left over from a tag that was moved) fails the job: it
# would swallow the files or mix two builds. Delete it and rerun.
#
# A rerun replaces everything its platform uploaded before: the old files are
# removed first. A manifest or feed from an earlier build must not stay next
# to new archives: its checksums or signature don't match them, and no
# device could install that release (#392).
#
#   TAG=v1.2.3 REPOSITORY=… scripts/publish-release.sh --image-tags
#
# Prints the tags the container image gets, one per line: the version, and
# "latest" unless a higher version is tagged. Published releases don't
# decide that: an image can be out while its release is still a draft, and
# servers that pulled it must not get an older one after it. Fails when the
# tag's release is public: its image isn't replaced either.
set -euo pipefail

die() { echo "::error::$1" >&2; exit 1; }

number='(0|[1-9][0-9]{0,8})'
release_tag="^v$number\.$number\.$number\$"
[[ "${TAG:?}" =~ $release_tag ]] || die "not a release tag: $TAG"
version=${TAG#v}
version_tag=${TAG//./\\.} # as a regular expression
: "${REPOSITORY:?}"

# All releases as "<id> <draft> <tag>". Drafts are listed only for a token
# that may write.
releases() {
    gh api --paginate "repos/$REPOSITORY/releases?per_page=100" \
        --jq '.[] | "\(.id) \(.draft) \(.tag_name)"'
}

# Whether none of the tags on stdin, one per line, is a higher release.
is_highest() {
    local highest
    highest=$({ echo "$version"; sed -nE "/$release_tag/s/^v//p"; } \
        | sort -t. -k1,1n -k2,2n -k3,3n | tail -n 1)
    [ "$highest" = "$version" ]
}

published="$TAG is already published. A published release isn't changed: devices may be installing it."

if [ "${1:-}" = --image-tags ]; then
    all=$(releases) || die "can't list the releases"
    if grep -q "^[0-9]* false $version_tag\$" <<< "$all"; then die "$published"; fi
    tags=$(gh api --paginate "repos/$REPOSITORY/git/matching-refs/tags/v" --jq '.[].ref | ltrimstr("refs/tags/")') \
        || die "can't list the tags"
    echo "$version"
    if is_highest <<< "$tags"; then echo latest; fi
    exit 0
fi

[ $# -gt 0 ] || die "no files to upload"
[[ "${COMMIT:?}" =~ ^[0-9a-f]{40}$ ]] || die "COMMIT isn't a full commit id"
for file in "$@"; do
    [ -s "$file" ] || die "$file is missing or empty"
done
marker="<!-- release-commit: $COMMIT -->"

# A rerun of an old run after the tag moved would publish old files under it.
tagged=$(gh api "repos/$REPOSITORY/commits/tags/$TAG" --jq .sha) || die "can't read tag $TAG"
[ "$tagged" = "$COMMIT" ] || die "tag $TAG is at $tagged now, not at $COMMIT, which this run built"

all=$(releases) || die "can't list the releases"
mine=$(awk -v tag="$TAG" '$3 == tag' <<< "$all")
case $(grep -c . <<< "$mine" || true) in
    0)
        notes="What changed: https://github.com/$REPOSITORY/blob/$TAG/CHANGELOG.md

$marker"
        id=$(gh api --method POST "repos/$REPOSITORY/releases" -f tag_name="$TAG" -f name="$TAG" \
            -f body="$notes" -F draft=true --jq .id) || die "can't create the draft"
        ;;
    1)
        read -r id draft _ <<< "$mine"
        [ "$draft" = true ] || die "$published"
        body=$(gh api "repos/$REPOSITORY/releases/$id" --jq .body) || die "can't read the draft"
        [[ "$body" == *"$marker"* ]] || die "there is a draft release for $TAG that these workflows didn't make from $COMMIT. Delete the draft and rerun."
        ;;
    *) die "there is more than one release for $TAG. Delete the drafts and rerun every job of every release workflow." ;;
esac

# Whose file it is: the server's, the Android app's, or the Mac app's (everything else).
platform() { case $1 in aitvarasd*) echo server ;; *-android-arm64.apk | aitvaras-android-*) echo android ;; *) echo mac ;; esac; }
uploading=$(for file in "$@"; do platform "$(basename "$file")"; done)
old=$(gh api --paginate "repos/$REPOSITORY/releases/$id/assets?per_page=100" \
    --jq '.[] | "\(.id) \(.name)"') || die "can't list the draft's files"
while read -r asset name; do
    if [ -z "$asset" ] || ! grep -qx "$(platform "$name")" <<< "$uploading"; then continue; fi
    gh api --method DELETE "repos/$REPOSITORY/releases/assets/$asset" --silent \
        || die "can't remove $name of an earlier run from the draft"
done <<< "$old"

gh release upload "$TAG" --repo "$REPOSITORY" --clobber "$@"

assets=$(gh api --paginate "repos/$REPOSITORY/releases/$id/assets?per_page=100" \
    --jq '.[] | select(.state == "uploaded") | .name') || die "can't list the release's files"
for file in "$@"; do
    grep -qxF -- "$(basename "$file")" <<< "$assets" || die "$(basename "$file") didn't reach the draft"
done

# What a complete release holds, as extended regular expressions. A new
# release file that devices need goes here.
v=${version//./\\.}
missing=()
for name in \
    "Aitvaras-(Next-)?$v-macos-arm64\.zip" \
    "aitvaras-mac-appcast\.xml" \
    "Aitvaras-$v-android-arm64\.apk" \
    "aitvaras-android-update\.json" \
    "aitvaras-android-update\.json\.sig" \
    "aitvarasd-$v-linux-x86_64\.tar\.gz" \
    "aitvarasd-$v-linux-aarch64\.tar\.gz" \
    "aitvarasd_${v}_amd64\.deb" \
    "aitvarasd_${v}_arm64\.deb" \
    "aitvarasd-update\.json" \
    "aitvarasd-update\.json\.sig"; do
    grep -qxE -- "$name" <<< "$assets" || missing+=("${name//\\/}")
done
if [ "${#missing[@]}" -gt 0 ]; then
    echo "::notice::$TAG stays a draft until these are uploaded too: ${missing[*]}"
    exit 0
fi

# "Latest" unless a higher version is already public.
all=$(releases) || die "can't list the releases"
latest=false
if awk '$2 == "false" { print $3 }' <<< "$all" | is_highest; then latest=true; fi
gh api --method PATCH "repos/$REPOSITORY/releases/$id" -F draft=false -f make_latest="$latest" --silent
echo "::notice::$TAG is complete and published (latest: $latest)."
