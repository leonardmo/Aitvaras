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
# LABELED=true: the PR has the `security` label. SAYS=<text>: the output must hold it, so
# a case can't fail for another reason than the one it is about.
expect() {
    local got out
    if out=$(PR_BODY=$3 PR_HEAD=$(git rev-parse pr) PR_BASE=main PR_AUTHOR=${4:-someone} \
        PR_SECURITY=${LABELED-false} "$check" 2>&1); then got=pass; else got=fail; fi
    if [[ "$got" == "$1" && "$out" == *"${SAYS:-}"* ]]; then
        echo "  ok    $2"
    else
        echo "  WRONG $2 (expected $1${SAYS:+ with \"$SAYS\"}, got $got): $out" >&2
        FAILED=1
    fi
}

# record <sha> [<level>]: both lines of a completed review.
record() {
    printf 'Review level: %s, round 1, up to %s (opus, high), a reason\nReviewed up to %s\n' "${2:-standard}" "$1" "$1"
}

start=$(commit code.txt one)
git switch -qc pr
first=$(commit feature.txt one)

expect fail "no record" "What and why"
expect fail "empty description" ""
expect pass "reviewed head" "Text

$(record "$first")"
expect pass "short sha in backticks, Windows line ending" "$(record "$first")"$'\r\n'"Reviewed up to \`${first:0:9}\`"$'\r\n'
expect fail "the template's placeholder" "Reviewed up to <sha>"
expect fail "the line inside a sentence" "Not Reviewed up to $first yet"
expect fail "a commit that doesn't exist" "$(record "0123456789abcdef")"
expect fail "a commit of the base branch" "$(record "$start")"
expect fail "someone else's commit in Dependabot's PR" "Bumps a crate" "dependabot[bot]"
expect fail "someone named like Dependabot" "Bumps a crate" "dependabot"

# The review level.
expect fail "no level line" "Reviewed up to $first"
expect fail "a level line without the reviewed line" "Review level: standard, round 1, up to $first (opus)"
expect fail "the template's placeholder as level" "Review level: <standard or critical>, round <n>, up to <sha> (<model>), <why>
Reviewed up to $first"
expect fail "an unknown level" "$(record "$first" light)"
SAYS="isn't 'Review level" expect fail "an unreadable level line below a good one" "$(record "$first")
Review level: critical, up to $first
Reviewed up to $first"
for tail in "" " (Opus 5.5 (allowed; critical level)), why" " (gpt), why" " (a) (b), why" " (no Must fix)"; do
    expect pass "level line ending in '$tail'" "Review level: critical, round 12, up to \`$first\`$tail
Reviewed up to ${first:0:9}"
done
# The same commit can get a second round (a critical one after a standard one).
# Its open Must fix must not pass on the first round's `Reviewed up to`.
SAYS="no 'Reviewed up to" expect fail "a round with a Must fix below an older record" "$(record "$first")
Review level: critical, round 1, up to $first (opus), a reason"
SAYS="Must fix open" expect fail "a round with a Must fix above an older record" "Review level: critical, round 1, up to $first, 1 Must fix open (opus), a reason
Reviewed up to $first"
SAYS="Must fix open" expect fail "ten Must fixes" "Review level: critical, round 1, up to $first, 10 Must fix open (opus), a reason
Reviewed up to $first"
for tail in ", 2 Must fixes open (opus), why" ", 1 must fix open (opus), why" " (opus), 1 Must fix open" ", <n> Must fix open (opus), why"; do
    SAYS="isn't 'Review level" expect fail "a Must fix count it can't read: '$tail'" "Review level: critical, round 1, up to $first$tail
Reviewed up to $first"
done
SAYS="below the last 'Review level'" expect fail "a newer level line written as a list item" "$(record "$first")
- Review level: critical, round 1, up to $first, 1 Must fix open (opus), a reason"
expect pass "no Must fix open" "Review level: critical, round 1, up to $first, 0 Must fix open (opus), a reason
Reviewed up to $first"
SAYS="critical review" LABELED=true expect fail "a standard review of a labeled PR" "$(record "$first")"
LABELED=true expect pass "a critical review of a labeled PR" "$(record "$first" critical)"
SAYS="PR_SECURITY" LABELED='' expect fail "the label isn't passed in" "$(record "$first" critical)"

second=$(commit feature.txt two)
SAYS="below the last 'Review level'" expect fail "a newer round that still had a Must fix" "$(record "$first")
Review level: standard, round 2, up to $second (opus), a reason"
SAYS="same, last round" expect fail "a review recorded for a later commit than its level" "Review level: standard, round 1, up to $first (opus)
Reviewed up to $second"
expect fail "a level for a commit that doesn't exist" "Review level: standard, round 1, up to 0123456789abcdef (opus)
Reviewed up to $second"
expect fail "a commit after the review" "$(record "$first")"
expect pass "the last record counts" "$(record "$first")
$(record "$second")"
expect fail "an older record below a newer one" "$(record "$second")
$(record "$first")"

