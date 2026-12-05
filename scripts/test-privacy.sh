#!/usr/bin/env bash
set -euo pipefail

checker="$(cd "$(dirname "$0")" && pwd)/check-privacy.sh"
sandbox="$(mktemp -d)"
trap 'rm -rf "$sandbox"' EXIT
cd "$sandbox"
git init -q
git config user.name 'Privacy tests'
git config user.email 'fixture@example.org'
export AITVARAS_PRIVACY_DENYLIST='private-fixture'
export CI=true

expect_blocked() {
    local report
    if report=$("$checker" "$@" 2>&1); then
        echo "Expected privacy check to reject the fixture ($*)" >&2
        exit 1
    fi
    if [[ "$report" != *'private denylist match'* || "$report" == *'private-fixture'* ]]; then
        echo "Expected a redacted denylist diagnostic ($*)" >&2
        exit 1
    fi
}

printf '%s\n' 'A public example and fixture@example.org' | "$checker" --text
printf '%s\n' 'refs/heads/private-fixture' | expect_blocked --text

touch private-fixture.md
git add private-fixture.md
expect_blocked --staged
git -c core.hooksPath=/dev/null commit -qm 'Add a fixture'
expect_blocked --commits HEAD

printf '%s\n' 'A safe publication draft' | (
    export AITVARAS_PRIVACY_DENYLIST='['
    # Its expected "could not apply" diagnostic is silenced so CI logs don't
    # show a failure line for a passing test.
    if "$checker" --text 2>/dev/null; then
        echo 'Expected an invalid denylist to block publication' >&2
        exit 1
    fi
)

# Dependabot's sign-off line passes only for a Dependabot PR, only on commits
# Dependabot authored and GitHub committed, and only that exact line.
# Addresses on a real domain are built from a constant (AGENTS.md).
real_domain='github.com'
signoff="Signed-off-by: dependabot[bot] <support@${real_domain}>"
bot_commit() {
    git -c core.hooksPath=/dev/null -c user.name='dependabot[bot]' \
        -c user.email='49699333+dependabot[bot]@users.noreply.github.com' \
        commit -q --allow-empty -m "$1" --author="dependabot[bot] <$2>"
}
expect_email_blocked() {
    if AITVARAS_DEPENDABOT_PR="$1" "$checker" --commits HEAD^..HEAD >/dev/null 2>&1; then
        echo "Expected the commit message address to be rejected ($2)" >&2
        exit 1
    fi
}
export AITVARAS_PRIVACY_DENYLIST=''
GIT_COMMITTER_NAME=GitHub GIT_COMMITTER_EMAIL=noreply@github.com \
    bot_commit "Bump a crate"$'\n\n'"$signoff" '49699333+dependabot[bot]@users.noreply.github.com'
AITVARAS_DEPENDABOT_PR=true "$checker" --commits HEAD^..HEAD >/dev/null
expect_email_blocked false 'not a Dependabot PR'
GIT_COMMITTER_NAME=GitHub GIT_COMMITTER_EMAIL=noreply@github.com \
    bot_commit "Bump a crate"$'\n\n'"$signoff"$'\n'"Signed-off-by: someone <person@${real_domain}>" \
    '49699333+dependabot[bot]@users.noreply.github.com'
expect_email_blocked true 'another address next to the sign-off'
GIT_COMMITTER_NAME=GitHub GIT_COMMITTER_EMAIL=noreply@github.com \
    bot_commit "Bump a crate"$'\n\n'"$signoff" 'fixture@example.org'
expect_email_blocked true 'not authored by Dependabot'
bot_commit "Bump a crate"$'\n\n'"$signoff" '49699333+dependabot[bot]@users.noreply.github.com'
expect_email_blocked true 'not committed by GitHub'
echo "✓ privacy check tests passed"
