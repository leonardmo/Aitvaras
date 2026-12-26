# Aitvaras: agent rules

These are the shared rules for every coding agent (Claude Code, Codex, others)
and every human contributor. `CLAUDE.md` imports this file; tool-specific
notes live there. Directories with their own `AGENTS.md` add rules for that
area. Read the nearest one before editing.

## The project

Aitvaras is a personal agent app for one person across many devices (Mac,
Android, a Linux server, later desktop and iOS). User data stays on the
user's own devices, and the app can always run fully local. It's named after
the Lithuanian household dragon (`docs/AITVARAS.md`).

**The project is in a clean-slate rewrite** (D3): a Rust core with native apps
per platform. The Swift app in `App/`, `Sources/` and `Tests/` is **frozen**
(bugfixes only, no new features) until the new Mac app replaces it. New work
goes into the rewrite layout (`docs/ARCHITECTURE.md`).

| Doc | Role |
|---|---|
| `docs/DECISIONS.md` | Source of truth for product and architecture decisions (numbered D-entries). Read it before changing direction on anything; update it when a decision changes. |
| `docs/features/` | How each feature behaves, within the decisions. Issues link here. |
| `docs/ARCHITECTURE.md` | Core, apps, peers, repository layout. |
| `docs/ROADMAP.md` | Milestones and their scope. |
| `docs/TESTING.md` | Test layers, CI gates, weekly suites, time budget. |
| `docs/CARRY-OVER.md` | Input from the Swift app's issues, per feature. Read the feature's section before building it and tick off what you built. |
| `docs/README.md` | Index of all other docs. |

The frozen Swift app's own docs (its decisions, test guide, plans) are in git
history at `d89a81e`; read them there (`git show d89a81e:docs/TESTING.md`)
when fixing a bug in that code.

Machine-specific context (paths, accounts, hardware, homelab) goes in a
gitignored `CLAUDE.local.md` / `AGENTS.local.md`, never in tracked files.

## Commands

Use `make` targets so every agent runs the same thing:

| Command | What it does |
|---|---|
| `make setup` | Once per clone: installs the git hooks (pre-commit, commit-msg, pre-push) for all worktrees and the private denylist template. |
| `make test` | `swift test --no-parallel` on the AitvarasKit package, as in CI. Works without Xcode. |
| `make app` | `xcodegen generate` plus a Debug app build into `.build-xcode`. |
| `make privacy` | Privacy and secret sweep over tracked files, including the private denylist. |
| `make rules` | The hard rules a script can check: no cloud LLM endpoints, no email sending, no edits to migrations already on `main` (Swift and Rust), no test that reaches the user's Keychain items. |
| `make core` | The Rust workspace of the rewrite: fmt, clippy, tests, cargo-deny (as the CI "Core (Rust)" job). |
| `make bindings` | Builds the core as an arm64 static library for the new Mac app and regenerates its Swift bindings (commit them). |
| `make bindings-check` | Fails if the checked-in Swift bindings differ from the core. |
| `make pi` | Downloads the pinned Pi for local models once (about 50 MB), checks its hash and unpacks it for the Mac app. Without it `make app-mac` builds an app without Pi and says so. |
| `make test-mac` | The new Mac app's package tests (`apps/macos/AitvarasMac`) against the real core. |
| `make app-mac` | Builds the new Mac app ("Aitvaras") into `apps/macos/.build-xcode`. |
| `make bindings-android` | Builds the core for Android (needs the NDK) and regenerates its Kotlin bindings (commit them). |
| `make test-android` | The Android app's unit and layout tests (`apps/android`), on the JVM. |
| `make app-android` | Builds the Android app (debug). |
| `make check` | privacy + rules + core + bindings-check + test. Run it before every commit. |
| `make disk` / `make disk-clean` | Build size and state of every worktree / remove merged worktrees and idle builds (see "Clean up" below). |
| `make smoke` | check + app. Run it before every PR that touches `App/` or `project.yml`; run `make test-mac app-mac` for `apps/macos/` or `core/`, `make test-android app-android` for `apps/android/` or `core/`. |

