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
expect "code core" scripts/ci-core-select.py
expect "mac" scripts/mac-sign.sh
expect "mac" scripts/mac-pi-check.sh
expect "core mac" scripts/pi-bundle.sh
expect "android" scripts/core-android.sh
expect "code mac android" Makefile
expect "code" Sources/AitvarasStore/Database.swift
expect "code" scripts/something-new.sh
expect "code core design mac android" .github/workflows/ci.yml
expect "code core design mac android" scripts/ci-changes.sh
expect "code core design mac android" design/README.md core/Cargo.toml App/Main.swift
got=$("$script" < /dev/null)
[[ "$got" == $'code=false\ncore=false\ndesign=false\nmac=false\nandroid=false' ]] || { echo "  WRONG no files: $got" >&2; FAILED=1; }

[[ "$FAILED" -eq 0 ]] && echo "✓ change detection tests passed"
exit "$FAILED"
