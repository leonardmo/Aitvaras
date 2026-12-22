#!/usr/bin/env bash
# Passes only when a pull request records a `review-pr` run that covers its
# current code at the level its diff needs (AGENTS.md, "Review grades"). Used
# by the "Review" workflow.
#
#   PR_BODY=<description> PR_HEAD=<sha> PR_BASE=<ref> \
#       PR_SECURITY=<true|false: has the `security` label> \
#       [PR_AUTHOR=<login>] scripts/check-reviewed.sh
#
# The record is two lines in the PR description, each on its own; the last of
# each counts, and both must name the same commit:
#   Review level: <standard|critical>, round <n>, up to <sha>, <n> Must fix open (<model>), <why>
#   Reviewed up to <sha>
# A new level line withdraws every `Reviewed up to` above it, and one that
# says a Must fix is open fails, so an earlier round's record can't stand in
# for a later one of the same commit. (Older lines don't state the number.)
# The level must be critical when the PR has the `security` label or touches a
# path in .github/security-paths or in the `critical-paths` block of the
# review-pr skill. (The paths are checked besides the label because the label
# workflow runs next to this one and may not have set it yet.)
#
# After the reviewed commit only these are allowed without a new round:
#   - merges of the base branch without any conflict;
#   - commits that change nothing but PNG files (accepted screenshots).
# Dependabot's PRs are exempt while every commit is its own. This trusts
# whoever wrote the lines; it stops forgotten, outdated and too light reviews,
# not a false record or a faked author. Any git error fails the check.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)

fail() {
    echo "✗ $1" >&2
    echo "  Run the review-pr skill, fix every Must fix, then put its" >&2
    echo "  'Review level: …' and 'Reviewed up to <sha>' lines, each on its own," >&2
    echo "  in the PR description." >&2
    exit 1
}
broken() {
    echo "✗ $1, so the review can't be checked" >&2
    exit 1
}

resolve() { git rev-parse --verify --quiet --end-of-options "$1^{commit}"; }

[[ "${PR_SECURITY:-}" == true || "${PR_SECURITY:-}" == false ]] || broken "PR_SECURITY must be true or false"
head=$(resolve "${PR_HEAD:?}") || fail "the PR's head commit isn't in this checkout"
base=$(resolve "${PR_BASE:?}") || fail "the base branch isn't in this checkout"

# True when the merge commit $1 (parents $2 $3) is exactly what git makes of
# its parents without a conflict. `git show --remerge-diff` can't tell: it is
# empty when a conflict was resolved by keeping what git left in the tree
# (modify/delete, binary files). Returns 2 on a git error.
clean_merge() {
    local commit=$1 merged actual status=0
    shift
    [[ $# -eq 2 ]] || return 1
    merged=$(git merge-tree --write-tree --no-messages --allow-unrelated-histories "$1" "$2") || status=$?
    case "$status" in
        0) ;;
        1) return 1 ;;
        *) return 2 ;;
    esac
    actual=$(git rev-parse --verify "$commit^{tree}") || return 2
    [[ "$merged" == "$actual" ]]
}

# Commits after $1 that need a review, one per line. $2 = "dependabot" also
# lets Dependabot's own commits through (GitHub commits them for it; an
# amended one has another committer). `set -e` doesn't reach into `$(…) || …`,
# so every git call here returns its own error.
unreviewed() {
    local commits commit parents changed path who status
    commits=$(git rev-list --parents "$head" "^$1" "^$base") || return 2
    while read -r commit parents; do
        [[ -n "$commit" ]] || continue
        if [[ "$parents" == *" "* ]]; then
            status=0
            # shellcheck disable=SC2086 # one argument per parent
            clean_merge "$commit" $parents || status=$?
            case "$status" in
                0) continue ;;
                1) ;;
                *) return 2 ;;
            esac
        else
            changed=$(git diff-tree --root --no-commit-id --no-renames --name-only -r "$commit") || return 2
            who=$(git log -1 --format='%ae %ce' "$commit") || return 2
            if [[ "${2:-}" == dependabot && "$who" == "49699333+dependabot[bot]@users.noreply.github.com noreply@github.com" ]]; then
                continue
            fi
            status=0
            while IFS= read -r path; do
                [[ -z "$path" || "$path" == *.png ]] || status=1
            done <<< "$changed"
            [[ "$status" -eq 1 ]] || continue
        fi
        git log -1 --format='%h %s' "$commit" || return 2
    done <<< "$commits"
}

if [[ "${PR_AUTHOR:-}" == "dependabot[bot]" ]]; then
    others=$(unreviewed "$base" dependabot) || broken "git failed"
    if [[ -z "$others" ]]; then
        echo "✓ dependency update by Dependabot, no review-pr record needed"
        exit 0
    fi
