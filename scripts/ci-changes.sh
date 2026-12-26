#!/usr/bin/env bash
# Which parts of the repository a change touches, for CI's "Detect code
# changes" job (.github/workflows/ci.yml).
#
#   git diff --name-only <range> | scripts/ci-changes.sh
#
# Prints code=, core=, design=, mac= and android= with true or false. `code` is
# the frozen Swift app or its build inputs, `core` the Rust workspace, `design`
# the design system and the apps' UI code its checks read, `mac` and `android`
# the new apps with what they are built from. Tests: scripts/test-ci-changes.sh.
set -euo pipefail

code=false core=false design=false mac=false android=false
while IFS= read -r file; do
    case "$file" in
        # Read by aitvaras-agents' tests (scripts/ci-core-select.py, EXTRA_INPUTS).
        docs/features/agent-capabilities.md) core=true ;;
        # Before *.md: a component spec is part of the design system.
        design/generated/kotlin/*) design=true; android=true ;;
        design/generated/swift/*) design=true; mac=true ;;
        design/samples.json | design/turns.json) design=true; mac=true; android=true ;;
        design/*) design=true ;;
        "" | docs/* | *.md | LICENSE | .github/ISSUE_TEMPLATE/*) ;;
        .github/workflows/ci.yml | scripts/ci-changes.sh) code=true; core=true; design=true; mac=true; android=true ;;
        scripts/ci-core-select.py | scripts/ci-sandbox-profile.sh) code=true; core=true ;;
        # Pi for the Mac app and the server; the core's job tests the script.
        scripts/pi-bundle.sh | scripts/test-pi-bundle.sh) core=true; mac=true ;;
        scripts/mac-pi-check.sh) mac=true ;;
        # The apps link the core and their tests run against it, so any core
        # change can break them (store, policy, bindings).
        core/*) core=true; mac=true; android=true ;;
        scripts/core-android.sh) android=true ;;
        apps/android/*) android=true; design=true ;;
        scripts/core-bindings.sh | scripts/test-mac-update.sh | scripts/sparkle-tools.sh | scripts/mac-appcast.sh | scripts/update-key.sh | scripts/mac-sign.sh | scripts/mac-sign-check.sh | scripts/test-mac-sign-check.sh | scripts/install-mac.sh | scripts/mac-version.sh | scripts/test-install-mac.sh) mac=true ;;
        apps/macos/*) mac=true; design=true ;;
        Makefile) code=true; mac=true; android=true ;;
        *) code=true ;;
    esac
done
printf '%s\n' "code=$code" "core=$core" "design=$design" "mac=$mac" "android=$android"
