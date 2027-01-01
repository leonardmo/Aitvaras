#!/usr/bin/env bash
# Whether an app's Info.plist has the expected update key and every setting
# the app itself asks for before it updates (UpdateConfig in UpdateGate.swift,
# D32). The release workflow, `make release-mac` and install-mac.sh run it.
#
# Usage: scripts/mac-update-settings-check.sh <app> <public update key>
set -euo pipefail
# An empty key is a build that can't update itself: it must have none, and
# the settings all the same.
app="${1:?the app}" key="${2?the public update key}"
plist="$app/Contents/Info.plist"
die() { echo "✗ $1" >&2; exit 1; }
# A missing value reads as nothing, and so does a file that isn't a plist.
value() { plutil -extract "$1" raw -o - "$plist" 2>/dev/null || true; }
type_of() { plutil -type "$1" "$plist" 2>/dev/null || true; }

[ "$(value SUPublicEDKey)" = "$key" ] || die "the build's update key isn't the expected one"
case "$(value SUFeedURL)" in
    (https://?*) ;;
    (*) die "the build has no update feed over HTTPS" ;;
esac
# Name, type and value. The type too: the app takes only a real boolean.
while read -r name type wanted; do
    [ "$(type_of "$name")" = "$type" ] && [ "$(value "$name")" = "$wanted" ] \
        || die "the build's update setting $name isn't $wanted"
done <<'EOF'
SURequireSignedFeed bool true
SUSignedFeedFailureExpirationInterval integer 0
SURequireFeedBundleIdentifier bool true
SUVerifyUpdateBeforeExtraction bool true
SUAllowsKeyRotationBeforeExtraction bool false
SUAllowsPackageUpdates bool false
SUAllowsAutomaticUpdates bool false
EOF
