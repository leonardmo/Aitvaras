#!/usr/bin/env bash
# Updates the installed Mac app ("Aitvaras") from this checkout in a
# few minutes, signed and checked as a release is (D32): `make install-mac`.
#
#   scripts/install-mac.sh                  build, sign, check, install, open
#   scripts/install-mac.sh setup <p12>      once: the signing keychain
#
# Builds incrementally in one kept folder outside every worktree, so the
# core's dependencies and Xcode's intermediates stay between runs, also
# across worktrees and `make clean`. Xcode signs ad-hoc; then, as the
# release does, scripts/mac-sign.sh signs every nested piece and the app
# with the release certificate (hardened runtime, secure timestamp,
# App/SelfSigned.entitlements only) and scripts/mac-sign-check.sh checks
# the result. Only then is the installed app quit, removed and replaced.
# Any failure before that leaves the installed app as it was.
#
# The certificate lives in a keychain file of its own, never the login
# keychain and never on the keychain search list, with a key only
# /usr/bin/codesign may use. The script asks once in the terminal for its
# password when the build is done, signs, and locks it again, in a trap on
# any exit. The keychain also locks itself after 15 minutes and on sleep.
#
# The version is the last release tag's, plus the commits since
# (scripts/mac-version.sh), so the copy sorts above that release and below
# the next one. With the update key built in, its Update button takes the
# next real release, and an older release can't replace newer local code.
# A build older than the installed copy is refused (ALLOW_OLDER=1 installs
# it anyway; the app refuses data from a newer version untouched).
#
# The app's data is never touched: the app backs its database up itself
# before a new version migrates it. The installed app is quit like ⌘Q
# (SIGTERM, which it answers by quitting normally) and the script waits for
# it, so nothing is cut off mid-write.
#
# Settings (environment):
#   AITVARAS_SIGNING_KEYCHAIN   the signing keychain
#                               (default ~/Library/Keychains/aitvaras-signing.keychain-db)
#   MAC_SIGNING_CERT_SHA1       the release certificate's SHA-1; default: the
#                               installed app's. Both must agree when both exist.
#   AITVARAS_UPDATE_PUBLIC_KEY  the update key to build in; default: the
#                               installed app's. Both must agree when both exist.
#   ALLOW_OLDER=1               install a build older than the installed one
#   AITVARAS_INSTALL_BUILD_DIR  the kept build folder
#                               (default ~/Library/Caches/Aitvaras/install-mac)
# For scripts/test-install-mac.sh only:
#   AITVARAS_INSTALL_DIR        where the app goes (default /Applications)
#   AITVARAS_INSTALL_OPEN=0     don't open the installed app
#   AITVARAS_INSTALL_PREBUILT   an unsigned app to use instead of building;
#                               it is signed and checked like a build
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
app_name="Aitvaras"
# Before 0.2.0 the app was called "Aitvaras Next"; an install replaces that copy.
old_name="Aitvaras Next"
bundle_id=app.aitvaras.next
keychain=${AITVARAS_SIGNING_KEYCHAIN:-$HOME/Library/Keychains/aitvaras-signing.keychain-db}
install_dir=${AITVARAS_INSTALL_DIR:-/Applications}
build_dir=${AITVARAS_INSTALL_BUILD_DIR:-$HOME/Library/Caches/Aitvaras/install-mac}
entitlements="$root/apps/macos/App/SelfSigned.entitlements"
installed="$install_dir/$app_name.app"
old_installed="$install_dir/$old_name.app"

say() { printf '\n== %s\n' "$*"; }
die() { echo "✗ $*" >&2; exit 1; }
plist_get() { /usr/libexec/PlistBuddy -c "Print :$2" "$1/Contents/Info.plist" 2>/dev/null || true; }
upper_sha1() { tr -d ': ' | tr 'a-f' 'A-F'; }

# Whether the keychain file is locked, read without unlocking it or asking
# anything (security's own commands either can't tell or ask to unlock).
keychain_state() { # <keychain> → locked | unlocked; fails if it can't tell
    /usr/bin/python3 -I - "$1" <<'EOF'
import ctypes, sys
sec = ctypes.cdll.LoadLibrary("/System/Library/Frameworks/Security.framework/Security")
keychain = ctypes.c_void_p()
status = ctypes.c_uint32()
if sec.SecKeychainOpen(sys.argv[1].encode(), ctypes.byref(keychain)) != 0:
    sys.exit(2)
if sec.SecKeychainGetStatus(keychain, ctypes.byref(status)) != 0:
    sys.exit(2)
print("unlocked" if status.value & 1 else "locked")
EOF
}