commit shot.png image > /dev/null
expect pass "accepted screenshots after the review" "$(record "$second")"

git switch -q main
commit code.txt main > /dev/null
git switch -q pr
git merge -q --no-edit main
expect pass "a clean merge of the base after the review" "$(record "$second")"

third=$(commit code.txt branch)
git switch -q main
commit code.txt other > /dev/null
git switch -q pr
git merge -q --no-edit main > /dev/null 2>&1 || true
printf 'resolved\n' > code.txt
git add -A
git commit -q --no-edit
expect fail "a conflict resolved by hand after the review" "$(record "$third")"
expect pass "the resolved merge was reviewed" "$(record "$(git rev-parse pr)")"

git rm -q --cached shot.png && rm shot.png
printf 'x\n' > notes.txt
git add -A && git commit -qm "Drop the image, add notes"
expect fail "code next to a screenshot" "$(record "$(git rev-parse pr~1)")"

reviewed=$(git rev-parse pr)
git switch -q --orphan side
commit other.txt code > /dev/null
git switch -q pr
git merge -q --no-edit --allow-unrelated-histories side
expect fail "an unrelated history merged after the review" "$(record "$reviewed")"
git switch -q side
outside=$(commit other.txt more)
git switch -q pr
later=$(commit feature.txt later)
git reset -q --hard HEAD~1
expect fail "a commit that comes after the PR's head" "$(record "$later")"
expect fail "a commit that isn't in the PR" "$(record "$outside")"

git switch -qC pr main
commit shot.png image > /dev/null
expect fail "a base commit recorded for a PR of only screenshots" "$(record "$(git rev-parse main)")"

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

# A valid record doesn't let Dependabot's later commits into someone's PR.
git switch -qC pr main
mine=$(commit feature.txt mine)
GIT_AUTHOR_NAME='dependabot[bot]' GIT_AUTHOR_EMAIL='49699333+dependabot[bot]@users.noreply.github.com' \
    GIT_COMMITTER_NAME=GitHub GIT_COMMITTER_EMAIL=noreply@github.com \
    commit lock.txt newer > /dev/null
SAYS="commits came after" expect fail "Dependabot's commit after the review of someone else's PR" "$(record "$mine")"

# The changelog is merged by union (.gitattributes, the repository's own here):
# entries of two branches at the same place are a clean merge, in that file only.
git switch -q main
cp "$(dirname "$check")/../.gitattributes" .gitattributes
commit CHANGELOG.md "## [Unreleased]" > /dev/null
git switch -qC pr
printf -- '- ours\n' >> CHANGELOG.md
entry=$(commit feature.txt entry)
git switch -q main
printf -- '- theirs\n' >> CHANGELOG.md
commit code.txt entry > /dev/null
git switch -q pr
git merge -q --no-edit main
if ! grep -qx -- '- ours' CHANGELOG.md || ! grep -qx -- '- theirs' CHANGELOG.md; then
    echo "  WRONG the changelog lost an entry" >&2
    FAILED=1
fi
expect pass "two branches' changelog entries merged by union" "$(record "$entry")"
printf -- '- more\n' >> CHANGELOG.md
git commit -qa --amend --no-edit
SAYS="commits came after" expect fail "an entry slipped into a union merge" "$(record "$entry")"
git reset -q --hard "$entry"
both=$(commit code.txt ours)
if git merge -q --no-edit main > /dev/null 2>&1; then echo "  WRONG no conflict in the code" >&2; FAILED=1; fi
git checkout -q --ours code.txt
git add -A && git commit -q --no-edit
SAYS="commits came after" expect fail "a conflict in the code next to a union merge" "$(record "$both")"

# Conflicts resolved by keeping what git left in the tree: the remerge diff of
# these merges is empty, so only the conflict itself gives them away.
git switch -q main
commit gone.txt one > /dev/null
printf 'a\0b' > data.bin
git add -A && git commit -qm "Add a binary file"
git switch -qC pr
kept=$(commit gone.txt mine)
git switch -q main
git rm -q gone.txt && git commit -qm "Delete the file"
git switch -q pr
if git merge -q --no-edit main > /dev/null 2>&1; then echo "  WRONG no modify/delete conflict" >&2; FAILED=1; fi
git add -A && git commit -q --no-edit
SAYS="commits came after" expect fail "a modify/delete conflict resolved by keeping the file" "$(record "$kept")"
expect pass "that merge was reviewed" "$(record "$(git rev-parse pr)")"

