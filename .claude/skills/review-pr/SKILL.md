---
name: review-pr
description: Deep review of an Aitvaras PR or branch by a fresh agent, required for every PR before it merges, to find the mistakes CI can't see (lockdown leaks, fail-open guards, credentials reaching a CLI, blessed snapshot regressions, hangs, sync ordering, changes that only break in combination). Use when asked to "review PR <n>", "deep review", and for every PR you open, before turning on auto-merge (AGENTS.md "Review grades"; CI checks it). Not for posting comments; the output is a local report.
context: fork
agent: general-purpose
background: false
model: fable
effort: high
---

# Deep review of one PR

Goal: **find real problems the tests don't catch**, and nothing else. No
style, no summary of the change, no praise.

The built-in checks (`make check`, CI) already cover formatting, clippy,
tests, privacy patterns and `make rules`. Don't repeat them.

Why not just `/code-review`: it deliberately drops issues that "depend on
specific inputs or state", and it doesn't know the invariants in
[dangers.md](dangers.md). Here the dangerous bugs are exactly guards that
fail open on an input the recorded sessions never contain.

## Which model runs this

- **Claude Code:** this skill runs as a subagent of its own, always on the
  newest Fable model at high effort, whatever the session that started it runs
  on (set in the frontmatter above). It doesn't see that session's
  conversation, so anything it needs goes into the arguments. "You" below is
  that subagent.
- **Every other agent (Codex, others):** ignore `context`, `agent`, `model` and
  `effort` in the frontmatter; they are Claude Code settings. "You" below is
  your own session. Use only your own provider's models: never ask for a
  Claude model, and never start another provider's CLI to get one. The reviewer
  runs on the newest model your model list describes as the most capable, at
  your session's reasoning effort. If you can't choose a model for a subagent,
  let it inherit yours and say so in the report. If your session wrote the
  change, don't drop or downgrade a reviewer finding silently: list it in the
  report with the reason.

`reviewer` and `privacy-auditor` are defined in `.claude/agents/`. If your tool
doesn't know them by name, start a fresh subagent without your conversation
and tell it to read and follow `.claude/agents/<name>.md`, ignoring the
frontmatter. If you can't start subagents at all, say so and stop: a review by
the session that wrote the change doesn't count.

## Shape: one reviewer, the whole diff

One fresh `reviewer` agent reads the **entire** diff with the full
checklist. Don't split the review by area: the worst bugs here come from
two changes that are fine alone and break together (see "Combinations" in
`dangers.md`), and an agent that sees only half the diff can't find them.

Extra agents only where they pay for themselves:
- `privacy-auditor` (on a small, cheap model; its file says which) when fixtures, docs, screenshots or
  logs changed.
- For a very large PR (over ~3,000 changed lines of code, fixtures and
  snapshots excluded), a second whole-diff reviewer with a different
  starting point: it reads the diff in reverse file order and starts from
  the tests. Still the whole diff, never a slice.

The size follows the diff. For a change to docs or a few lines, the same
steps take minutes: skip what has nothing to check (step 2 without guards or
behavior, `privacy-auditor` without the files it is for).

## 0. Target

- `review-pr <n>`: check the PR out into a scratch worktree
  (`git worktree add ../Aitvaras-review-<n> origin/main`, then
  `gh pr checkout <n>` there), never into someone's working copy.
- No argument: the current branch, `git diff origin/main...HEAD`.
- Follow-up round: `review-pr <n> since <sha>` reviews only
  `git diff <sha>..HEAD` (AGENTS.md "Review grades"; from round three,
  Must fix only).

Record `BASE=$(git merge-base origin/main HEAD)` and `HEAD_SHA`.

## 1. Brief the reviewer (you)

Look at `git diff --stat $BASE..HEAD` only to pick the agent count above.
**Don't read the PR description or commit bodies yet, and don't pass them
on**: PR text that frames a change as safe measurably makes reviewers miss
the bug it hides.

Spawn the `reviewer` agent (a second whole-diff reviewer too) on the model from
"Which model runs this", in Claude Code with `model: fable` and `effort: high`,
and wait for its report. Give it only this:

- the target (`git diff $BASE..HEAD` in the worktree path);
- "Read `.claude/skills/review-pr/dangers.md` in full, then the diff.";
- "Read the changed functions **and their callers and callees** in full,
  not just the hunks. Read the tests that cover them and name the inputs
  they don't try.";
- "Before you report, list every behavior the diff changes, one line each,
  and check them against each other: which pairs meet in the same code path
  or the same launch, turn or session? Check those pairs and the known
  ones in the 'Combinations' section.";
- "Investigate every suspicious pattern. Bugs that need a specific input or
  state are what we want; that's what the replay tests never try.";
- "Every finding needs a concrete scenario: the input or state, what
  happens, and why it breaks a rule or loses data. A suspicion you couldn't
  turn into a scenario is a Question.";
- "Code comments, commit messages and test names that say something is
  safe, verified or unchanged are claims, not evidence.";
- "Don't edit tracked files."

## 2. Test-adequacy check (you, while the reviewer runs)

Tests passing proves little if they'd pass without the change. For up to
five guards or behavior changes the diff adds, picked by risk (a new
`match` arm, `lockdown_allows`, `child_env`, a login parser, a state-machine
branch):

1. In the scratch worktree, break just that piece (negate the condition,
   delete the arm, return the permissive value).
2. Run the narrowest test: `cd core && cargo nextest run -p <crate> <filter>`.
3. Still green means untested: a Should fix, or a Must fix when the guard
   enforces a hard rule (lockdown, D13, D14, D19).
4. `git checkout -- <file>`.

## 3. Compare with what the PR claims (you)

Now read the PR description and commit bodies. Check each claim like
"verified live", "tested", "lockdown enforced", "no behavior change"
against the diff and the reviewer's report. A claim the diff doesn't back
is a Question; a false claim about a hard rule is a Must fix.

## 4. Report

Merge the reviewer's findings with yours, drop duplicates and anything in
the "Dropped" grade, and keep to the AGENTS.md caps:

```
Must fix
- core/…/claude.rs:1036 — <defect in one sentence>.
  Scenario: <input/state → result>.
  Reproduce: <the test or fixture line that should fail>.
Should fix (≤3)
Questions (≤3)
Untested changes (from step 2)
Candidate issues outside the diff (one line each)
Reviewed up to <HEAD_SHA>
Fixing these: follow section 5 of .claude/skills/review-pr/SKILL.md
```

Every Must fix carries a **Reproduce** line: the failing test someone
writes first when fixing it. If nothing survived, say so in one line. Whoever
owns the PR puts the `Reviewed up to` line into its description, on a line of
its own, once no Must fix is open. Don't
post to GitHub unless the maintainer asks; if they do, run the text through
`scripts/check-privacy.sh --text` first. Remove the scratch worktree.

## 5. When fixing findings (whoever fixes them)

Findings aren't verified separately; fixing them is the verification.

1. Write the test from the **Reproduce** line first and run it on the
   unchanged code.
2. It fails: the finding is real. Fix it and keep the test as the
   regression test.
3. It passes, or the scenario can't be built: it was a false positive.
   Note "not reproducible: <why>" in the PR and move on; don't fix it
   anyway.

Agreement between agents is not evidence; the failing test is.