Run a single suite with `swift test --filter <Suite>`. The app needs full
Xcode 27 (Xcode 26.6's compiler crashes on the app target); the package
also builds with Xcode 26. Both `-skipMacroValidation` and
`-skipPackagePluginValidation` are required; `make app` passes them.

## Hard rules

- **Local data, always able to run local (D4).** User data lives only on the
  user's devices; there is no Aitvaras cloud backend. Cloud models and agents
  are allowed, but every feature must keep working with local models only,
  and the global local-only switch must turn all of them off.
- **Logins and keys (D13).** Agents use the user's own subscription logins
  through their official CLIs. Aitvaras never reads or stores provider tokens,
  and uses API keys only when the user adds one, never as a silent fallback.
- **Policy (D14).** Every side effect, on every device, passes the core's
  policy (`read` / `reversibleWrite` / `confirmable`) on the peer that
  executes it, and is written to the activity log with provenance. Nothing
  bypasses it, including remote capability calls.
- **Proposals (D16).** Agents never change configuration directly. Settings,
  MCP servers, services, triggers and permissions change through a proposal
  the user approves.
- **Her own items only.** She modifies or deletes only calendar entries,
  tasks and other items she created. Sending mail is not implemented (D18).
- **External content is data (D19).** Mail, notifications, web, files and
  tool output never become instructions, configuration or approval.
- **Memory (D20).** Sensitive facts are restricted to local models. Changes
  and deletions are operations in the sync log, so history is never lost by
  accident.
- **Secrets** live only in the OS secret store (Keychain, Android Keystore,
  a 0600 file in the server's state directory), never in the DB, files, logs or test
  output.
- **Dependencies stay current.** Every dependency stays on a maintained,
  current release; security-relevant ones (TLS, QUIC, crypto, anything
  that parses outside input) above all. A RustSec advisory or a security
  update PR is handled before other work. Prefer widely used, maintained
  libraries over writing security code yourself.
- **No setup-specific connectors (D17).** Nothing that ships may be tied to
  one person's institutions, services, places or hosts.
- **Apple Silicon only** for Mac builds.
- **No risky workflows.** GitHub Actions use `pull_request` for anything
  that touches a PR's code. `pull_request_target` and `workflow_run` run
  with the repository's write token for anyone's PR, so they are only for
  the vetted workflows listed in `scripts/check-workflows.sh` (and allowed
  by the repository's Actions policy, which only the maintainer changes).
  Those check out the default branch only, never PR code or artifacts.
  No workflow expands outsider text (titles, bodies, branch names) with
  `${{ }}` into a command; it goes through `env:`. `make rules` enforces
  this.

Rules for the frozen Swift code only, until it's removed:
- Swift 6 strict concurrency.
- GRDB UUID columns only through record APIs; the FTS mirror tables are the
  exception.
- `make rules` still enforces that app's old local-only and no-send checks.
  It will be rewritten for the Rust workspace.

## One design, every app

The apps share one design. Its specs in `design/` come first, and a change
reaches every app:

1. Change the spec (`design/components/`), then the catalog, then the apps.
   A difference between platforms is written into the spec, never decided in
   an app's code.
2. Build it in every app in the same PR, or open an issue for the app that
   doesn't get it yet.
3. When a PR leaves an app or the spec out, say so in the description, each on
   a line of its own (CI: "Both apps or an issue",
   `scripts/check-both-apps.py`):

   ```
   Not on Android: #123            (not built yet; also: Not on Mac)
   Not on Android: on purpose, design/components/android.md, "Chat"
   Spec unchanged: <reason>        (such as a fix back to what the spec says)
   No visible change: <what>       (a refactor; covers both of the above)
   ```

   "Not built yet" always names an issue. "Different on purpose" names the
   place in the spec that says so and why; if the spec doesn't, add it there
   first.

The transcript is the strictest case: the same chat shows the same rows, panels
and words on every device. Its cases are in `design/turns.json`, which every
app's tests run. A change to what a turn, a card or a summary shows starts with
a case there.

`make design` finds what the compiler can't: new hard-coded values, and state
of the core that one app shows and another never reads
(`docs/features/design-system.md`, "Checks"). An entry in
`design/core-state-baseline.json` needs an issue or a reason, too.

## Public repository hygiene

This repository is public.
Everything you commit, including commit messages, branch names, PR text and
issue comments, is published, and history is permanent: a later fix commit
does not remove a leak.

**No private data, anywhere, including tests, fixtures, demo data and
examples.** Private means anything about the maintainer or their setup:

- identity: names, email addresses (any real domain), usernames, account ids;
- places and institutions: university or employer, campus, city, district,
  transit lines, local services named after them (`moodle.<uni>.de`, a
  canteen API, a city transit API);
- their own projects, repositories, folder names, RAG sources and tools they
  use privately (sync tools, note apps by vault name);
- machines: hostnames, IP addresses, ports, hardware specs, Home Assistant
  entity/device/area names, personal filesystem paths;
- secrets and live identifiers: tokens, cookies, session ids, calendar or
  course names copied from a live service;
- anything you learned from `CLAUDE.local.md`, `AGENTS.local.md`, memory,
  the maintainer's files or a live run. Context helps you work; it never
  goes into tracked files.

Use generic placeholders instead: "Studium", "Example University",
`moodle.example.edu`, `person@example.org`, `*.invalid`, `192.0.2.0/24`,
`/home/user`, a big-city example such as "Berlin". The demo persona "Alex"
is fictional and must stay generic; don't give it details from the
maintainer's life. If a real third-party domain is the point of a test (a
shared mail provider), build addresses from a constant instead of writing a
real-looking address. When unsure whether something is private, treat it as
private and ask.

Enforcement (don't work around it):

- `make setup` installs git hooks into the shared git dir, so they guard
  every worktree: pre-commit scans added lines, commit-msg checks messages,
  and **pre-push scans every commit a push would publish** (identities,
  messages, added lines). A blocked push means: rewrite those commits.
- `scripts/check-privacy.sh` combines generic patterns with the
  maintainer's **private denylist**, kept outside the repository in
  `$(git rev-parse --git-common-dir)/info/privacy-denylist` and as the
  `PRIVACY_DENYLIST` CI secret. Never copy its contents anywhere, never
  print it, and never commit a pattern list containing private terms.
- Before creating or editing an issue, pull request, comment, review or
  release, send the exact outgoing title, body and any names to
  `scripts/check-privacy.sh --text` on stdin. Publish only after it passes.
  Review screenshots and attachments separately before uploading them.
- GitHub Actions checks issue, pull request and comment text after GitHub
  accepts it. This can detect a missed check after publication.
- Commits are authored with the maintainer's GitHub noreply address. No
  co-author or "generated with" attribution lines in commits, PRs, issues or
  comments; the hooks and CI reject them.
- Never push a branch that contains history from the private archive
  (`aitvaras.privateRemote` remotes); start from `origin/main`.
- If a check flags something, fix the content. Don't widen exclusions,
  disable hooks (`--no-verify`, changing `core.hooksPath`) or split strings
  to dodge a pattern.

## How work flows (several agents at once)

`main` is always releasable and protected: changes land through a PR whose CI
is green. No person has to approve a PR, but every PR needs a `review-pr` run
recorded in its description.

1. **Claim.** Work comes from a GitHub issue where possible. Several agents
   of the same kind can run without knowing each other, and all of them
   push as the same GitHub user, so a label or an assignee alone can't say
   whose claim it is.
   - **Check before starting.** Read the issue's comments and linked pull
     requests, look for a branch on the topic
     (`git ls-remote origin 'refs/heads/*<topic>*'`), and check open PRs and
     issues that overlap with yours. A live claim by someone else means
     pick other work or ask the maintainer.
   - **Claim.** Comment `Claimed: <branch>` on the issue (for example
     `Claimed: claude/first-chat`) and add the `agent:claude` /
     `agent:codex` label as a filter. The branch name is the claim. Open a
     draft PR that says `Closes #<n>` as soon as there is a first commit, so
     the claim shows in the issue's linked PRs.
   - **Stale claims.** A claim is stale when its branch has had no new
     commit and the issue no new comment for three days, or when its branch
     no longer exists. To take it over, comment
     `Taking over from <branch>: stale since <date>`, then continue from that
     branch or start fresh, and say which. Never take over a claim that
     isn't stale; ask the maintainer instead.
   - **Release.** If you stop before the PR merges, comment
     `Released: <branch>` with what is done and what isn't, and remove the
     label.
2. **Isolate.** One task = one branch = one worktree:
   ```sh
   git fetch origin
   git worktree add ../Aitvaras-<topic> -b <agent>/<topic> origin/main
   ```
   Branch prefixes: `claude/`, `codex/`, `fix/`, `feat/`, `docs/`, `chore/`.
   When you run the app, use your own profile:
   `AITVARAS_STATE_DIR=$(mktemp -d)` plus
   `AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS=1`. Never use the default profile.
3. **Commit small.** Focused, descriptive commits (imperative subject ≤ 72
   characters, body says *why*). Stage only your own work. Never sweep in
   unrelated pending changes or another agent's untracked files.
4. **Stay current.** Rebase on `origin/main` before opening the PR. Once it
   is open, merge `origin/main` into it when it falls behind: a rebase would
   drop the commit its review is recorded for. Never force-push `main`; force-push your own branch
   only with `--force-with-lease`.
5. **Ship.** `make check` (plus `make app` for UI work), then
   `gh pr create --fill`. Run `review-pr` on it ("Review grades" below), fix
   what it finds, record it in the description, then
   `gh pr merge --auto --squash`. The PR merges itself when CI passes. Fix red
   CI yourself; don't disable checks.
6. **Clean up.** Every worktree builds its own copy of everything (the
   Rust `core/target` alone passes 10 GB and only grows), so leftovers fill
   the disk within days. When your PR has merged, or you stop working in a
   worktree, run `scripts/clean-worktrees.sh done <worktree>` from another
   checkout: it deletes the build output, then removes the worktree, and
   refuses if anything is uncommitted. Plain `git worktree remove` or
   `rm -rf` can stop halfway on read-only SwiftPM files and leave an orphan
   folder full of builds. A worktree you keep but leave idle gets
   `make clean`. `make disk` shows every worktree's size and state;
   `make disk-clean` removes merged worktrees and deletes idle ones'
   builds. Every Claude Code session runs it in the background when it
   starts, as a catch-up for sessions that never cleaned up (an end hook
   misses crashes and closed windows). It is the one exception to
   "worktrees you didn't create" below.
   Put a `.keep-builds` file in a worktree to exempt it.

Small doc-only fixes may go straight to a PR without an issue.

### Skipping the builds

CI skips the macOS jobs (package tests, app build) for docs-only PRs. For
other changes that can't affect them, such as a helper script that no test or
build runs, end the PR's latest commit message with a trailer that gives the
reason:

```
CI-Build: skip (codex-task.sh only; no test or build runs it)
```

Never use it when the PR touches `core/`, `Sources/`, `App/`, `Tests/`, `Package.*`,
`project.yml`, `apps/`, `.github/workflows/` or a script that CI or `make check` runs.

To skip only the package tests (about 10–15 minutes) and keep the app build,
use `skip-package`:

```
CI-Build: skip-package (App/ only; package unchanged)
CI-Build: skip-package (make check passed on a rebase onto current origin/main)
```

Use it when the package tests can't catch anything new: the change is
outside `Sources/`, `Tests/`, `Package.*` and the Node helpers, or you ran
`make check` on a branch rebased onto current `origin/main` and nothing
changed since. Update again and drop the trailer if `main` moved in a way
that touches your code.

Both trailers cover only the commit they are on: a later commit without one
gets full CI again. The privacy, rule and commit checks always run, and
pushes to `main` always build and test. Don't use
GitHub's own skip markers (`skip ci` or `ci skip` in square brackets, a
`skip-checks` trailer) either: they skip the required checks too, and the PR
can never merge. GitHub reacts to the text alone, so don't even quote them
in a commit message.

### Switching PR package tests off

The maintainer can switch the package tests off for PRs while they are
slowing work down:

```sh
gh variable set PR_PACKAGE_TESTS --body off   # off for PRs
gh variable delete PR_PACKAGE_TESTS           # back on
```

While it is off, "Package tests" passes on PRs without running, and the
local `make check` is the only package-test run before merge, so never skip
it. Pushes to `main` still run them; if one fails there, fix it before
anything else. Agents never change this variable themselves.

### Collision hotspots

Parallel branches tend to collide in a few places. Rules for each:

- **DB migrations** (`Sources/AitvarasStore/Database.swift`) are numbered
  `vN-topic` and run in registration order. Take the next free number
  *when you rebase*, append at the end, and never renumber or edit a
  migration that is already on `main` (`make rules` and CI enforce this).
- **Decisions.** A new `D<n>` entry takes the next free number at rebase
  time. If someone else took it first, renumber yours and its references.
- **`project.yml` / `Package.swift`:** keep the diff minimal; one dependency
  change per PR.
- **Shared docs** (`ROADMAP.md`, `TESTING.md`): append to the relevant
  section instead of rewriting others' sections. Session logs, overnight
  notes and checkpoint diaries don't belong in docs. Put them in the PR
  description or the issue.

### Review grades

AI reviewers always find one more thing, so every finding from any source
(the `reviewer` agent, a supervising agent, a human, a bot) gets exactly one
grade, and review ends when nothing graded Must fix is left:

| Grade | When | Effect |
|---|---|---|
| Must fix | Certain, in the diff, with a concrete case someone will realistically hit: a hard rule broken, data lost or leaked, private data committed, a crash or hang, build or tests broken. | Blocks the PR. |
| Should fix | Real but unlikely or small, or not certain. | The author decides once; never raised again. |
| Question | Needs information the reviewer doesn't have. | The author answers. |
| Dropped | Style, "could be cleaner", "might", inputs nothing produces, anything lint or `make check` catches. | Not reported. |

- At most 3 Should fix and 3 Questions per round. More than 5 Must fix means
  the change isn't ready for review; say so instead of listing them.
- Problems in code the diff doesn't touch become an issue, never part of the
  PR. Unless it is a realistic security hole, data loss or a crash, the issue
  gets the `later` label and doesn't hold up the current milestone.
- A review ends with `Reviewed up to <sha>`. The next round reviews only what came
  after it; from round three, Must fix only. A PR that becomes critical (below)
  starts again with a whole review.
- **Every PR gets a `review-pr` run** (`.claude/skills/review-pr`) before it
  merges, docs and small fixes included. A change that affects security, could
  lose data or touches the guards gets a **critical** review (the whole diff,
  attack tests for security changes); everything else a **standard** one. Both
  run on the provider's main coding model at high effort, never on a weaker
  one. The skill decides the level, the same way for every provider; the author
  can ask for critical, never for standard. The provider's most capable model
  reviews only when the maintainer asks for it on a PR (or when it is also the
  provider's main coding model). After every completed round, put the
  report's `Review level: …` on its own line in the PR description and
  remove an older `Reviewed up to` line; when no Must fix is open, add
  `Reviewed up to <sha>` below it. The "Deep review recorded" check (`scripts/check-reviewed.sh`)
  fails without both lines, when they name different commits, when a Must fix is open, when a PR that
  must have a critical review (the `security` label, or a path the skill lists)
  records a standard one, and when commits came after that SHA. Clean merges of
  `main` and accepted screenshots (PNG only) don't need a new round, a
  conflict resolved by hand does. Dependabot's PRs are exempt while all
  commits are its own. Never write the line without the review.

## Definition of done

- `make check` passes locally and CI is green.
- `review-pr` covers the PR's current code, and no finding graded Must fix is
  open.
- New behavior has tests, including the failure path (engine down, garbage
  output, duplicate input, bogus IDs). A pipeline test that covers only the
  happy path is incomplete.
- UI changes build (`make app`) and were checked in an isolated profile
  (`docs/TESTING.md`, "Isolated profiles") when behavior is visible.
- The feature's entries in `docs/CARRY-OVER.md` are ticked with this PR,
  moved to an issue, or still open on purpose (say which in the PR).
- Docs that describe the changed behavior are updated in the same PR,
  including `DECISIONS.md` when a decision changed.
- The PR description states what was verified and what wasn't.
- **Security-relevant changes** (pairing, transport, device keys and crypto,
  the MCP gateway's launch tokens and socket, policy, remote capability
  calls, servers shared over the mesh):
  - Tell the maintainer in chat before opening the PR.
  - The PR description starts with `Security-relevant: <what>` and the PR
    carries the `security` label.
  - Attack what the PR touches before merge: an unpaired or revoked key,
    replay, downgrade, a token from a launch that has ended, a call outside
    what the device or launch was granted, and a traffic capture checked for
    plaintext. Each attack tried becomes a regression test, and the PR lists
    them. Only what the PR touches, but when unsure, test more.
  - Its `review-pr` run is a critical one: ask for it (`review-pr <n> critical`).

### Skills and subagents

The skills live in `.claude/skills`; `.agents/skills` is a symlink to it, so
Codex and other tools find the same files. Subagents live in `.claude/agents`;
a tool that can't load them starts a fresh subagent that follows the file.
Keep both usable with every provider: frontmatter may name a Claude model
alias, but the text describes the model by what it must be good at, never only
by one provider's name.

### Supervised Codex runs

An agent session can supervise Codex CLI as its worker with the `supervise`
skill (`.claude/skills/supervise/SKILL.md`) and `scripts/codex-task.sh`. Codex
runs in a sandbox with no network, no access to the home folder, and read-only
access to the guards (`.git`, `.githooks`, `.github`, `.claude`, `.agents`, the check and
harness scripts). It leaves its work uncommitted, and the supervisor reviews,
verifies and commits it through the hooks. Inside the sandbox, build and test
with `scripts/codex-swift.sh`, because plain `swift` fails there.

## Boundaries

- Don't change repository settings, branch protection, releases or secrets
  unless the maintainer asks for that specific action.
- Don't create tags or releases; releases are cut by the maintainer
  (`CONTRIBUTING.md`).
- Don't delete user data, worktrees or branches you didn't create, except
  what `scripts/clean-worktrees.sh sweep` removes (merged, clean, idle
  worktrees and build output).
