#!/usr/bin/env bash
# Guards GitHub Actions workflows against the two classic ways a public
# repository gets taken over through a pull request. Runs from
# scripts/check-rules.sh (make rules, make check, CI).
#
#   scripts/check-workflows.sh            # .github/workflows of this checkout
#   scripts/check-workflows.sh <dir> [settings]
#                                         # another folder, and what stands in for
#                                         # scripts/configure-github.sh (tests)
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
# 3. Required checks. GitHub waits forever for a required check that no job
#    reports, so every name in scripts/configure-github.sh must be the name
#    of a job in a workflow that runs on every pull request.
#
# 4. Secrets. Every secret but those in OPEN_SECRETS is a signing key or its
#    password, so only a job in the environment `release`, which GitHub opens
#    for release tags alone, may name one (#357). Passing all of them on
#    (`secrets: inherit`, toJSON(secrets), secrets[...]) is never allowed.
#
# If a rule blocks something legitimate, change the rule here with a test in
# scripts/test-workflows.sh; don't rename things to dodge it.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

DIR=${1:-.github/workflows}
SETTINGS=${2:-}
[[ $# -eq 0 ]] && SETTINGS=scripts/configure-github.sh

# Workflows allowed to use privileged triggers. Adding one also needs the
# maintainer to add it to the repository's Actions policy.
PRIVILEGED=(publication-privacy.yml security-label.yml)

# Secrets a workflow on any branch may read.
OPEN_SECRETS="PRIVACY_DENYLIST GITHUB_TOKEN"

FAILED=0
REPORTED=""
fail() { echo "✗ $1" >&2; FAILED=1; }

shopt -s nullglob
for file in "$DIR"/*.yml "$DIR"/*.yaml; do
    name=$(basename "$file")
    # Comments don't count, so strip them before matching.
    body=$(sed -E 's/(^|[[:space:]])#.*$//' "$file")

    # 3. The jobs a pull request always gets, for the end: `pull_request`
    #    without a filter on paths or branches, and with every push if it
    #    lists types. A filter in braces isn't read, so it doesn't count.
    REPORTED+=$(awk '
        function value(s) {
            sub(/^[^:]*:[[:space:]]*/, "", s); sub(/[[:space:]]+$/, "", s)
            if (s ~ /^".*"$/ || s ~ /^\047.*\047$/) s = substr(s, 2, length(s) - 2)
            return s
        }
        function finish() { if (job != "") names[++count] = job; job = "" }
        /^[^[:space:]]/ {
            finish(); part = $0; sub(/:.*/, "", part); gsub(/["\047]/, "", part); event = ""
            if (part == "on" && $0 !~ /[{]/ && $0 ~ /[^a-z_]pull_request([^a-z_]|$)/) runs = 1
        }
        part == "on" && /^  [a-z_]+:/ { event = $1; if ($0 ~ /^  pull_request:[[:space:]]*$/) runs = 1 }
        part == "on" && event == "pull_request:" && /^    [a-z-]+:/ { key = $1 }
        part == "on" && event == "pull_request:" && key == "types:" { types = types " " $0 " " }
        part == "on" && event == "pull_request:" && /^    (paths|paths-ignore|branches|branches-ignore):/ { filtered = 1 }
        part == "jobs" && /^  [A-Za-z0-9_-]+:/ { finish(); job = $1; sub(/:$/, "", job) }
        part == "jobs" && /^    name:/ { job = value($0) }
        END {
            finish(); gsub(/[^a-z_]+/, " ", types)
            if (types != "" && (types !~ / opened / || types !~ / reopened / || types !~ / synchronize /)) filtered = 1
            if (runs && !filtered) for (i = 1; i <= count; i++) print names[i]
        }
    ' <<< "$body")$'\n'

    # 2. Script injection (every workflow).
    if hits=$(grep -nE '\$\{\{[^}]*(github\.head_ref|github\.event\.[A-Za-z0-9_.]*\.(title|body|message|name|email|label|ref|head_branch|description))[^}]*\}\}' <<< "$body" \
        | grep -vE '^[0-9]+:[[:space:]]*[A-Za-z_][A-Za-z0-9_]*:[[:space:]]*\$\{\{[^}]*\}\}[[:space:]]*$'); then
        fail "$name: untrusted event text expanded into a command (pass it through env:):"
        sed 's/^/    /' <<< "$hits" >&2
    fi

    # 4. Secrets outside the release environment. GitHub fills in an expression
    #    behind a # too, so those lines are read whole.
    while IFS= read -r problem; do
        [[ -n "$problem" ]] && fail "$name: $problem"
    done < <(awk -v open="$OPEN_SECRETS" '
        function out(  i) {
            for (i = 1; i <= n; i++) if (!released) print "line " held[i] ": a secret outside a job with `environment: release`"
            n = 0; released = 0
        }
        BEGIN { split(open, names, " "); for (i in names) free[names[i]] = 1 }
        /^[^[:space:]]/ || /^  [^[:space:]]/ { out() }
        /^    environment:[[:space:]]*release[[:space:]]*$/ { released = 1 }
        {
            low = tolower($0)
            for (l = $0; match(l, /[$][{][{]/); l = substr(l, RSTART + 2)) {
                l = substr(l, RSTART + 3)
                if (!match(l, /}}/)) { print "line " NR ": an expression over several lines hides what it uses; write it on one"; break }
            }
            if (low ~ /secrets:[[:space:]]*["\047]?inherit/ || low ~ /(^|[^a-z0-9_.-])secrets[[:space:]]*([[),]|[|][|]|&&|[=!]=|}})/ || low ~ /(^|[^a-z0-9_.-])secrets[[:space:]]*[.][[:space:]]*[*]/)
                print "line " NR ": passes all secrets on; name the one that is needed"
            rest = $0
            while (match(tolower(rest), /(^|[^a-z0-9_.-])secrets[[:space:]]*[.][[:space:]]*[a-z0-9_]+/)) {
                secret = toupper(substr(rest, RSTART, RLENGTH)); sub(/.*[.][[:space:]]*/, "", secret)
                if (!(secret in free)) held[++n] = NR
                rest = substr(rest, RSTART + RLENGTH)
            }
        }
        END { out() }
    ' < <(sed -E '/\$\{\{/!s/(^|[[:space:]])#.*$//' "$file"))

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

# 3. Required checks.
if [[ -n "$SETTINGS" ]]; then
    required=$(sed -nE 's/.*\{"context": *"([^"]*)".*/\1/p' "$SETTINGS")
    [[ -n "$required" ]] || fail "$SETTINGS: found no required checks to compare with the workflows"
    while IFS= read -r check; do
        [[ -z "$check" ]] || grep -qxF -- "$check" <<< "$REPORTED" \
            || fail "$SETTINGS requires the check \"$check\", but no job with that name runs on every pull request, so no PR could merge"
    done <<< "$required"
fi

[[ "$FAILED" -eq 0 ]] && echo "✓ workflow checks passed"
exit "$FAILED"
