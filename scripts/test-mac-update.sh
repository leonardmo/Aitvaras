#!/usr/bin/env bash
# The Mac update path end to end (D32, #148), with throwaway keys only: a
# small test app is updated by the app's own updater code (AitvarasUpdates,
# through scripts/../aitvaras-update-harness) from a feed made by
# scripts/mac-appcast.sh and served on loopback, and every attack must
# install nothing.
#
# Everything secret here is made in a temporary folder and deleted at the
# end: an Ed25519 update key, a second "attacker" key, two self-signed
# code-signing certificates in a keychain file of the test's own, made and
# unlocked here and never added to the search list. Nothing touches the
# login keychain or any item in it, and nothing can bring up a macOS
# prompt: the test app's program has no Keychain code at all.
#
# The happy path checks that the update meets the old build's designated
# requirement, which keeps the permissions macOS gave the app. What a
# self-signed update means for the app's Keychain item (macOS asks once for
# the login password, D32) can only be seen in the login keychain, so it
# isn't tested here; the app's handling of an allowed, refused and cancelled
# read is (KeychainKeyStoreTests, DeviceKeyAccessTests, with a stub).
# Releases are signed with the one self-signed certificate until there is a
# Developer ID; the throwaway certificates stand in for it here.
#
# Usage: scripts/test-mac-update.sh   (macOS, Xcode, network once for Sparkle's tools)
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
package="$root/apps/macos/AitvarasMac"
work=$(mktemp -d "${TMPDIR:-/tmp}/aitvaras-update-test.XXXXXX")
keychain="$work/test.keychain-db"
server_pid=
app_pid=
# The user's keychain search list, which the test must leave as it was.
search_list=$(security list-keychains -d user)
cleanup() {
    [ -n "$server_pid" ] && kill "$server_pid" 2>/dev/null || true
    [ -n "$app_pid" ] && kill "$app_pid" 2>/dev/null || true
    sparkle_reset
    forget_checks
    if [ -n "${KEEP:-}" ]; then echo "kept: $work"; return; fi
    security delete-keychain "$keychain" 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT

# Sparkle keeps a downloaded update per bundle id and installs it instead
# of downloading again, so a case could pass on another case's archive.
# Every case starts without one.
sparkle_reset() { [ -n "${bundle_id:-}" ] && rm -rf "$HOME/Library/Caches/$bundle_id" || true; }

# What Sparkle remembers about earlier feed checks of the test app. It is in
# the harness's own defaults, never in an app's.
remembered=SUInitialFailedFeedSigningValidationDate_app.aitvaras.updatetest
forget_checks() { defaults delete aitvaras-update-harness "$remembered" 2>/dev/null || true; }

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
evil_public=$("$root/scripts/update-key.sh" public < "$work/evil.pem")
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
// The test app's program. It does nothing: the update is all that is
// tested, and it has no Keychain code, so it can't bring up a prompt.
// `stay` keeps it running, without a Dock icon, for the at-quit cases;
// it ends by itself should the test leave it behind.
import AppKit
if CommandLine.arguments.last == "stay" {
    NSApplication.shared.setActivationPolicy(.prohibited)
    DispatchQueue.main.asyncAfter(deadline: .now() + 180) { exit(0) }
    NSApplication.shared.run()
}
print("Update Test")
EOF
swiftc -O -o "$work/src/probe" "$work/src/main.swift" 2>/dev/null
bundle_id=app.aitvaras.updatetest
# make_app <out.app> <version> <codesign identity> [public key] [build version]
# The build version (CFBundleVersion, what Sparkle compares) is the version
# unless given: a local build (make install-mac) is X.Y.Z.N.
make_app() {
    local app=$1 version=$2 identity=$3 key=${4-$public} build=${5:-$2}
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
<key>CFBundleVersion</key><string>$build</string>
<key>LSMinimumSystemVersion</key><string>14.0</string>
<key>SUFeedURL</key><string>https://updates.invalid/appcast.xml</string>
<key>SUPublicEDKey</key><string>$key</string>
<key>SURequireSignedFeed</key><true/>
<key>SUSignedFeedFailureExpirationInterval</key><integer>0</integer>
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
# Seven commits after the 1.0.0 release (scripts/mac-version.sh).
make_app "$work/local/Update Test.app" 1.0.0 "$cert_a" "$public" 1.0.0.7
printf local > "$work/local/Update Test.app/Contents/Resources/version.txt"

www="$work/www"
mkdir -p "$www"
port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
base="http://127.0.0.1:$port"
zip_app() { ditto -c -k --keepParent "$1" "$www/$2"; }
zip_app "$work/v2/Update Test.app" good.zip
zip_app "$work/v2b/Update Test.app" othercert.zip
zip_app "$work/old/Update Test.app" old.zip
zip_app "$work/v1/Update Test.app" same.zip
# feed <name> <version> <zip> <seed> [bundle id]; the attacker checks the
# feed against a public key of their own.
feed() {
    local half=$public
    [ "$4" = "$evil_seed" ] && half=$evil_public
    SPARKLE_ED_KEY=$4 UPDATE_PUBLIC_KEY=$half "$root/scripts/mac-appcast.sh" "$2" "$www/$3" "$base/$3" "${5:-$bundle_id}" "$www/$1.xml"
}
feed good 1.1.0 good.zip "$good_seed"
feed old 0.9.0 old.zip "$good_seed"
feed same 1.0.0 same.zip "$good_seed"
feed evil 1.1.0 good.zip "$evil_seed"
feed otherapp 1.1.0 good.zip "$good_seed" app.example.other
feed evil-otherapp 1.1.0 good.zip "$evil_seed" app.example.other
feed evil-old 0.9.0 old.zip "$evil_seed"
feed othercert 1.1.0 othercert.zip "$good_seed"
# tampered <name> <change>: the good archive changed after signing, in a feed
# of its own. The change is a Python expression over the archive's bytes `b`;
# it must change them, or the case would test the good archive (#420).
tampered() {
    python3 - "$www/good.zip" "$www/$1.zip" "$2" <<'EOF'
import sys
b = open(sys.argv[1], "rb").read()
flip = lambda at: b[:at] + bytes([b[at] ^ 1]) + b[at + 1:]
open(sys.argv[2], "wb").write(eval(sys.argv[3]))
EOF
    ! cmp -s "$www/good.zip" "$www/$1.zip" || fail "$1: the archive isn't changed"
    # Without the signature of the good feed, whose URL no longer matches,
    # and signed again with the good key, as an attacker can't. Only the
    # archive check is left.
    python3 - "$www/good.xml" "$www/$1.xml" "$base/good.zip" "$base/$1.zip" <<'EOF'
import re, sys
s = open(sys.argv[1]).read()
s = re.sub(r"<!--.*?-->\s*", "", s, flags=re.S)
assert s.count(sys.argv[3]) == 1
open(sys.argv[2], "w").write(s.replace(sys.argv[3], sys.argv[4]))
EOF
    printf '%s' "$good_seed" | "$tools/sign_update" --ed-key-file - "$www/$1.xml" --disable-signing-warning
}
tampered tampered-archive 'flip(len(b) // 2)'
tampered tampered-first-byte 'flip(0)'
tampered tampered-last-byte 'flip(len(b) - 1)'
tampered tampered-longer 'b + b"\0"'
tampered tampered-shorter 'b[:-1]'
# The archive signed with the attacker's key inside a feed signed with the
# good one (again only possible with the good key; checks the archive alone).
evil_sig=$(printf '%s' "$evil_seed" | "$tools/sign_update" --ed-key-file - -p "$www/good.zip")
# A whole signature of the good archive, only by the other key: Sparkle's
# reason below is the same for one that is empty or cut off.
printf '%s' "$evil_sig" | base64 -d > "$work/evil.sig"
openssl pkey -in "$work/evil.pem" -pubout -out "$work/evil.pub"
openssl pkeyutl -verify -rawin -pubin -inkey "$work/evil.pub" -in "$www/good.zip" -sigfile "$work/evil.sig" >/dev/null \
    || fail "the other key's signature isn't one of the good archive"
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
# How a case may end: a part of the last state the harness prints. Every
# error is exit 2, so without this an attack refused for another reason (a
# feed that isn't there) would pass. These are Sparkle's own details, more
# exact than the message before them; a Sparkle update may change them.
archive_signature='(Ed)DSA signature validation before unarchiving failed'
feed_signature='EdDSA signature does not match. Data of the appcast'
feed_unsigned='there is no EdDSA signature in the appcast'
feed_other_app='SURequireFeedBundleIdentifier is enabled and no sparkle:bundleIdentifier element in the feed matches'
up_to_date='state: upToDate'
offered='state: available("1.1.0")'
installing='state: installing("1.1.0")'
ready='state: ready("1.1.0")'
# run_case <name> <feed> <expected exit> <expected version after> <expected end> [harness mode...]
# BASE=<dir> starts from another app than 1.0.0 (its version.txt: "local").
# RUNNING=1 keeps the app open during the case; nothing may replace it
# before it quits.
run_case() {
    local name=$1 feed=$2 want_exit=$3 want_version=$4 want_end=$5
    shift 5
    local mode=("$@")
    [ "${#mode[@]}" -gt 0 ] || mode=(install)
    local dir="$work/case-$name" app
    rm -rf "$dir"; mkdir -p "$dir"
    sparkle_reset
    app="$dir/Update Test.app"
    ditto "${BASE:-$work/v1}/Update Test.app" "$app"
    local before status=0
    before=$(installed_version "$app")
    if [ -n "${RUNNING:-}" ]; then
        "$app/Contents/MacOS/probe" stay >/dev/null 2>&1 &
        app_pid=$!
        sleep 1
    fi
    run_for 60 "$harness" "$app" "$base/$feed.xml" "${mode[@]}" > "$dir/log" 2>&1 || status=$?
    if [ -n "$app_pid" ]; then
        sleep 2
        [ "$(installed_version "$app")" = "$before" ] || fail "$name: replaced the app while it was open"
        kill "$app_pid"
        wait "$app_pid" 2>/dev/null || true
        app_pid=
    fi
    # A good install finishes in Sparkle's own process after the harness.
    if [ "$want_version" != "$before" ]; then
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
    local end
    end=$(grep '^state: ' "$dir/log" | tail -n 1 || true)
    if [[ "$end" != *"$want_end"* ]]; then
        cat "$dir/log" >&2
        fail "$name: ended with '$end' (wanted '$want_end')"
    fi
    echo "ok: $name (exit $status, version $got) — $want_end"
}

say "The update installs and meets the old designated requirement"
dir="$work/case-good"
mkdir -p "$dir"
sparkle_reset
ditto "$work/v1/Update Test.app" "$dir/Update Test.app"
run_for 120 "$harness" "$dir/Update Test.app" "$base/good.xml" install > "$dir/log" 2>&1 || { cat "$dir/log"; fail "good update"; }
for _ in $(seq 100); do [ "$(installed_version "$dir/Update Test.app")" = 1.1.0 ] && break; sleep 0.2; done
[ "$(installed_version "$dir/Update Test.app")" = 1.1.0 ] || { cat "$dir/log"; fail "good update didn't install"; }
codesign --verify --strict "$dir/Update Test.app" || fail "the installed app's signature"
designated=$(codesign -d -r- "$work/v1/Update Test.app" 2>&1 | sed -n 's/^designated => //p')
codesign --verify -R="$designated" "$dir/Update Test.app" || fail "the update doesn't meet the old designated requirement"
echo "ok: installed 1.1.0, same designated requirement"
# The test's keychain was never put on the user's search list.
[ "$(security list-keychains -d user)" = "$search_list" ] || fail "the keychain search list changed"

say "Attacks: nothing installs"
for change in archive first-byte last-byte longer shorter; do
    run_case "tampered-$change" "tampered-$change" 2 1.0.0 "$archive_signature"
done
run_case archive-signed-by-another-key evil-archive 2 1.0.0 "$archive_signature"
run_case feed-signed-by-another-key evil 2 1.0.0 "$feed_signature"
run_case feed-edited-after-signing edited 2 1.0.0 "$feed_signature"
run_case unsigned-feed unsigned 2 1.0.0 "$feed_unsigned"
run_case plain-feed plain 2 1.0.0 "$feed_unsigned"
run_case garbage-feed garbage 2 1.0.0 "$feed_unsigned"
run_case feed-for-another-app otherapp 2 1.0.0 "$feed_other_app"
run_case downgrade old 1 1.0.0 "$up_to_date"
run_case same-version-replayed same 1 1.0.0 "$up_to_date"
# The card showed one version, the feed offers another by the time it
# installs: only the approved version may install.
run_case approved-another-version good 1 1.0.0 "$offered" install 1.0.5
# After the approval the newer offer is shown again, for its own OK.
sed -n '/^state: installing/,$p' "$work/case-approved-another-version/log" \
    | grep -q 'state: available("1.1.0")' \
    || fail "approved-another-version: the newer offer isn't shown"

say "A valid feed signature is always required, whatever earlier checks found"
remember() { defaults write aitvaras-update-harness "$remembered" -date "2020-01-01 00:00:00 +0000"; }
for case in evil:"$feed_signature" edited:"$feed_signature" evil-otherapp:"$feed_signature" \
    evil-old:"$feed_signature" unsigned:"$feed_unsigned" plain:"$feed_unsigned" garbage:"$feed_unsigned"; do
    remember
    run_case "later-${case%%:*}" "${case%%:*}" 2 1.0.0 "${case#*:}"
done
remember
RUNNING=1 run_case later-unsigned-at-quit unsigned 2 1.0.0 "$feed_unsigned" quit
# A good feed works right after them, and Sparkle forgets: were the name
# above wrong, the cases before this one would test nothing.
remember
run_case later-good good 0 1.1.0 "$installing"
! defaults read aitvaras-update-harness "$remembered" >/dev/null 2>&1 \
    || fail "Sparkle doesn't use $remembered any more: the cases above test nothing"

say "A local build (1.0.0.7) takes the next release, not the one it builds on"
BASE="$work/local" run_case local-build-refuses-its-release same 1 local "$up_to_date"
BASE="$work/local" run_case local-build-refuses-an-older-release old 1 local "$up_to_date"
BASE="$work/local" run_case local-build-takes-the-next-release good 0 1.1.0 "$installing"

say "Update pressed while a scheduled check runs"
run_case during-background-check good 0 1.1.0 "$installing" background

say "Update on its own: installs at quit, and not once it is turned off"
RUNNING=1 run_case at-quit good 0 1.1.0 "$ready" quit
RUNNING=1 run_case at-quit-turned-off good 1 1.0.0 "$offered" quit-off
RUNNING=1 run_case at-quit-turned-off-while-downloading good 1 1.0.0 "$offered" quit-off-early
RUNNING=1 run_case at-quit-survives-a-check good 0 1.1.0 "$ready" quit-check
RUNNING=1 run_case at-quit-tampered tampered-archive 2 1.0.0 "$archive_signature" quit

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
run_case other-certificate othercert 0 1.1.0 "$installing"

echo
echo "All Mac update tests passed."
