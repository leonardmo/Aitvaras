#!/usr/bin/env bash
# Updates the Android app on a phone connected by cable from this checkout,
# signed and checked as a release is (D32): `make install-android`.
#
#   scripts/install-android.sh    build, check, sign, check, install
#
# The release app (app.aitvaras.android), shrunk, with the core and the speech
# engine. Its version is the last release's plus the commits since
# (scripts/android-version.sh): newer than that release, older than the next,
# so the app's own Update takes the next one. The app's data stays. Android
# refuses an older version, and one signed with another key.
#
# Everything is built and checked before apksigner asks in the terminal for
# the key's password. Nothing here reads the password.
#
# Settings (environment):
#   SERIAL                      the phone (adb devices), needed with several
#   AITVARAS_ANDROID_KEYSTORE   the release key (default ~/.aitvaras-signing/android.p12),
#                               made by scripts/android-key.sh
#   AITVARAS_UPDATE_PUBLIC_KEY  the update key to build in; default: the
#                               repository's AITVARASD_UPDATE_PUBLIC_KEY
#   AITVARAS_INSTALL_ANDROID_DIR  the kept build folder
#                               (default ~/Library/Caches/Aitvaras/install-android)
# For scripts/test-android-release.sh only:
#   ADB                         a stand-in for adb
#   AITVARAS_INSTALL_PREBUILT   an unsigned package to use instead of building
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
package=app.aitvaras.android
keystore=${AITVARAS_ANDROID_KEYSTORE:-$HOME/.aitvaras-signing/android.p12}
build_dir=${AITVARAS_INSTALL_ANDROID_DIR:-$HOME/Library/Caches/Aitvaras/install-android}
# Gradle has no default of its own.
export ANDROID_HOME=${ANDROID_HOME:-$HOME/Library/Android/sdk}
adb=${ADB:-$ANDROID_HOME/platform-tools/adb}
# Hides what is typed from before the password is announced until this ends:
# keytool, apksigner, openssl and gh hide it only from their own prompt on, and
# somebody may paste it a moment earlier.
hide() { [ ! -t 0 ] || stty -echo; }
# A password pasted twice must not reach the shell: what nobody read is dropped.
show() { [ ! -t 0 ] || { perl -MPOSIX -e 'tcflush(0, TCIFLUSH)'; stty echo; }; }
say() { printf '\n== %s\n' "$*"; }
die() { echo "✗ $*" >&2; exit 1; }

# android-sign.sh refuses too, but only after the build.
[ -n "${ANDROID_SIGNING_PASSWORD_VARIABLE:-}" ] || [ ! -t 0 ] || [ -t 1 ] || die "Run this without a pipe or a file behind it: the password would be shown while you type."
command -v "$adb" > /dev/null || die "No adb at $adb (the SDK's platform tools, or set ANDROID_HOME)."
[ -s "$keystore" ] || die "No release key at $keystore: scripts/android-key.sh create (CONTRIBUTING.md, \"Android releases\")."
certificate=$(cat "$keystore.sha256" 2>/dev/null || true)
[[ "$certificate" =~ ^[0-9a-f]{64}$ ]] || die "No certificate in $keystore.sha256 (scripts/android-key.sh create writes it)."

say "Which phone"
devices=$("$adb" devices | awk -F'\t' '$2 == "device" { print $1 }')
serial=${SERIAL:-}
if [ -z "$serial" ]; then
    [ "$(grep -c . <<< "$devices" || true)" = 1 ] || die "Connect one phone with USB debugging on, or name one: SERIAL=<serial> make install-android. Connected: $(tr '\n' ' ' <<< "$devices")"
    serial=$devices
fi
grep -qxF "$serial" <<< "$devices" || die "$serial isn't connected, or hasn't allowed this computer. Connected: $(tr '\n' ' ' <<< "$devices")"

key=${AITVARAS_UPDATE_PUBLIC_KEY:-}
if [ -z "$key" ] && command -v gh > /dev/null; then key=$(gh variable get AITVARASD_UPDATE_PUBLIC_KEY 2>/dev/null || true); fi
scripts/update-key.sh check "$key" || die "Which update key? Set AITVARAS_UPDATE_PUBLIC_KEY (gh variable get AITVARASD_UPDATE_PUBLIC_KEY)."
both=$(scripts/android-version.sh --check-origin) || die "No version for this checkout."
version=${both% *} code=${both#* }
current=$("$adb" -s "$serial" shell dumpsys package "$package" < /dev/null | sed -nE 's/^ *versionCode=([0-9]+).*$/\1/p' | sort -n | tail -n 1)
[ -z "$current" ] || [ "$code" -ge "$current" ] || die "This checkout is $code, older than the installed $current. Android doesn't go back without deleting the app's data."
echo "$serial: version $version ($code)${current:+, over $current}, certificate $certificate"
[ -z "$(git status --porcelain)" ] || echo "Uncommitted changes are included; the version doesn't show them."

mkdir -p "$build_dir"
exec 9>> "$build_dir/lock"
perl -MFcntl=:flock -e 'open(my $f, ">&=", 9) or die; flock($f, LOCK_EX | LOCK_NB) or exit 1' \
    || die "Another install-android is running with $build_dir."
if [ -n "${AITVARAS_INSTALL_PREBUILT:-}" ]; then
    built=$AITVARAS_INSTALL_PREBUILT
else
    say "Building (kept in $build_dir)"
    AITVARAS_ANDROID_VERSION=$both AITVARAS_UPDATE_PUBLIC_KEY=$key \
        CARGO_TARGET_DIR="$build_dir/cargo" AITVARAS_ANDROID_BUILD_DIR="$build_dir/gradle" make release-android
    built="$build_dir/gradle/app/outputs/apk/release/app-release-unsigned.apk"
fi

signed="$build_dir/Aitvaras-$version-$code.apk"
trap 'rm -f "$signed"; show' EXIT
hide
say "Signing: the release key's password"
printf '\a'
scripts/android-sign.sh "$built" "$signed" "$keystore"
show
say "Checking it as a release"
scripts/android-check.sh "$signed" "$version" "$code" "$certificate" "$key"

say "Installing on $serial"
"$adb" -s "$serial" install -r "$signed" || die "Android didn't install it; the app on the phone is unchanged."
echo "✓ Aitvaras $version ($code) is on $serial."