# The keychain must be a file of its own: not the login keychain, not on
# the search list (where other tools would find the certificate).
keychain_apart() {
    case $(basename "$keychain") in
        login.keychain*|System.keychain*) die "$keychain is a system keychain; the certificate needs a keychain of its own." ;;
    esac
    local real list
    real=$(cd "$(dirname "$keychain")" 2>/dev/null && pwd -P)/$(basename "$keychain")
    list=$(security list-keychains -d user | tr -d '"' | sed 's/^[[:space:]]*//')
    while IFS= read -r entry; do
        [ -n "$entry" ] || continue
        local resolved
        resolved=$(cd "$(dirname "$entry")" 2>/dev/null && pwd -P)/$(basename "$entry")
        if [ "$resolved" = "$real" ] || [ "$entry" = "$keychain" ]; then
            die "$keychain is on the keychain search list, where every tool finds it. Take it off: security list-keychains -d user -s <the other keychains>"
        fi
    done <<< "$list"
}

# The one code-signing identity in the keychain (its SHA-1). Works while the
# keychain is locked, without asking.
keychain_identity() {
    local ids
    ids=$(security find-identity -p codesigning "$keychain" \
        | awk '/^ *[0-9]+\) [0-9A-F]{40} / {print $2}' | sort -u)
    [ "$(printf '%s\n' "$ids" | grep -c .)" = 1 ] \
        || die "$keychain must hold exactly one code-signing identity; it holds $(printf '%s\n' "$ids" | grep -c .)."
    printf '%s\n' "$ids"
}

# The leaf certificate's SHA-1 of a signed app, or nothing.
app_certificate() {
    local scratch
    scratch=$(mktemp -d "${TMPDIR:-/tmp}/aitvaras-install-cert.XXXXXX")
    if codesign -d --extract-certificates="$scratch/c" "$1" >/dev/null 2>&1 && [ -s "$scratch/c0" ]; then
        shasum -a 1 "$scratch/c0" | awk '{print toupper($1)}'
    fi
    rm -rf "$scratch"
}

# Sparkle's order for versions of numbers only: part by part, and one more
# part sorts above none (1.2.3.1 > 1.2.3). Fails if a < b.
version_at_least() { # <a> <b>
    awk -v a="$1" -v b="$2" 'BEGIN {
        n = split(a, x, "."); m = split(b, y, ".")
        for (i = 1; i <= (n > m ? n : m); i++) {
            if (i > n) exit 1
            if (i > m) exit 0
            if (x[i] + 0 > y[i] + 0) exit 0
            if (x[i] + 0 < y[i] + 0) exit 1
        }
        exit 0
    }'
}

