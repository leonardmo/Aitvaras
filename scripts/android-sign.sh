#!/usr/bin/env bash
# Signs a finished Android package with the release key (D32).
#
#   scripts/android-sign.sh <unsigned.apk> <signed.apk> <keystore.p12>
#
# Without more, apksigner asks for the password in the terminal. The release
# workflow names the environment variable that holds it:
#   ANDROID_SIGNING_PASSWORD_VARIABLE=<name>
# The password is never an argument, which other programs could read.
#
# The signature covers every byte of the package, so nothing may change it
# afterwards. Schemes v2 and v3: every Android the app runs on checks v3.
set -euo pipefail
[ $# -eq 3 ] || { echo "usage: $0 <unsigned.apk> <signed.apk> <keystore.p12>" >&2; exit 64; }
unsigned=$1 signed=$2 keystore=$3
scripts=$(cd "$(dirname "$0")" && pwd)
apksigner=$("$scripts/android-sdk.sh" apksigner)
zipalign=$("$scripts/android-sdk.sh" zipalign)
[ -s "$unsigned" ] || { echo "✗ no package at $unsigned" >&2; exit 1; }
[ -s "$keystore" ] || { echo "✗ no keystore at $keystore" >&2; exit 1; }
"$zipalign" -c -P 16 4 "$unsigned" > /dev/null || { echo "✗ $unsigned isn't aligned" >&2; exit 1; }
password=()
if [ -n "${ANDROID_SIGNING_PASSWORD_VARIABLE:-}" ]; then
    password=(--ks-pass "env:$ANDROID_SIGNING_PASSWORD_VARIABLE")
elif [ -t 0 ] && [ ! -t 1 ]; then
    echo "✗ Run this without a pipe or a file behind it: the password would be shown while you type." >&2
    exit 1
fi
rm -f "$signed"
"$apksigner" sign --ks "$keystore" --ks-type PKCS12 ${password[@]+"${password[@]}"} \
    --v1-signing-enabled false --v2-signing-enabled true --v3-signing-enabled true --v4-signing-enabled false \
    --out "$signed" "$unsigned" || { rm -f "$signed"; echo "✗ not signed" >&2; exit 1; }
