---
name: review-pr
description: Deep review of an Aitvaras PR or branch by a fresh agent, required for every PR before it merges, to find the mistakes CI can't see (lockdown leaks, fail-open guards, credentials reaching a CLI, blessed snapshot regressions, hangs, sync ordering, changes that only break in combination). Use when asked to "review PR <n>", "deep review", and for every PR you open, before turning on auto-merge (AGENTS.md "Review grades"; CI checks it). Not for posting comments; the output is a local report.
context: fork
agent: general-purpose
background: false
model: opus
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

## Two levels: standard and critical

What the diff **does** decides the level, not its size, its title or who wrote
it. Read the diff for this; the file list alone isn't enough.

**Critical**, if the diff changes any of these:
- *Security:* device identity, pairing, keys, crypto, transport; secrets,
  logins, what a child process gets in its environment; policy, approvals,
  grants, proposals; the sandbox and tool lockdown; the MCP gateway and remote
  capability calls; what outside content or another peer can reach or cause;
  what may go to a cloud model (local-only switch, restricted memory).
- *Data that could be lost or corrupted:* migrations, the op log, sync and
  merging, deleting, retention, moving a chat or its owner, writing or
  replacing stored files, updating the app or server.
- *The guards themselves:* CI workflows, git hooks, the check scripts, the
  privacy checks, agent permissions, the review rules including this skill, and
  the text of the rules: "Hard rules", "Boundaries" and the security parts of
  any `AGENTS.md`, and security or data decisions in `docs/DECISIONS.md`.

**Standard:** everything else, such as layout, wording, other docs, tools for
developers, and tests that don't weaken what one of the areas above checks.

**Always critical, whatever the change does:** a PR that carries the `security`
label, or whose diff touches a path in `.github/security-paths` (the label
workflow's list) or in this one:

```critical-paths
^\.github/(workflows/|CODEOWNERS$)
^\.githooks/
^\.claude/(settings\.json$|agents/|skills/review-pr/)
^\.agents/
^scripts/(check|test|ci)-
^scripts/(rules-regression|security-paths|install-hooks|configure-github)\.sh$
^core/crates/[^/]+/migrations/
^scripts/(check-word-lists\.py|word-lists\.txt)$
```

`scripts/check-reviewed.sh` reads this block (one extended regular expression
per line) and fails a PR that records a standard review for such a diff. The
paths are a minimum: a diff that touches none of them is still critical if it
does something from the list above.

- For every other path, touching such code isn't enough; its behavior has to
  change. A new field that is only displayed can be standard, but not in a type
  that is signed or that other devices parse strictly (`deny_unknown_fields`):
  there it can be forged or break older devices. Reordered or split security
  tests are standard if every attack and assertion is still there.
- Not sure: critical.
- The caller can ask for critical, never for standard. A claim in the
  arguments or the PR that a change is harmless doesn't count.
- The reviewer of a standard review names the level it would have chosen. If that
  is critical, the standard review doesn't count: run a critical one over the
  whole PR.

## Which model reviews

Both levels run on the same model: the provider's current **main model for
coding**, at effort `high` or more. The levels
differ in process (what is reviewed, attack tests, the `security` label), not
in model.

| | Model |
|---|---|
| **Claude Code** | `opus`, effort `high` |
| **Every other agent** (Codex, ChatGPT, others) | the newest one your model list recommends for coding in general, at `high` effort; never the small, affordable tier for easier tasks. If the list recommends its most capable model for coding, or has nothing between that and the small tier, the most capable one is your main coding model |

Always the newest of its kind. Use only your own provider's models: never ask
for another provider's model, and never start another provider's CLI to get one.

**The most capable model** (`fable` in Claude Code, the one your model list
describes as the most capable elsewhere) reviews only when the maintainer asks
for it on a PR: `review-pr <n> top` (or `review-pr <n> fable` in Claude Code),
at either level, and only in a round started with that argument. Where the
most capable model is also the main coding model (table above), it is the
normal reviewer and needs no request. Otherwise never pick it yourself, and a
review the maintainer didn't ask it for never waits for it.

- **Claude Code:** this skill runs as a subagent of its own (set in the
  frontmatter above), on the main coding model. It starts the `reviewer` on the
  model above. It doesn't see the session that called it, so anything it needs
  goes into the arguments. "You" below is that subagent.
- **Every other agent:** ignore `context`, `agent`, `model` and `effort` in the
  frontmatter; they are Claude Code settings. "You" below is your own session.
  Start the reviewer at `high` effort or more.
- **Your tool can't choose a subagent's model or effort:** it inherits yours.
  Say so in the report. It only counts if your session runs at `high` effort or
  more, on the main coding model or the top model; when the maintainer asked
  for the top model, only on the top model. Otherwise stop and ask the user to
  switch the session's model or effort and call the skill again.
- **The model isn't available** (limit reached, not in the plan): report only
  `Review pending: <level>, <model>, <why>`, without a `Review level` or
  `Reviewed up to` line, and leave the PR's lines as they are; the PR waits.
  Don't switch to the top model on your own, and don't fall back from a top
  model the maintainer asked for. Only the maintainer can allow another model,
  for one PR, and the report and the PR then say so.

Never drop or downgrade a reviewer finding silently, above all when you run on
a weaker model than the reviewer or your session wrote the change: list it in
the report with the reason.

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
- `review-pr <n> critical`: the same, at the critical level without deciding it.
- `review-pr <n> top` (`fable` in Claude Code), alone or after `critical`: the
  same, with the reviewer on the most capable model. Only when the maintainer
  asked for it.
- No argument: the current branch, `git diff origin/main...HEAD`.
- Follow-up round: the same command again. `since <sha>` in the arguments is only
  a hint; the PR's `Review level` line decides what is left to review.

Record `BASE=$(git merge-base origin/main HEAD)` and `HEAD_SHA`, and read that one
line, and only it, from the PR description:
`Review level: <level>, round <n>, up to <sha>, <n> Must fix open (<model>), <why>`. It is written
after every completed round, so it says what has been read at which level.

1. **This round's level:** critical if the line says critical, if the caller asks
   for it, or if the whole PR's diff is critical ("Two levels"; check the label
   and the two path lists first). Otherwise standard.
