#!/usr/bin/env bash
# Guards GitHub Actions workflows against the two classic ways a public
# repository gets taken over through a pull request. Runs from
# scripts/check-rules.sh (make rules, make check, CI).
#
#   scripts/check-workflows.sh            # .github/workflows of this checkout
#   scripts/check-workflows.sh <dir>      # another folder (used by the tests)
#
# 1. Privileged triggers. pull_request_target and workflow_run run with the
#    repository's write token and secrets, also for a stranger's fork PR.
#    A workflow may use them only if it is listed in PRIVILEGED below (the
#    same list as the repository's Actions policy that allows the event,
#    which the maintainer changes by hand), and then it must:
#    - declare top-level `permissions:`;
#    - check out only the default branch, with persist-credentials: false;
#    - never reference the PR's code or branch (head sha/ref, merge commit,
#      refs/pull/, github.head_ref, workflow_run.head_*), download
#      artifacts, or opt into actions/checkout's allow-unsafe-pr-checkout.
# 2. Script injection, in every workflow. Text an outsider controls (titles,
#    bodies, messages, branch names, labels) must never be expanded with
#    ${{ }} into a command. Pass it through an `env:` variable instead; a
#    line that only assigns an environment variable is allowed.
#
# If a rule blocks something legitimate, change the rule here with a test in
# scripts/test-workflows.sh; don't rename things to dodge it.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

DIR=${1:-.github/workflows}

# Workflows allowed to use privileged triggers. Adding one also needs the
# maintainer to add it to the repository's Actions policy.
PRIVILEGED=(publication-privacy.yml security-label.yml)

FAILED=0
fail() { echo "✗ $1" >&2; FAILED=1; }

shopt -s nullglob
for file in "$DIR"/*.yml "$DIR"/*.yaml; do
    name=$(basename "$file")
    # Comments don't count, so strip them before matching.
    body=$(sed -E 's/(^|[[:space:]])#.*$//' "$file")

    # 2. Script injection (every workflow).
    if hits=$(grep -nE '\$\{\{[^}]*(github\.head_ref|github\.event\.[A-Za-z0-9_.]*\.(title|body|message|name|email|label|ref|head_branch|description))[^}]*\}\}' <<< "$body" \
        | grep -vE '^[0-9]+:[[:space:]]*[A-Za-z_][A-Za-z0-9_]*:[[:space:]]*\$\{\{[^}]*\}\}[[:space:]]*$'); then
        fail "$name: untrusted event text expanded into a command (pass it through env:):"
        sed 's/^/    /' <<< "$hits" >&2
    fi

    privileged=0
    grep -qE '(^|[^a-z_])(pull_request_target|workflow_run)([^a-z_]|$)' <<< "$body" && privileged=1
    [[ "$privileged" -eq 1 ]] || continue

    # 1. Privileged triggers.
    allowed=0
    for p in "${PRIVILEGED[@]}"; do [[ "$name" == "$p" ]] && allowed=1; done
    if [[ "$allowed" -eq 0 ]]; then
        fail "$name: uses pull_request_target or workflow_run but isn't in PRIVILEGED (scripts/check-workflows.sh); use pull_request unless it truly needs a write token"
        continue
    fi

    grep -qE '^permissions:' <<< "$body" || fail "$name: privileged workflow without top-level permissions:"

    if hits=$(grep -nE 'pull_request\.head\.|\.head\.(sha|ref)|merge_commit_sha|refs/pull/|github\.head_ref|workflow_run\.head_|head_sha|actions/download-artifact|allow-unsafe-pr-checkout' <<< "$body"); then
        fail "$name: privileged workflow references the PR's code or artifacts:"
        sed 's/^/    /' <<< "$hits" >&2
    fi

    # Every actions/checkout step: the default branch, no stored credentials.
    while IFS= read -r problem; do
        [[ -n "$problem" ]] && fail "$name: $problem"
    done < <(awk '
        function indent(s) { match(s, /^[ ]*/); return RLENGTH }
        function finish() {
            if (!inside) return
            if (!ref) print "line " start ": actions/checkout without ref: ${{ github.event.repository.default_branch }}"
            if (!creds) print "line " start ": actions/checkout without persist-credentials: false"
            inside = 0
        }
        /uses:[[:space:]]*actions\/checkout@/ {
            finish(); inside = 1; start = NR; ref = 0; creds = 0
            step = indent($0); if ($0 ~ /^[ ]*- /) step += 2
            next
        }
        inside && /[^[:space:]]/ {
            if (indent($0) < step || ($0 ~ /^[ ]*- / && indent($0) <= step - 2)) finish()
            else {
                if ($0 ~ /ref:[[:space:]]*\$\{\{[[:space:]]*github\.event\.repository\.default_branch[[:space:]]*\}\}[[:space:]]*$/) ref = 1
                if ($0 ~ /persist-credentials:[[:space:]]*false[[:space:]]*$/) creds = 1
            }
        }
        END { finish() }
    ' <<< "$body")
done

[[ "$FAILED" -eq 0 ]] && echo "✓ workflow checks passed"
exit "$FAILED"
