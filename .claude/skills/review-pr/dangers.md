# Aitvaras: where mistakes hide that the tests don't catch

Each area lists what to look for, why CI stays green anyway, and how to
confirm a suspicion. The reviewer reads all of it and the whole diff;
areas the diff doesn't touch still matter when a touched area meets them.
Paths are current as of the agent-adapter work; when an area moves into a new
crate (`aitvaras-policy`, `aitvaras-store`, `aitvaras-tools`, …), the same
questions apply there.

The common thread: **most hard rules are enforced by a few small guards that
fail open.** A test suite built from recorded happy paths rarely exercises
the case where a guard should say no. So for every guard a diff touches, ask
what happens with an input the guard has never seen.

## Combinations: changes that are fine alone and break together

Read this section for every PR. The areas below are a checklist, not a
way to split the review: most serious bugs need two of them. Pairs that
meet in this code today:

- **`one_shot` × policy.** `claude::arguments` is `if one_shot … else if
  Lockdown`; Codex turns the shell off for either. A change to one branch
  or a new policy variant decides what a background job may do. Check
  `one_shot` with `FullAccess` (Claude `bypassPermissions`, Codex
  `danger-full-access`): safe only while the tool list stays empty and the
  shell stays off.
- **Resume or fork × lockdown or policy.** Lockdown is fixed at launch,
  but a resumed or forked session carries its history. Resuming a session
  recorded under another policy, or forking into a locked-down chat, must
  get the new launch's flags, never the old session's.
- **Policy switch × pending request.** `set_policy` while an approval,
  plan or question is open: which policy answers it?
- **Interrupt or Stop × approval, result or crash.** An answer after Stop,
  an interrupt racing `result`, the CLI exiting with requests pending
  (`on_closed`).
