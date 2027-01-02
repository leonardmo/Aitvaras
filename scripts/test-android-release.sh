#!/usr/bin/env bash
# Tests the Android release's scripts (D32): the version, the signature, the
# check of a finished package, its update manifest, the key's setup and the
# install over the cable. Packages are made here with the SDK's own tools, in
# seconds and without Gradle; keys are throwaway, gh and adb are stand-ins.
# Runs in CI's "Android app" job.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
tmp=$(cd "$(mktemp -d)" && pwd -P)
trap 'rm -rf "$tmp"' EXIT
FAILED=0
exec < /dev/null # so no script asks in the terminal this runs in
ok() { echo "  ok    $1"; }
wrong() { echo "  WRONG $1" >&2; FAILED=1; }
is() { if [ "$2" = "$3" ]; then ok "$1"; else wrong "$1: '$2', not '$3'"; fi; }
# expect <pass|fail> <description> <text in the output> <command>...
expect() {
    local want=$1 what=$2 text=$3 got=pass
    shift 3
    out=$("$@" 2>&1) || got=fail
    if [ "$got" = "$want" ] && [[ "$out" == *"$text"* ]]; then ok "$what"; else wrong "$what ($got: $out)"; fi
}
# The maintainer's own settings never reach a test.
unset AITVARAS_ANDROID_KEYSTORE AITVARAS_UPDATE_PUBLIC_KEY SERIAL ALLOW_OLDER AITVARAS_INSTALL_PREBUILT

echo "versions"
version="$root/scripts/android-version.sh"
code() { local both; both=$("$version" "$1" 2>/dev/null) || { echo none; return; }; echo "${both#* }"; }
is "1.2.3" "$("$version" 1.2.3)" "1.2.3 102030000"
before=0
for v in 0.1.0 0.1.1 0.1.99 0.2.0 0.99.99 1.0.0 1.0.1 1.1.0 2.0.0 20.99.99; do
    now=$(code "$v")
    if [ "$now" -gt "$before" ] && [ "$now" -le 2100000000 ]; then ok "$v is higher ($now)"; else wrong "$v: $now after $before"; fi
    before=$now
done
for v in 21.0.0 1.100.0 1.0.100 1.2 1.2.3.4 01.2.3 1.2.3-beta.1 v1.2.3 x; do is "$v has none" "$(code "$v")" none; done

echo "packages"
sdk="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
platform="$sdk/platforms/$(ls "$sdk/platforms" | sort -V | tail -n 1)/android.jar"
aapt2=$("$root/scripts/android-sdk.sh" aapt2) zipalign=$("$root/scripts/android-sdk.sh" zipalign)
apksigner=$("$root/scripts/android-sdk.sh" apksigner)
openssl=$("$root/scripts/update-key.sh" openssl)
"$openssl" genpkey -algorithm ed25519 -out "$tmp/update.pem"
"$openssl" genpkey -algorithm ed25519 -out "$tmp/other.pem"
update=$("$root/scripts/update-key.sh" public < "$tmp/update.pem")
other_update=$("$root/scripts/update-key.sh" public < "$tmp/other.pem")
export THROWAWAY=throwaway-password ANDROID_SIGNING_PASSWORD_VARIABLE=THROWAWAY
for name in release stranger; do
    keytool -genkeypair -keystore "$tmp/$name.p12" -storetype PKCS12 -storepass:env THROWAWAY -alias aitvaras \
        -keyalg RSA -keysize 2048 -validity 2 -dname "CN=$name" > /dev/null 2>&1
done
fingerprint() { keytool -exportcert -keystore "$1" -storepass:env THROWAWAY -alias aitvaras 2>/dev/null | "$openssl" dgst -sha256 | sed 's/^.*= *//'; }
certificate=$(fingerprint "$tmp/release.p12") stranger=$(fingerprint "$tmp/stranger.p12")