fi

line='^[[:space:]]*Reviewed up to `?([0-9a-f]{7,40})`?[.]?[[:space:]]*$'
level_line='^[[:space:]]*Review level: (standard|critical), round [0-9]+, up to `?([0-9a-f]{7,40})`?([^0-9a-zA-Z].*)?$'
any_level_line='^[[:space:]>*_`-]*Review level:' # also in a list or bold, which then can't be read
must_fix_part='^, ([0-9]+) Must fix open'
reviewed="" level="" level_sha="" level_text="" must_fix=0
while IFS= read -r text; do
    text=${text%$'\r'}
    if [[ "$text" =~ $line ]]; then reviewed=${BASH_REMATCH[1]}; fi
    if [[ "$text" =~ $any_level_line ]]; then
        # A last line that can't be read must not leave an older one counting.
        level_text=$text level="" level_sha="" reviewed="" must_fix=0
        if [[ "$text" =~ $level_line ]]; then
            level=${BASH_REMATCH[1]} level_sha=${BASH_REMATCH[2]}
            tail=${BASH_REMATCH[3]}
            if [[ "$tail" =~ $must_fix_part ]]; then
                must_fix=${BASH_REMATCH[1]}
            elif [[ "$tail" =~ [Mm]ust\ [Ff]ix && "$tail" != *"(no Must fix)"* ]]; then
                level="" # a count in other words must not read as zero
            fi
        fi
    fi
done <<< "${PR_BODY:-}"
[[ "$must_fix" =~ ^0+$ ]] || fail "the last review round left $must_fix Must fix open"
[[ -n "$reviewed" ]] || fail "the PR description has no 'Reviewed up to <sha>' line${level_text:+ below the last 'Review level' line}"
[[ -n "$level_text" ]] || fail "the PR description has no 'Review level: …' line"
[[ -n "$level" ]] || fail "the last 'Review level' line isn't 'Review level: <standard|critical>, round <n>, up to <sha>, <n> Must fix open (<model>), <why>'"

sha=$(resolve "$reviewed") || fail "the reviewed commit $reviewed isn't in this PR"
git merge-base --is-ancestor "$sha" "$head" || fail "the reviewed commit $reviewed isn't in this PR (a rebase after the review? merge the base branch instead)"
# A commit of the base branch would count as "reviewed nothing of this PR".
status=0
git merge-base --is-ancestor "$sha" "$base" || status=$?
case "$status" in
    0) fail "the reviewed commit $reviewed is already on the base branch, so it covers nothing of this PR" ;;
    1) ;;
    *) broken "git failed" ;;
esac
[[ "$(resolve "$level_sha" || true)" == "$sha" ]] ||
    fail "the last 'Review level' line is for ${level_sha:0:9}, but 'Reviewed up to' names ${sha:0:9}: both come from the same, last round"

if [[ "$level" != critical ]]; then
    why=""
    if [[ "$PR_SECURITY" == true ]]; then why="it has the 'security' label"; fi
    skill="$root/.claude/skills/review-pr/SKILL.md"
    patterns=$(awk '/^```critical-paths$/ { on = 1; next } /^```/ { on = 0 } on && NF' "$skill") ||
        broken "$skill can't be read"
    [[ -n "$patterns" ]] || broken "$skill has no critical-paths block"
    changed=$(git -c core.quotePath=false diff --no-renames --name-only "$base...$head") || broken "git failed"
    listed=$("$root/scripts/security-paths.sh" <<< "$changed") || broken "scripts/security-paths.sh failed"
    status=0
    guards=$(grep -E -f <(printf '%s\n' "$patterns") <<< "$changed") || status=$?
    [[ "$status" -le 1 ]] || broken "the critical-paths block isn't valid"
    paths=$(printf '%s\n%s\n' "$listed" "$guards" | sed '/^$/d' | sort -u)
    if [[ -n "$paths" ]]; then
        sed 's/^/    /' <<< "$paths" >&2
        why="${why:+$why and }it touches the paths above"
    fi
    [[ -z "$why" ]] || fail "this PR needs a critical review, not a standard one: $why. Run review-pr <n> critical"
fi

open=$(unreviewed "$sha") || broken "git failed"
if [[ -n "$open" ]]; then
    sed 's/^/    /' <<< "$open" >&2
    fail "commits came after the review of ${sha:0:9}: run review-pr <n> since ${sha:0:9}"
fi
echo "✓ review-pr ($level) covers this PR up to ${head:0:9}"
