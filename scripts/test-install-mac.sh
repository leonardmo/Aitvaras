#!/usr/bin/env bash
# Tests make install-mac (scripts/install-mac.sh) and the versions it and
# make release-mac build (scripts/mac-version.sh), with throwaway pieces
# only: two self-signed certificates, keychain files made by the script's
# own setup in a temporary folder (never on the search list), a throwaway
# install folder, a small fixture app instead of the real build, and a
# throwaway git repository with a local "origin". The terminal password is
# typed by expect. Nothing touches the login keychain or /Applications,
# and nothing can bring up a macOS prompt: the keychains are unlocked
# whenever codesign uses them.
#
# - setup: makes a keychain with the certificate, codesign only, locked,
#   search list unchanged; takes a relative .p12 path; refuses another
#   certificate (and leaves no keychain) and an existing keychain;
# - versions: the tag's on a tag, X.Y.Z.N after it, the highest release tag
#   in the history, no pre-release tags, none without a tag, and with the
#   update key only a tag that is on origin as it is here;
# - a good install replaces the running copy (quit by SIGTERM), signed with
#   the release certificate and checked, and locks the keychain;
# - attacks, each installing nothing and leaving the keychain locked:
#   another certificate in the keychain, a wrong password, a check that
#   fails after signing, a run stopped while signing, a build with the
#   update key without a release tag or with a tag only made locally, a
#   build whose version or update key isn't the derived one, another
#   update key, and a version older than the installed one (unless
#   ALLOW_OLDER=1), also for a copy under the app's earlier name, and
#   another app that is called Aitvaras.app; make release-mac refuses the update key without a tag
#   and can't be given a version. The tests' prebuilt shortcut never
#   installs into /Applications.
#
# Usage: scripts/test-install-mac.sh   (macOS with Xcode's command-line tools)
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
install="$root/scripts/install-mac.sh"
version_script="$root/scripts/mac-version.sh"
work=$(mktemp -d "${TMPDIR:-/tmp}/aitvaras-install-test.XXXXXX")
search_list=$(security list-keychains -d user)
keychains=()
pids=()
cleanup() {
    for pid in ${pids[@]+"${pids[@]}"}; do kill "$pid" 2>/dev/null || true; done
    for keychain in ${keychains[@]+"${keychains[@]}"}; do
        security delete-keychain "$keychain" 2>/dev/null || true
    done
    if [ -n "${KEEP:-}" ]; then echo "kept: $work"; return; fi
    rm -rf "$work"
}
trap cleanup EXIT
passed=0
fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { passed=$((passed + 1)); echo "ok   $*"; }
say() { printf '\n== %s\n' "$*"; }
run_for() { perl -e 'alarm shift; exec @ARGV' "$@"; }
command -v expect >/dev/null || fail "needs expect(1)"

openssl=$("$root/scripts/update-key.sh" openssl)
kc_password=$("$openssl" rand -hex 16)
certificate() { # <name> -> SHA-1; leaves $work/<name>.p12 (password "p12pass")
    "$openssl" req -x509 -newkey rsa:2048 -sha256 -days 2 -nodes -subj "/CN=Aitvaras install test $1" \
        -keyout "$work/$1.key" -out "$work/$1.crt" \
        -addext "keyUsage=critical,digitalSignature" -addext "extendedKeyUsage=critical,codeSigning" \
        -addext "basicConstraints=critical,CA:false" 2>/dev/null
    "$openssl" pkcs12 -export -legacy -inkey "$work/$1.key" -in "$work/$1.crt" -out "$work/$1.p12" \
        -passout pass:p12pass 2>/dev/null
    rm "$work/$1.key"
    "$openssl" x509 -in "$work/$1.crt" -noout -fingerprint -sha1 | sed 's/.*=//; s/://g'
}
cert_a=$(certificate A)
cert_b=$(certificate B)

# Answers the terminal prompts: keychain passwords with $KC_PASSWORD, the
# .p12's with p12pass. The command's own exit status is expect's.
cat > "$work/answer.exp" <<'EOF'
set timeout 120
spawn -noecho {*}$argv
expect {
  -re "password for new keychain: $" { send "$env(KC_PASSWORD)\r"; exp_continue }
  -re "retype password for new keychain: $" { send "$env(KC_PASSWORD)\r"; exp_continue }
  -re "password to unlock .*\\.p12: $" { send "p12pass\r"; exp_continue }
  -re "password to unlock .*keychain-db: $" { send "$env(KC_PASSWORD)\r"; exp_continue }
  eof
}
catch wait result
exit [lindex $result 3]
EOF
answer() { KC_PASSWORD=${KC_PASSWORD:-$kc_password} run_for 300 expect "$work/answer.exp" "$@"; }
state() { "$install" keychain-state "$1"; }