# unsigned <file>: as the variables below say
defaults() {
    id=app.aitvaras.android name=0.4.0 number=4000000 debuggable=false key=$update extra=
    feed='<meta-data android:name="app.aitvaras.test-feed" android:value=""/>' libraries="core engine" machine='\xb7\x00'
}
unsigned() {
    local work
    work=$(mktemp -d "$tmp/package.XXXXXX")
    cat > "$work/AndroidManifest.xml" <<XML
<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="$id" android:versionCode="$number" android:versionName="$name">
  <uses-sdk android:minSdkVersion="33" android:targetSdkVersion="36"/>$extra
  <application android:debuggable="$debuggable"><meta-data android:name="app.aitvaras.update-key" android:value="$key"/>$feed</application>
</manifest>
XML
    "$aapt2" link --manifest "$work/AndroidManifest.xml" -I "$platform" -o "$work/out.apk"
    mkdir -p "$work/lib/arm64-v8a"
    [[ "$libraries" != *core* ]] || head -c 5000 /dev/zero > "$work/lib/arm64-v8a/libaitvaras_ffi.so"
    [[ "$libraries" != *engine* ]] || { printf "\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x03\x00$machine"; head -c 5000 /dev/zero; } > "$work/lib/arm64-v8a/libaitvaras-dictate.so"
    [[ "$libraries" != *intel* ]] || { mkdir "$work/lib/x86_64"; head -c 5000 /dev/zero > "$work/lib/x86_64/libother.so"; }
    [ -z "$(ls "$work/lib/arm64-v8a")" ] || (cd "$work" && zip -q -r out.apk lib)
    # Many files after them, as in a real package: a check that stops reading early fails on them.
    mkdir "$work/res"
    (cd "$work/res" && touch a_rather_long_name_of_a_resource_{1..3000} && cd .. && zip -q -r out.apk res)
    "$zipalign" -f -P 16 4 "$work/out.apk" "$1"
}
sign() { "$root/scripts/android-sign.sh" "$1" "$2" "${3:-$tmp/release.p12}"; }
check() { "$root/scripts/android-check.sh" "$1" 0.4.0 4000000 "${2:-$certificate}" "${3-$update}"; }
# refused <description> <message> [<keystore>]: the package the variables describe, signed
refused() {
    unsigned "$tmp/bad-unsigned.apk"
    sign "$tmp/bad-unsigned.apk" "$tmp/bad.apk" "${3:-$tmp/release.p12}" > /dev/null
    expect fail "$1" "$2" check "$tmp/bad.apk"
    defaults
}
defaults
unsigned "$tmp/unsigned.apk"
good="$tmp/Aitvaras-0.4.0-android-arm64.apk"
expect pass "a release is signed" "" sign "$tmp/unsigned.apk" "$good"
expect pass "and passes the check" "✓" check "$good"
colons=$(tr 'a-f' 'A-F' <<< "$certificate" | sed 's/../&:/g; s/:$//')
expect pass "the certificate as keytool writes it" "✓" check "$good" "$colons"
refused "another signature" "signed with $stranger" "$tmp/stranger.p12"
expect fail "not signed" "the signature doesn't hold" check "$tmp/unsigned.apk"
expect fail "no certificate to check against" "isn't a SHA-256" check "$good" "not-one"
# One byte in the middle of the core's library.
cp "$good" "$tmp/changed.apk"
python3 -I - "$tmp/changed.apk" <<'PY'
import sys, zipfile
path = sys.argv[1]
info = zipfile.ZipFile(path).getinfo("AndroidManifest.xml")
with open(path, "r+b") as f:
    f.seek(info.header_offset + 30 + len(info.filename) + 40)
    byte = f.read(1)
    f.seek(-1, 1)
    f.write(bytes([byte[0] ^ 1]))
PY
expect fail "a changed byte" "the signature doesn't hold" check "$tmp/changed.apk"
cp "$good" "$tmp/added.apk"
(cd "$tmp" && echo more > classes2.dex && zip -q added.apk classes2.dex)
expect fail "an added file" "the signature doesn't hold" check "$tmp/added.apk"
"$apksigner" sign --ks "$tmp/stranger.p12" --ks-type PKCS12 --ks-pass env:THROWAWAY --v1-signing-enabled false --out "$tmp/again.apk" "$good"
expect fail "signed again by somebody else" "signed with $stranger" check "$tmp/again.apk"
id=app.aitvaras.android.debug; refused "a debug app" "not the release app"
id=app.aitvaras.android.updatetest; refused "the app for update tests" "not the release app"
name=0.3.0; refused "another version" "its version is 0.3.0"
number=3000000; refused "another version code" "its version code is 3000000"
debuggable=true; refused "debuggable" "it is debuggable"
key=$other_update; refused "another update key" "another update key"
key=; refused "no update key" "another update key, or none"
feed='<meta-data android:name="app.aitvaras.test-feed" android:value="http://127.0.0.1:8080"/>'; refused "a test feed" "a test feed"
feed=; refused "no word of its feed" "doesn't say where"
extra='<uses-permission android:name="android.permission.UPDATE_PACKAGES_WITHOUT_USER_ACTION"/>'; refused "may replace itself without asking" "without asking"
libraries=engine; refused "without the core" "without the core"
libraries=core; refused "without the speech engine" "without a speech engine"
machine='\x3e\x00'; refused "a speech engine for another processor" "without a speech engine"
libraries="core engine intel"; refused "libraries for another processor" "aren't for arm64 alone"
expect fail "no package" "missing or empty" check "$tmp/none.apk"
expect fail "an update key that isn't one" "isn't one" check "$good" "$certificate" "x"

