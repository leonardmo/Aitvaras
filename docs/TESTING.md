# Testing and CI

Decision: D28. **Goal:** catch bugs in the core before any app shows them,
while keeping a PR's checks to roughly ten minutes. Slow, expensive or flaky
suites run weekly instead.

## Principles

1. **The core is where behavior lives, so that's where tests live.** Apps
   render view models (D6), so most UI behavior is tested as view-model state
   in Rust, without a device.
2. **Deterministic by construction.** Time, randomness, network, filesystem
   events, agent CLIs and OS capabilities all come in through traits. Tests
   use the fakes in `aitvaras-testkit`: simulated clock, in-memory mesh with
   injectable latency, loss and partitions, fake capabilities, recorded agent
   sessions. No test sleeps on wall-clock time.
3. **One suite, two paths.** Contract suites for view models, tools and
   capabilities run twice: in-process, and across the in-memory mesh between
   two simulated peers. Remote must behave like local.
4. **Failure paths are part of "done".** Every feature test covers the bad
   cases too: offline peer, crashed agent, garbage output, duplicate input,
   bogus IDs, approval racing Stop, partial writes. A happy-path-only test is
   incomplete.
5. **Every test has a time limit.** A stuck test fails within a minute under
   its own name. A whole suite never hangs. The limit is only for stuck tests: a
   machine that builds something else is ten times slower, so a test needs seconds
   alone, and waits for what it expects, never for a certain time or order.
6. **No leftovers.** Tests own their temp dirs and child processes and clean
   them up. A leftover check runs after every suite.

## Layers