say "setup"
make_keychain() { # <name> <p12> <expected SHA-1> -> keychain path
    local keychain="$work/$1.keychain-db" out
    keychains+=("$keychain")
    out=$(AITVARAS_SIGNING_KEYCHAIN="$keychain" MAC_SIGNING_CERT_SHA1=$3 answer "$install" setup "$2" 2>&1) \
        || { echo "$out" >&2; return 1; }
    grep -q "usable by codesign only, locked, not on the search list" <<< "$out" || { echo "$out" >&2; return 1; }
    printf '%s\n' "$keychain"
}
kc_a=$(make_keychain a "$work/A.p12" "$cert_a") || fail "setup with the release certificate"
[ "$(state "$kc_a")" = locked ] || fail "setup left the keychain unlocked"
[ "$(security list-keychains -d user)" = "$search_list" ] || fail "setup changed the search list"
ok "setup makes a locked keychain, codesign only, off the search list"
if make_keychain wrong "$work/B.p12" "$cert_a" >/dev/null 2>&1; then fail "setup took another certificate"; fi
[ -e "$work/wrong.keychain-db" ] && fail "a refused setup left its keychain"
ok "setup refuses a .p12 with another certificate and leaves no keychain"
out=$(AITVARAS_SIGNING_KEYCHAIN="$kc_a" MAC_SIGNING_CERT_SHA1=$cert_a run_for 30 "$install" setup "$work/A.p12" 2>&1 </dev/null) \
    && fail "setup replaced an existing keychain"
grep -q "exists already" <<< "$out" || { echo "$out" >&2; fail "no reason for refusing an existing keychain"; }
ok "setup refuses to replace a keychain"
kc_b=$(make_keychain b "$work/B.p12" "$cert_b") || fail "setup with the other certificate"
# A .p12 path relative to where it's run (the script works in its checkout).
keychains+=("$work/rel.keychain-db")
out=$(cd "$work" && AITVARAS_SIGNING_KEYCHAIN="$work/rel.keychain-db" MAC_SIGNING_CERT_SHA1=$cert_a answer "$install" setup A.p12 2>&1) \
    || { echo "$out" >&2; fail "setup with a relative .p12 path"; }
[ "$("$install" keychain-state "$work/rel.keychain-db")" = locked ] || fail "setup with a relative .p12 path left no locked keychain"
ok "setup takes a .p12 path relative to where it's run"

say "versions (scripts/mac-version.sh)"
export GIT_AUTHOR_NAME=Test GIT_AUTHOR_EMAIL=test@example.org GIT_COMMITTER_NAME=Test GIT_COMMITTER_EMAIL=test@example.org
repo="$work/repo"
git init -q --bare "$work/origin.git"
git init -q "$repo"
g() { git -C "$repo" "$@"; }
commit() { g commit -q --allow-empty -m "$1"; }
g remote add origin "$work/origin.git"
version() { (cd "$repo" && "$version_script" "$@"); }
commit one
version >/dev/null 2>&1 && fail "a version without a release tag"
ok "no release tag: no version"
g tag v1.2.3
[ "$(version)" = "1.2.3 1.2.3" ] || fail "on a tag: $(version)"
ok "on a tag: the tag's version"
commit two; commit three
[ "$(version)" = "1.2.3 1.2.3.2" ] || fail "two commits after: $(version)"
ok "two commits after v1.2.3: 1.2.3 1.2.3.2"
g tag v1.2.4-rc1; g tag v1.10.0-beta; g tag vfoo
[ "$(version)" = "1.2.3 1.2.3.2" ] || fail "pre-release tags counted: $(version)"
ok "pre-release and other tags don't count"
version --check-origin >/dev/null 2>&1 && fail "a tag that isn't on origin passed --check-origin"
ok "--check-origin refuses a tag only made here"
g push -q origin main 2>/dev/null || g push -q origin HEAD:refs/heads/main
g push -q origin v1.2.3
[ "$(version --check-origin)" = "1.2.3 1.2.3.2" ] || fail "--check-origin with the tag on origin"
ok "--check-origin takes a tag that is on origin"
# A side branch's release, merged later, is nearer than a higher one.
g checkout -q -b side v1.2.3; commit fix; g tag v1.2.9; g checkout -q main
commit four; g tag v1.3.0; g push -q origin v1.3.0; commit five; commit six
g merge -q --no-edit side
[ "$(version)" = "1.3.0 1.3.0.4" ] || fail "highest tag: $(version)"
ok "the highest release tag in the history, not the nearest (1.3.0.4)"
g tag -d v1.3.0 >/dev/null; g tag v1.3.0 HEAD~1
version --check-origin >/dev/null 2>&1 && fail "a tag moved here passed --check-origin"
g tag -d v1.3.0 >/dev/null; g fetch -q origin tag v1.3.0
ok "--check-origin refuses a tag that differs from origin's"

