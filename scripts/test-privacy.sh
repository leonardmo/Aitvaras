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

# Dependabot's sign-off names GitHub's support address, which is allowed;
# other addresses on that domain are not. Built from a constant (AGENTS.md).
real_domain='github.com'
printf '%s\n' "Signed-off-by: dependabot[bot] <support@${real_domain}>" | "$checker" --text >/dev/null
if printf '%s\n' "Signed-off-by: someone <person@${real_domain}>" | "$checker" --text >/dev/null 2>&1; then
    echo 'Expected another address on the support domain to be rejected' >&2
    exit 1
fi

# Two names of OpenSSH's protocol look like addresses. Exactly those are
# allowed: no other one on that domain, and nothing before or after them.
ssh_domain='openssh.com'
for name in session-bind publickey-hostbound-v00; do
    printf '%s\n' "if name != \"${name}@${ssh_domain}\" {" | "$checker" --text >/dev/null
    for other in "x${name}@${ssh_domain}" "a.${name}@${ssh_domain}" "${name}x@${ssh_domain}" \
        "${name}@${ssh_domain}.net" "${name}@mail.${ssh_domain}" \
        "${name}@${ssh_domain} person@${ssh_domain}"; do
        if printf 'Name: %s\n' "$other" | "$checker" --text >/dev/null 2>&1; then
            echo "Expected '$other' to be rejected" >&2
            exit 1
        fi
    done
done
echo "✓ privacy check tests passed"
