#!/usr/bin/env bash
# Signs an update manifest, the server's or the Android app's (D32, #148),
# and checks the signature with the public key each build carries, as they will. Writes
# <manifest>.sig only when it holds: two key halves that don't belong
# together would publish a release every device refuses, and a published
# release isn't changed (#386).
#
#   UPDATE_SIGNING_KEY=<PEM> scripts/sign-update-manifest.sh <manifest> <key file>...
#
# A key file holds the public key (base64) one build compiled in, written by
# the build job. Not the repository variable: a rerun of only the publish job
# reads its new value, while the binaries keep the old one.
#
# The signed message is a fixed context line, then the manifest's exact
# bytes (core/crates/aitvaras-updates/src/lib.rs, SIGNING_CONTEXT).
set -euo pipefail
[ $# -ge 2 ] || { echo "usage: $0 <manifest> <key file>..." >&2; exit 64; }
manifest=$1
shift
: "${UPDATE_SIGNING_KEY:?UPDATE_SIGNING_KEY is not set}"
[ -s "$manifest" ] || { echo "no manifest: $manifest" >&2; exit 1; }
scripts=$(cd "$(dirname "$0")" && pwd)
openssl=$("$scripts/update-key.sh" openssl)

umask 077
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
rm -f "$manifest.sig"
printf '%s\n' "$UPDATE_SIGNING_KEY" > "$work/key"
{ printf 'aitvaras-update-manifest-v1\n'; cat "$manifest"; } > "$work/message"
"$openssl" pkeyutl -sign -rawin -inkey "$work/key" -in "$work/message" -out "$work/raw"
rm "$work/key"
signature=$(base64 < "$work/raw" | tr -d '\n')
for file in "$@"; do
    built=$(cat "$file")
    "$scripts/update-key.sh" verify "$built" "$signature" "$work/message" || {
        echo "::error::this was built with another update key than the one that signs ($(basename "$file")). Correct UPDATE_SIGNING_KEY or AITVARASD_UPDATE_PUBLIC_KEY, delete the draft and rerun all jobs of every release workflow." >&2
        exit 1
    }
done
umask 022
printf '%s' "$signature" > "$manifest.sig"