echo "signing"
expect fail "a wrong password" "not signed" env THROWAWAY=wrong-password "$root/scripts/android-sign.sh" "$tmp/unsigned.apk" "$tmp/nothing.apk" "$tmp/release.p12"
[ ! -e "$tmp/nothing.apk" ] && ok "a wrong password leaves no package" || wrong "a wrong password leaves no package"
expect fail "no key" "no keystore" sign "$tmp/unsigned.apk" "$tmp/nothing.apk" "$tmp/none.p12"
printf 'x' | cat - "$tmp/unsigned.apk" > "$tmp/shifted.apk"
expect fail "not aligned" "isn't aligned" sign "$tmp/shifted.apk" "$tmp/nothing.apk"

echo "update manifest"
manifest="$tmp/aitvaras-android-update.json"
"$root/scripts/android-manifest.sh" 0.4.0 "$good" > "$manifest"
is "names the product, the version and the file" "$(jq -r '[.product, .version, .assets[0].target, .assets[0].file, (.assets | length)] | join(" ")' "$manifest")" \
    "aitvaras-android 0.4.0 android-aarch64 Aitvaras-0.4.0-android-arm64.apk 1"
is "has the package's SHA-256" "$(jq -r '.assets[0].sha256' "$manifest")" "$("$openssl" dgst -sha256 "$good" | sed 's/^.*= *//')"
printf '%s' "$update" > "$tmp/built.txt"
printf '%s' "$other_update" > "$tmp/built-other.txt"
expect pass "is signed with the update key" "" env UPDATE_SIGNING_KEY="$(cat "$tmp/update.pem")" "$root/scripts/sign-update-manifest.sh" "$manifest" "$tmp/built.txt"
expect fail "not with a key the app doesn't carry" "doesn't verify" env UPDATE_SIGNING_KEY="$(cat "$tmp/update.pem")" "$root/scripts/sign-update-manifest.sh" "$manifest" "$tmp/built-other.txt"
expect fail "none without a package" "no package" "$root/scripts/android-manifest.sh" 0.4.0 "$tmp/none.apk"

echo "the key"
# keytool gets the password from the environment in place of the terminal.
mkdir "$tmp/bin" "$tmp/drive" "$tmp/gh"
real=$(command -v keytool)
cat > "$tmp/bin/keytool" <<SH
#!/bin/sh
[ "\$1" != -help ] || exit 0
exec "$real" "\$@" -storepass:env THROWAWAY
SH
# gh: keeps what it is given in files; refuses nothing by itself.
cat > "$tmp/bin/gh" <<'SH'
#!/usr/bin/env bash
state="$GH_STATE"
echo "$*" >> "$state/log"
[ ! -e "$state/offline" ] || exit 1
case "$1 $2" in
    "variable list") cat "$state/variable" 2>/dev/null || true ;;
    "variable set") printf '%s' "$5" > "$state/variable" ;;
    "variable get") exit 1 ;;
    "repo view") echo example/app ;;
    "secret set") cat > "$state/$3" ;;
    "api --silent") case $4 in PUT) ;; POST) echo "tag v*" > "$state/rules" ;; esac ;;
    "api repos/"*) cat "$state/rules" 2>/dev/null || true ;;
    *) exit 1 ;;