say "make release-mac versions"
# The update key needs a release tag; MAC_VERSION can't be set from outside.
(cd "$work" && git init -q notags && git -C notags commit -q --allow-empty -m one)
out=$(GIT_DIR="$work/notags/.git" run_for 60 make -s -C "$root" release-mac MAC_SIGN="Aitvaras Release" \
    AITVARAS_UPDATE_PUBLIC_KEY=dGVzdA== MAC_VERSION="9.9.9 9.9.9" 2>&1) && fail "release-mac built with the key and no tag"
grep -q "needs a version from a release tag" <<< "$out" || { echo "$out" >&2; fail "release-mac: no reason"; }
ok "make release-mac refuses the update key without a release tag, MAC_VERSION given or not"
dry=$(GIT_DIR="$repo/.git" make -s -n -C "$root" release-mac MAC_SIGN="Aitvaras Release" AITVARAS_UPDATE_PUBLIC_KEY=dGVzdA== \
    MAC_VERSION="9.9.9 9.9.9" 2>/dev/null)
grep -q 'MARKETING_VERSION="1.3.0" CURRENT_PROJECT_VERSION="1.3.0.4"' <<< "$dry" || { echo "$dry" >&2; fail "release-mac version"; }
grep -q 9.9.9 <<< "$dry" && fail "release-mac took MAC_VERSION from outside"
ok "make release-mac with the key builds 1.3.0.4 after v1.3.0"

say "the fixture app"
printf '%s\n' '#include <signal.h>' '#include <stdio.h>' '#include <stdlib.h>' '#include <unistd.h>' \
    'static void quit(int s) { (void)s; const char *m = getenv("QUIT_MARKER"); if (m) { FILE *f = fopen(m, "w"); if (f) fclose(f); } _exit(0); }' \
    'int main(void) { signal(SIGTERM, quit); sleep(120); return 0; }' \
    | clang -x c - -o "$work/bin"