printf 'p\0p' > data.bin
git add -A && git commit -qm "Change the binary file"
kept=$(git rev-parse pr)
git switch -q main
printf 'm\0m' > data.bin
git add -A && git commit -qm "Change it differently"
git switch -q pr
if git merge -q --no-edit main > /dev/null 2>&1; then echo "  WRONG no binary conflict" >&2; FAILED=1; fi
git add -A && git commit -q --no-edit
SAYS="commits came after" expect fail "a binary conflict resolved by keeping our side" "$(record "$kept")"

git switch -q main
commit code.txt further > /dev/null
git switch -q pr
kept=$(git rev-parse pr)
git merge -q --no-edit main
expect pass "a clean merge next to them" "$(record "$kept")"
printf 'slipped in\n' > extra.txt
git add -A && git commit -q --amend --no-edit
SAYS="commits came after" expect fail "a change slipped into a clean merge" "$(record "$kept")"

# Every git error fails the check, whichever call it hits.
git reset -q --hard "$kept"
git merge -q --no-edit main
commit shot.png again > /dev/null
real_git=$(command -v git)
mkdir "$tmp/.git/bin"
cat > "$tmp/.git/bin/git" <<'STUB'
#!/usr/bin/env bash
for arg in "$@"; do
    # BREAK=<argument>, or BREAK=last:<sha>: only calls that end with it.
    if [[ "$arg" == "$BREAK" || "last:${*: -1}" == "$BREAK" ]]; then exit 128; fi
done
exec "$REAL_GIT" "$@"
STUB
chmod +x "$tmp/.git/bin/git"
export REAL_GIT=$real_git
broken_git() { BREAK=$1 PATH="$tmp/.git/bin:$PATH" expect "${@:2}"; }
broken_git nothing pass "the git stub alone changes nothing" "$(record "$kept")"
for call in rev-list merge-tree diff-tree log diff merge-base; do
    broken_git "$call" fail "git $call fails" "$(record "$kept")"
done
SAYS="git failed" broken_git rev-list fail "git rev-list fails in Dependabot's PR" "Bumps a crate" "dependabot[bot]"

# Paths that always need a critical review, from the skill and from
# .github/security-paths, also when the label isn't there (yet).
for path in .github/workflows/x.yml .githooks/pre-push .claude/skills/review-pr/SKILL.md \
    scripts/check-x.sh .gitattributes core/crates/some/migrations/0001_x.sql deploy/x scripts/mac-sign.sh \
    core/crates/aitvaras-sandbox/src/x.rs; do
    git switch -qC pr main
    mkdir -p "$(dirname "$path")"
    guard=$(commit "$path" x)
    SAYS="$path" expect fail "a standard review of $path" "$(record "$guard")"
    expect pass "a critical review of $path" "$(record "$guard" critical)"
done
git switch -q main
mkdir -p .githooks
commit .githooks/pre-push x > /dev/null
git switch -qC pr main
git mv .githooks/pre-push plain.txt && git commit -qm "Move the hook away"
SAYS=".githooks/pre-push" expect fail "a standard review of a guard moved away" "$(record "$(git rev-parse pr)")"
git switch -qC pr main
plain=$(commit docs.txt x)
expect pass "a guard changed only on the base branch" "$(record "$plain")"
# The call that asks whether the base holds the reviewed commit. A critical
# review and no merge, so no later call ends with the same commit.
SAYS="git failed" broken_git "last:$(git rev-parse main)" fail "git fails on the base branch check" "$(record "$plain" critical)"

# Without a readable list, nothing counts as standard.
copy="$tmp/.git/copy"
mkdir -p "$copy/scripts" "$copy/.github" "$copy/.claude/skills/review-pr"
cp "$check" "$(dirname "$check")/security-paths.sh" "$copy/scripts/"
cp "$(dirname "$check")/../.github/security-paths" "$copy/.github/"
real_check=$check check="$copy/scripts/check-reviewed.sh"
SAYS="SKILL.md" expect fail "the skill is missing" "$(record "$plain")"
echo "no block" > "$copy/.claude/skills/review-pr/SKILL.md"
SAYS="no critical-paths block" expect fail "the skill has no list" "$(record "$plain")"
printf '```critical-paths\n^(\n```\n' > "$copy/.claude/skills/review-pr/SKILL.md"
SAYS="isn't valid" expect fail "the skill's list is broken" "$(record "$plain")"
cp "$(dirname "$real_check")/../.claude/skills/review-pr/SKILL.md" "$copy/.claude/skills/review-pr/"
expect pass "the copied lists work" "$(record "$plain")"
echo '^(' >> "$copy/.github/security-paths"
SAYS="security-paths.sh failed" expect fail "a broken pattern in security-paths" "$(record "$plain")"
check=$real_check

[[ "$FAILED" -eq 0 ]] && echo "✓ review check tests passed"
exit "$FAILED"
