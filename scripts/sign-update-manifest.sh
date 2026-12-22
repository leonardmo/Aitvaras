#!/usr/bin/env bash
# Signs the server's update manifest (D32, #148) and checks the signature
# with the public key that is built into the servers, as they will. Writes
# <manifest>.sig only when it holds: two key halves that don't belong
# together would publish a release every server refuses, and a published
# release isn't changed (#386).
#
#   UPDATE_SIGNING_KEY=<PEM> UPDATE_PUBLIC_KEY=<base64> \
#       scripts/sign-update-manifest.sh <manifest>
#
# The signed message is a fixed context line, then the manifest's exact
# bytes (core/bins/aitvarasd/src/update.rs, SIGNING_CONTEXT).
set -euo pipefail
[ $# -eq 1 ] || { echo "usage: $0 <manifest>" >&2; exit 64; }
manifest=$1
: "${UPDATE_SIGNING_KEY:?UPDATE_SIGNING_KEY is not set}" "${UPDATE_PUBLIC_KEY:?UPDATE_PUBLIC_KEY is not set}"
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
"$scripts/update-key.sh" verify "$UPDATE_PUBLIC_KEY" "$signature" "$work/message"
umask 022
printf '%s' "$signature" > "$manifest.sig"
