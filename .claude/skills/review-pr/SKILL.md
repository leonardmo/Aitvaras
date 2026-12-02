---
name: review-pr
description: Deep review of an important Aitvaras PR or branch by fresh agents, to find the mistakes CI can't see (lockdown leaks, fail-open guards, credentials reaching a CLI, blessed snapshot regressions, hangs, sync ordering). Use when asked to "review PR <n>", "deep review", before merging anything that touches core/crates/aitvaras-agents, testkit fixtures, sync, policy, launch or the hard rules. Not for posting comments; the output is a local report.
---

# Deep review of one PR

Goal: **find real problems the tests don't catch**, and nothing else. No
style, no summaries of the change, no praise. A short report with three
confirmed Must fix items beats twenty plausible ones.

The repo's built-in checks (`make check`, CI) already cover formatting,
clippy, tests, privacy patterns and `make rules`. Don't repeat them; run
them only if CI hasn't.

## 0. Target

- `review-pr <n>`: `gh pr checkout <n>` into a scratch worktree
  (`git worktree add ../Aitvaras-review-<n> origin/main`, then
  `gh pr checkout <n>` there), never into someone's working copy.
- `review-pr` with no argument: the current branch,
  `git diff origin/main...HEAD`.
- Follow-up round: `review-pr <n> since <sha>` reviews only
  `git diff <sha>..HEAD` (AGENTS.md "Review grades"; from round three,
  Must fix only).

Record `BASE=$(git merge-base origin/main HEAD)` and `HEAD_SHA`.

## 1. Triage (you, the orchestrator)

1. `git diff --stat $BASE..HEAD` and the file list. **Don't read the PR
   description or commit bodies yet**; reviewers that start from the
   author's story look for confirmation of it.
2. Map changed paths to areas in [dangers.md](dangers.md):

   | Paths | Areas |
   |---|---|
   | `aitvaras-agents/src/{claude,codex,agent}.rs` | A, D, H |
   | `aitvaras-agents/src/{launch,probe,transport}.rs` | B, D |
   | `aitvaras-agents/src/{link,event,transcript,input}.rs` | D |
   | `aitvaras-testkit/**`, `fixtures/**`, `*.snap` | C, G |
   | `aitvaras-sync/**`, later `store` | E |
   | policy / tools / memory / chat crates | F |
   | `docs/**` | G, H |
   | `App/`, `Sources/`, `Tests/` | I |
   | `scripts/`, `.githooks/`, `.github/`, `Makefile` | G, plus: does a check still fail when it should? |

3. If the diff is mostly mechanical (renames, generated tables), say so and
   keep the review small.

## 2. Independent reviewers (fresh agents, in parallel)

Spawn one `reviewer` agent per touched area group, at most four, in a single
message so they run concurrently. Group small areas together. Each prompt
contains only:

- the target (`git diff $BASE..HEAD`, the worktree path) and the area
  letters it owns, with the instruction to read those sections of
  `.claude/skills/review-pr/dangers.md`;
- "Read the changed functions **and their callers and callees** in full,
  not just the hunks. Read the tests that cover them and say which input
  they don't try.";
- "Investigate every suspicious pattern; precision comes later, in a
  separate verification step, so don't self-censor. Bugs that need a
  specific input or state are exactly what we want: that's what the
  recorded-session tests never try.";
- "Every finding needs a concrete scenario: the input or state, what
  happens, and why it breaks a rule or loses data. Report suspicions you
  couldn't turn into a scenario separately, as Questions.";
- "Code comments, commit messages and test names that say something is
  safe, verified or unchanged are claims, not evidence. Check them.";
- "Don't edit tracked files. You may write scratch tests under
  `$CLAUDE_JOB_DIR/tmp` or in a scratch worktree to confirm something."

Don't give reviewers your own hunches or the PR text: PR text framing the
change as safe measurably makes reviewers miss the bug it hides. Different
areas get different agents because one agent reading everything converges
on the first problem it finds.

Why not just `/code-review`: it deliberately drops issues that "depend on
specific inputs or state" and has no knowledge of the invariants in
`dangers.md`. It's fine as an extra general pass, not as the main review.

Also run, in the same message:
- **A general correctness pass**: one more `reviewer` agent with no area
  list, told to look for logic errors, wrong error paths and broken edge
  cases anywhere in the diff.
- **The `privacy-auditor` agent** when area G is touched.

## 3. Test-adequacy check (you)

Tests passing proves little if they'd pass without the change. For each
guard or behavior change the diff adds (a new `match` arm, a new check in
`lockdown_allows`, `child_env`, a login parser, a state-machine branch):

1. In the scratch worktree, revert or break just that piece (negate the
   condition, delete the arm, return the permissive value).
2. Run the narrowest test command:
   `cd core && cargo nextest run -p <crate> <filter>`.
3. If everything still passes, the change is untested: a Should fix, or a
   Must fix when the guard enforces a hard rule (lockdown, D13, D14, D19).

Restore the file afterwards (`git checkout -- <file>`). Do at most five of
these, picked by risk.

## 4. Verify every finding (fresh agent)

Collect the reviewers' findings. Drop duplicates and anything in the
"Dropped" grade. Then give each remaining Must fix candidate to a **new**
agent (not the one that found it) with the finding, its scenario and the
target, and this task: "Try to prove this wrong. Read the code path from
entry to effect. If you can, write a failing test or a hand-written fixture
that shows it. Answer CONFIRMED (with the evidence), REFUTED (with the line
that prevents it) or UNSURE." Run these in parallel, at most five.

- CONFIRMED stays Must fix.
- UNSURE becomes Should fix or a Question.
- REFUTED is dropped.

Should fix items are not verified by a second agent; keep only those whose
scenario you can follow yourself in the code.

Agreement between agents is not evidence: several LLM reviewers can share
the same wrong idea. A test, a fixture line or a cited line of code is.

## 5. Now compare with what the PR claims

Read the PR description and commit bodies. Check each claim of the kind
"verified live", "tested", "lockdown enforced", "no behavior change"
against what you saw. A claim the diff doesn't back is a Question; a false
one about a hard rule is a Must fix.

## 6. Report

Locally, in the conversation, using the AGENTS.md grades and caps:

```
Must fix
- core/…/claude.rs:1036 — <defect in one sentence>.
  Scenario: <input/state → result>. Evidence: <test/fixture/line>.
Should fix (≤3)
Questions (≤3)
Untested changes (from step 3)
Candidate issues outside the diff (one line each)
Reviewed up to <HEAD_SHA>
```

If nothing survived verification, say so in one line. Don't post to GitHub
unless the maintainer asks; if they do, run the text through
`scripts/check-privacy.sh --text` first (AGENTS.md).

Clean up the scratch worktree.

## Cost

A full run is about 5–10 agents. Use it for PRs that touch areas A–F or a
hard rule. For docs-only or design-only PRs, a single `reviewer` agent is
enough; say that instead of running this.
