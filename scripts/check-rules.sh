#!/usr/bin/env bash
# Hard rules from AGENTS.md that a script can check, so they don't depend on
# a reviewer noticing. Runs in `make check` and in CI.
#
#   scripts/check-rules.sh                 # compare migrations with origin/main
#   scripts/check-rules.sh --base <rev>    # compare migrations with <rev>
#
# Checks:
# - no model provider's API address in the core or an app (D13): cloud models
#   are reached through the providers' own CLIs. Only the sandbox's list of
#   hosts those CLIs may reach names them, and tests of it;
# - no way to send email (D18): compose APIs, AppleScript outgoing messages,
#   SMTP clients and crates;
# - migrations that already exist on the base are unchanged and keep their
#   order (new migrations are appended), in the store's migration files;
# - the Mac app turns off no protection against code injection (D32):
#   no entitlement for library validation, DYLD_ variables or unprotected
#   executable memory in apps/ (mac-release.yml checks the signed build too,
#   scripts/mac-sign-check.sh);
# - GitHub Actions workflows: no privileged trigger outside the vetted list,
#   no PR code in a privileged workflow, no script injection
#   (scripts/check-workflows.sh);
# - tests never reach the user's Keychain items: test scripts name their own
#   keychain file, app tests use a stub (scripts/rules-regression.sh
#   tests this);
# - no new or longer hard-coded list of programs, services or words, and no
#   new rule about a single command (scripts/check-word-lists.py);
# - no list drawn by position and no system notification taken on the wrong
#   thread, which both ended the apps (scripts/check-crash-patterns.py).
#
# The other hard rules (policy, memory discipline) need
# judgment and stay with the reviewer agent. If a check is wrong, fix the
# pattern here with a test case in mind; don't rename things to dodge it.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

BASE=origin/main
case "${1:-}" in
    --base) [[ -n "${2:-}" ]] || { echo "usage: $0 [--base <rev>]" >&2; exit 2; }; BASE=$2 ;;
    "") ;;
    *) echo "usage: $0 [--base <rev>]" >&2; exit 2 ;;
esac

# Word boundaries are spelled as character classes: BSD git grep (macOS)
# doesn't support \b.
CODE_PATHS=(core apps scripts deploy)
FAILED=0

# Tracked and new (not ignored) files, so uncommitted work is checked too.
scan() {
    local label=$1 regex=$2 hits
    shift 2
    local status=0
    hits=$(git grep --untracked -nIiE "$regex" -- "$@") || status=$?
    if [[ $status -eq 0 ]]; then
        echo "✗ $label:" >&2
        sed 's/^/    /' <<< "$hits" >&2
        FAILED=1
    elif [[ $status -ne 1 ]]; then
        echo "✗ $label: git grep failed ($status)" >&2
        FAILED=1
    fi
}

# An address the user types in for a provider they add themselves (D13) is
# data, never in the code. A new file here needs a reason in its review.
ENDPOINT_EXCEPTIONS=(
    ':(exclude)core/crates/aitvaras-agents/src/sandbox.rs'
    ':(exclude)core/crates/aitvaras-agents/tests/sandbox.rs'
    ':(exclude)core/crates/aitvaras-sandbox/src/proxy.rs'
    ':(exclude)core/crates/aitvaras-agents/pi/NOTICES.txt'
    ':(exclude)scripts/check-rules.sh' ':(exclude)scripts/rules-regression.sh'
)
scan "a model provider's API address in the code (D13: only through the provider's own CLI)" \
    'api\.anthropic\.com|api\.openai\.com|openai\.azure\.com|generativelanguage\.googleapis\.com|aiplatform\.googleapis\.com|bedrock-runtime|api\.mistral\.ai|api\.groq\.com|api\.cohere\.(ai|com)|openrouter\.ai|api\.together\.(ai|xyz)|api\.deepseek\.com|api\.x\.ai' \
    "${CODE_PATHS[@]}" "${ENDPOINT_EXCEPTIONS[@]}"