- **Catch-up × slash commands or attachments** (#86): a catch-up must
  never wrap a command, and a command must never drop the catch-up.
- **Profile env × `INHERITED` × `locate`.** `locate` searches the parent's
  `PATH`, the child runs with the profile's. A profile that sets `PATH`,
  `HOME` or a config-dir variable changes which CLI and which home are
  really used, and so what the probe reported.
- **MCP server list × the gateway prefix.** A user server whose name makes
  its tools start with `mcp__aitvaras__` passes `lockdown_allows`.
- **Adapter change × re-recorded fixture × snapshot** in one PR: the test
  then proves only that the code matches itself (area C).
- **Capability table × chat layer.** A capability switched to "native"
  while the adapter's handling of that feature has a gap: the UI stops
  offering the generic fallback.
- **Sanitizer × new recorded fields.** A new scenario or CLI version adds
  frames the sanitizer has never seen (area C).

When the diff touches two items of one pair, check the pair explicitly.

## Every platform: Mac, Android and the server

Check this for every PR that changes what the user can see or do. CI only sees
that the lines are there ("Every platform"); whether they are true is yours.

- Look for the feature in each app's code and in a chat that runs on the
  server. If one lacks it, and no section of the spec gives a reason that
  holds, that is a **Must fix**, also when an issue exists or the description
  admits it.
- "On purpose": does the section really speak about this feature, and is it a
  property of the platform? "Not built yet" in other words is no reason. A
  reason that this PR adds is listed in the report, for the maintainer.
- A gap from before this rule (known in `design/core-state-baseline.json` or an
  issue) doesn't block a fix or a small improvement of what one app already
  has. A new part of the feature that widens the gap does.
- "Already on <app>: #n": did that PR build this feature there? CI accepts any
  merged PR that touched the app's code. Another feature's number is a Must fix.
- "Core first": the PR adds nothing the user sees in one app only, and says what
  both apps get next. Then the missing apps are no finding.
- "Maintainer allows a gap": quote the line in the report, so the maintainer
  sees it and can object.
- "No visible change" and "Fix on … only": does the diff bear them out?
- `Mac:`, `Android:` and `Server:` name what was tested. Compare them with the
  tests in the diff.

## General, never one program's case

Check this for every PR that adds a feature, a rule or a tool (AGENTS.md, hard
rules; D17). CI counts only lists of texts in the code.

- Ask of each new part: does it work for a program, service or system nobody
  thought of? One that helps only with a named product, or that decides by the
  name of a command, is a **Must fix**, however useful the case is.
- The same thing in other clothes: a list in a data file or a prompt, one
  split into short pieces or built from parts, a chain of `if name == …`, a tool
  or screen for one service, an area or permission for one program.
- Names spread over pairs (`("postgres", 1), …`), match arms with an answer each,
  or comparisons: the check doesn't count them.
- `scripts/word-lists.txt`: a new, bigger or renamed entry needs a true reason.
  "fixed:" means that a format, a protocol, the system or our own schema defines
  the list; "guard:" that it only closes something or asks more. Weakening the
  check itself is a Must fix.
- No finding: the agent CLIs, git and its hosts, SSH, protocols, formats, and
  examples in tests and docs.

## A. Tool lockdown and permission decisions

Files: `core/crates/aitvaras-agents/src/{claude,codex,agent}.rs`
(`arguments`, `lockdown_allows`, `control_request`, `answer`,
`approval_policy`, `sandbox_policy`, `sandbox_mode`, `set_policy`).

Lockdown is what lets an external agent power the Aitvaras chat
(`docs/features/agent-capabilities.md`). If it leaks, a prompt injection in
mail, web or a file (D19) gets a shell.

Look for:
- **A new `PermissionPolicy` variant, or a new `match` arm**, that maps to a
  more permissive CLI mode than intended. Check all four mappings together:
  Claude `--permission-mode`, Codex `approvalPolicy`, `sandboxPolicy`,
  `sandbox` mode. They must agree for every variant.
- **`one_shot` and `Lockdown` combined or changed:** `arguments` uses
  `if one_shot … else if Lockdown`, so a change to one branch can silently
  drop the other's flags.
- **Allowlist vs denylist.** Claude's lockdown is an allowlist
  (`lockdown_allows`: the gateway prefix `mcp__aitvaras__` plus `WebSearch`).
  Codex's is a denylist of three approval methods; any server request method
  not in that list reaches the user as a card instead of being declined.
  A new Codex request method, or a widened Claude allowlist (prefix match,
  `contains`, a second tool name), is a finding until shown safe.
- **Name spoofing:** anything that lets a non-gateway MCP server be named
  `aitvaras`, or a tool name built from user/agent input that starts with
  `mcp__aitvaras__`.
- **Answers that allow more than was asked:** `Allow` with `updatedInput`
  from somewhere other than the user; Codex `Permissions` allow with
  `scope` wider than `turn`; a `Deny` path that still returns `accept`.
- **`set_policy` mid-session** entering or leaving Lockdown (must stay
  refused; lockdown is fixed at launch).
- **Flags that a CLI ignores** (typo, wrong value, removed in a new CLI
  version). Replay tests compare frames to the recording, so a launch flag
  that never had an effect still passes.

Why tests miss it: fixtures record what the CLI did with the flags at
recording time; nothing replays a hostile request. `lockdown.rs` covers the
tool names that were recorded.

Confirm: write a unit test or a hand-written fixture line with the request
the guard should refuse (unknown tool, unknown method, spoofed prefix) and
check the frame the adapter sends back.

## B. Logins, keys and the child environment (D13)

Files: `launch.rs` (`INHERITED`, `child_env`, `locate`), `probe.rs`
(`claude_login`, `codex_login`, `run`), `transport.rs` (`env_clear`).

Look for:
- **A variable added to `INHERITED`** or a prefix rule (`LC_` is the only
  one). Anything that carries a key, token, endpoint, proxy or config path
  (`ANTHROPIC_*`, `OPENAI_*`, `*_API_KEY`, `*_BASE_URL`, `HTTP(S)_PROXY`,
  `CLAUDE_CODE_*`, `NODE_OPTIONS`, `DYLD_*`) must come only from the profile.
- **A `Command` without `.env_clear()`**, or a new spawn path that skips
  `child_env` (probes, recorders, helpers, `git`, `gh`).
- **Fail-open classification of login state.** `claude_login` maps an
  unknown `authMethod` to `Ready`; a new branch must not widen that, and a
  CLI that changes its wording must not turn an API-key login into `Ready`.
  Same for `codex_login` string matching.
- **Reading anything in a CLI home** other than through the CLI's own
  `--version` / login-status commands.
- **`locate` returning a relative or attacker-placed path** (a PATH entry
  that isn't absolute, the project folder, `cwd`).

Why tests miss it: probe tests use fake scripts with the outputs someone
thought of; the replay stub never looks at its environment.

Confirm: call `child_env` with a parent env holding `ANTHROPIC_API_KEY`,
`OPENAI_BASE_URL`, `HTTPS_PROXY` and check none survive; feed the login
parser an unexpected method string.

## C. Recorded fixtures and snapshots

Files: `core/crates/aitvaras-testkit/fixtures/**`, `**/snapshots/*.snap`,
`aitvaras-testkit/src/{sanitize,record,scenario}.rs`.

`make record-agents` runs with `INSTA_UPDATE=always`. **A re-record rewrites
every snapshot to whatever the adapter now does, so a regression arrives as
a green, reviewed-looking snapshot diff.**

Look for:
- **Snapshot changes the PR text doesn't explain.** Read every changed
  `.snap`: a lost event, a `TurnEnded` with a different outcome, a tool row
  that switched from denied to completed, a transcript row that vanished,
  a user input no longer bound to its echo. Each needs a reason.
- **Fixture and snapshot changed in the same PR as the adapter code.** Then
  the test proves only that the code matches itself. Ask which test would
  fail on the old code.
- **Hand-written fixtures** (`"source": "hand-written"`) that encode the
  adapter's assumption instead of a shape the CLI really produced.
- **Sanitizer gaps:** new keys in recorded frames that carry identity
  (`name`, `displayName`, `login`, `organization*`, `email` nested in a
  string, `account*`), absolute paths in a form the literal replacement
  misses (`~`, URL-encoded, Windows-style, `/private/var/...`, a path in a
  base64 blob), real session/request IDs that weren't mapped. The privacy
  check catches only the denylist and generic patterns.
- **Scenarios that stopped asserting** (a removed `expect`, a widened
  matcher, `problems()` no longer checked).

Confirm: `git diff origin/main...HEAD -- '*.snap'`, then copy the new
fixture and test into a scratch worktree of `origin/main` and run it there;
it should fail on the old code. If it passes, it doesn't test the change.

## D. Process, async and cancellation

Files: `transport.rs`, `link.rs`, `probe.rs`, `testkit/src/{replay,process}.rs`,
anything with `tokio::spawn`, `select!`, `timeout`, `Mutex`.

Look for:
- **Child processes that outlive their owner:** a spawn without
  `kill_on_drop(true)`, a `close` path that doesn't `wait()`, an early
  return between spawn and storing the handle.
- **Hangs:** `recv_line` / `next_event` awaited without a timeout where the
  CLI can stall; a control request that waits for a response the CLI never
  sends (`control(..., timeout)` must keep its timeout); a pending request
  that never resolves when the CLI exits (`on_closed` must fail every
  pending request and end the turn).
- **Cancel safety:** a `tokio::select!` over a future that isn't
  cancel-safe (partial line reads, a lock held across `.await`).
- **Locks held across `.await`** on the stdin/stdout/child mutexes, so
  `close` can deadlock against a blocked `recv_line`.
- **Unbounded growth:** buffers, pending-request maps, denied-call maps,
  event queues that are never drained per turn; `MAX_LINE_BYTES` bypassed.
- **State machine edges:** interrupt racing a result, an approval answered
  after Stop, a second `send` during a turn, duplicate `request_id`s, a
  resume after a crashed process. TESTING.md requires these failure paths.

Why tests miss it: replays run on tokio's paused clock with a perfectly
behaved stub; real CLIs stall, crash mid-line and answer out of order.

Confirm: the replay stub supports crash, exit and garbage endings; write the
ending that the suspicion needs.

## E. Sync and ordering (D8)

Files: `core/crates/aitvaras-sync/**`, later `aitvaras-store`, merge code.

Look for:
- **`Timestamp` field order or derived `Ord` changed** (the comment says
  don't). Any new field in a timestamp or operation that takes part in
  ordering.
- **Wall-clock reads that bypass `PhysicalClock`** (`SystemTime::now`,
  `Instant::now`) in core logic.
- **Drift and overflow:** `max_drift_ms` checks, counter rollover, a remote
  timestamp that is accepted and then advances the local clock into the
  future; `saturating_*` vs checked arithmetic hiding an error.
- **Non-determinism in merge:** iteration over `HashMap`/`HashSet`,
  floating point, locale-dependent sorting, anything where two peers could
  apply the same operations in a different order.
- **Deletes that destroy history** instead of writing a tombstone operation
  (D20: memory changes are operations in the sync log).

Confirm: extend the proptest in `tests/clock_properties.rs` with the
operation sequence in question.

## F. Policy, proposals and external content (D14, D16, D19, D20)

Applies as the policy, tools, memory and chat crates land.

Look for:
- **A side effect without a policy check on the executing peer**, or a
  remote call where the caller's approval is trusted.
- **A side effect missing from the activity log**, or logged without
  provenance.
- **Agents changing configuration directly** (settings, MCP servers,
  triggers, grants) instead of through a proposal.
- **External content flowing into instructions:** tool output, mail, web or
  file text concatenated into a system prompt, a slash command, a proposal
  that auto-applies, or an approval.
- **"Always allow" grants that aren't tied to the exact tool revision.**
- **Sensitive memory reachable by a cloud model**, or a cloud call that
  ignores the global local-only switch (D4).
- **Modifying or deleting items Aitvaras didn't create**; any mail send.

## S. Security: mesh, pairing, keys, gateway auth (D9, D14)

Applies as the mesh, pairing and gateway land. A gap here means remote
execution on every paired device, so treat it as the most severe area.
Check only what the diff touches, but when unsure, check more.

Look for:
- **Anything an unknown device gets before it proves a pinned key:** a
  banner, a version, an error that differs between "unknown key" and "bad
  packet", a response at all where the listener should stay silent (D9).
- **Key handling:** a revoked key still accepted (cached session, resumed
  connection), a key compared by prefix or by name, pairing accepted outside
  the user-opened window, a pairing secret reused or logged.
- **Downgrade and replay:** a fallback to a weaker protocol, cipher or an
  unauthenticated path when the strong one fails; a message or capability
  call that can be replayed.
- **Gateway launch tokens:** a token on a command line, in a log or a file;
  a token still valid after its launch ended; a token for one chat or
  project that reaches another's tools; a socket another user can open.
- **Remote and shared calls:** the executing peer trusting the caller's
  approval or grant instead of its own policy; a shared MCP server reachable
  by a device the D7 switch says "never" for.
- **Plaintext:** anything crossing devices outside the encrypted channel,
  including a fallback for "just discovery" or "just status".

Confirm: write the attack as a test (in-memory mesh or a real two-process
run) and check it fails on the change. Every attack tried stays as a
regression test (AGENTS.md, "Definition of done").

## G. Public repository hygiene

Everything in the PR is public forever (`AGENTS.md`). Beyond what
`make privacy` catches, read new docs, examples, fixtures, test names and
commit messages for the maintainer's places, institutions, machines and
projects. Delegate to the `privacy-auditor` agent when fixtures, docs or
screenshots changed.

## H. Docs and decisions drift

- The capability table in `docs/features/agent-capabilities.md` is
  generated; a code change that alters a capability without updating it
  fails `docs_table_matches_the_code`, but a **claim in the prose** (the
  lockdown "How" column, "verified live") can go stale silently.
- Behavior that contradicts a `docs/DECISIONS.md` entry without updating
  that entry.
- `docs/CARRY-OVER.md` entries ticked for things the diff doesn't build.