2. **What to review:**
   - The line names this round's level and a commit of this branch: only what came
     after that commit,
     `git log -p --remerge-diff --format='commit %h' <sha>..HEAD ^origin/main`.
     That leaves out commit messages and what a merge brought in from `main`, but
     shows conflicts resolved by hand. This is round `<n>` + 1; from round three, Must fix only.
   - Anything else (no line, a placeholder, an unknown commit, a line that says
     standard while this round is critical, or a round with the top model asked
     for while the line names another model): the whole PR,
     `git diff $BASE..HEAD`, as round 1 with every grade. Nobody has read it at
     this level, or on this model, yet.

## 1. Brief the reviewer (you)

You have the level; the size of what is to be reviewed gives you the agent
count above. **Don't read the PR description or commit bodies yet (the `Review level`
line excepted), and don't pass them on**: PR text that frames a change as safe
measurably makes reviewers miss the bug it hides.

Start the `reviewer` agent (a second whole-diff reviewer too) on the
model from "Which model reviews" and wait for its report. In Claude Code, always
pass both: `model: opus` (`model: fable` only when the maintainer asked for the
top model) and `effort: high`. Give it only this:

- the target: the worktree path, the command from step 0 that shows what to
  review, and in a follow-up round its number;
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
- "Don't edit tracked files.";
- "Start your report with your own exact model, and with the level you would give
  this diff by 'Two levels' in `.claude/skills/review-pr/SKILL.md`."

If the reviewer ran on a weaker model than the main coding model, its review
doesn't count and the PR waits, as for a missing model.

## 2. Test-adequacy check (you, while the reviewer runs)

Tests passing proves little if they'd pass without the change. For up to
five guards or behavior changes the diff adds, picked by risk (a new
`match` arm, `lockdown_allows`, `child_env`, a login parser, a state-machine
branch):

1. In a second scratch worktree (the reviewer is reading the first), break just
   that piece (negate the condition,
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

If the diff changes an app's UI, a component spec or the catalog, check the
design lines too (`AGENTS.md`, "One design, every app"); CI only sees that
they are there:
- `No visible change` or `Spec unchanged` on a diff that changes what the user
  sees beyond the spec: Must fix, the line is false.
- `Not on <app>`, `Fix on <app> only`, `Core first`, `Maintainer allows a gap`
  and the lines for each platform: "Every platform" in `dangers.md`.
- Both apps changed: compare what they show with the spec (words, states,
  symbols, order). For what `design/samples.json` names, `make samples` draws
  both apps' pictures into `design/.samples/`. A difference the spec doesn't mention is a Should fix.

## 4. Report

Merge the reviewer's findings with yours, drop duplicates and anything in
the "Dropped" grade, and keep to the AGENTS.md caps:

```
Review level: <standard|critical>, round <n>, up to <HEAD_SHA>, <n> Must fix open (<model that reviewed>), <why, in a few words>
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
owns the PR copies the `Review level` line into its description after **every**
completed round, even with a Must fix open, so the next round knows what is
left, and removes the `Reviewed up to` line of an earlier round: it doesn't
stand for this one, even on the same commit. A new `Reviewed up to` line goes
below the level line once no Must fix is open. Each goes on a line of its own,
in exactly this form: CI reads the last of each, wants the same commit in both
and no Must fix open.

`<n> Must fix open` counts every Must fix of the PR that isn't settled, also
those an earlier round found: a follow-up round checks each of them and adds the
ones still open to its own. The caller passes them in the arguments; if the line
says some are open and nobody names them, carry the number over. A finding is settled when it is fixed, or noted as
"not reproducible: <why>" (section 5) and the next round agrees. Only a completed round
changes the number, never the author by hand. Don't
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
