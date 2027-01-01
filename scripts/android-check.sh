#!/usr/bin/env bash
# Checks a signed Android package before anybody installs it (D32): what the
# release workflow publishes and what `make install-android` installs.
#
#   scripts/android-check.sh <apk> <version name> <version code> \
#       <certificate SHA-256> <public update key>
#
# - signed by exactly that certificate, and nothing changed since;
# - the release app (no .debug or test build), that version, arm64;
# - not debuggable: else anybody with a cable could read its data;
# - the update key it will check the next release with, and no test feed;
# - no permission to replace itself without asking;
# - with the core and the speech engine.
set -euo pipefail
[ $# -eq 5 ] || { echo "usage: $0 <apk> <version name> <version code> <certificate SHA-256> <public update key>" >&2; exit 64; }
apk=$1 name=$2 code=$3 certificate=$4 key=$5
scripts=$(cd "$(dirname "$0")" && pwd)
apksigner=$("$scripts/android-sdk.sh" apksigner)
aapt2=$("$scripts/android-sdk.sh" aapt2)
die() { echo "::error::$(basename "$apk"): $*" >&2; exit 1; }
fingerprint() { tr -d ': \n' | tr 'A-F' 'a-f'; }

[ -s "$apk" ] || die "missing or empty"
certificate=$(printf '%s' "$certificate" | fingerprint)
[[ "$certificate" =~ ^[0-9a-f]{64}$ ]] || die "the certificate to check against isn't a SHA-256"

signature=$("$apksigner" verify --verbose --print-certs "$apk" 2>&1) || die "the signature doesn't hold: $signature"
found=$(sed -nE 's/^.*certificate SHA-256 digest: ([0-9a-f]{64})$/\1/p' <<< "$signature" | sort -u)
[ "$found" = "$certificate" ] || die "signed with ${found:-nothing}, not with the release certificate $certificate"
grep -q '^Number of signers: 1$' <<< "$signature" || die "it has more than one signer"

badging=$("$aapt2" dump badging "$apk") || die "can't be read"
package=$(grep '^package: ' <<< "$badging")
value() { sed -nE "s/^.* $1='([^']*)'.*$/\1/p" <<< "$package"; }
[ "$(value name)" = app.aitvaras.android ] || die "it is $(value name), not the release app"
[ "$(value versionName)" = "$name" ] || die "its version is $(value versionName), not $name"
[ "$(value versionCode)" = "$code" ] || die "its version code is $(value versionCode), not $code"
if grep -q '^application-debuggable' <<< "$badging"; then die "it is debuggable"; fi
[ "$(grep '^native-code: ' <<< "$badging")" = "native-code: 'arm64-v8a'" ] || die "its libraries aren't for arm64 alone"
if grep -q 'android.permission.UPDATE_PACKAGES_WITHOUT_USER_ACTION' <<< "$badging"; then
    die "it may replace itself without asking"
fi

# The value of a meta-data entry of the manifest.
manifest=$("$aapt2" dump xmltree --file AndroidManifest.xml "$apk") || die "its manifest can't be read"
metadata() {
    awk -v name="$1" '
        /E: / { on = 0 }
        /android:name\(/ && index($0, "\"" name "\"") { on = 1 }
        on && /android:value\(/ { sub(/^[^=]*=/, ""); sub(/^"/, ""); sub(/".*$/, ""); print; exit }' <<< "$manifest"
}
"$scripts/update-key.sh" check "$key" || die "the update key to check against isn't one"
[ "$(metadata app.aitvaras.update-key)" = "$key" ] || die "it has another update key, or none"
grep -q '"app.aitvaras.test-feed"' <<< "$manifest" || die "it doesn't say where it looks for updates"
[ -z "$(metadata app.aitvaras.test-feed)" ] || die "it looks for updates at a test feed"

files=$(unzip -Z1 "$apk") || die "can't be read"
grep -qxF lib/arm64-v8a/libaitvaras_ffi.so <<< "$files" || die "without the core"
"$scripts/android-dictate-check.sh" "$apk" > /dev/null || die "without a speech engine Android can start"
echo "✓ $(basename "$apk"): $name ($code), certificate $certificate"
