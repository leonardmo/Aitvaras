#!/usr/bin/env bash
# Passes only when a pull request records a `review-pr` run that covers its
# current code (AGENTS.md, "Review grades"). Used by the "Review" workflow.
#
#   PR_BODY=<description> PR_HEAD=<sha> PR_BASE=<ref> [PR_AUTHOR=<login>] \
#       scripts/check-reviewed.sh
#
# The record is a line in the PR description: `Reviewed up to <sha>`. The last
# one counts. After that commit only these are allowed without a new round:
#   - merges of the base branch that git resolved by itself;
#   - commits that change nothing but PNG files (accepted screenshots).
# Dependabot's PRs are exempt while every commit is its own. This trusts whoever wrote the line; it stops
# forgotten and outdated reviews, not a false record or a faked author.
set -euo pipefail

fail() {
    echo "✗ $1" >&2
    echo "  Run the review-pr skill, fix every Must fix, then put" >&2
    echo "  'Reviewed up to <sha>' on its own line in the PR description." >&2
    exit 1
}

head=$(git rev-parse --verify --quiet --end-of-options "${PR_HEAD:?}^{commit}") || fail "the PR's head commit isn't in this checkout"
base=$(git rev-parse --verify --quiet --end-of-options "${PR_BASE:?}^{commit}") || fail "the base branch isn't in this checkout"

# Commits after $1 that need a review, one per line. $2 = "dependabot" also
# lets Dependabot's own commits through (GitHub commits them for it; an
# amended one has another committer).
unreviewed() {
    local commits commit parents changed who
    commits=$(git rev-list --parents "$head" "^$1" "^$base")
    while read -r commit parents; do
        [[ -n "$commit" ]] || continue
        if [[ "$parents" == *" "* ]]; then
            # What the merge holds beyond git's own result: resolved conflicts
            # and anything slipped into the merge commit.
            changed=$(git show --remerge-diff --format= --name-only "$commit")
        else
            changed=$(git diff-tree --root --no-commit-id --no-renames --name-only -r "$commit" | grep -v '\.png$' || true)
            who=$(git log -1 --format='%ae %ce' "$commit")
            if [[ "${2:-}" == dependabot && "$who" == "49699333+dependabot[bot]@users.noreply.github.com noreply@github.com" ]]; then
                changed=""
            fi
        fi
        if [[ -n "$changed" ]]; then git log -1 --format='%h %s' "$commit"; fi
    done <<< "$commits"
}

if [[ "${PR_AUTHOR:-}" == "dependabot[bot]" ]]; then
    others=$(unreviewed "$base" dependabot)
    if [[ -z "$others" ]]; then
        echo "✓ dependency update by Dependabot, no review-pr record needed"
        exit 0
    fi
fi

line='^[[:space:]]*Reviewed up to `?([0-9a-f]{7,40})`?[.]?[[:space:]]*$'
reviewed=""
while IFS= read -r text; do
    text=${text%$'\r'}
    if [[ "$text" =~ $line ]]; then reviewed=${BASH_REMATCH[1]}; fi
done <<< "${PR_BODY:-}"
[[ -n "$reviewed" ]] || fail "the PR description has no 'Reviewed up to <sha>' line"

sha=$(git rev-parse --verify --quiet --end-of-options "$reviewed^{commit}") || fail "the reviewed commit $reviewed isn't in this PR"
git merge-base --is-ancestor "$sha" "$head" || fail "the reviewed commit $reviewed isn't in this PR (a rebase after the review? merge the base branch instead)"
# A commit of the base branch would count as "reviewed nothing of this PR".
if git merge-base --is-ancestor "$sha" "$base"; then
    fail "the reviewed commit $reviewed is already on the base branch, so it covers nothing of this PR"
fi

open=$(unreviewed "$sha")
if [[ -n "$open" ]]; then
    sed 's/^/    /' <<< "$open" >&2
    fail "commits came after the review of ${sha:0:9}: run review-pr <n> since ${sha:0:9}"
fi
echo "✓ review-pr covers this PR up to ${head:0:9}"