scan "email sending capability (D18: no mail sending)" \
    'MFMailComposeViewController|\.composeEmail([^a-z0-9_]|$)|outgoing message|smtplib|nodemailer|SwiftSMTP|smtps?://|(^|[^a-z0-9_])lettre([^a-z0-9_]|$)|async-smtp|mail-send' \
    "${CODE_PATHS[@]}" ':(exclude)scripts/check-rules.sh' ':(exclude)scripts/rules-regression.sh'

scan "entitlement that allows code injection (D32)" \
    'com\.apple\.security\.cs\.(allow-dyld-environment-variables|allow-unsigned-executable-memory|disable-executable-page-protection)' \
    apps
# Library validation goes off only for self-signed builds, only through
# their one entitlements file. Beside it both files hold the microphone
# (dictation), and nothing else.
SELF_SIGNED_ENTITLEMENTS=apps/macos/App/SelfSigned.entitlements
scan "library validation off outside $SELF_SIGNED_ENTITLEMENTS (D32)" \
    'com\.apple\.security\.cs\.disable-library-validation' \
    apps ":(exclude)$SELF_SIGNED_ENTITLEMENTS"
only_entitlements() { # <file> <key>... (sorted)
    local file=$1
    shift
    [[ -f $file ]] || return 0
    [[ $(grep -o '<key>[^<]*</key>' "$file" | sort) == "$(printf '<key>%s</key>\n' "$@")" ]] && return 0
    echo "✗ $file may hold only $*" >&2
    FAILED=1
}
only_entitlements "$SELF_SIGNED_ENTITLEMENTS" \
    com.apple.security.cs.disable-library-validation com.apple.security.device.audio-input
only_entitlements apps/macos/App/Aitvaras.entitlements com.apple.security.device.audio-input

# Tests never reach the user's Keychain items or bring up a macOS prompt:
# test scripts use a keychain file of their own (signing only), app tests a
# stubbed Keychain. Only these paths are scanned: Rust unit tests inside
# src/ are not. MCP secrets go through the app's device key store.
# scripts/rules-regression.sh tests these checks.
KEYCHAIN_TEST_PATHS=(
    'scripts/test-*.sh' 'scripts/fixtures/**' apps/macos/AitvarasMac/Tests
    'core/crates/*/tests/**' 'core/bins/*/tests/**'
)
scan "a test reaching the user's Keychain items (use a test keychain file or a stub)" \
    'generic-password|internet-password|list-keychains.*[[:space:]]-s([[:space:]]|$)|login-keychain|login\.keychain|default-keychain|add-trusted-cert|generate_keys|SecItem(Add|CopyMatching|Update|Delete)|SecKeychain|SecPKCS12Import|security_framework|(set|get|add|find|delete)_(generic|internet)_password|keyring::|SystemKeychain' \
    "${KEYCHAIN_TEST_PATHS[@]}"

# matching <regex> <path>...: sets HITS to the matching lines, or fails the
# run when git grep itself fails.
matching() {
    local regex=$1 status=0
    shift
    HITS=$(git grep --untracked -nIE "$regex" -- "$@") || status=$?
    if [[ $status -gt 1 ]]; then
        echo "✗ git grep failed ($status) for: $regex" >&2
        FAILED=1
    fi
}
# refuse <label> <lines>: reports the lines, if any.
refuse() {
    [[ -z "$2" ]] && return
    echo "✗ $1:" >&2
    sed 's/^/    /' <<< "$2" >&2
    FAILED=1
}

