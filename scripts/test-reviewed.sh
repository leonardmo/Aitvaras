#!/usr/bin/env bash
# Regression tests for scripts/check-reviewed.sh, in a throwaway repository.
# Runs in the "Review" workflow before the check itself.
set -euo pipefail
check="$(cd "$(dirname "$0")" && pwd)/check-reviewed.sh"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME=Test GIT_AUTHOR_EMAIL=test@example.org
export GIT_COMMITTER_NAME=Test GIT_COMMITTER_EMAIL=test@example.org
git init -q -b main .
FAILED=0

# commit <file> <text>: writes the file and prints the new commit.
commit() {
    printf '%s\n' "$2" > "$1"
    git add -A
    git commit -qm "Change $1"
    git rev-parse HEAD
}

# expect <pass|fail> <description> <body> [<author>]
expect() {
    local got
    if PR_BODY=$3 PR_HEAD=$(git rev-parse pr) PR_BASE=main PR_AUTHOR=${4:-someone} \
        "$check" > /dev/null 2>&1; then got=pass; else got=fail; fi
    if [[ "$got" == "$1" ]]; then
        echo "  ok    $2"
    else
        echo "  WRONG $2 (expected $1, got $got)" >&2
        FAILED=1
    fi
}

start=$(commit code.txt one)
git switch -qc pr
first=$(commit feature.txt one)

expect fail "no record" "What and why"
expect fail "empty description" ""
expect pass "reviewed head" "Text

Reviewed up to $first"
expect pass "short sha in backticks, Windows line ending" "Reviewed up to \`${first:0:9}\`"$'\r\n'
expect fail "the template's placeholder" "Reviewed up to <sha>"
expect fail "the line inside a sentence" "Not Reviewed up to $first yet"
expect fail "a commit that doesn't exist" "Reviewed up to 0123456789abcdef"
expect fail "a commit of the base branch" "Reviewed up to $start"
expect fail "someone else's commit in Dependabot's PR" "Bumps a crate" "dependabot[bot]"
expect fail "someone named like Dependabot" "Bumps a crate" "dependabot"

second=$(commit feature.txt two)
expect fail "a commit after the review" "Reviewed up to $first"
expect pass "the last record counts" "Reviewed up to $first
Reviewed up to $second"
expect fail "an older record below a newer one" "Reviewed up to $second
Reviewed up to $first"

commit shot.png image > /dev/null
expect pass "accepted screenshots after the review" "Reviewed up to $second"

git switch -q main
commit code.txt main > /dev/null
git switch -q pr
git merge -q --no-edit main
expect pass "a clean merge of the base after the review" "Reviewed up to $second"

third=$(commit code.txt branch)
git switch -q main
commit code.txt other > /dev/null
git switch -q pr
git merge -q --no-edit main > /dev/null 2>&1 || true
printf 'resolved\n' > code.txt
git add -A
git commit -q --no-edit
expect fail "a conflict resolved by hand after the review" "Reviewed up to $third"
expect pass "the resolved merge was reviewed" "Reviewed up to $(git rev-parse pr)"

git rm -q --cached shot.png && rm shot.png
printf 'x\n' > notes.txt
git add -A && git commit -qm "Drop the image, add notes"
expect fail "code next to a screenshot" "Reviewed up to $(git rev-parse pr~1)"

reviewed=$(git rev-parse pr)
git switch -q --orphan side
commit other.txt code > /dev/null
git switch -q pr
git merge -q --no-edit --allow-unrelated-histories side
expect fail "an unrelated history merged after the review" "Reviewed up to $reviewed"
git switch -q side
outside=$(commit other.txt more)
git switch -q pr
later=$(commit feature.txt later)
git reset -q --hard HEAD~1
expect fail "a commit that comes after the PR's head" "Reviewed up to $later"
expect fail "a commit that isn't in the PR" "Reviewed up to $outside"

git switch -qC pr main
commit shot.png image > /dev/null
expect fail "a base commit recorded for a PR of only screenshots" "Reviewed up to $(git rev-parse main)"

git switch -qC pr main
GIT_AUTHOR_NAME='dependabot[bot]' GIT_AUTHOR_EMAIL='49699333+dependabot[bot]@users.noreply.github.com' \
    GIT_COMMITTER_NAME=GitHub GIT_COMMITTER_EMAIL=noreply@github.com \
    commit lock.txt bump > /dev/null
expect pass "Dependabot" "Bumps a crate" "dependabot[bot]"
expect fail "Dependabot's commit in someone else's PR" "Bumps a crate"
git switch -q main
commit code.txt again > /dev/null
git switch -q pr
git merge -q --no-edit main
expect pass "the base merged into Dependabot's PR" "Bumps a crate" "dependabot[bot]"
git reset -q --hard HEAD^1
printf 'x\n' > extra.txt
git add -A && git commit -q --amend --no-edit
expect fail "Dependabot's commit amended by someone else" "Bumps a crate" "dependabot[bot]"

[[ "$FAILED" -eq 0 ]] && echo "✓ review check tests passed"
exit "$FAILED"