esac
SH
chmod +x "$tmp/bin/keytool" "$tmp/bin/gh"
export GH_STATE="$tmp/gh"
made="$tmp/keys/android.p12"
key() { PATH="$tmp/bin:$PATH" AITVARAS_ANDROID_KEYSTORE="$made" "$root/scripts/android-key.sh" "$@"; }
yes_key() { echo y | key "$@"; }
mode() { stat -c %a "$1" 2>/dev/null || stat -f %Lp "$1"; }
touch "$tmp/gh/offline"
expect fail "none while GitHub can't be asked" "Can't ask GitHub" key create
rm "$tmp/gh/offline"
echo "$stranger" > "$tmp/gh/variable"
expect fail "none when GitHub has one" "already has a release key" key create
rm "$tmp/gh/variable"
[ ! -e "$made" ] && ok "a refusal makes no key" || wrong "a refusal makes no key"
expect fail "a password too short for a key" "" env THROWAWAY=short PATH="$tmp/bin:$PATH" AITVARAS_ANDROID_KEYSTORE="$made" "$root/scripts/android-key.sh" create
[ ! -e "$made" ] && ok "a failure keeps no key" || wrong "a failure keeps no key"
printf '#!/bin/sh\nexit 1\n' > "$tmp/bin/openssl"; chmod +x "$tmp/bin/openssl"
expect fail "a certificate that can't be read" "nothing was kept" key create
rm "$tmp/bin/openssl"
[ ! -e "$made" ] && [ ! -e "$made.sha256" ] && ok "keeps no key either" || wrong "keeps no key either"
expect pass "a key is made" "certificate" key create
is "only its owner reads it" "$(mode "$made")" 600
is "its certificate is beside it" "$(cat "$made.sha256")" "$(fingerprint "$made")"
expect fail "never a second one" "exists already" key create
expect pass "a backup" "opens and holds the release key" key backup "$tmp/drive"
expect fail "a password that doesn't open the copy" "doesn't open" env THROWAWAY=wrong-password PATH="$tmp/bin:$PATH" AITVARAS_ANDROID_KEYSTORE="$made" "$root/scripts/android-key.sh" backup "$tmp/drive"
cp "$tmp/stranger.p12" "$tmp/drive/aitvaras-android.p12"
expect fail "over another key" "is another key" key backup "$tmp/drive"
cmp -s "$tmp/stranger.p12" "$tmp/drive/aitvaras-android.p12" && ok "the other key stays" || wrong "the other key stays"
: > "$tmp/gh/log"
expect fail "GitHub only after a yes" "Nothing was changed" key github < /dev/null
is "nothing is sent without one" "$(grep -cE 'set|api' "$tmp/gh/log" || true)" 0
echo "branch main,tag v*" > "$tmp/gh/rules"
expect fail "no secret while a branch may use it" "No secret was set" yes_key github
[ ! -e "$tmp/gh/ANDROID_SIGNING_P12" ] && ok "really none" || wrong "really none"
rm "$tmp/gh/rules"
expect pass "GitHub gets the key" "✓" yes_key github
is "the whole key" "$(base64 --decode < "$tmp/gh/ANDROID_SIGNING_P12" | "$openssl" dgst -sha256)" "$("$openssl" dgst -sha256 < "$made")"
is "in the environment for release tags" "$(grep -c '^secret set ANDROID_SIGNING_P12.* --env release$' "$tmp/gh/log")" 2
is "and its certificate" "$(cat "$tmp/gh/variable")" "$(cat "$made.sha256")"
echo "$stranger" > "$tmp/gh/variable"
expect fail "never over another key" "another release key" yes_key github

# The same with the real keytool in a terminal, where it asks: it must hide what is typed.
mkdir "$tmp/asks" "$tmp/drive2"
ln -s "$tmp/bin/gh" "$tmp/asks/gh"
rm "$tmp/gh/variable"
typed() { PATH="$tmp/asks:$PATH" JAVA_TOOL_OPTIONS=-Duser.language=en TYPED="$THROWAWAY" AITVARAS_ANDROID_KEYSTORE="$tmp/typed/android.p12" "$root/scripts/test-hidden-input.py" "$@"; }
expect pass "a typed password of a new key is never shown" "none shown" typed 3 "$root/scripts/android-key.sh" create
expect pass "nor that of a backup" "none shown" typed 1 "$root/scripts/android-key.sh" backup "$tmp/drive2"
expect fail "nor by a pipe behind it" "without a pipe" typed 1 bash -c "'$root/scripts/android-key.sh' backup '$tmp/drive2' | cat; exit \${PIPESTATUS[0]}"
# keytool takes a moment longer here, so the second paste comes while the script still runs.
mkdir "$tmp/slow"
printf '#!/bin/sh\n"%s" "$@"; code=$?; sleep 2; exit $code\n' "$real" > "$tmp/slow/keytool"; chmod +x "$tmp/slow/keytool"
pasted() { PATH="$tmp/slow:$tmp/asks:$PATH" EARLY='to check the copy' TYPED="$THROWAWAY" AITVARAS_ANDROID_KEYSTORE="$tmp/typed/android.p12" "$root/scripts/test-hidden-input.py" 1 "$@"; }
expect pass "nor when it is pasted too soon, and the shell gets none of it" "none shown" pasted bash -c "'$root/scripts/android-key.sh' backup '$tmp/drive2' || exit; ! read -r -t 2 rest || exit 7"
expect pass "typing is shown again afterwards" "none shown" pasted bash -c "'$root/scripts/android-key.sh' backup '$tmp/drive2' || exit; stty -a | grep -q '[^-]echo '"
expect fail "nor by a pipe behind make install-android" "without a pipe" typed 0 env -u ANDROID_SIGNING_PASSWORD_VARIABLE bash -c "'$root/scripts/install-android.sh' | cat; exit \${PIPESTATUS[0]}"
expect fail "nor by one behind signing" "without a pipe" typed 1 env -u ANDROID_SIGNING_PASSWORD_VARIABLE bash -c "'$root/scripts/android-sign.sh' '$tmp/unsigned.apk' '$tmp/typed.apk' '$tmp/typed/android.p12' | cat; exit \${PIPESTATUS[0]}"
expect pass "nor when signing at the cable" "none shown" typed 1 env -u ANDROID_SIGNING_PASSWORD_VARIABLE "$root/scripts/android-sign.sh" "$tmp/unsigned.apk" "$tmp/typed.apk" "$tmp/typed/android.p12"