# In test scripts each line holds at most one security call, called by
# name, and that command names the script's own "$keychain" outside a
# comment; only
# reading the search list goes without. A KeychainKeyStore has no default
# backend, so a test has to pass one, and SystemKeychain is refused above.
# Sparkle's sign_update and generate_appcast read their key from a file,
# never the Keychain.
matching '(^|[^[:alnum:]_.-])(security|sign_update|generate_appcast)([^[:alnum:]_.-]|$)' 'scripts/test-*.sh'
HITS_VAR=$(grep -E '\$\{?security([^[:alnum:]_]|$)|security=' <<< "$HITS" || true)
CALLS=$(awk '
        { line = $0; sub(/^[^:]+:[0-9]+:/, "", line); sub(/[[:space:]]#.*$/, "", line) }
        line ~ /^[[:space:]]*(#|$)/ { next }
        {
            # A call is security by name, quoted or not.
            call = "(^|[^[:alnum:]_.-])(security|\"security\"|\x27security\x27)[[:space:]]"
            calls = 0; rest = line
            while (match(rest, call)) { calls++; rest = substr(rest, RSTART + RLENGTH) }
            ok = 1
            if (calls > 1) ok = 0
            # The keychain must be named by the call itself, not by another
            # command on the same line.
            n = split(line, cmds, /;|&&|\|\||\|/)
            for (i = 1; i <= n; i++) {
                if (cmds[i] ~ /sign_update|generate_appcast/ && cmds[i] !~ /--ed-key-file/) ok = 0
                if (cmds[i] !~ call) continue
                if (index(cmds[i], "\"$keychain\"") == 0 \
                    && cmds[i] !~ /\$\(security list-keychains -d user\)/) ok = 0
                if (cmds[i] ~ /security list-keychains/ && cmds[i] ~ /[[:space:]]-s([[:space:]]|$)/) ok = 0
            }
            if (!ok) print
        }' <<< "$HITS") || { echo "✗ the test-script Keychain check failed to run" >&2; FAILED=1; }
refuse "a security or sign_update call in a test script that may reach the user's Keychain" "$CALLS"
refuse "security run through a variable in a test script (call it by name)" "$HITS_VAR"

# General, never one program's case: lists of names only shrink.
scripts/check-word-lists.py --base "$BASE" || FAILED=1

scripts/check-crash-patterns.py || FAILED=1

# Store migrations (core): they run in the order of the MIGRATIONS
# list in migrate.rs, and a database records how many it has applied. So
# the base's list must stay an unchanged prefix of this side's list, and
# every migration file on the base must stay byte-identical. New migrations
# are new files appended to the list.
RUST_MIGRATIONS=core/crates/aitvaras-store/migrations
RUST_MIGRATION_LIST=core/crates/aitvaras-store/src/migrate.rs
# Only the MIGRATIONS list: code after it may name a migration too.
migration_names() {
    sed -n '/MIGRATIONS: &\[/,/^\];/p' | grep -oE '"[0-9]{4}_[A-Za-z0-9_]+"' || true
}
if ! git rev-parse --verify -q "$BASE^{commit}" > /dev/null; then
    echo "• migrations: base $BASE not available, skipped (git fetch origin)"
elif FORK=$(git merge-base "$BASE" HEAD) \
    && git cat-file -e "$FORK:$RUST_MIGRATION_LIST" 2> /dev/null; then
    OLD_LIST=$(git show "$FORK:$RUST_MIGRATION_LIST" | migration_names)
    NEW_LIST=$(migration_names < "$RUST_MIGRATION_LIST" | head -n "$(grep -c . <<< "$OLD_LIST")")
    if [[ -n "$OLD_LIST" && "$OLD_LIST" != "$NEW_LIST" ]]; then
        echo "✗ Rust migrations reordered or removed in $RUST_MIGRATION_LIST (append new ones at the end):" >&2
        diff <(echo "$OLD_LIST") <(echo "$NEW_LIST") | sed 's/^/    /' >&2 || true
        FAILED=1
    fi
fi
if git rev-parse --verify -q "$BASE^{commit}" > /dev/null && FORK=$(git merge-base "$BASE" HEAD); then
    while IFS= read -r file; do
        [[ -n "$file" ]] || continue
        if [[ ! -f "$file" ]]; then
            echo "✗ Rust migration deleted or renamed: $file (add a new migration instead)" >&2
            FAILED=1
        elif ! git show "$FORK:$file" | cmp -s - "$file"; then
            echo "✗ Rust migration already on the base was changed: $file (add a new migration instead)" >&2
            FAILED=1
        fi
    done < <(git ls-tree -r --name-only "$FORK" -- "$RUST_MIGRATIONS" 2> /dev/null)
fi

scripts/check-workflows.sh || FAILED=1

[[ "$FAILED" -eq 0 ]] && echo "✓ hard-rule checks passed"
exit "$FAILED"