self_ents="$root/apps/macos/App/SelfSigned.entitlements"
key=$(printf 'test update key' | base64)
other_key=$(printf 'another update key' | base64)
# make_app <dir> <marketing> <build> <update key> [entitlements] → <dir>/Aitvaras.app, ad-hoc as Xcode leaves it
make_app() {
    local app="$1/Aitvaras.app" ents=${5:-$self_ents}
    rm -rf "$1"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Helpers/Helper.app/Contents/MacOS"
    cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>Aitvaras</string>
<key>CFBundleIdentifier</key><string>app.aitvaras.mac</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$2</string>
<key>CFBundleVersion</key><string>$3</string>
<key>SUPublicEDKey</key><string>$4</string>
<key>SUFeedURL</key><string>https://updates.invalid/appcast.xml</string>
<key>SURequireSignedFeed</key><true/>
<key>SUSignedFeedFailureExpirationInterval</key><integer>0</integer>
<key>SURequireFeedBundleIdentifier</key><true/>
<key>SUVerifyUpdateBeforeExtraction</key><true/>
<key>SUAllowsKeyRotationBeforeExtraction</key><false/>
<key>SUAllowsPackageUpdates</key><false/>
<key>SUAllowsAutomaticUpdates</key><false/>
<key>AitvarasQuitsOnSIGTERM</key><true/>
</dict></plist>
EOF
    sed -e 's/Aitvaras/Helper/; s/app.aitvaras.mac/app.aitvaras.mac.helper/' "$app/Contents/Info.plist" \
        > "$app/Contents/Helpers/Helper.app/Contents/Info.plist"
    cp "$work/bin" "$app/Contents/MacOS/Aitvaras"
    cp "$work/bin" "$app/Contents/MacOS/aitvaras-mcp"
    cp "$work/bin" "$app/Contents/Helpers/Helper.app/Contents/MacOS/Helper"
    codesign -s - -f "$app/Contents/MacOS/aitvaras-mcp" 2>/dev/null
    codesign -s - -f "$app/Contents/Helpers/Helper.app" 2>/dev/null
    codesign -s - -f -o runtime --entitlements "$ents" "$app" 2>/dev/null
}
apps="$work/Applications"
installed="$apps/Aitvaras.app"
# install_old <build> [certificate keychain]: a release-signed copy in the install folder
install_old() {
    local keychain=${2:-$kc_a} cert=$cert_a
    [ "$keychain" = "$kc_b" ] && cert=$cert_b
    make_app "$work/old" 1.2.3 "$1" "$key"
    security unlock-keychain -p "$kc_password" "$keychain"
    "$root/scripts/mac-sign.sh" "$work/old/Aitvaras.app" "$cert" --keychain "$keychain" >/dev/null 2>&1 \
        || { security lock-keychain "$keychain"; fail "signing the installed copy"; }
    security lock-keychain "$keychain"
    rm -rf "$apps"; mkdir -p "$apps"
    ditto "$work/old/Aitvaras.app" "$installed"
}
installed_build() { /usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "$installed/Contents/Info.plist"; }
# run_install <keychain> [VAR=value...] -- prompts answered; output in $out, status in $status
run_install() {
    local keychain=$1
    shift
    status=0
    out=$(env GIT_DIR="$repo/.git" GIT_WORK_TREE="$repo" AITVARAS_SIGNING_KEYCHAIN="$keychain" \
        AITVARAS_INSTALL_DIR="$apps" AITVARAS_INSTALL_BUILD_DIR="$work/build" AITVARAS_INSTALL_OPEN=0 \
        AITVARAS_INSTALL_PREBUILT="$work/new/Aitvaras.app" "$@" \
        KC_PASSWORD="${KC_PASSWORD:-$kc_password}" perl -e 'alarm shift; exec @ARGV' 300 expect "$work/answer.exp" "$install" 2>&1) || status=$?
}
# refused <case> <message> <keychain>: installed copy unchanged, keychain locked
refused() {
    [ "$status" != 0 ] || { echo "$out" >&2; fail "$1: installed"; }
    grep -Fq -- "$2" <<< "$out" || { echo "$out" >&2; fail "$1: no '$2'"; }
    [ "$(installed_build)" = 1.2.3 ] || fail "$1: the installed copy changed"
    [ -e "$apps/.Aitvaras.app.installing" ] && fail "$1: a half-installed copy was left"
    [ "$(state "$3")" = locked ] || fail "$1: the keychain was left unlocked"
    ok "$1"
}

say "a good install"
install_old 1.2.3
export QUIT_MARKER="$work/quit"
"$installed/Contents/MacOS/Aitvaras" &
running_pid=$!
pids+=("$running_pid")
sleep 0.5
make_app "$work/new" 1.3.0 1.3.0.4 "$key"
run_install "$kc_a"
[ "$status" = 0 ] || { echo "$out" >&2; fail "the good install failed"; }
[ "$(installed_build)" = 1.3.0.4 ] || fail "installed $(installed_build), not 1.3.0.4"
"$root/scripts/mac-sign-check.sh" "$installed" --self-signed "$cert_a" "$self_ents" >/dev/null \
    || fail "the installed copy isn't signed as a release"
kill -0 "$running_pid" 2>/dev/null && fail "the running copy wasn't quit"
[ -e "$work/quit" ] || fail "the running copy didn't get SIGTERM"
[ "$(state "$kc_a")" = locked ] || fail "the keychain was left unlocked"
[ "$(security list-keychains -d user)" = "$search_list" ] || fail "the search list changed"
grep -q "Uncommitted\|uncommitted" <<< "$out" && fail "a clean checkout was called uncommitted"
ok "installs 1.3.0.4 signed with the release certificate, quits the running copy, locks the keychain"
grep -q "password to unlock" <<< "$out" || fail "no password was asked"
[ "$(grep -c "password to unlock" <<< "$out")" = 1 ] || fail "the password was asked more than once"
ok "asks for the password once"

