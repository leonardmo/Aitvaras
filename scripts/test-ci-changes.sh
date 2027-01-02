#!/usr/bin/env bash
# Regression tests for scripts/ci-changes.sh: which CI jobs a change starts.
set -euo pipefail
script="$(cd "$(dirname "$0")" && pwd)/ci-changes.sh"
FAILED=0

# expect "<parts that are true>" <file>...
expect() {
    local wanted=$1 got
    shift
    got=$(printf '%s\n' "$@" | "$script" | sed -n 's/=true$//p' | tr '\n' ' ')
    if [[ "${got% }" == "$wanted" ]]; then
        echo "  ok    $* → ${wanted:-nothing}"
    else
        echo "  WRONG $*: expected '${wanted}', got '${got% }'" >&2
        FAILED=1
    fi
}

expect "" docs/TESTING.md README.md apps/android/AGENTS.md core/README.md LICENSE ""
expect "design" design/components/composer.md
expect "design" design/PRINCIPLES.md docs/README.md
expect "design" design/tokens/size.tokens.json
expect "design mac android" design/samples.json
expect "design mac android" design/turns.json
expect "design mac" design/generated/swift/AitvarasMotion.swift
expect "design android" design/generated/kotlin/app/aitvaras/tokens/AitvarasMotion.kt
expect "design mac" apps/macos/AitvarasMac/Sources/AitvarasMacUI/Chat/TurnPanel.swift
expect "design android" apps/android/app/src/main/kotlin/app/aitvaras/android/ui/Dock.kt
expect "core mac android" core/crates/aitvaras-viewmodels/src/chats.rs
expect "core" docs/features/agent-capabilities.md
expect "core" scripts/ci-core-select.py
expect "mac" scripts/mac-sign.sh
expect "mac" scripts/mac-pi-check.sh
expect "core mac" scripts/pi-bundle.sh
expect "android" scripts/core-android.sh scripts/android-check.sh scripts/install-android.sh scripts/test-android-release.sh scripts/test-hidden-input.py
expect "mac android" scripts/update-key.sh scripts/mac-version.sh
expect "core design mac android" Makefile
expect "core design mac android" scripts/something-new.sh
expect "core design mac android" new-folder/file.txt
expect "" .claude/settings.json .githooks/pre-commit .github/workflows/weekly.yml scripts/check-rules.sh scripts/check-crash-patterns.py scripts/rules-regression.sh
expect "core" scripts/check-rules.sh docs/features/agent-capabilities.md
expect "core design mac android" .github/workflows/ci.yml
expect "core design mac android" scripts/ci-changes.sh
expect "core design mac android" design/README.md core/Cargo.toml
got=$("$script" < /dev/null)
[[ "$got" == $'core=false\ndesign=false\nmac=false\nandroid=false' ]] || { echo "  WRONG no files: $got" >&2; FAILED=1; }

[[ "$FAILED" -eq 0 ]] && echo "✓ change detection tests passed"
exit "$FAILED"
