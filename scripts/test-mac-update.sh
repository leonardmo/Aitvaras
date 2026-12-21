#!/usr/bin/env bash
# The Mac update path end to end (D32, #148), with throwaway keys only: a
# small test app is updated by the app's own updater code (AitvarasUpdates,
# through scripts/../aitvaras-update-harness) from a feed made by
# scripts/mac-appcast.sh and served on loopback, and every attack must
# install nothing.
#
# Everything secret here is made in a temporary folder and deleted at the
# end: an Ed25519 update key, a second "attacker" key, two self-signed
# code-signing certificates in their own keychain, and one probe item in
# the login keychain under a name made for this run. No real key is used.
#
# The happy path also checks what a self-signed update means for the
# Keychain (D32): the new build meets the old one's designated requirement,
# but macOS ties an item to the build that made it (its code hash, as a
# self-signed certificate has no Team ID), so the new build can't read it
# until the user allows it with the login password. The probe reads with
# questions turned off and never unlocks the keychain itself, so a refusal
# shows. That has to be the login keychain: one made with
# `security create-keychain` doesn't tie items to the build. Releases are signed with the one self-signed certificate until
# there is a Developer ID; the throwaway certificates stand in for it here.
#
# Usage: scripts/test-mac-update.sh   (macOS, Xcode, network once for Sparkle's tools)
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
package="$root/apps/macos/AitvarasMac"
work=$(mktemp -d "${TMPDIR:-/tmp}/aitvaras-update-test.XXXXXX")
keychain="$work/test.keychain-db"
server_pid=
# The probe's item in the login keychain, unique to this run.
probe_service="aitvaras.update.test.$(basename "$work")"
cleanup() {
    [ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null || true
    security delete-generic-password -s "$probe_service" >/dev/null 2>&1 || true
    sparkle_reset
    if [ -n "${KEEP:-}" ]; then echo "kept: $work"; return; fi
    security delete-keychain "$keychain" 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT

# Sparkle keeps a downloaded update per bundle id and installs it instead
# of downloading again, so a case could pass on another case's archive.
# Every case starts without one.
sparkle_reset() { [ -n "${bundle_id:-}" ] && rm -rf "$HOME/Library/Caches/$bundle_id" || true; }

# `timeout` isn't on every Mac.
run_for() { perl -e 'alarm shift; exec @ARGV' "$@"; }
say() { printf '\n== %s\n' "$*"; }
fail() { echo "FAIL: $*" >&2; exit 1; }

say "Tools"
tools=$("$root/scripts/sparkle-tools.sh")
swift build --package-path "$package" --product aitvaras-update-harness -c debug 2>&1 | tail -1
harness="$package/.build/debug/aitvaras-update-harness"
[ -x "$harness" ] || fail "no harness"

say "Throwaway update keys"
openssl=$("$root/scripts/update-key.sh" openssl)
openssl() { "$openssl" "$@"; }
umask 077
openssl genpkey -algorithm ed25519 -out "$work/good.pem"
openssl genpkey -algorithm ed25519 -out "$work/evil.pem"
public=$("$root/scripts/update-key.sh" public < "$work/good.pem")
good_seed=$("$root/scripts/update-key.sh" seed < "$work/good.pem")
evil_seed=$("$root/scripts/update-key.sh" seed < "$work/evil.pem")
umask 022

say "Throwaway signing certificates in their own keychain"
keychain_password=$(openssl rand -hex 16)
security create-keychain -p "$keychain_password" "$keychain"
security set-keychain-settings "$keychain"
security unlock-keychain -p "$keychain_password" "$keychain"
certificate() { # name -> SHA-1 of the certificate, the codesign identity
    openssl req -x509 -newkey rsa:2048 -sha256 -days 2 -nodes -subj "/CN=Aitvaras update test $1" \
        -keyout "$work/$1.key" -out "$work/$1.crt" \
        -addext "keyUsage=critical,digitalSignature" -addext "extendedKeyUsage=critical,codeSigning" \
        -addext "basicConstraints=critical,CA:false" 2>/dev/null
    openssl pkcs12 -export -legacy -inkey "$work/$1.key" -in "$work/$1.crt" -out "$work/$1.p12" \
        -passout pass:test 2>/dev/null \
        || openssl pkcs12 -export -inkey "$work/$1.key" -in "$work/$1.crt" -out "$work/$1.p12" -passout pass:test
    security import "$work/$1.p12" -k "$keychain" -P test -T /usr/bin/codesign >/dev/null
    rm "$work/$1.key" "$work/$1.p12"
    openssl x509 -in "$work/$1.crt" -noout -fingerprint -sha1 | sed 's/.*=//; s/://g'
}
cert_a=$(certificate A)
cert_b=$(certificate B)
security set-key-partition-list -S apple-tool:,apple: -s -k "$keychain_password" "$keychain" >/dev/null 2>&1

say "Test app builds"
mkdir -p "$work/src"
cat > "$work/src/main.swift" <<'EOF'
// probe write|read <service>: stores or reads one item in the login
// keychain, as the app does, with questions turned off, so a read that
// would need the user's OK fails instead of asking. It never unlocks a
// keychain: that would count as the OK.
import Foundation
import Security
let a = CommandLine.arguments
guard a.count == 3 else { exit(64) }
SecKeychainSetUserInteractionAllowed(false)
var query: [String: Any] = [
    kSecClass as String: kSecClassGenericPassword,
    kSecAttrService as String: a[2],
    kSecAttrAccount as String: "device key",
]
if a[1] == "write" {
    query[kSecValueData as String] = Data("kept".utf8)
    let status = SecItemAdd(query as CFDictionary, nil)
    print("write: \(status)")
    exit(status == errSecSuccess ? 0 : 1)
}
query[kSecReturnData as String] = true
var out: CFTypeRef?
let status = SecItemCopyMatching(query as CFDictionary, &out)
print("read: \(status)")
exit(status == errSecSuccess ? 0 : 1)
EOF
swiftc -O -o "$work/src/probe" "$work/src/main.swift" 2>/dev/null
bundle_id=app.aitvaras.updatetest
# make_app <out.app> <version> <codesign identity> [public key]
make_app() {
    local app=$1 version=$2 identity=$3 key=${4-$public}
    mkdir -p "$app/Contents/MacOS"
    cp "$work/src/probe" "$app/Contents/MacOS/probe"
    mkdir -p "$app/Contents/Resources"; printf "%s" "$version" > "$app/Contents/Resources/version.txt"
    cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>$bundle_id</string>
<key>CFBundleExecutable</key><string>probe</string>
<key>CFBundleName</key><string>Update Test</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>LSMinimumSystemVersion</key><string>14.0</string>
<key>SUFeedURL</key><string>https://updates.invalid/appcast.xml</string>
<key>SUPublicEDKey</key><string>$key</string>
<key>SURequireSignedFeed</key><true/>
<key>SURequireFeedBundleIdentifier</key><true/>
<key>SUVerifyUpdateBeforeExtraction</key><true/>
<key>SUAllowsKeyRotationBeforeExtraction</key><false/>
<key>SUAllowsPackageUpdates</key><false/>
<key>SUAllowsAutomaticUpdates</key><false/>
<key>SUEnableAutomaticChecks</key><false/>
</dict></plist>
EOF
    codesign --force --options runtime --keychain "$keychain" --sign "$identity" "$app"
}
make_app "$work/v1/Update Test.app" 1.0.0 "$cert_a"
make_app "$work/v2/Update Test.app" 1.1.0 "$cert_a"
make_app "$work/v2b/Update Test.app" 1.1.0 "$cert_b"
make_app "$work/old/Update Test.app" 0.9.0 "$cert_a"

www="$work/www"
mkdir -p "$www"
port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
base="http://127.0.0.1:$port"
zip_app() { ditto -c -k --keepParent "$1" "$www/$2"; }
zip_app "$work/v2/Update Test.app" good.zip
zip_app "$work/v2b/Update Test.app" othercert.zip
zip_app "$work/old/Update Test.app" old.zip
zip_app "$work/v1/Update Test.app" same.zip
# feed <name> <version> <zip> <seed> [bundle id]
feed() {
    SPARKLE_ED_KEY=$4 "$root/scripts/mac-appcast.sh" "$2" "$www/$3" "$base/$3" "${5:-$bundle_id}" "$www/$1.xml"
}
feed good 1.1.0 good.zip "$good_seed"
feed old 0.9.0 old.zip "$good_seed"
feed same 1.0.0 same.zip "$good_seed"
feed evil 1.1.0 good.zip "$evil_seed"
feed otherapp 1.1.0 good.zip "$good_seed" app.example.other
feed othercert 1.1.0 othercert.zip "$good_seed"
# The archive is changed after signing, same length.
cp "$www/good.zip" "$www/tampered.zip"
size=$(stat -f %z "$www/tampered.zip")
printf '\x00' | dd of="$www/tampered.zip" bs=1 seek=$((size / 2)) conv=notrunc 2>/dev/null
sed "s|$base/good.zip|$base/tampered.zip|" "$www/good.xml" > "$www/tampered-archive.xml"
# The URL changed, so the feed's signature no longer matches: sign it again
# with the good key, as an attacker can't. Only the archive check is left.
python3 - "$www/tampered-archive.xml" <<'EOF'
import re, sys
p = sys.argv[1]
s = open(p).read()
s = re.sub(r"<!--.*?-->\s*", "", s, flags=re.S)
open(p, "w").write(s)
EOF
printf '%s' "$good_seed" | "$tools/sign_update" --ed-key-file - "$www/tampered-archive.xml" --disable-signing-warning
# The archive signed with the attacker's key inside a feed signed with the
# good one (again only possible with the good key; checks the archive alone).
evil_sig=$(printf '%s' "$evil_seed" | "$tools/sign_update" --ed-key-file - -p "$www/good.zip")
python3 - "$www/good.xml" "$www/evil-archive.xml" "$evil_sig" <<'EOF'
import re, sys
s = open(sys.argv[1]).read()
s = re.sub(r"<!--.*?-->\s*", "", s, flags=re.S)
s = re.sub(r'sparkle:edSignature="[^"]+"', 'sparkle:edSignature="%s"' % sys.argv[3], s)
open(sys.argv[2], "w").write(s)
EOF
printf '%s' "$good_seed" | "$tools/sign_update" --ed-key-file - "$www/evil-archive.xml" --disable-signing-warning
# The good feed with its version changed after signing.
sed 's|<sparkle:version>1.1.0<|<sparkle:version>1.2.0<|' "$www/good.xml" > "$www/edited.xml"
# The good feed without its signature.
python3 - "$www/good.xml" "$www/unsigned.xml" <<'EOF'
import re, sys
s = open(sys.argv[1]).read()
open(sys.argv[2], "w").write(re.sub(r"<!--.*?-->\s*", "", s, flags=re.S))
EOF
head -c 4096 /dev/urandom > "$www/garbage.xml"
printf '<rss><channel><item><enclosure url="%s/good.zip"/></item></channel></rss>' "$base" > "$www/plain.xml"

python3 -m http.server "$port" --bind 127.0.0.1 --directory "$www" >/dev/null 2>&1 &
server_pid=$!
for _ in $(seq 50); do curl -fs "$base/good.xml" >/dev/null && break; sleep 0.1; done

installed_version() { cat "$1/Contents/Resources/version.txt"; }
# run_case <name> <feed> <expected exit> <expected version after> [harness mode...]
run_case() {
    local name=$1 feed=$2 want_exit=$3 want_version=$4
    shift 4
    local mode=("$@")
    [ "${#mode[@]}" -gt 0 ] || mode=(install)
    local dir="$work/case-$name" app
    rm -rf "$dir"; mkdir -p "$dir"
    sparkle_reset
    app="$dir/Update Test.app"
    ditto "$work/v1/Update Test.app" "$app"
    local status=0
    run_for 120 "$harness" "$app" "$base/$feed.xml" "${mode[@]}" > "$dir/log" 2>&1 || status=$?
    # A good install finishes in Sparkle's own process after the harness.
    if [ "$want_version" != 1.0.0 ]; then
        for _ in $(seq 100); do [ "$(installed_version "$app")" = "$want_version" ] && break; sleep 0.2; done
    else
        sleep 2
    fi
    local got
    got=$(installed_version "$app")
    if [ "$status" != "$want_exit" ] || [ "$got" != "$want_version" ]; then
        cat "$dir/log" >&2
        fail "$name: exit $status (wanted $want_exit), version $got (wanted $want_version)"
    fi
    local why
    why=$(grep -m1 -E '^(error|state): (failed|upToDate)' "$dir/log" | cut -c1-160 || true)
    echo "ok: $name (exit $status, version $got) ${why:+— $why}"
}

say "The update installs; its Keychain item needs the user's OK once (D32)"
dir="$work/case-good"
mkdir -p "$dir"
sparkle_reset
ditto "$work/v1/Update Test.app" "$dir/Update Test.app"
probe_ready=
if "$dir/Update Test.app/Contents/MacOS/probe" write "$probe_service" >/dev/null \
    && "$dir/Update Test.app/Contents/MacOS/probe" read "$probe_service" >/dev/null; then
    probe_ready=1
else
    echo "skipped: the login keychain can't take the probe's item here (locked?), so the Keychain check doesn't run"
fi
run_for 120 "$harness" "$dir/Update Test.app" "$base/good.xml" install > "$dir/log" 2>&1 || { cat "$dir/log"; fail "good update"; }
for _ in $(seq 100); do [ "$(installed_version "$dir/Update Test.app")" = 1.1.0 ] && break; sleep 0.2; done
[ "$(installed_version "$dir/Update Test.app")" = 1.1.0 ] || { cat "$dir/log"; fail "good update didn't install"; }
codesign --verify --strict "$dir/Update Test.app" || fail "the installed app's signature"
designated=$(codesign -d -r- "$work/v1/Update Test.app" 2>&1 | sed -n 's/^designated => //p')
codesign --verify -R="$designated" "$dir/Update Test.app" || fail "the update doesn't meet the old designated requirement"
echo "ok: installed 1.1.0, same designated requirement"
if [ -n "$probe_ready" ]; then
    if refused=$("$dir/Update Test.app/Contents/MacOS/probe" read "$probe_service"); then
        fail "the updated self-signed build read the old build's item without the user's OK; D32 and the app's explanation assume it can't: check them"
    fi
    # Refused, as the app expects (it explains, then asks). Not found would
    # make the app take the key for missing.
    case "$refused" in
        "read: -25293" | "read: -25308") ;;
        *) fail "the updated build's read failed with ${refused}, not as refused (-25293 or -25308): KeychainKeyStore would misread it" ;;
    esac
    echo "ok: as D32 says, the updated build needs the user's OK for the old build's Keychain item (${refused})"
    # Control: a build with another certificate can't read it either.
    if "$work/v2b/Update Test.app/Contents/MacOS/probe" read "$probe_service" >/dev/null; then
        fail "a build with another certificate read the item"
    fi
    echo "ok: another certificate's build is refused the item"