say "attacks"
install_old 1.2.3
run_install "$kc_b"
refused "another certificate in the keychain is refused before the password" "holds certificate $cert_b" "$kc_b"
grep -q "password to unlock" <<< "$out" && fail "the password was asked before the certificate check"

KC_PASSWORD=wrong-password run_install "$kc_a"
refused "a wrong password installs nothing" "stayed locked" "$kc_a"

printf '%s\n' '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>' \
    '<key>com.apple.security.cs.disable-library-validation</key><true/>' \
    '<key>com.apple.security.get-task-allow</key><true/></dict></plist>' > "$work/debug.entitlements"
make_app "$work/new" 1.3.0 1.3.0.4 "$key" "$work/debug.entitlements"
run_install "$kc_a"
refused "a check that fails after signing (get-task-allow) installs nothing, keychain locked" "get-task-allow" "$kc_a"

make_app "$work/new" 1.3.0 1.3.0.4 "$key"
stub="$work/stub"
mkdir -p "$stub"
cat > "$stub/codesign" <<'EOF'
#!/bin/sh
# Stops at the first signing so the test can end the run there.
case " $* " in
    *" --sign "*) if [ ! -e "$STUB_DIR/signing" ]; then
        ps -o pgid= -p $$ | tr -d ' ' > "$STUB_DIR/signing"; sleep 60; fi ;;
esac
exec /usr/bin/codesign "$@"
EOF
chmod +x "$stub/codesign"
rm -f "$stub/signing"
( run_install "$kc_a" PATH="$stub:$PATH" STUB_DIR="$stub"; echo "$status" > "$stub/status"; printf '%s' "$out" > "$stub/out" ) &
runner=$!
for _ in $(seq 300); do [ -s "$stub/signing" ] && break; sleep 0.1; done
[ -s "$stub/signing" ] || fail "the stopped run never reached signing"
[ "$(state "$kc_a")" = unlocked ] || fail "the keychain wasn't unlocked while signing"
kill -TERM -- "-$(cat "$stub/signing")" 2>/dev/null || true
wait "$runner" || true
status=$(cat "$stub/status"); out=$(cat "$stub/out")
refused "a run stopped while signing locks the keychain and installs nothing" "" "$kc_a"

make_app "$work/new" 1.3.0 1.3.0.4 "$key"
g tag v1.4.0
run_install "$kc_a"
refused "a build with the update key on a tag only made here is refused" "isn't on origin" "$kc_a"
g tag -d v1.4.0 >/dev/null

run_install "$kc_a" GIT_DIR="$work/notags/.git" GIT_WORK_TREE="$work/notags"
refused "a build with the update key without a release tag is refused" "No version" "$kc_a"

make_app "$work/new" 9.9.9 9.9.9 "$key"
run_install "$kc_a"
refused "a build claiming another version is refused" "not 1.3.0" "$kc_a"

make_app "$work/new" 1.3.0 1.3.0.4 "$other_key"
run_install "$kc_a"
refused "a build with another update key is refused" "update key isn't the expected one" "$kc_a"

# One setting of the update at a time: missing, turned round, or a text that
# only reads like the value.
settings="$root/scripts/mac-update-settings-check.sh"
make_app "$work/new" 1.3.0 1.3.0.4 "$key"
"$settings" "$work/new/Aitvaras.app" "$key" || fail "the good build's update settings are refused"
plist="$work/new/Aitvaras.app/Contents/Info.plist"
cp "$plist" "$work/good.plist"
bad_settings() {
    if "$settings" "$work/new/Aitvaras.app" "$key" > "$work/settings.out" 2>&1; then fail "$1 was accepted"; fi
    grep -Fq -- "$2" "$work/settings.out" || { cat "$work/settings.out" >&2; fail "$1: no '$2'"; }
    cp "$work/good.plist" "$plist"
}
for setting in SURequireSignedFeed:true:false SUSignedFeedFailureExpirationInterval:0:864000 \
    SURequireFeedBundleIdentifier:true:false SUVerifyUpdateBeforeExtraction:true:false \
    SUAllowsKeyRotationBeforeExtraction:false:true SUAllowsPackageUpdates:false:true \
    SUAllowsAutomaticUpdates:false:true; do
    IFS=: read -r name good bad <<< "$setting"
    plutil -remove "$name" "$plist"
    bad_settings "a build without $name" "$name"
    /usr/libexec/PlistBuddy -c "Set :$name $bad" "$plist"
    bad_settings "$name = $bad" "$name"
    plutil -replace "$name" -string "$good" "$plist"
    bad_settings "$name as a text" "$name"
