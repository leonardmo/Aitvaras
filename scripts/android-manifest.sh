#!/usr/bin/env bash
# Prints the Android app's update manifest (D32): the version and the
# package's SHA-256, as the app reads it
# (core/crates/aitvaras-viewmodels/src/app_update.rs).
#
#   scripts/android-manifest.sh <version> <apk>
#
# scripts/sign-update-manifest.sh signs it. Its product name keeps it apart
# from the server's manifest, which the same key signs.
set -euo pipefail
version=${1:?usage: $0 <version> <apk>}
apk=${2:?usage: $0 <version> <apk>}
[ -s "$apk" ] || { echo "no package: $apk" >&2; exit 1; }
if command -v sha256sum > /dev/null; then sum=$(sha256sum < "$apk"); else sum=$(shasum -a 256 < "$apk"); fi
jq -cn --arg v "$version" --arg f "$(basename "$apk")" --arg s "${sum%% *}" \
    '{product: "aitvaras-android", version: $v, assets: [{target: "android-aarch64", file: $f, sha256: $s}]}'