echo "install over the cable"
# A repository of its own, with an origin that has the release's tag.
repo="$tmp/repo"
mkdir -p "$repo/scripts"
cp "$root"/scripts/{android-*,install-android,mac-version,update-key}.sh "$repo/scripts/"
g() { git -C "$repo" -c user.name=Test -c user.email=test@example.org "$@" > /dev/null 2>&1; }
git init -q -b main "$repo"; git init -q --bare "$tmp/origin"
g add . ; g commit -m one; g tag v0.4.0; g remote add origin "$tmp/origin"; g push origin main v0.4.0
cat > "$tmp/bin/adb" <<'SH'
#!/usr/bin/env bash
echo "$*" >> "$ADB_STATE/log"
case "$*" in
    devices) printf 'List of devices attached\n'; cat "$ADB_STATE/devices"; echo ;;
    *dumpsys*) cat "$ADB_STATE/installed" 2>/dev/null || true ;;
    *install*) [ ! -e "$ADB_STATE/refuses" ] || exit 1 ;;
esac
SH
chmod +x "$tmp/bin/adb"
mkdir "$tmp/adb"; export ADB_STATE="$tmp/adb"
echo "$certificate" > "$tmp/release.p12.sha256"
install() {
    : > "$tmp/adb/log"
    ADB="$tmp/bin/adb" AITVARAS_ANDROID_KEYSTORE="${keystore:-$tmp/release.p12}" AITVARAS_UPDATE_PUBLIC_KEY="$update" \
        AITVARAS_INSTALL_ANDROID_DIR="$tmp/build" AITVARAS_INSTALL_PREBUILT="${prebuilt:-$tmp/unsigned.apk}" "$repo/scripts/install-android.sh"
}
untouched() { is "$1: nothing is installed" "$(grep -c install "$tmp/adb/log" || true)" 0; }
printf 'one\tdevice\n' > "$tmp/adb/devices"
expect pass "on the only phone" "0.4.0 (4000000) is on one" install
is "on that phone, keeping its data" "$(grep -c "^-s one install -r $tmp/build/Aitvaras-0.4.0-4000000.apk$" "$tmp/adb/log")" 1
printf 'one\tdevice\ntwo\tdevice\nthree\tunauthorized\n' > "$tmp/adb/devices"
expect fail "two phones" "name one" install; untouched "two phones"
SERIAL=two expect pass "the phone that was named" "is on two" install
SERIAL=three expect fail "a phone that hasn't allowed it" "hasn't allowed" install; untouched "not allowed"
printf 'one\tdevice\n' > "$tmp/adb/devices"
echo '    versionCode=4000001 minSdk=33' > "$tmp/adb/installed"
expect fail "over a newer one" "older than the installed 4000001" install; untouched "over a newer one"
rm "$tmp/adb/installed"
keystore="$tmp/stranger.p12"; echo "$certificate" > "$tmp/stranger.p12.sha256"
expect fail "another key than its certificate says" "not with the release certificate" install; untouched "another key"
keystore="$tmp/none.p12"; expect fail "no key" "No release key" install; keystore=
name=0.5.0; unsigned "$tmp/newer.apk"; defaults
prebuilt="$tmp/newer.apk"; expect fail "a build of another version" "its version is 0.5.0" install; untouched "another version"; prebuilt=
touch "$tmp/adb/refuses"; expect fail "Android refuses" "unchanged" install; rm "$tmp/adb/refuses"
[ -z "$(ls "$tmp/build" | grep apk || true)" ] && ok "no signed package is left behind" || wrong "no signed package is left behind"

[ "$FAILED" -eq 0 ] && echo "✓ Android release tests passed"
exit "$FAILED"
