#!/usr/bin/env bash
# Prints the folder with Sparkle's release tools (sign_update), fetching the
# pinned release once into the user's cache and checking its SHA-256 first.
# The version matches the Sparkle package the Mac app uses (D32, #148).
#
# Usage: tools=$(scripts/sparkle-tools.sh)
set -euo pipefail

version=2.11.0
sha256=34940e60a4f8a0b1c3bcbb8a6ecc15a0708b55d0b667e9a3bfc732df354bb89e
cache="${XDG_CACHE_HOME:-$HOME/Library/Caches}/aitvaras/sparkle-$version"

if [ ! -x "$cache/bin/sign_update" ]; then
    download=$(mktemp -d)
    trap 'rm -rf "$download"' EXIT
    curl -fsSL --retry 3 -o "$download/sparkle.tar.xz" \
        "https://github.com/sparkle-project/Sparkle/releases/download/$version/Sparkle-$version.tar.xz"
    echo "$sha256  $download/sparkle.tar.xz" | shasum -a 256 -c - >/dev/null \
        || { echo "Sparkle $version: checksum mismatch" >&2; exit 1; }
    mkdir -p "$download/x"
    tar -xf "$download/sparkle.tar.xz" -C "$download/x" bin/sign_update
    mkdir -p "$cache/bin"
    install -m 755 "$download/x/bin/sign_update" "$cache/bin/sign_update"
fi
echo "$cache/bin"
