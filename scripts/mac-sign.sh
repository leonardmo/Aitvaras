#!/usr/bin/env bash
# Signs a built Mac app and everything nested in it with one identity, from
# the inside out (D32, #148): every Mach-O file, every nested bundle
# (Sparkle.framework, its Updater.app, Autoupdate and XPC services, the
# aitvaras-mcp helper), then the app. Each gets the hardened runtime and a
# secure timestamp, which notarization requires. Nested code is signed
# without entitlements (Sparkle's own sets, such as Autoupdate's
# application-identifier, belong to Sparkle's team); only the app keeps its
# own. scripts/mac-sign-check.sh checks the result.
#
# Usage: scripts/mac-sign.sh <app> <identity> [codesign option...]
#   <identity> is a SHA-1 or a certificate name; "-" signs ad-hoc (tests),
#   without a timestamp. Extra options go to every codesign call, e.g.
#   --keychain <path>.
set -euo pipefail
[ $# -ge 2 ] || { echo "usage: $0 <app> <identity> [codesign option...]" >&2; exit 2; }
app=${1%/}
identity=$2
shift 2
[ -d "$app/Contents" ] || { echo "not an app bundle: $app" >&2; exit 2; }
command -v file >/dev/null || { echo "needs file(1) to find the Mach-O files" >&2; exit 2; }

timestamp=--timestamp
[ "$identity" = - ] && timestamp=--timestamp=none
sign() { codesign --force --sign "$identity" --options runtime "$timestamp" "$@"; }

# The app's own executable carries the app's signature and entitlements, so
# it is signed with the app at the end, not as nested code.
main="$app/Contents/MacOS/$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$app/Contents/Info.plist")"

# Nested code, deepest first, so a bundle is signed after what it contains.
# Symlinks (Sparkle.framework/Updater.app, Versions/Current) are skipped:
# they point at what is signed here anyway.
nested=$(
    {
        find "$app/Contents" -type d \( -name '*.framework' -o -name '*.xpc' \
            -o -name '*.app' -o -name '*.appex' \) -print
        find "$app/Contents" -type f -print | while IFS= read -r f; do
            [ "$f" = "$main" ] && continue
            case $(file -b "$f") in (*Mach-O*) printf '%s\n' "$f" ;; esac
        done
    } | awk -F/ '{ print NF "\t" $0 }' | sort -rn -k1,1 -s | cut -f2-
)

while IFS= read -r item; do
    [ -n "$item" ] || continue
    sign "$@" "$item"
done <<< "$nested"

sign "$@" --preserve-metadata=entitlements "$app"
codesign --verify --deep --strict "$app"