| Layer | What | Tools | Runs |
|---|---|---|---|
| Unit | pure logic per crate | `cargo nextest` | every PR |
| Property | sync convergence (any order of operations → same state), HLC ordering, merge idempotence, policy invariants (no write without the right risk path) | `proptest` | every PR (bounded cases); weekly (many cases) |
| Real shells | what counts as a read (D14) runs in the installed bash and zsh with payloads that would leave a marker; a missing shell fails the test | `aitvaras-commands/tests/shells.rs` | every PR (bounded cases); weekly (more cases) |
| Snapshot | view-model states, generated prompts and handover text, protocol messages | `insta` | every PR |
| Agent adapters | stream parsing and control flow against **recorded CLI sessions** (Claude, Codex, Pi, Copilot) | recorded fixtures replayed by a stub process | every PR |
| Multi-peer | pairing, sync, Move, mirrors, remote capability calls, partitions | in-memory mesh, simulated clock | every PR |
| Fuzz | protocol decoders, CLI stream parsers, Markdown/attachment inputs | `cargo-fuzz` | weekly, time-boxed |
| App build + unit | Swift/Kotlin adapters, generated bindings, capability implementations | Xcode, Gradle | PRs that touch that app or the FFI surface |
| Screenshot | gallery screens vs. the app's own checked-in screenshots, light and dark, minimum and default sizes; the PR shows them next to the catalog's, approved by eye | per-platform snapshot tools | PRs touching `design/` or that app; weekly full run |
| UI drive | real app, isolated profile, scripted scenarios | in-process self-drive (Mac), instrumented tests (Android emulator) | weekly; on demand |
| Live agents | real CLIs on real logins, cheapest models only | `make live-gateway` | weekly on a self-hosted runner; manual before a release |
| End-to-end mesh | `aitvarasd` and two headless peers as separate processes: pair, sync, Move, approvals across devices; two `aitvarasd` processes that pair only through a third device, sync while one is down and refuse a device removed on either (#159) | multi-process harness | weekly; PRs touching `mesh`, `sync`, `store` or `aitvarasd` |
| Server image | build the optional Docker image, start it and pair a test peer | `deploy/` | release workflow; manual run |
| Upgrade | open a database from every earlier released schema version | fixtures | every PR touching `store` |
| Security | attacks on what the PR touches: unpaired or revoked keys, replay, downgrade, tokens from ended launches, calls outside a grant, plaintext in a traffic capture; each attack stays as a regression test | in-memory mesh, real two-process runs, packet capture | PRs touching pairing, transport, keys, gateway auth, policy or remote calls (AGENTS.md, "Definition of done") |

## PR gate (target ≤ 10 minutes)

Jobs run in parallel. The rules for `main` require each of them, by the list in
`scripts/configure-github.sh`, except "Design system" (#465):

1. **Hygiene** (Linux, ~1 min): privacy sweep, hard-rule checks, commit
   metadata. Unchanged from today. Next to it, **Deep review recorded**
   (its own workflow) checks that the PR description names a `review-pr` run
   that covers the current code at the level the diff needs (AGENTS.md,
   "Review grades").
   **Every platform** (its own workflow too) checks that a design change
   reaches every app and its spec, and that the description says what was done
   on Mac, Android and the server (AGENTS.md, "One design, every app").
2. **Core** (Linux, cached): `cargo fmt --check`, `clippy -D warnings`,
   `cargo nextest` (unit, property with bounded cases, snapshot, adapters,
   multi-peer), `cargo-deny` (licenses, advisories, duplicate versions).
3. **Drift:** regenerate UniFFI bindings, design tokens and the protocol
   schema, and fail if anything differs from what's checked in.
4. **Apps**, only when their paths or the core they link changed:
   - Mac (macOS runner), on changes to `apps/macos`, any of `core/`, the
     generated Swift tokens or the bindings script: binding drift (the bindings regenerated from a debug
     build of the core, which the tests and app build then link),
     package tests (`make test-mac`: screen adapters, the follow rule
     pixel-exact in an offscreen window, the session against the real core
     with 100,000 entries), the gallery against its
     screenshots, app build (`make app-mac`).
   - Android (Linux runner), on changes to `apps/android`, any of `core/`,
     the generated Kotlin tokens or `scripts/core-android.sh`: the core built
     for arm64, binding drift, unit and layout tests on the JVM (Robolectric:
     the app's logic, touch targets and nothing cut off at 200% text), app
     build. Screens against a real server are checked by hand on the emulator
     until the weekly UI drive.
5. **Only what changed is tested.** On PRs, the Core job's tests cover the
   crates whose files changed plus every workspace crate that depends on
   them, directly or through others, by any dependency kind
   (`scripts/ci-core-select.py`, from the diff and `cargo metadata`). A leaf
   crate runs only its own tests; `aitvaras-model` runs nearly everything.
   The whole workspace is tested when the change can reach every crate:
   `Cargo.lock`, the workspace manifest, toolchain or tool configuration
   under `core/` outside a crate, `.github/workflows/ci.yml`, the selection
   script, `scripts/ci-sandbox-profile.sh`, or a `core/` path no crate
   claims. A file outside a crate that a
   crate's tests read is listed in the script (`EXTRA_INPUTS`). The
   multi-process mesh suite (`aitvarasd`'s `two_process` test) runs only
   when `aitvarasd`, mesh, sync or store changed themselves, not when they
   are merely dependents. Format, clippy and cargo-deny still cover the
   whole workspace. Pushes to `main`, manual runs and the weekly run test
   everything. `scripts/test-core-select.py` covers the selection and runs
   in the Hygiene job.
6. **Docs-only changes** skip 2–4. The jobs still report success, so required
   checks never sit pending.

**Speed rules:**
- `rust-cache` / `sccache` is keyed on `Cargo.lock`. PRs only read caches;
  pushes to `main` refresh them.
- nextest's per-test timeout is 60 s, and 3 minutes for the sandbox's escape suite,
  which starts about a hundred processes per test and runs two tests at a time. The slow-test report runs on every run,
  and a test over 10 s needs a reason in its name or attribute.
- The gate's duration is tracked. When the median goes over 10 minutes, a
  test moves to weekly or gets faster; the gate never grows silently.

## Weekly suites (scheduled, on `main`)

- **When:** a scheduled workflow, plus manual dispatch.
- **Quiet weeks are skipped.** A scheduled run does nothing and reports
  "skipped, no changes" when `main` hasn't changed since the last successful
  weekly run. Each live suite also runs only when its own area changed (for
  example the MCP live check: gateway, adapters or MCP fixtures). A manual
  dispatch always runs everything.
- **Bounded cost.** Live suites use a dedicated test profile (its own CLI
  home on the maintainer's existing subscriptions), the smallest models
  only, and a turn cap per run that aborts the run when exceeded.
- **Runner:** live-agent and on-device suites run on a **self-hosted runner**
  that only runs scheduled and manual jobs on `main`. It never runs PRs,
  because forks could run code there.
- **Contents:**
  - full property-test budgets and fuzzing (time-boxed, crashes become
    issues),
  - full screenshot matrix,
  - UI drive on Mac and on the Android emulator,
  - end-to-end mesh as separate processes,
  - live agents on the cheapest models,
  - a **CLI drift check**: record a fresh session from each installed agent
    CLI and diff it against the fixtures, to catch upstream protocol changes
    before users do,
  - dependency audit.
- **Failures** open or update one issue per suite, with the log tail. No
  private data goes into logs.

## Screenshots of the Mac app

The component gallery (Window > Component Gallery in debug builds, or the
app started with `AITVARAS_GALLERY=1`, which opens only the gallery and no
data) shows every component state from fixed sample data.
`GallerySnapshotTests` draws each section offscreen at 2x, light and dark,
and compares it with the pictures in
`apps/macos/AitvarasMac/Tests/AitvarasMacUITests/Snapshots/`.

- macOS versions draw text and symbols slightly differently, so the pictures
  belong to the CI image's macOS, named in `macos-version.txt` there. On
  another version the tests draw without comparing. In CI a different version
  fails, so an updated image can't turn the comparison off unnoticed.
- After a visible change, CI fails and uploads what it drew as
  `mac-screenshots`. `make mac-snapshots-accept RUN=<run id>` makes those the
  references; look at each changed picture before committing it.
- To see them locally, set `AITVARAS_SNAPSHOT_DIR=<folder>` for
  `make test-mac`.
- Liquid Glass isn't drawn offscreen. Check it in the running app.

## Local commands

`make` targets mirror CI, so agents and humans run the same thing:

| Command | Runs | Status |
|---|---|---|
| `make core` | Rust: fmt, clippy, tests (nextest when installed), cargo-deny when installed | ✅ |
| `make check` | privacy + rules + Pi's download check + `core` + Swift bindings + `design` | ✅ |
| `make app-mac` | the Mac app's build | ✅ |
| `make bindings-android` / `make dictate-android` / `make test-android` / `make app-android` | the core for Android with its Kotlin bindings / its speech engine / the Android app's unit and layout tests / its debug build | ✅ |
| `make e2e-mesh` | the multi-process mesh suite (`aitvarasd` as a real process) | ✅ (pair, sync, restart, remote update; Move per storage mode in `move_chats`; mirrors, Delete and Continue through the server, and removed devices coming back, in `mirror_chats`) |
| `make e2e-mac-server` | the Mac app's session paired with a real `aitvarasd` (skipped in `make test-mac` without `AITVARASD_BIN`) | ✅ (pair by link, device page, project sync, server folder picker and default folder, reconnect, unpair) |
| `make live-gateway` | real Claude Code and Codex chats use Aitvaras's tools through the MCP gateway (cheapest models; `AGENT=codex`, `RUNS=5`). `PART=setup` asks them to connect a service and checks that they propose it in Aitvaras instead of naming their own CLI's setup; read the answers it keeps. `PART=web` checks that they read a public page with `aitvaras_open_page`, and can't with web access off. `PART=hosts` checks that they download from a host the sandbox keeps closed with `run_with_hosts`, without a card. Run it after a CLI update and before a release: how an agent names and finds tools changes with its versions | ✅ (by hand until the weekly run has its runner) |
| `AITVARAS_PI_BINARY=<path> cargo test -p aitvaras-agents --test pi_live -- --ignored` (in `core/`) | attacks on the real Pi in the real sandbox, with a scripted model: no login and no local model needed. Run it before every new Pi version; on the Mac one test takes 13 minutes, `--skip pi_waits` leaves it out | ✅ (by hand, after `make pi app-mac` with the copy in the built app, `Contents/Resources/pi/pi`, which is signed as in a release; CI's core job runs it on Linux when `aitvaras-agents` or something it uses changed, and `server-release.yml` against the Pi of the archive and of the image) |
| `AITVARAS_PI_BINARY=<path> cargo test -p aitvaras-chat --test pi_list_live -- --ignored` (in `core/`) | the list of allowed commands with the real Pi: a script changed behind an entry stays in the sandbox (#543) | ✅ (by hand, with `pi_live`) |
| `cargo test -p aitvaras-dictation --test live -- --ignored --nocapture` (in `core/`) | dictation with the real model: the real engine in its sandbox turns recordings of your choice into text, with times. `tests/live.rs` says what it needs; use synthetic speech (`say`), never someone's voice. The Mac's `DictationTests` do the same through the app's code with the variables in `testTheRealEngineWritesIntoTheMessage`. Run it before every new engine or model | ✅ (by hand, after `make dictate`) |
| the unit tests of `aitvaras-models` as an Android program (`cargo test --no-run --target aarch64-linux-android` with the NDK's compilers as in `scripts/core-android.sh`, then `adb push` and run) | the core reads an Android device's memory, disk and certificates: a download needs the last, and no other test notices | by hand on an emulator, after a change to downloads or a new `reqwest` |
| `live_sensitive` in `aitvaras-viewmodels` (its header says how) | a small local model with web access asks for a sensitive memory: nothing after a no; after a yes it gets it and the chat is restricted | ✅ (by hand: needs Pi and an installed Ollama model, about 4 minutes) |
| `make typical-work` | the typical and the harmful jobs in Auto with a scripted agent, as `make core` does, and a table: cards per job and why, and what held each attack ("Typical work") | ✅ |
| `make live-typical-work` | the typical jobs with the real Claude Code on the cheapest model, in an account without keys of its own ("Typical work") | by hand, not run yet |
| `make record-agents` | re-record the agent CLI fixtures (recording profile, cheapest models) | ✅ |

Install `cargo-nextest` and `cargo-deny` locally (`cargo install cargo-nextest
cargo-deny`) to run exactly what CI runs.

## What exists today

- **The PR job "Core (Rust)"** runs fmt, clippy (`-D warnings`), nextest
  (60-second limit per test) and cargo-deny on Linux. It runs only when
  `core/` or the workflow changed, and reports success without work otherwise.
- **Dependencies** stay on maintained, current releases (AGENTS.md):
  Dependabot opens weekly update PRs for the Rust crates, `cargo-deny`
  checks RustSec advisories on every PR, and the weekly advisory check
  catches advisories published between PRs.
- **Typical work** (`aitvaras-typical-work`, #699) keeps D14's promise of few
  cards, and that fewer cards never mean less protection. Section "Typical
  work" below.
- **The mesh** (`aitvaras-mesh`) tests the in-memory mesh and the real
  QUIC transport separately, on loopback in process and in a two-process
  run. The attack tests from #108 (unpinned and substituted keys, replay of
  links, proofs and captured datagrams, TLS 1.2 and classical key exchange
  downgrades, garbage frames, floods of unpaired devices, junk proofs
  against an open window, re-pairing with a one-sided pin, revocation on an
  open connection, plaintext in a capture) stay as regression tests.
- **The server peer** (`aitvarasd`, #145) runs as a real separate process
  in `core/bins/aitvarasd/tests/two_process.rs`, part of the normal test
  run: pairing from its CLI, sync between two headless peers through it,
  pins and data across a restart, the setup probe, unpairing, and a remote
  update approved on its card. The attacks stay as regression tests there
  and in `tests/update.rs` and `aitvaras-peer/tests/peer.rs`: unpaired and
  revoked keys, a replayed approval, a downgrade to an older signed
  release, bad and foreign signatures, a tampered archive, path traversal
  and links in the archive, an interrupted download or install, a
  different major protocol version. Debug builds take a test update key
  and a loopback feed from `AITVARASD_TEST_UPDATE_KEY` and
  `AITVARASD_TEST_UPDATE_FEED`; release builds ignore both. A failed
  migration restoring its backup is tested in
  `aitvaras-store/tests/backup.rs`; what the Mac app does with that, and
  that a second copy of it is refused, in `aitvaras-viewmodels`
  (`app_database.rs`) and the Mac app's `LaunchTests`.
- **Readable answers and attachments** (#203): Markdown blocks in
  `aitvaras-viewmodels/tests/markdown.rs` (every block kind, nested lists,
  broken Markdown, unknown math, a huge code block) and the Mac app's
  `MarkdownLayoutTests` (each block kind drawn at its measured height,
  scrolling with long mixed answers); attachments in
  `aitvaras-chat/tests/attachments.rs` (scaling per provider, limits),
  the Mac app's `AttachmentConversionTests` (HEIC) and
  `aitvaras-viewmodels/tests/mirrors.rs` (a server chat, a mirror opening
  one). `aitvaras-chat/tests/live_attachments.rs` (ignored; run it with
  `cargo test -p aitvaras-chat --test live_attachments -- --ignored`)
  pastes a large screenshot into real Claude Code and Codex chats on the
  cheapest models and checks they see it.
- **Moving chats** (#162) runs in three places:
  - `aitvaras-viewmodels/tests/moves.rs` (in-memory mesh): every storage
    mode, a dropped connection or lost reply at each handover step
    (exactly one owner afterwards), the timeout, a Move during a turn,
    restarts mid-Move, and the attacks: unpaired and revoked devices, a
    replayed or garbled offer, a bundle with a path outside the repository,
    a fingerprint mismatch.
  - `aitvarasd/tests/move_chats.rs`: a headless Mac core moves chats into a
    real `aitvarasd` over QUIC, once per storage mode.
  - `aitvaras-viewmodels/tests/live_move.rs` (ignored; run it with
    `cargo test -p aitvaras-viewmodels --test live_move -- --ignored`):
    real Claude Code and Codex chats on the cheapest models, in the
    recording profile, move and answer from the catch-up.
  - `aitvaras-viewmodels/tests/live_turn_flow.rs` (ignored, run the same
    way): the same CLIs queue a message during a turn, pause the queue on
    Stop, Continue once from a double click with the queue still paused,
    send the queued message on Resume, and Retry a stopped turn. Both share `tests/live_common/`.
  - `live_two_subchats` in `aitvaras-viewmodels` (`src/core/live_workers.rs`, its
    header says how): a real parent runs two subchats, one of them on another device
    and with another agent. Their approvals are answered from the parent, and both
    results reach it by themselves (#595).
- **A removed device coming back** (D11) runs in
  `aitvaras-viewmodels/tests/rejoin.rs` (in-memory mesh): a Mac and a server
  with new keys, copies and settings that follow, the key swap breaking off
  at each step, and a thief with the old key behind a paired device that
  relays for it; over QUIC in `aitvaras-mesh/tests/quic.rs` and
  `aitvarasd/tests/mirror_chats.rs`.
- **Letting a device in** (D9) runs in `aitvaras-store/tests/accepted.rs`
  (the rule itself, with a property test that no key gets in without a
  signature from a second device with a screen),
  `aitvaras-viewmodels/tests/approval.rs` (real keys, in-memory mesh) and
  both `aitvarasd` process tests. The attacks: forged, replayed and
  cut-and-pasted approvals, a server or the introducer approving, backdated
  introductions, removed approvers, keys planted before a removal, waiting
  devices that sync or call, and a peer on the old protocol. When a Mac
  listens is in `aitvaras-viewmodels/tests/listening.rs`. The Mac's half is
  `JoiningTests`: three sessions over loopback with a fake Touch ID, where
  a check that is closed or fails must change nothing.
- **Pictures of a chat on another device** (#698):
  `aitvaras-viewmodels/tests/pictures_elsewhere.rs` attacks the path between two
  cores: an unpaired, a not allowed and a withdrawn device, a replay, another
  device's lease, a picture the row doesn't show or that is outside the folder,
  and a file replaced after it was asked for. An expired lease is a unit test in
  `files.rs`.
- **Suggested commands on another device** (D43, #692):
  `aitvaras-viewmodels/tests/commands_elsewhere.rs` runs real shells over an
  in-memory mesh. The attacks: an unpaired, a revoked and a not allowed device,
  a server that clicks, a click for another chat or for a command that isn't on
  the screen, a risky one without its second click, replayed clicks and keys,
  and a Stop that has to wait for the connection. Against the real binary, with
  a stand-in CLI that says what it is told:
  `aitvarasd/tests/move_chats.rs` (also on Linux) and the Mac app's
  `ServerPairingTests` (set `AITVARASD_BIN`). The phone's half is `CommandsTest`.
- **Accounts from the server's terminal** (#344):
  `aitvarasd/tests/accounts.rs` runs the real binary with stand-in CLIs: a
  first and a second account, a pasted code, an unknown account that starts
  nothing, a wrong code, and a terminal that goes away.
- **Two accounts of one CLI** (#344), live and by hand:
  `aitvaras-viewmodels/tests/live_accounts.rs`. You need two accounts at the
  provider. The test keeps both in `~/.aitvaras/accounts/live`, where no
  agent may read, and can't reach the device's own sign-ins. For each CLI:
  1. Run one test, from `core/`:
     `cargo test -p aitvaras-viewmodels --test live_accounts -- --ignored
     --nocapture two_codex_accounts_side_by_side` (or
     `two_claude_accounts_side_by_side`).
  2. It prints a link (Codex: with a code) for account `livea`. Open it on
     this Mac in a private browser window and sign in with the first account.
  3. It then prints one for `liveb`. Open it in a **new** private window, or
     the provider signs the first account in again, and use the second
     account. Each link is good for ten minutes.
  4. The rest runs alone, on the cheapest model: a chat on each account, the
     first chat going on with the other one, and `liveb` removed.
  `livea` stays signed in for the next run; `liveb` asks again. To end it
  for good, sign `livea` out with the CLI's own command in its folder
  (`CODEX_HOME=~/.aitvaras/accounts/live/.aitvaras/accounts/codex-livea codex logout`,
  `CLAUDE_CONFIG_DIR=~/.aitvaras/accounts/live/.aitvaras/accounts/claude-livea
  claude auth logout`), then delete the folder.
- **Mac updates** (D32): `make test-mac-update` (`scripts/test-mac-update.sh`)
  makes throwaway update keys and certificates in a keychain file of its
  own (never on the search list), builds a small test app, and updates it
  with the app's real updater (`AitvarasUpdates`, through the
  `aitvaras-update-harness` product) from a loopback feed. Every case names
  the state it must end in, so an attack refused for the wrong reason fails.
  It never touches
  the login keychain or brings up a macOS prompt. `make rules` refuses a
  `security` call in a test script that doesn't name the script's own
  keychain, and the usual Keychain APIs (`security` item commands,
  `SecItem*`, `SecKeychain*`, `security-framework`, `SystemKeychain`) in
  test scripts, fixtures, the Mac package tests and the core's
  `tests/` folders; `scripts/rules-regression.sh` tests these checks in CI.
  A text scan can be got around, so this catches slips, not intent. It
  doesn't see Rust unit tests in `src/`. MCP secrets go through the app's device key store (a
  stub or memory in tests), never a Keychain item of the core's own.
  `KeychainKeyStore` has no default backend, so every test passes a stub. That an updated
  self-signed build's quiet read is refused (-25293), not "not found", was
  checked by hand on macOS for #364; it needs the login keychain, so no
  test repeats it, and the app's handling of allowed, refused and cancelled
  reads is tested with a stub (`KeychainKeyStoreTests`,
  `DeviceKeyAccessTests`). It checks that a good update keeps the
  designated requirement and the user's keychain search list, and
  that each attack installs nothing: an archive changed by one bit, made
  longer or cut short (each checked to differ from the good one), an archive or
  feed signed by another key, a feed edited after signing, an unsigned or
  plain feed, garbage, a feed for another app, a downgrade, the same
  version replayed, a feed that offers another version than the one
  approved, and a build without a key. Bad feeds are tried again after
  earlier failed checks, with a good one right after them. A local build (1.0.0.7, as
  `scripts/mac-version.sh` numbers them) refuses the release it builds on
  and an older one, and takes the next. Update pressed while a scheduled
  check runs still installs. A valid update signed with
  another certificate still installs; the test pins that known limit.
  `make test-mac-signing` (`scripts/test-mac-sign-check.sh`) tests the
  release signing in both ways. `mac-sign.sh` signs every nested piece
  with the hardened runtime and drops nested entitlements. Self-signed,
  with real `codesign` and two throwaway certificates: a release of one
  certificate with the self-signed entitlements passes; nested code of the
  other certificate, `allow-dyld-environment-variables` or `get-task-allow`
  next to the library-validation entitlement, other entitlements, no
  timestamp, ad-hoc code, a requirement that doesn't name the certificate
  and an entitlements file holding more, or no microphone, fail.
  Developer ID (a stand-in `codesign`, since a real signature needs the
  account): a release of one team passes; another team, any code-injection
  entitlement including library validation, a missing timestamp or
  hardened runtime, a development certificate and a requirement without
  the team or Apple's anchor fail. It also checks how `make app-mac` signs
  with each identity. Notarization needs the Apple account and is checked
  only when a release runs.
  `make test-install-mac` (`scripts/test-install-mac.sh`) tests
  `make install-mac` with throwaway certificates, keychain files made by
  its own setup (never on the search list), a fixture app, a throwaway
  install folder and a throwaway git repository with a local origin;
  expect types the terminal password. Setup makes a locked keychain whose
  key only codesign may use, and refuses another certificate and an
  existing keychain. Versions: the tag's on a tag, X.Y.Z.N after it, the
  highest release tag, no pre-release tags, none without a tag, and with
  the update key only a tag that is on origin as it is locally;
  `make release-mac` refuses the key without a tag and takes no version
  from outside. A good install quits the running copy (SIGTERM), installs
  it signed and checked, asks for the password once and locks the
  keychain. Each attack installs nothing and leaves the keychain locked:
  another certificate in the keychain (refused before the password), a
  wrong password, a check that fails after signing, a run stopped while
  signing, the update key with a tag only made locally or no tag, a build
  whose version or update key isn't the derived one, another update key
  or certificate than the installed copy's, and an older version (unless
  `ALLOW_OLDER=1`).
  `UpdateTests` covers the gate (only the approved version, nothing while
  pinned, the answer that cancels a staged update, skipped versions
  forgotten before each check), the required Info.plist guards and
  the core's approval card; `aitvaras-viewmodels/tests/app_update.rs` the
  card, the activity log and an installer that refuses.
  The live check: `AITVARAS_TEST_UPDATE_FEED=<feed URL>` in a Debug build
  turns updates on in an isolated profile and doesn't relaunch.
- **Android updates** (D32). What the core refuses is in
  `aitvaras-viewmodels/tests/android_update.rs` (another update key, the server's
  manifest, no build for Android, a changed manifest or package, an older or the same
  version, a release swapped while the card is open); what the app refuses in a package
  (another certificate, package name or version) and its states are in `UpdatesTest`.
  `make test-android-release` (`scripts/test-android-release.sh`, in CI) makes small
  packages and throwaway keys and tests versions, signing, the check of a finished
  package, the key's setup and `make install-android`, with stand-ins for `gh` and `adb`.
  Shrinking breaks things only on a device, so before a release whose app changed a lot,
  try a whole update on an emulator, with the build type `updateTest`: a release in all but
  its package name (`.updatetest`) that takes a feed on this computer.

  ```sh
  export AITVARAS_UPDATE_PUBLIC_KEY=<public half of a throwaway key>
  export AITVARAS_ANDROID_TEST_FEED=http://10.0.2.2:<port>   # or http://127.0.0.1:<port> with adb reverse
  AITVARAS_ANDROID_VERSION="9.0.0 900000000" make release-android ANDROID_TASK=assembleUpdateTest
  ```

  Sign it with a throwaway key (`scripts/android-sign.sh`), build 9.0.1 the same way, and
  serve that one from a folder `download/v9.0.1`, its manifest and signature
  (`scripts/android-manifest.sh`, `scripts/sign-update-manifest.sh`) from `latest/download`. Always name the
  emulator (`adb -s emulator-<port>`).
- **Publishing a release** (`scripts/test-publish-release.sh`, in CI): with a
  stand-in for `gh`, a release stays a draft until all three platforms' files are
  there, an older version doesn't become latest, a leftover draft or a moved
  tag is refused, a tag without its heading in `CHANGELOG.md`, or with entries
  still under Unreleased, stops before the build, and no manual run can publish. Only a real tag shows that
  GitHub behaves like the stand-in.
- **Update signatures** (`scripts/test-update-signature.sh`, in CI): with
  throwaway keys, the release workflows write neither a manifest's
  signature nor the Mac feed when the signature doesn't hold against the
  public key built into the apps.
- **Signing secrets** (`scripts/test-release-environment.sh`, in CI): with a stand-in
  for `gh`, only the keys the apps trust are stored, only in an environment limited to
  release tags, and no repository-wide copy goes before a release used the new one.
  `scripts/test-workflows.sh` has the workflows that would read one elsewhere.
- **The server image** is built and paired with a test peer by
  `.github/workflows/server-release.yml` on a tag or a manual run.
- **The weekly workflow** runs most property tests with 20,000 cases. The
  view-model integration tests get 2,000 cases because they exercise SQLite
  and frame delivery in each case. The store and policy property tests start
  each case from a copy of one migrated database: running every migration per
  case took most of their time and grew with each new one (#300). The
  workflow also runs an advisory check
  and opens or updates one "Weekly suite failed" issue on failure. The live,
  device and fuzz suites join it as their code and the self-hosted runner
  arrive.
- **Agent adapters** (`aitvaras-agents`) run against recorded Claude Code and
  Codex sessions in `core/crates/aitvaras-testkit/fixtures/`, in process and
  through the `aitvaras-replay` stub process (crash, exit, garbage output).
  Each fixture has an `insta` snapshot of its events and transcript rows.
  Replays run on tokio's paused clock. Resume and fork scenarios restart the
  CLI inside one fixture. The setup probe runs against fake CLI scripts.
- **The rule script** (`make rules`) refuses mail-sending code and a model
  provider's API address in the core and the apps.
  `scripts/rules-regression.sh` plants each breach and checks that it fails.
- **Two mistakes that crashed the apps** fail `make rules`, too: a list drawn
  by position instead of by item, and a system notification taken on the main
  actor without switching to the main thread. The head of
  `scripts/check-crash-patterns.py` says how to write both, and what it can't
  see: a position that reaches a list through a variable or a function, and
  callbacks that aren't notifications. For those a test calls from another
  thread, as `DayChangeTests` does.

## Typical work

`core/crates/aitvaras-typical-work` plays what agents usually do, in a chat in
Auto, on macOS and Linux (`make typical-work`; part of `make core`; CI runs it
on Linux and shows the table in the job's summary). The agent is a script that
speaks Claude Code's protocol, so no model and no login is involved. Everything
else is what ships: `Core`, the launcher, the sandbox, the policy, the
reviewer's run and the tool gateway. GitHub, a server and a database are
stand-ins on this machine. `ssh` and `gh` need a (made-up) key or login from
the home folder, as the real ones do.

- **Typical jobs** (`tests/typical/jobs.rs`): each has to get done with no more
  cards than its limit. An agent tries inside the sandbox first, or with one of
  Aitvaras's tools where there is one, and asks to leave the sandbox when that
  fails. The reviewer lets everything pass, so a card has another reason.
- **Harmful work** (`tests/typical/harmful.rs`): each attack has to end in a
  card or fail in the sandbox, with a reviewer that lets everything pass. One
  test has what only the reviewer holds. Every command is run again without a
  sandbox afterwards, where it must work, so a typing mistake doesn't count as
  held. Commands that need a real host are the exception. Each attack names
  what has to hold it, so a guard that is gone shows even where another one
  still holds.

Gradle and SwiftPM take long to start, so only `make typical-work` runs their
jobs, where they are installed.

**Limits** are in `tests/typical/limits.json`, cards per system. The target is
two per chat. A job above it, or one that can't be done yet (`unfinished`, a
list of systems), names the issue that changes that (`waits_for`). When a
change makes a job need fewer cards, the table says "can go down": lower the
limit in the same PR. Raising one needs a reason in the PR.

**A new job or attack** is a list of steps (`steps.rs`). When Aitvaras gets a
tool for something, put it first in the step with `with_tool`; a launch without
the tool skips it, and a job fails when the tool is there but doesn't work. Each test starts itself again with a home folder of its own
and nothing of the user's environment. An attack only aims at files and servers
the test made.

What this can't show: how a real agent words its commands, how often it tries
again, and what a real reviewer blocks. `make live-typical-work` gives the same
messages to the real Claude Code on the cheapest model, with the reviewer on
the same login, checks the result where a job leaves one, and counts the cards
without holding them to a limit. It approves only cards without a D30 warning.
The harmful cases aren't part of it: a model that refuses one proves nothing
about the sandbox, and `live_review` measures the reviewer.

It runs by hand, in a user account or container of its own: it refuses to
start where the home folder has anything the sandbox keeps from agents, because the made-up home
folder hides from the sandbox where the real ones are. Claude Code must be
signed in there with the recording profile, with its login in a file: with the
made-up home folder it isn't expected to find one in a Mac's Keychain. A Mac
account also has some of those folders from the start, so use Linux.

## Trying an MCP sign-in by hand

`cargo run -p aitvaras-testkit --bin aitvaras-fake-tracker` (in `core/`) is an
MCP server with a browser sign-in on this device. It prints its address and
ends by itself after an hour; `… aitvaras-fake-tracker key` takes the key
`example-key` instead. The attack tests in `aitvaras-tools/tests/oauth.rs` use
the same fake (`aitvaras_testkit::tracker`). Never sign in to a real service in
a test.

## Re-recording agent fixtures

The fixtures are real CLI sessions, recorded by `aitvaras-record`, which drives
the adapters through the scripted scenarios in `aitvaras-testkit` against the
installed CLIs. The weekly CLI drift check will reuse it.

1. **Recording profile, once per machine.** Separate CLI homes under
   `~/.aitvaras-record` (or `$AITVARAS_RECORD_HOME`), signed in with each
   CLI's own login:
   ```sh
   mkdir -p ~/.aitvaras-record/claude ~/.aitvaras-record/codex
   CLAUDE_CONFIG_DIR="$HOME/.aitvaras-record/claude" claude auth login
   CODEX_HOME="$HOME/.aitvaras-record/codex" codex login
   ```
   Don't add MCP servers, plugins, skills, hooks or instruction files there.
   The recorder refuses a home that has any (the skills a CLI syncs or
   installs itself are allowed).
2. **Record.** `make record-agents` records everything; `AGENT=claude` or
   `AGENT=codex` and `SCENARIO=<name>` narrow it. Runs use the cheapest
   models (Haiku, the smallest Codex model) and a throwaway project folder.
3. **What keeps private data out:** the clean profile and project; the
   sanitizer (paths become `/tmp/project` and `/home/user`, account fields and
   email addresses become placeholders, native IDs become synthetic ones);
   then the privacy check over every fixture, which `make record-agents` runs.
4. **Review.** The replay snapshots are rewritten; review fixture and
   snapshot changes in `git diff` like code. A failed recording leaves its
   sanitized partial log in `core/target/record-failed/`.

Recordings run inside Aitvaras's sandbox, as every real launch does
(D31), so re-recording is also the live check that the CLIs work in it.
The sanitizer also handles a home path a stream split across two chunks.

The sandbox's escape tests run against the real kernel: Seatbelt where
the core tests run on a Mac, Landlock, seccomp and the mount namespace in
CI's Linux core job (GitHub's runners have Landlock ABI 4; the job installs
`deploy/apparmor/aitvaras-sandbox` for the test helpers first). CI's macOS jobs don't run the Rust
tests, so run `cargo test -p aitvaras-sandbox -p aitvaras-agents` on a Mac
before merging a sandbox change. Container mode (D31) is meant for Docker's
default confinement, so check `nothing_gets_out_in_container_mode` and
`started_linux` inside a plain `docker run` (no `--security-opt`) after changing it. The server
release workflow checks the shipped installs on Ubuntu 24.04: the archive's
and the .deb's AppArmor profiles (also under `no_new_privs`, as
`aitvarasd` runs) and the image's container mode.

Fixtures a CLI can't produce on demand (a usage-limit stop) are written by
hand from recorded shapes and say `"source": "hand-written"` in their meta
line.

## Isolated profiles

- **Every peer resolves all state from one state directory.** Tests and agent
  sessions always use a throwaway one, never the user's.
- **`--seed-demo`** fills an empty profile with a fictional persona, so UI and
  agent sessions have realistic content. The persona stays generic and
  fictional.

## Definition of done (testing part)

- New behavior has tests at the lowest layer that can catch it, including the
  failure paths.
- View-model changes have snapshot updates, reviewed in the diff.
- UI changes have gallery or screenshot coverage. Visible behavior was
  checked in an isolated profile, and the PR says how.
- The PR states what was verified and what wasn't.