fi

say "Attacks: nothing installs"
run_case tampered-archive tampered-archive 2 1.0.0
run_case archive-signed-by-another-key evil-archive 2 1.0.0
run_case feed-signed-by-another-key evil 2 1.0.0
run_case feed-edited-after-signing edited 2 1.0.0
run_case unsigned-feed unsigned 2 1.0.0
run_case plain-feed plain 2 1.0.0
run_case garbage-feed garbage 2 1.0.0
run_case feed-for-another-app otherapp 2 1.0.0
run_case downgrade old 1 1.0.0
run_case same-version-replayed same 1 1.0.0
# The card showed one version, the feed offers another by the time it
# installs: only the approved version may install.
run_case approved-another-version good 1 1.0.0 install 1.0.5
# After the approval the newer offer is shown again, for its own OK.
sed -n '/^state: installing/,$p' "$work/case-approved-another-version/log" \
    | grep -q 'state: available("1.1.0")' \
    || fail "approved-another-version: the newer offer isn't shown"

say "Update pressed while a scheduled check runs"
run_case during-background-check good 0 1.1.0 background

say "A build with no update key refuses to update"
make_app "$work/nokey/Update Test.app" 1.0.0 "$cert_a" ""
status=0
run_for 60 "$harness" "$work/nokey/Update Test.app" "$base/good.xml" install > "$work/nokey.log" 2>&1 || status=$?
[ "$status" = 2 ] && grep -q "no update key" "$work/nokey.log" || { cat "$work/nokey.log"; fail "no-key build"; }
echo "ok: no key, no update"

say "Known limit: another code-signing certificate with a valid update signature"
# Sparkle accepts it (the update key is the trust root); the updated app
# then loses its Keychain items and permissions. The release workflow signs
# with the one identity and checks every piece (mac-sign-check.sh).
# Whether Sparkle refuses another team between Developer ID builds needs a
# second team to test (#355). Recorded here so a change shows.
run_case other-certificate othercert 0 1.1.0

echo
echo "All Mac update tests passed."
