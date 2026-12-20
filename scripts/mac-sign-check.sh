#!/usr/bin/env bash
# Fails unless a Mac app and every piece of code in it is signed the way a
# release must be (D32, #148), so nothing can inject code into it:
# - the whole bundle verifies (codesign --verify --deep --strict);
# - the app, every nested bundle and every Mach-O file is signed with a
#   Developer ID Application certificate of the given team, not ad-hoc;
# - each has the hardened runtime and a secure timestamp;
# - no entitlement anywhere turns a protection off: library validation,
#   DYLD_ variables, unsigned or unprotected executable memory, JIT, or a
#   debugger attaching (get-task-allow);
# - the app's designated requirement names Apple's anchor and the team, so
#   permissions and Keychain items follow the team across updates.
#
# Usage: scripts/mac-sign-check.sh <app> <team id>
# Runs in mac-release.yml on the signed build; scripts/test-mac-sign-check.sh
# tests it.
set -euo pipefail
[ $# -eq 2 ] || { echo "usage: $0 <app> <team id>" >&2; exit 2; }
app=${1%/}
team=$2
[ -d "$app/Contents" ] || { echo "not an app bundle: $app" >&2; exit 2; }
command -v file >/dev/null || { echo "needs file(1) to find the Mach-O files" >&2; exit 2; }
printf '%s' "$team" | grep -Eq '^[A-Z0-9]{10}$' \
    || { echo "not a team id: $team" >&2; exit 2; }

forbidden=(
    com.apple.security.cs.disable-library-validation
    com.apple.security.cs.allow-dyld-environment-variables
    com.apple.security.cs.allow-unsigned-executable-memory
    com.apple.security.cs.disable-executable-page-protection
    com.apple.security.cs.allow-jit
    com.apple.security.get-task-allow
)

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
    if ! grep -Eq '^Authority=Developer ID Application: ' <<< "$info"; then
        fail "$name: not signed with a Developer ID Application certificate"
    fi
    got=$(sed -n 's/^TeamIdentifier=//p' <<< "$info")
    [ "$got" = "not set" ] && got=
    [ "$got" = "$team" ] || fail "$name: team ${got:-none}, expected $team"
    grep -q '^Timestamp=' <<< "$info" || fail "$name: no secure timestamp"
    grep -Eq '^CodeDirectory .*flags=0x[0-9a-f]+\([^)]*runtime' <<< "$info" \
        || fail "$name: no hardened runtime"
    entitlements=$(codesign -d --entitlements - --xml "$item" 2>/dev/null || true)
    for key in "${forbidden[@]}"; do
        if grep -Fq "<key>$key</key>" <<< "$entitlements"; then
            fail "$name: entitlement $key"
        fi
    done
done <<< "$items"

requirement=$(codesign -d -r- "$app" 2>&1 || true)
grep -q 'anchor apple generic' <<< "$requirement" \
    || fail "the app's designated requirement doesn't name Apple's anchor"
grep -Eq "certificate leaf\[subject\.OU\] = \"?$team\"?" <<< "$requirement" \
    || fail "the app's designated requirement doesn't name team $team"

if [ "$failed" -ne 0 ]; then
    echo "The app isn't signed as a release must be." >&2
    exit 1
fi
echo "✓ $count signed items, all Developer ID team $team, hardened runtime, timestamped, no code-injection entitlements"