done
plutil -remove SUFeedURL "$plist"
bad_settings "a build without a feed" "no update feed"
plutil -replace SUFeedURL -string http://updates.invalid/appcast.xml "$plist"
bad_settings "a feed without HTTPS" "no update feed"
echo garbage > "$plist"
bad_settings "an unreadable Info.plist" "update key isn't the expected one"
ok "every update setting that is missing or changed is refused"

plutil -replace SUVerifyUpdateBeforeExtraction -bool false "$plist"
run_install "$kc_a"
refused "a build with a changed update setting installs nothing" "SUVerifyUpdateBeforeExtraction isn't true" "$kc_a"

make_app "$work/new" 1.3.0 1.3.0.4 "$other_key"
run_install "$kc_a" AITVARAS_UPDATE_PUBLIC_KEY="$other_key"
refused "an update key other than the installed copy's is refused" "differs from the installed app's update key" "$kc_a"

run_install "$kc_a" MAC_SIGNING_CERT_SHA1="$cert_b"
refused "a certificate other than the installed copy's is refused" "but the installed app is signed with" "$kc_a"

install_old 1.3.0.9
make_app "$work/new" 1.3.0 1.3.0.4 "$key"
run_install "$kc_a"
[ "$status" != 0 ] && grep -q "older than the installed 1.3.0.9" <<< "$out" \
    && [ "$(installed_build)" = 1.3.0.9 ] && [ "$(state "$kc_a")" = locked ] \
    || { echo "$out" >&2; fail "an older version was installed"; }
ok "a version older than the installed one is refused"
run_install "$kc_a" ALLOW_OLDER=1
[ "$status" = 0 ] && [ "$(installed_build)" = 1.3.0.4 ] || { echo "$out" >&2; fail "ALLOW_OLDER=1"; }
ok "ALLOW_OLDER=1 installs it anyway"

say "a build without an update key"
# It can't update itself, and is installed like any other.
make_app "$work/old" 1.2.3 1.2.3 ""
security unlock-keychain -p "$kc_password" "$kc_a"
"$root/scripts/mac-sign.sh" "$work/old/Aitvaras.app" "$cert_a" --keychain "$kc_a" >/dev/null 2>&1 || fail "signing the copy without a key"
security lock-keychain "$kc_a"
rm -rf "$apps"; mkdir -p "$apps"
ditto "$work/old/Aitvaras.app" "$installed"
make_app "$work/new" 1.3.0 1.3.0.4 ""
run_install "$kc_a"
[ "$status" = 0 ] && [ "$(installed_build)" = 1.3.0.4 ] || { echo "$out" >&2; fail "a build without an update key wasn't installed"; }
ok "a build without an update key replaces another one without"

say "another app with the same name"
# Another app that is called Aitvaras.app too is never replaced.
rm -rf "$apps"; mkdir -p "$apps"
make_app "$work/other" 9.9.9 9.9.9 ""
/usr/libexec/PlistBuddy -c 'Set :CFBundleIdentifier org.example.other' "$work/other/Aitvaras.app/Contents/Info.plist"
codesign -s - -f "$work/other/Aitvaras.app" 2>/dev/null
ditto "$work/other/Aitvaras.app" "$installed"
run_install "$kc_a" MAC_SIGNING_CERT_SHA1="$cert_a"
[ "$status" != 0 ] && grep -q "is another app" <<< "$out" && [ "$(installed_build)" = 9.9.9 ] \
    && [ "$(state "$kc_a")" = locked ] \
    || { echo "$out" >&2; fail "another app called Aitvaras.app was replaced"; }
ok "another app called Aitvaras.app is never replaced"
install_old 1.2.3

out=$(AITVARAS_SIGNING_KEYCHAIN="$kc_a" AITVARAS_INSTALL_DIR=/Applications \
    AITVARAS_INSTALL_PREBUILT="$work/new/Aitvaras.app" run_for 30 "$install" 2>&1 </dev/null) \
    && fail "a prebuilt app was installed into /Applications"
grep -q "is for tests" <<< "$out" || { echo "$out" >&2; fail "no reason for refusing a prebuilt app"; }
ok "a prebuilt app (the tests' shortcut) is never installed into /Applications"

[ "$(security list-keychains -d user)" = "$search_list" ] || fail "the keychain search list changed"
echo
echo "all $passed install-mac checks passed"
