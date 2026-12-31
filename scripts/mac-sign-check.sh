#!/usr/bin/env bash
# Fails unless a Mac app and every piece of code in it is signed the way a
# release must be (D32, #148): nothing in it that turns a protection
# against code injection off, beyond what self-signed builds can't avoid.
#
# Developer ID:  scripts/mac-sign-check.sh <app> <team id>
# Self-signed:   scripts/mac-sign-check.sh <app> --self-signed <certificate SHA-1> <entitlements file>
#
# Both modes:
# - the whole bundle verifies (codesign --verify --deep --strict);
# - the app, every nested bundle and every Mach-O file is signed, not
#   ad-hoc, with the hardened runtime and a secure timestamp;
# - no entitlement anywhere turns a protection off: DYLD_ variables,
#   unsigned or unprotected executable memory, JIT, a debugger attaching
#   (get-task-allow), or library validation (one exception below).
# Developer ID: every piece is signed with a Developer ID Application
# certificate of the team, and the app's designated requirement names
# Apple's anchor and the team.
# Self-signed: every piece is signed with the one certificate (its SHA-1),
# and the app's designated requirement names that certificate. A
# certificate without an Apple team can't pass library validation for the
# app's own frameworks, so disable-library-validation is allowed there, but
# only as part of the given entitlements file
# (apps/macos/App/SelfSigned.entitlements): a piece's entitlements are
# either none or exactly that file's, and the file may hold nothing else
# but the microphone, which dictation needs.
#
# Runs in mac-release.yml on the signed build; scripts/test-mac-sign-check.sh
# tests it.
set -euo pipefail
usage() {
    echo "usage: $0 <app> <team id>" >&2
    echo "       $0 <app> --self-signed <certificate SHA-1> <entitlements file>" >&2
    exit 2
}
[ $# -ge 2 ] || usage
app=${1%/}
[ -d "$app/Contents" ] || { echo "not an app bundle: $app" >&2; exit 2; }
command -v file >/dev/null || { echo "needs file(1) to find the Mach-O files" >&2; exit 2; }

forbidden=(
    com.apple.security.cs.allow-dyld-environment-variables
    com.apple.security.cs.allow-unsigned-executable-memory
    com.apple.security.cs.disable-executable-page-protection
    com.apple.security.cs.allow-jit
    com.apple.security.get-task-allow
)
library_validation=com.apple.security.cs.disable-library-validation
# Dictation. It turns no protection off, and macOS asks the user first.
microphone=com.apple.security.device.audio-input

# The entitlement keys of a plist, sorted, one per line.
keys() { { grep -o '<key>[^<]*</key>' || true; } | sed 's/<key>//; s/<\/key>//' | sort -u; }

if [ "$2" = --self-signed ]; then
    [ $# -eq 4 ] || usage
    mode=self-signed
    certificate=$(printf '%s' "$3" | tr -d ': ' | tr 'a-f' 'A-F')
    printf '%s' "$certificate" | grep -Eq '^[0-9A-F]{40}$' \
        || { echo "not a certificate SHA-1: $3" >&2; exit 2; }
    [ -f "$4" ] || { echo "no entitlements file: $4" >&2; exit 2; }
    allowed_keys=$(keys < "$4")
    [ "$allowed_keys" = "$(printf '%s\n' "$library_validation" "$microphone")" ] \
        || { echo "$4 may hold only $library_validation and $microphone" >&2; exit 2; }
    scratch=$(mktemp -d "${TMPDIR:-/tmp}/aitvaras-sign-check.XXXXXX")
    trap 'rm -rf "$scratch"' EXIT
else
    [ $# -eq 2 ] || usage
    mode=developer-id
    team=$2
    printf '%s' "$team" | grep -Eq '^[A-Z0-9]{10}$' \
        || { echo "not a team id: $team" >&2; exit 2; }
    forbidden+=("$library_validation")
fi

failed=0
fail() { echo "✗ $*" >&2; failed=1; }

codesign --verify --deep --strict "$app" 2>/dev/null \
    || fail "the bundle doesn't verify (codesign --verify --deep --strict)"

# The app and everything in it that is code: bundles and Mach-O files.
# Symlinks point at what is listed anyway.
items=$(
    printf '%s\n' "$app"
    find "$app/Contents" -type d \( -name '*.framework' -o -name '*.xpc' \
        -o -name '*.app' -o -name '*.appex' \) -print
    find "$app/Contents" -type f -print | while IFS= read -r f; do
        case $(file -b "$f") in (*Mach-O*) printf '%s\n' "$f" ;; esac
    done
)

count=0
while IFS= read -r item; do
    [ -n "$item" ] || continue
    count=$((count + 1))
    name=${item#"$app"/}
    [ "$item" = "$app" ] && name="the app"
    if ! info=$(codesign -dvvv "$item" 2>&1); then
        fail "$name: not signed"
        continue
    fi
    if grep -Eq '^CodeDirectory .*flags=0x[0-9a-f]+\([^)]*adhoc' <<< "$info"; then
        fail "$name: signed ad-hoc"
    fi
    got=$(sed -n 's/^TeamIdentifier=//p' <<< "$info")
    [ "$got" = "not set" ] && got=
    if [ "$mode" = developer-id ]; then
        if ! grep -Eq '^Authority=Developer ID Application: ' <<< "$info"; then
            fail "$name: not signed with a Developer ID Application certificate"
        fi
        [ "$got" = "$team" ] || fail "$name: team ${got:-none}, expected $team"
    else
        rm -f "$scratch"/leaf*
        leaf=
        if codesign -d --extract-certificates="$scratch/leaf" "$item" >/dev/null 2>&1 \
            && [ -s "$scratch/leaf0" ]; then
            leaf=$(shasum -a 1 "$scratch/leaf0" | awk '{print toupper($1)}')
        fi
        [ "$leaf" = "$certificate" ] \
            || fail "$name: signed with certificate ${leaf:-none}, expected $certificate"
    fi
    grep -q '^Timestamp=' <<< "$info" || fail "$name: no secure timestamp"
    grep -Eq '^CodeDirectory .*flags=0x[0-9a-f]+\([^)]*runtime' <<< "$info" \
        || fail "$name: no hardened runtime"
    entitlements=$(codesign -d --entitlements - --xml "$item" 2>/dev/null || true)
    for key in "${forbidden[@]}"; do
        if grep -Fq "<key>$key</key>" <<< "$entitlements"; then
            fail "$name: entitlement $key"
        fi
    done
    if [ "$mode" = self-signed ]; then
        present=$(keys <<< "$entitlements")
        if [ -n "$present" ] && [ "$present" != "$allowed_keys" ]; then
            fail "$name: entitlements other than the self-signed file's: $(tr '\n' ' ' <<< "$present")"
        fi
    fi
done <<< "$items"

requirement=$(codesign -d -r- "$app" 2>&1 || true)
if [ "$mode" = developer-id ]; then
    grep -q 'anchor apple generic' <<< "$requirement" \
        || fail "the app's designated requirement doesn't name Apple's anchor"
    grep -Eq "certificate leaf\[subject\.OU\] = \"?$team\"?" <<< "$requirement" \
        || fail "the app's designated requirement doesn't name team $team"
else
    grep -qi "certificate leaf = H\"$certificate\"" <<< "$requirement" \
        || fail "the app's designated requirement doesn't name certificate $certificate"
fi

if [ "$failed" -ne 0 ]; then
    echo "The app isn't signed as a release must be." >&2
    exit 1
fi
if [ "$mode" = developer-id ]; then
    echo "✓ $count signed items, all Developer ID team $team, hardened runtime, timestamped, no code-injection entitlements"
else
    echo "✓ $count signed items, all certificate $certificate, hardened runtime, timestamped, library validation off only through the self-signed entitlements"
fi
