#!/usr/bin/env bash
# Which parts of the repository a change touches, for CI's "Detect code
# changes" job (.github/workflows/ci.yml).
#
#   git diff --name-only <range> | scripts/ci-changes.sh
#
# Prints core=, design=, mac= and android= with true or false. `core` is the
# Rust workspace, `design` the design system and the apps' UI code its checks
# read, `mac` and `android` the apps with what they are built from. A file
# nothing here knows counts as all of them. Tests: scripts/test-ci-changes.sh.
set -euo pipefail

core=false design=false mac=false android=false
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
        .github/workflows/ci.yml | scripts/ci-changes.sh) core=true; design=true; mac=true; android=true ;;
        # Rules, hooks and tools for agents. No build reads them, and the
        # "Privacy & commit hygiene" job always tests the scripts it runs.
        .githooks/* | .claude/* | .agents | .github/* | CODEOWNERS) ;;
        scripts/check-*.sh | scripts/check-word-lists.py | scripts/check-crash-patterns.py | scripts/word-lists.txt | scripts/check-both-apps.py | scripts/test-both-apps.py | scripts/rules-regression.sh | scripts/security-paths.sh) ;;
        scripts/test-privacy.sh | scripts/test-workflows.sh | scripts/test-reviewed.sh | scripts/test-core-select.py | scripts/test-ci-changes.sh) ;;
        scripts/install-hooks.sh | scripts/clean-worktrees.sh | scripts/configure-github.sh | scripts/sweep-test-leftovers.sh | scripts/live-gateway.sh | scripts/release-environment.sh | scripts/test-release-environment.sh) ;;
        scripts/ci-core-select.py | scripts/ci-sandbox-profile.sh) core=true ;;
        # Pi for the Mac app and the server; the core's job tests the script.
        scripts/pi-bundle.sh | scripts/test-pi-bundle.sh) core=true; mac=true ;;
        scripts/mac-pi-check.sh) mac=true ;;
        # The apps link the core and their tests run against it, so any core
        # change can break them (store, policy, bindings).
        core/*) core=true; mac=true; android=true ;;
        scripts/test-hidden-input.py | scripts/core-android.sh | scripts/android-*.sh | scripts/install-android.sh | scripts/test-android-release.sh) android=true ;;
        apps/android/*) android=true; design=true ;;
        scripts/core-bindings.sh | scripts/test-mac-update.sh | scripts/sparkle-tools.sh | scripts/mac-appcast.sh | scripts/mac-sign.sh | scripts/mac-sign-check.sh | scripts/mac-update-settings-check.sh | scripts/test-mac-sign-check.sh | scripts/install-mac.sh | scripts/test-install-mac.sh) mac=true ;;
        # The Android app's release uses them too.
        scripts/update-key.sh | scripts/mac-version.sh | scripts/sign-update-manifest.sh) mac=true; android=true ;;
        apps/macos/*) mac=true; design=true ;;
        *) core=true; design=true; mac=true; android=true ;;
    esac
done
printf '%s\n' "core=$core" "design=$design" "mac=$mac" "android=$android"