setup() { # <p12>
    local p12=${1:-}
    [ -n "$p12" ] || die "usage: make install-mac-setup P12=<path to signing.p12>"
    [ -f "$p12" ] || die "no such file: $p12"
    [ -e "$keychain" ] && die "$keychain exists already. To make it again: security delete-keychain \"$keychain\""
    local expected=${MAC_SIGNING_CERT_SHA1:-}
    if [ -z "$expected" ] && command -v gh >/dev/null; then
        expected=$(gh variable get MAC_SIGNING_CERT_SHA1 2>/dev/null || true)
    fi
    if [ -z "$expected" ] && [ -d "$installed" ]; then
        expected=$(app_certificate "$installed")
    fi
    expected=$(printf '%s' "$expected" | upper_sha1)
    printf '%s' "$expected" | grep -Eq '^[0-9A-F]{40}$' \
        || die "Which certificate? Set MAC_SIGNING_CERT_SHA1 (gh variable get MAC_SIGNING_CERT_SHA1)."
    local search_list
    search_list=$(security list-keychains -d user)
    mkdir -p "$(dirname "$keychain")"
    umask 077
    # Anything short of a complete keychain is removed again.
    trap 'security delete-keychain "$keychain" 2>/dev/null || true' EXIT
    trap 'exit 130' INT TERM HUP

    say "A new keychain for the release certificate: choose its password (keep it with the .p12)"
    security create-keychain "$keychain"
    # Locks itself after 15 minutes and on sleep, even if a run is killed.
    security set-keychain-settings -l -u -t 900 "$keychain"
    if [ "$(security list-keychains -d user)" != "$search_list" ]; then
        # Some macOS versions add a new keychain to the search list. Paths
        # may hold spaces: one array entry per line.
        local entries=() entry
        while IFS= read -r entry; do
            entry=$(printf '%s' "$entry" | sed 's/^[[:space:]]*"//; s/"[[:space:]]*$//')
            [ -n "$entry" ] && entries+=("$entry")
        done <<< "$search_list"
        [ "${#entries[@]}" -gt 0 ] || die "can't read the keychain search list to restore it"
        security list-keychains -d user -s "${entries[@]}"
    fi
    say "The .p12's password"
    # Not extractable, and usable by /usr/bin/codesign only.
    security import "$p12" -k "$keychain" -x -T /usr/bin/codesign -f pkcs12 >/dev/null
    say "The new keychain's password again (lets codesign use the key without asking)"
    security set-key-partition-list -S apple-tool:,apple: -s "$keychain" >/dev/null
    local identity
    identity=$(keychain_identity)
    [ "$identity" = "$expected" ] \
        || die "$p12 holds certificate $identity, not the release certificate $expected."
    # Only codesign may use the private key.
    local apps
    apps=$(security dump-keychain -a "$keychain" 2>/dev/null \
        | awk '/entry [0-9]+:/ { take = 0 }
               /authorizations \([0-9]+\):/ { take = / (sign|decrypt)( |$)/; next }
               take && /applications: <null>/ { print "any" }
               take && /^ *[0-9]+: / { print $2 }' | sort -u)
    [ "$apps" = /usr/bin/codesign ] || die "the key's access list isn't codesign only: ${apps:-none}"
    security lock-keychain "$keychain"
    [ "$(security list-keychains -d user)" = "$search_list" ] || die "the keychain search list changed"
    trap - EXIT
    echo "✓ $keychain: certificate $identity, usable by codesign only, locked, not on the search list."
    echo "  Keep $p12 on offline media only; this copy isn't needed any more."
}

install() {
    [ "$(uname -m)" = arm64 ] || die "Apple Silicon only."
    if [ -n "${AITVARAS_INSTALL_PREBUILT:-}" ] && [ "$(cd "$install_dir" 2>/dev/null && pwd -P)" = /Applications ]; then
        die "AITVARAS_INSTALL_PREBUILT is for tests, which never install into /Applications."
    fi
    [ -f "$keychain" ] || die "No signing keychain at $keychain: make install-mac-setup P12=<path to signing.p12> (CONTRIBUTING.md, \"Mac updates\")."
    keychain_apart

    say "What to build"
    # The copy this install replaces: the app under its name, else under its
    # earlier one. Its version, certificate and update key are what the new
    # copy is checked against. Another app of the same name (the earlier
    # Swift Aitvaras installs as Aitvaras.app too) is never replaced.
    local existing= copy
    for copy in "$old_installed" "$installed"; do
        [ -d "$copy" ] || continue
        [ "$(plist_get "$copy" CFBundleIdentifier)" = "$bundle_id" ] \
            || die "$copy is another app, not this one ($bundle_id). Move it away first; nothing was installed."
        # Both would be replaced, and only one can be checked against.
        [ -z "$existing" ] \
            || die "Both $old_installed and $installed are installed. Remove the one you don't use, then run this again; nothing was installed."
        existing=$copy
    done
    local current=
    [ -n "$existing" ] && current=$(plist_get "$existing" CFBundleVersion)
    # The certificate every installed copy trusts: the installed one's.
    local expected=${MAC_SIGNING_CERT_SHA1:-} have=
    expected=$(printf '%s' "$expected" | upper_sha1)
    [ -n "$existing" ] && have=$(app_certificate "$existing")
    if [ -n "$expected" ] && [ -n "$have" ] && [ "$expected" != "$have" ]; then
        die "MAC_SIGNING_CERT_SHA1 is $expected, but the installed app is signed with $have."
    fi
    expected=${expected:-$have}
    printf '%s' "$expected" | grep -Eq '^[0-9A-F]{40}$' \
        || die "Which certificate? Nothing is installed: set MAC_SIGNING_CERT_SHA1 (gh variable get MAC_SIGNING_CERT_SHA1)."
    # Checked before the build, without unlocking: a wrong certificate stops here.
    local identity
    identity=$(keychain_identity)
    [ "$identity" = "$expected" ] \
        || die "$keychain holds certificate $identity, not the release certificate $expected."

    local key=${AITVARAS_UPDATE_PUBLIC_KEY:-} installed_key=
    [ -n "$existing" ] && installed_key=$(plist_get "$existing" SUPublicEDKey)
    if [ -n "$key" ] && [ -n "$installed_key" ] && [ "$key" != "$installed_key" ]; then
        die "AITVARAS_UPDATE_PUBLIC_KEY differs from the installed app's update key."
    fi
    key=${key:-$installed_key}

    local version marketing build
    if [ -n "$key" ]; then
        version=$("$root/scripts/mac-version.sh" --check-origin) || die "No version for a build with the update key."
    else
        version=$("$root/scripts/mac-version.sh") || die "No version for this checkout."
    fi
    marketing=${version% *}
    build=${version#* }
    if [ -n "$current" ] && ! version_at_least "$build" "$current"; then
        [ "${ALLOW_OLDER:-}" = 1 ] \
            || die "This checkout is $build, older than the installed $current. ALLOW_OLDER=1 installs it anyway."
        echo "Installing $build over the newer $current (ALLOW_OLDER=1)."
    fi
    echo "Version $marketing ($build), certificate $expected, $( [ -n "$key" ] && echo "with the update key" || echo "without an update key: it can't update itself" )."
    if [ -n "$(git -C "$root" status --porcelain 2>/dev/null)" ]; then
        echo "Uncommitted changes are included; the version doesn't show them."
    fi

    mkdir -p "$build_dir"
    # One run at a time per build folder (other worktrees share it).
    exec 9>>"$build_dir/lock"
    perl -MFcntl=:flock -e 'open(my $f, ">&=", 9) or die; flock($f, LOCK_EX | LOCK_NB) or exit 1' \
        || die "Another install-mac is running with $build_dir."

    local built stage="$build_dir/stage/$app_name.app" started=$SECONDS
    if [ -n "${AITVARAS_INSTALL_PREBUILT:-}" ]; then
        built=${AITVARAS_INSTALL_PREBUILT%/}
        echo "Using $built (tests)."
    else
        say "Building (kept in $build_dir)"
        CARGO_TARGET_DIR="$build_dir/cargo" "$root/scripts/core-bindings.sh"
        "$root/scripts/pi-bundle.sh" macos-aarch64 "$root/apps/macos/.build-rust/pi"
        (cd "$root/apps/macos" && xcodegen generate --quiet)
        mkdir -p "$build_dir/xcode"
        # Xcode doesn't remove files a build no longer makes from the
        # product, and the build folder is shared by every branch: the app
        # is made anew (its intermediates stay), so nothing stale is signed.
        rm -rf "$build_dir/xcode/Build/Products/Release/$app_name.app"
        # Signed ad-hoc here, with the self-signed entitlements; the release
        # certificate signs it all below. No get-task-allow.
        if ! xcodebuild -project "$root/apps/macos/AitvarasNext.xcodeproj" -scheme AitvarasNext \
            -destination 'platform=macOS,arch=arm64' -configuration Release \
            -derivedDataPath "$build_dir/xcode" -skipMacroValidation -skipPackagePluginValidation \
            AITVARAS_SIGN_IDENTITY=- AITVARAS_SIGN_FLAGS= \
            AITVARAS_ENTITLEMENTS=App/SelfSigned.entitlements CODE_SIGN_INJECT_BASE_ENTITLEMENTS=NO \
            MARKETING_VERSION="$marketing" CURRENT_PROJECT_VERSION="$build" \
            AITVARAS_UPDATE_PUBLIC_KEY="$key" \
            build > "$build_dir/build.log" 2>&1; then
            grep -E ' error: |error: |BUILD FAILED' "$build_dir/build.log" | sort -u | head -40 >&2
            die "The build failed. Full log: $build_dir/build.log"
        fi
        built="$build_dir/xcode/Build/Products/Release/$app_name.app"
        echo "Built in $((SECONDS - started)) s."
    fi
    [ -d "$built/Contents" ] || die "no app at $built"
    # Signed as a copy, so Xcode's own build folder stays as Xcode left it.
    rm -rf "$(dirname "$stage")"
    mkdir -p "$(dirname "$stage")"
    ditto "$built" "$stage"

    # What the build says it is, before anything is signed.
    [ "$(plist_get "$stage" CFBundleIdentifier)" = app.aitvaras.next ] || die "not $app_name: $built"
    [ "$(plist_get "$stage" CFBundleShortVersionString)" = "$marketing" ] \
        || die "the build's version is $(plist_get "$stage" CFBundleShortVersionString), not $marketing"
    [ "$(plist_get "$stage" CFBundleVersion)" = "$build" ] \
        || die "the build's version is $(plist_get "$stage" CFBundleVersion), not $build"
    [ "$(plist_get "$stage" SUPublicEDKey)" = "$key" ] || die "the build's update key isn't the expected one"
    [ "$(plist_get "$stage" SURequireSignedFeed)" = true ] || die "the build doesn't require a signed feed"

    say "Signing with the release certificate"
    # Locked again on every way out, also a failure or Ctrl-C.
    lock() {
        security lock-keychain "$keychain" 2>/dev/null || true
        [ "$(keychain_state "$keychain" 2>/dev/null)" = locked ] \
            || echo "✗ $keychain may still be unlocked: security lock-keychain \"$keychain\"" >&2
    }
    trap lock EXIT
    trap 'exit 130' INT TERM HUP
    printf '\a'
    security unlock-keychain "$keychain" || die "The keychain stayed locked; nothing was installed."
    "$root/scripts/mac-sign.sh" "$stage" "$identity" --keychain "$keychain" > /dev/null \
        2> >(grep -v ': replacing existing signature$' >&2)
    lock
    trap - EXIT

    say "Checking it as a release"
    "$root/scripts/mac-sign-check.sh" "$stage" --self-signed "$expected" "$entitlements"
    [ "$(plist_get "$stage" CFBundleVersion)" = "$build" ] || die "the signed app's version changed"
    [ "$(plist_get "$stage" SUPublicEDKey)" = "$key" ] || die "the signed app's update key changed"

    [ -n "${AITVARAS_INSTALL_PREBUILT:-}" ] || "$root/scripts/mac-pi-check.sh" "$stage"

    say "Installing into $install_dir"
    quit_installed "$installed"
    quit_installed "$old_installed"
    local fresh="$install_dir/.$app_name.app.installing"
    rm -rf "$fresh"
    ditto "$stage" "$fresh"
    codesign --verify --deep --strict "$fresh" || { rm -rf "$fresh"; die "the copy doesn't verify; the installed app is unchanged"; }
    case $installed in (*"/$app_name.app") ;; (*) die "refusing to remove $installed" ;; esac
    rm -rf "$installed"
    mv "$fresh" "$installed"
    if [ -d "$old_installed" ]; then
        rm -rf "$old_installed"
        echo "Removed the old $old_name.app; your data stays where it was."
    fi
    echo "✓ Installed $marketing ($build) in $((SECONDS - started)) s: $installed"
    if [ "${AITVARAS_INSTALL_OPEN:-1}" != 0 ]; then
        open "$installed"
        echo "Opened. macOS asks once for your login password for the app's Keychain item: choose Always Allow."
    fi
}

# Quits the installed copy like ⌘Q and waits until it's gone. Copies that
# answer SIGTERM by quitting normally say so in their Info.plist; an older
# one is asked to be quit by hand. Nothing installs while it runs.
quit_installed() {
    local app=$1 name binary pids
    [ -d "$app" ] || return 0
    # The program's own name: a copy updated in place keeps its folder's
    # earlier name around a program with the new one.
    name=$(plist_get "$app" CFBundleExecutable)
    [ -n "$name" ] || die "$app names no program; nothing was installed."
    binary="$app/Contents/MacOS/$name"
    running() { ps -axww -o pid= -o comm= | awk -v b="$binary" '{ pid = $1; sub(/^ *[0-9]+ /, ""); if ($0 == b) print pid }'; }
    pids=$(running)
    [ -n "$pids" ] || return 0
    if [ "$(plist_get "$app" AitvarasQuitsOnSIGTERM)" = true ]; then
        echo "Quitting the running copy…"
        # shellcheck disable=SC2086
        kill -TERM $pids 2>/dev/null || true
    else
        echo "Quit $name now (⌘Q); this copy can't be quit from here. Waiting…"
    fi
    local waited=0
    while [ -n "$(running)" ]; do
        [ "$waited" -lt 300 ] || die "$name is still running; quit it and run this again. Nothing was installed."
        sleep 1
        waited=$((waited + 1))
    done
}

# The version comes from the checkout the script is in, wherever it's run.
# Paths given as arguments are relative to where it was run.
path_arg=${2:-}
case $path_arg in
    ""|/*) ;;
    *) path_arg="$PWD/$path_arg" ;;
esac
cd "$root"
case $keychain in
    /*) ;;
    *) die "AITVARAS_SIGNING_KEYCHAIN must be an absolute path: $keychain" ;;
esac
case ${1:-} in
    "") install ;;
    setup) setup "$path_arg" ;;
    keychain-state) keychain_state "${path_arg:?keychain}" ;;
    *) echo "usage: $0 [setup <p12> | keychain-state <keychain>]" >&2; exit 2 ;;
esac
