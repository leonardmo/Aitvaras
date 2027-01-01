# Core (Rust) rules

The core is the product (D5): everything an app shows or does goes through
it. `make core` runs what CI runs (fmt, clippy `-D warnings`, nextest,
cargo-deny).

## Layers

Dependencies point one way: `model` → `store`/`sync` → `policy` and the other
domain crates → `viewmodels` → `ffi` (and later `aitvarasd`). A lower crate
never depends on a higher one.

- **model:** plain types and traits (tools, capabilities, records). No I/O.
- **store:** SQLite through one writer thread; reads on a reader pool.
  Every side effect's activity entry, every approval card and every synced
  op lives here. Migrations are files in `migrations/`; never edit one that
  is on `main` (`make rules` checks it), add the next number instead.
- **policy:** every side effect passes `Engine::invoke` (D14). Decide by
  risk level and grants only, never by tool names or input text (#104).
- **review:** the Auto reviewer (D33). It judges one call against the
  user's own messages and fails closed: an error, a timeout or an answer
  that doesn't parse is a block. It never sees the agent's text or tool
  results, and the call goes in fenced as data (D19). Its prompt goes out
  as `TurnInput::literal` with every `@` made inert, and its run works in
  an empty folder: a review must never bring in a project file. Check
  changes to it with the live `aitvaras-chat` test `live_review`.
  Its `explain` says what a command does (D30), under the same rules, from
  the command and its folder alone. Nothing may decide by its answer. Check
  changes to it with the live test `live_explain`.
- **commands:** fixed warnings about the shell commands agents run (D30).
  Information only: the policy records them but never decides by them. Add
  a command to `tests/table.rs` with every rule you change. `is_read` is
  the exception: it sets a request's risk level in the chat bridge (D14),
  so a wrong "read" skips a card. Keep it an allow-list and add a
  `not_reads` case for every program or option you allow. It has its own
  strict splitter (`split.rs`), not the warnings' grammar, and
  `tests/shells.rs` runs what it accepts in the real bash and zsh.
- **ssh-keys:** the agents' own SSH keys (D48): certificates and the agent that
  holds the login key. `check` builds a certificate again and compares every
  byte, so a new field goes into `Draft` and nowhere else. The attacks are in
  `docs/features/areas.md`; each gets a test.
- **chat:** runs agent CLIs for chats. Every approval an agent asks for is
  a policy invocation (a card, a grant or a denial), never answered by the
  chat layer itself; the transcript is stored row by row and is the only
  record (chat.md, #95). Streaming text is live state, never stored.
- **viewmodels:** screen state for every app (D29). A screen is a
  subscription: `Reset` first, then patches, coalesced per frame. Long
  lists are windows. Screen types are plain records and enums with serde
  and, behind the `ffi` feature, UniFFI derives. A new screen needs a
  property test that a mirror built from its patches equals a fresh load.
- **ffi:** thin UniFFI objects over the view models. No logic here.

## Rules

- No blocking work on an app's thread: store reads run on the blocking
  pool, writes on the writer thread.
- Counted budgets over timing: assert rows read, patches and batches sent
  (`Core::metrics`) instead of durations.
- Tests wait on store changes or deliveries, never on fixed sleeps.
- Changing a screen type changes the protocol: update the insta snapshots
  in `aitvaras-viewmodels/tests/snapshots` on purpose, then regenerate the
  Swift bindings (`make bindings`) and commit both.
- A new setting goes into the settings registry, once that exists. First read
  `design/components/settings-and-empty-states.md`, "Rules for every
  setting".
- New dependencies must pass `cargo deny`. Don't widen `deny.toml`; add a
  named exception with its reason if a license needs one.
