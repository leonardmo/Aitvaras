#!/usr/bin/env bash
# Prints the path of one of the Android SDK's build tools (apksigner, aapt2,
# zipalign), from the newest version installed.
#
#   scripts/android-sdk.sh <tool>
set -euo pipefail
tool=${1:?usage: $0 <tool>}
sdk="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
newest=$(ls "$sdk/build-tools" 2>/dev/null | grep -E '^[0-9.]+$' | sort -V | tail -n 1 || true)
path="$sdk/build-tools/$newest/$tool"
[ -n "$newest" ] && [ -x "$path" ] || { echo "No $tool in the Android SDK ($sdk/build-tools). Install its build tools, or set ANDROID_HOME." >&2; exit 1; }
echo "$path"
