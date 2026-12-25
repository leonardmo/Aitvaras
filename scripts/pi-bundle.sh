#!/usr/bin/env bash
# Unpacks the Pi release Aitvaras ships (#512, docs/features/local-models.md,
# "Shipping and updating"): the official release file, pinned by version and
# SHA-256 in core/crates/aitvaras-agents/pi/release.json. A file with another
# hash is never unpacked, and nothing is left at <folder>.
#
#   scripts/pi-bundle.sh <target> <folder>            fetch if needed, unpack
#   scripts/pi-bundle.sh --cached <target> <folder>   never fetch: without the
#                                                     file, say so and exit 3
#   scripts/pi-bundle.sh --version                    the pinned version
#
# <target> is macos-aarch64, linux-x86_64 or linux-aarch64. <folder> is
# replaced and gets `pi`, the files it reads next to it, and NOTICES.txt.
# The release file is kept in the user's cache (AITVARAS_PI_CACHE moves it) and
# checked again on every use. --release <file> before the rest names another pin
# (scripts/test-pi-bundle.sh).
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
pin="$root/core/crates/aitvaras-agents/pi/release.json"
notices="$root/core/crates/aitvaras-agents/pi/NOTICES.txt"
cached=
die() { echo "✗ Pi: $*" >&2; exit 1; }

if [ "${1:-}" = --release ]; then
    pin=${2:?file}
    shift 2
fi
version=$(jq -er .version "$pin")
printf '%s' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || die "not a version in $pin: $version"
if [ "${1:-}" = --version ]; then
    echo "$version"
    exit 0
fi
if [ "${1:-}" = --cached ]; then
    cached=1
    shift
fi
[ $# -eq 2 ] || { echo "usage: $0 [--cached] <target> <folder> | --version" >&2; exit 2; }
target=$1
out=${2%/}

name=$(jq -er --arg t "$target" '.files[$t].name' "$pin") || die "no release file for $target in $pin"
sha256=$(jq -er --arg t "$target" '.files[$t].sha256' "$pin") || die "no hash for $target in $pin"
printf '%s' "$name" | grep -Eq '^[A-Za-z0-9][A-Za-z0-9._-]*$' || die "not a file name: $name"
printf '%s' "$sha256" | grep -Eq '^[0-9a-f]{64}$' || die "not a SHA-256: $sha256"
repository=$(jq -er .repository "$pin")

if [ "$(uname)" = Darwin ]; then
    cache=${AITVARAS_PI_CACHE:-$HOME/Library/Caches/aitvaras/pi}
    sum() { shasum -a 256 "$1" | cut -d' ' -f1; }
else
    cache=${AITVARAS_PI_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/aitvaras/pi}
    sum() { sha256sum "$1" | cut -d' ' -f1; }
fi
file="$cache/$version-$name"

work=$(mktemp -d "${TMPDIR:-/tmp}/aitvaras-pi.XXXXXX")
staged="$out.unpacking"
trap 'rm -rf "$work" "$staged"' EXIT

# Work on a copy, so what was checked is what is unpacked.
if [ -f "$file" ]; then
    cp "$file" "$work/release.tar.gz"
    if [ "$(sum "$work/release.tar.gz")" != "$sha256" ]; then
        [ -z "$cached" ] || die "$file isn't the pinned file. Delete it, then: make pi"
        rm -f "$work/release.tar.gz"
    fi
fi
if [ ! -f "$work/release.tar.gz" ]; then
    if [ -n "$cached" ]; then
        rm -rf "$out"
        echo "Pi $version is missing: this build can't run local models. To add it (about 50 MB from GitHub): make pi" >&2
        exit 3
    fi
    curl -fsSL --proto '=https' --retry 3 -o "$work/release.tar.gz" \
        "https://github.com/$repository/releases/download/v$version/$name" \
        || die "can't download $name $version"
    got=$(sum "$work/release.tar.gz")
    [ "$got" = "$sha256" ] || die "$name $version has SHA-256 $got, not the pinned $sha256. Nothing was unpacked."
    mkdir -p "$cache"
    cp "$work/release.tar.gz" "$file.part"
    mv -f "$file.part" "$file"
fi

mkdir "$work/x"
tar -xzf "$work/release.tar.gz" -C "$work/x"
[ "$(ls -A "$work/x")" = pi ] || die "$name holds something besides the folder pi"
[ -z "$(find "$work/x" ! -type f ! -type d)" ] || die "$name holds a link or a special file"
[ -f "$work/x/pi/pi" ] && [ -x "$work/x/pi/pi" ] || die "$name has no program pi"
[ "$(jq -r .version "$work/x/pi/package.json")" = "$version" ] || die "$name isn't version $version"
grep -Fqx "Pi $version" "$notices" \
    || die "the notices aren't for $version: scripts/pi-notices.py > $notices"
cp "$notices" "$work/x/pi/NOTICES.txt"
# The same modes whoever builds it, readable for every user.
chmod -R u=rwX,go=rX "$work/x/pi"

# Next to its place first, so a run cut off leaves the old copy or none.
mkdir -p "$(dirname "$out")"
rm -rf "$staged"
cp -R "$work/x/pi" "$staged"
rm -rf "$out"
mv "$staged" "$out"
echo "Pi $version ($target): $out"
