# Decisions

Source of truth for product and architecture decisions. Each entry is short:
the decision and why. The details live in the feature docs under
[`features/`](features/), which follow these decisions and say how a feature
behaves.

Status: ✅ decided · 🔍 decided in principle, to be confirmed by a spike or
before its milestone.

This log restarted on 2026-12-01 with the rewrite (D3). The earlier log
belongs to the first Swift app and stays in git history (last version at
`d89a81e`). Ideas from it that still fit were carried into the entries and
feature docs below; everything else was dropped on purpose.

---

## Product

### D1: One person, many devices, mobile is first-class ✅
Aitvaras is a personal agent app for one person who uses several devices: a
Mac, a phone, a Linux server, later Windows, Linux desktops and iOS. No device
is second-class. A feature is limited only by what a device can physically do
(D5), never by being "the mobile version". Several people means several
installations (on a shared server, one Linux user each), not accounts inside
one (D5).

### D2: Project-first, plus one Aitvaras chat ✅
- **Agent work happens in projects.** Every chat that works belongs to a
  project. **General** is the project for work that fits no other, including
  voice and background jobs.
- **One chat sits outside projects:** the Aitvaras chat (the "dispatcher").
  The user throws in whatever they're thinking about. It reads across all
  projects, chats, memory, mail and calendar, answers, proposes setup changes,
  and delegates work into project chats.
- **It executes nothing in projects itself.** Delegations and proposals are
  cards the user clicks. Beyond that, the user decides how to use it: reading
  mail or a page adds no extra clicks, with any model. Because this one agent
  combines all private data, text from outside and the power to act, which is
  what prompt injection needs, the app warns about it (D19).
→ [features/dispatcher.md](features/dispatcher.md), [features/projects.md](features/projects.md)

### D3: Clean-slate rewrite ✅
The Swift app is rebuilt on a new architecture instead of being ported piece
by piece. Reasons: parts of the old design are outdated, and new features
written in Swift now would have to be carried over again later.
- The Swift app was frozen, and removed from the repository on 2026-12-27, once
  the new Mac app covered daily use. What only the old one could do (mail,
  calendar, voice, meetings) comes back with its milestone (D27). Its code is in
  git history at `f7ab356b`, what it taught in the feature docs.
- The Mac app was called "Aitvaras Next" while both existed. It is now Aitvaras
  everywhere: bundle id `app.aitvaras.mac`, data in
  `~/Library/Application Support/Aitvaras`. Nothing moves old data over. The few
  installed copies are changed by hand, so D32's "updates cleanly" starts anew
  with the first release under this id.
- No data moves over from the Swift app: there is no import, and no
  migration framework. The new app starts empty.
- The old docs are replaced. Old decisions survive only where an entry here
  carries them over.

### D4: Local data, any model, always able to run fully local ✅
- User data lives only on the user's own devices. There is no Aitvaras cloud
  backend and no cloud sync service: devices sync directly with each other (D8).
- Models can be local or cloud, chosen per task (D15). Cloud agents (Claude
  Code, Codex, …) are first-class.
- **Everything must keep working with local models only.** A global
  "local only" switch turns every cloud model and agent off. It covers
  models and agents only, and its text says so: web search and page reading
  stay on, because fetching a page isn't sending the user's data to a cloud
  model. Web access has a switch of its own (D36).
- Data scopes decide what a cloud model may see. Some scopes default to local
  models only, for example sensitive memory (D20).
- A paid, hosted server that behaves like the self-hosted one is a later idea,
  not a plan.

## Architecture

### D5: Rust core, native apps, capabilities instead of tiers ✅
- **Core.** One Rust core holds all behavior: agents, policy, activity log,
  memory, knowledge, sync, mesh, proposals, and the state of every screen
  (D6). It runs embedded in each app and as a headless daemon (`aitvarasd`).
- **Apps.**
  - **Mac:** SwiftUI, Apple Silicon (arm64) only.
  - **Android:** Kotlin/Compose.
  - **iOS:** later.
  - **Windows/Linux desktop:** a Tauri app with the web UI. Tauri embeds the
    core, so it's a full peer.
  - **Server:** `aitvarasd`, a headless peer installed natively: one Linux
    binary (amd64 and arm64) running as a systemd user service. A Docker
    image is an optional way to run it for people who want a container,
    never required. Several people on one host means one Linux user (or one
    container) each.
- **One core per user per machine.** An app that starts where that user's
  `aitvarasd` already runs connects to it instead of starting a second core.
  The Linux desktop app comes after the Mac app and the server; whether it
  ships with `aitvarasd` or embeds the core is decided in M4.
- **Capabilities.** Each device advertises what it can do: calendar,
  microphone, CLI agents, local models, files, location… The UI and the core
  gate features by capability, never by platform name. A device that lacks a
  capability still works, and can often reach the capability on another
  device (D7). Capabilities are added to a device module by module.
- **Why Rust:** one portable core, small static binaries for the server and
  phones, and generated bindings into Swift and Kotlin. Why native UIs: the
  Mac's materials, controls and OS integrations, which a cross-platform UI
  would lose.

### D6: The core owns screen state ✅
The core exposes view models (chat, thread list, approval card, settings
page, …) as plain state plus actions, and sends small "what changed" updates.
Apps render that state and send user actions back.
- Behavior is identical everywhere, and a native app is mostly rendering.
- The same view-model API works for a chat on this device and for one on
  another device, so remote use is not a separate feature.
- Updates are incremental. Whole transcripts never cross the
  binding or the network on every change.

### D29: One screen protocol for every app ✅
How D6 reaches an app, the same for Swift, Kotlin, web and remote peers.
- **Subscribe, then patches.** An app subscribes to a screen with a
  listener. The first batch is a `Reset` with the whole visible state; then
  only patches, in order, at most one batch per display frame. The first
  change after a quiet moment goes out at once, so an action shows its
  result in the next frame. Apps never poll and never re-read a list.
- **Long lists are windows.** A list that can grow without bound (activity,
  transcripts) is subscribed as a window: the newest rows while the app
  follows the end, or a range around one row while scrolled back. Only rows
  entering the window cross; rows leaving it are counts. A window that is
  scrolled back never moves under new rows; they only raise its "newer"
  count. List length doesn't change the cost of any patch.
- **Plain data.** Screen types are records and enums in the Rust view
  models, generated for each app (UniFFI) and serialized with serde for the
  remote path. The JSON form is pinned by snapshot tests, so a protocol
  change shows up in review.
- **Apps own pixels, not state.** Scroll position, the follow rule
  ([chat.md](features/chat.md), "Following") and focus are the app's; what
  rows exist is the core's.
- Counted budgets (rows read, patches and batches sent) are tested in the
  PR gate, independent of timing.

### D7: Capability mesh ✅
Paired devices offer their capabilities to each other as tools. A chat
running on the server can read the phone's location, post a notification on
the phone or read the Mac's calendar.
- **The device that owns the data or capability enforces policy** (D16), and
  approvals show on whichever device the user is at.
- Per device and per capability: always / ask / never. Per project: which
  devices a chat may run on and whose capabilities it may use.
- **Local models are a capability too** (`inference`). A chat can use a
  model on another device (a model server on the Mac or the Linux box)
  without running there; only the prompts cross the mesh, and nothing
  changes on that device. Whether one counts as local (D4, D20) is
  D15's rule. Cloud
  agents always run where the chat runs: using them from another device
  without its files has no use.
- **Agents know where they run:** a one-line note per turn (device, OS,
  project path, which devices are online) and a read-only gateway tool for
  details. Never addresses, ports or keys.

### D8: Ownership and sync ✅
- **Replicated to every paired device** through a conflict-free operation log:
  memory, project definitions, settings, pairings and capability grants,
  service definitions.
  - Every change is an immutable, timestamped operation (hybrid logical
    clock). Deletion is a tombstone operation.
  - The same operations in any order give the same state, and history comes
    for free.
- **Owned by one device, viewed remotely:** chats, the activity entries for
  that device's actions, knowledge indexes, embeddings, service runtime state.
- **No sync failures for the user.** The data layer can't conflict by
  construction. Content that contradicts itself, like two facts that disagree,
  is not a sync error: an agent resolves it and notifies the user.
- The server, being always on, is the natural meeting point. Devices that are
  never online at the same time still converge through it.

### D9: Pairing and transport ✅
Confirmed by the #108 spike (`core/crates/aitvaras-mesh`).
- **Standard parts only, no own crypto.** Each device has a self-signed
  Ed25519 certificate, created once. Devices pin each other's certificate by
  its SHA-256 fingerprint (the device id). Connections are QUIC (`quinn`)
  with mutual TLS 1.3 (`rustls` on `aws-lc-rs`), the common pattern for
  peer-to-peer apps (libp2p uses it too). Aitvaras only decides which fingerprints are trusted; rustls
  does the handshake and signatures. Raw public keys (RFC 7250) were
  considered and left out: newer and less used in rustls, for no real gain.
- **One secure setting, nothing to downgrade to.** TLS 1.3 only, the
  post-quantum hybrid key exchange X25519MLKEM768 only (so recorded traffic
  can't be decrypted later by a quantum computer), Ed25519 only, no 0-RTT,
  no session tickets. Device keys aren't post-quantum yet; they switch when
  rustls supports it.
- **Every network is hostile**, the home network included (a compromised
  device on the LAN is the expected attacker). Security comes from the
  device keys, never from which network a device is on.
- **Unknown devices are rejected in the handshake**, before any app data:
  a listener answers a TLS handshake like any QUIC server, and its client
  certificate check refuses every key that isn't pinned. The earlier goal of
  a listener that stays completely silent needs a custom layer under QUIC;
  it was dropped for standard behavior. The listener names nothing: no name
  in the certificate, no SNI (connections go to IP addresses), a neutral
  ALPN, a random port. A scanner sees "some QUIC server". Full invisibility
  is the job of a VPN in front, which works with no extra setting.
- **Flood limits** are quinn's standard ones: stateless retry (address
  validation) before any handshake state, a cap on handshakes in flight
  (overall and per source host: an IPv4 address or an IPv6 /64), handshake and pairing timeouts, a cap on unpaired connections while a
  pairing window is open, stream and size limits per connection.
- **Listening.** Phones never listen; they connect outward, and the other
  side answers over that connection. The server listens. A Mac listens only
  while other devices need to reach it: no server among them, a device with
  a screen may use it (D35), its own pairing window is open, it waits for
  the user's OK itself, or a device that paired there hasn't heard yet that
  it is in. Using a Mac takes a connection to it: a server passes on only
  what syncs, so beside a server the yes had no effect without this. A
  device turned down while offline never hears it and keeps waiting until
  the user stops the waiting there: every app offers Stop Waiting on a
  device that waits, which forgets the devices it paired with on itself
  only and records no removal. By default a listener is reachable on all
  networks with no setup (safe, see above).
  The user can restrict it to chosen addresses: the app lists the device's
  addresses with labels (local network, likely VPN, public), so no lookup is
  needed. The port is random on first start and can be changed in settings.
- **A resting device.** While both devices are in use, each checks a quiet
  connection every 5 s and ends it after 10 s without an answer. A phone
  whose app isn't on screen says that it rests. From then on only the other
  device checks, about every two minutes (a sleeping phone's own timers
  stand still), and it sends only what can become a notification, and at
  once what changes about the user's devices: one waits for a yes, asks to
  use another one (D35), was let in or removed, or is reached elsewhere. A file for
  the phone (D51) comes too. The rest waits until the phone is
  in use again or asks by itself, about every 15 minutes. A device can say
  this only of itself, over its own connection. It opens nothing and keeps
  nothing open: removing a resting device cuts it off at once. A device on
  an older version doesn't know it and goes on checking every few seconds.
- **No push service.** A phone hears from its devices over its own
  connection. Google's push service would need a secret server key: a relay
  run by the maintainer (against D4), or a Google project per user. It may
  come later as an option with the user's own project.
- **Pairing** runs only in a window the user opens (ten minutes, one use;
  one minute proved too short to copy a link from a server's terminal).
  The listening device shows a QR code or a link to paste; the server prints
  both in its log. It carries the listener's fingerprint, its addresses and
  a fresh 256-bit secret. The joining device connects, pinning the
  fingerprint, and proves the secret with an HMAC bound to the TLS exporter
  of that connection (RFC 8446), so a proof can't be replayed or relayed.
  The listener proves it back, then both may connect; whether they trust
  each other is the next point. While a window is
  open an unknown key may finish the handshake, but that connection can
  only run this one exchange. Wrong proofs don't close the window (the
  secret can't be guessed, and a limit would only let others block
  pairing). Re-pairing a device that is still pinned on one side works the
  same way. There is no typed short code: a 6-digit code
  would need a PAKE, more crypto to get right for little gain.
- **Letting a device in** (#159). Pairing proves that two devices belong
  together; it doesn't decide that a new one belongs to the user. A new key
  counts only with two signatures: an introduction by the device that
  paired with it, and the user's OK on another of their devices that has a
  screen, confirmed there with Touch ID or the password. Any one is enough.
  - If no other device has a screen, the one that runs the pairing is
    enough. If no accepted device with a screen is left at all, any device
    can let in the first one, the server too.
  - The server has no screen. It can start a pairing and remove devices,
    never approve, not in its terminal either. Agents can't approve or
    propose it: it's a call of the app only, after the system's check.
  - Until then the new device gets nothing: no sync, no calls, no list of
    devices, only the names of the devices where the user can say yes. Both
    sides show the same short code, made from its key.
  - Each signature is made with the signer's device key and covers a domain
    tag, the kind of record, the new key, its role (screen or server), its
    name, the signer and the time. The records travel in the replicated
    log, but each device checks them itself and keeps its own set of
    accepted keys. Anything unsigned in the log counts for nothing,
    whatever its date. Once accepted, a key stays until it is removed,
    whatever happens to its signers. Once a device is removed, nothing it
    signed counts for a key that isn't in yet, neither its introductions
    nor its OKs.
  - A new device takes its first set of keys from the device it paired
    with. Two devices that each have others can't be joined: one has to
    leave its group first.
  - Removing needs no second OK and is immediate. Any device can remove any
    other, so a lost one can be removed first, and then the device left is
    enough again.
  - **Upgrading** to this rule keeps only the devices each one paired with
    itself (its pins), never what the old synced list of devices names,
    since any device that synced could have written it. Each signs once
    what it is (screen or server). Until a device did, it counts as a
    possible screen that can't approve.
  - **What a hacked device can still do** until it's removed: act as the
    user's device it is (read and change what is synced); remove other
    devices, which every device shows, and which the server's terminal can
    answer by removing it; introduce keys, which then wait; as the only
    device with a screen, let in keys alone. If it removes the others with a
    screen first, it is that only one. A hacked server that removes every
    device with a screen can let in one of its own. It can also give a
    device that pairs with it a wrong first set of keys, overwrite records
    in the log, also those others read already, for a device that isn't in
    yet (it then waits and is approved again, or has to be paired again), lie about who removed a device, and, if it was
    trusted before the upgrade, claim then to have a screen. It can tell
    another device that it was removed without removing it: that device
    then shows "Removed" and its own removals stay on it, while every other
    device still lists it. A Mac told so also takes no new connections from
    the others; those it has or makes itself go on. Pairing it again brings
    it back.
- **No discovery.** Addresses come from the pairing link, a manual entry or
  the user's VPN, and paired devices tell each other new addresses over the
  mesh. Nothing announces Aitvaras or a device name to the network, not on
  the LAN either. Aitvaras builds no VPN and no relay. Peers never aim to be
  publicly exposed.
- **Fail fast.** Connecting gives up after 3 s; every call has the caller's
  deadline. After a failure, calls to that device fail at once with
  "offline" for 1 s, twice as long after each further failure up to 10 s, or
  until it connects in. A phone that wakes up or changes networks tries
  again at once: a VPN there may have needed a moment.
- **Versions.** Peers exchange their protocol version when they connect.
  Same major version: they work together, and the older one shows "update
  available". Different major: they connect only to say "update needed",
  sync nothing, and the Devices page offers the update (D32). The
  exchange is a `Hello` in the peer protocol (`aitvaras-peer`), and every
  request carries the version too. A device sends another one nothing else
  before it knows its version. Protocol 2 is the one with approvals: an
  older version would trust any key in the list, so it gets no data. Its
  own update button can't reach a device on the other major version, so a
  server from before is updated on the server itself.
- **Keys** live in the OS secret store behind a trait each app implements
  (a 0600 file on the server). Pins are public and are replicated
  pairing data: every device trusts the keys it accepted ("Letting a device
  in"), whichever device paired them, and a listening device records its own
  addresses in the replicated list of devices, so devices paired through any
  one of them reach each other directly (#159).
- **Dependencies stay current.** TLS, QUIC and crypto crates follow their
  maintained releases; a security advisory comes first (AGENTS.md).
- The core uses the `Mesh` trait. `iroh` (NAT traversal, self-hostable
  relay) can replace quinn behind it if "reach my devices without a VPN"
  becomes a goal.
- Browsers aren't peers. Browser access to a peer's web UI will use
  passkey-only login, enrolled by approval from a paired device, behind a
  user-managed HTTPS proxy. Decided when the web UI is built.

### D10: Tech stack ✅
Rust with `tokio`, `rusqlite` + `sqlite-vec` + FTS5, UniFFI for
Swift/Kotlin (C# later), `quinn` + `rustls`. Tauri for the desktop/web shell.
The database schema is designed fresh for the rewrite: one consistent ID
format (UUIDv7) and ownership and version fields from the start.

## Chats and agents

### D11: Chats are owned, mirrored and moved deliberately ✅
- A chat has exactly one owning device, which runs it. Other devices watch
  and steer it remotely.
- **Mirrors.** Transcripts replicate as read-only mirrors, set per project:
  all devices / selected / off. Mirrors are small because they hold no working
  files or agent session state, and very large tool outputs are shortened in
  them. The owner signs its mirrors and the old owner signs each Move's
  handover, so any paired device can pass them on (the server, or an awake
  Mac when there is none) and no device, the server included, is trusted
  to speak for another device's chats. Approvals and removals of devices are
  recorded in the replicated log, and mirrors count only from devices this
  one accepts (D9). Removing a device (Unpair) is final for
  its key: every other device also stops trusting it as soon as it hears of
  the removal, and it can come back only with a new device key, which it
  gets when it's paired again. Its chats and settings then follow the new key;
  the old one stays removed. Until a device hears of the removal, the removed
  one can still act there as a paired device. A key it introduces meanwhile
  only waits for the user's OK (D9). The removed device is told once which
  device removed it, if it's connected.
- **Move** hands a chat over completely (transcript, files, ownership) while
  both devices are online and the chat is idle. The source stays the owner
  until the target confirms it has everything, so a failure leaves the chat
  where it was. The target starts a fresh native session with a catch-up;
  provider session files are never copied (they're specific to a provider
  and its version). The catch-up says where the chat came from and lists
  what didn't move. Before the source freezes the chat, the agent can get
  one turn to prepare the handover (commit, push, notes; on by default):
  Aitvaras tells it only facts and leaves what to do to the agent, so
  nothing project-specific is built in. If that turn fails or is stopped,
  the Move is called off. If the source is permanently gone before answering a
  fully received Move, explicitly unpairing the source on the target
  recovers the received copy as a new chat.
- **Continue from mirror** is for when the owner is offline. It starts a new,
  linked chat on this device, seeded from the mirror. Two devices never write
  to the same chat, and nothing fails over automatically.
- **Aitvaras's transcript is the only record of a chat.** An agent's native
  session files are used to resume and fork, never to fill in or correct the
  transcript.
- A chat can switch provider at any time, except a restricted one to a cloud
  model (D20). The next Send carries a bounded,
  acknowledged catch-up of what the new provider missed.

→ [features/chat.md](features/chat.md), [features/devices-and-sync.md](features/devices-and-sync.md)

### D12: Agents: one list, a backend per job 🔍
- Aitvaras knows a list of agents:
  - **The built-in agent:** a small agent loop in the core that works with any
    model.
  - **External agents:** Claude Code, Codex, GitHub Copilot, Pi for local
    coding, others.
- **For each job the user picks the backend:** chat, voice, mail triage,
  memory consolidation, scheduled work. If the chosen backend isn't available
  (offline, iOS, local-only mode), the built-in agent takes over.
- **The built-in agent is not a coding harness.** It's for assistant work,
  voice, background jobs, devices without CLI agents, and local-only mode.
  Building a second coding harness stays rejected.
- **Local coding uses an open-source harness** as an external agent. Pi is the
  default and ships with Aitvaras. It was compared with Goose on the same tasks
  and planted instructions: equal quality with a strong model, more control and
  fewer tokens with Pi. Pi has no approvals of its own, so Aitvaras
  adds a gate that asks the core before every call.
- **Aitvaras's own agent interface sets the features.** Each harness it ships
  gets a full adapter over that harness's most complete native interface:
  - Claude Code: stream-json plus its control protocol.
  - Codex: `app-server`.
  - Pi: its RPC mode.
  - Copilot: ACP, which is its native interface.
- **ACP is otherwise only for harnesses the user adds** (#521, later). They get
  the same modes, because limits would make them useless. ACP doesn't make a
  harness ask, so how D14 treats one that doesn't is decided with that issue.
  They can't power the Aitvaras chat without tool lockdown.
- **Every chat feature has a generic version that works with every agent.** A
  native version is only an upgrade. When it fails, Aitvaras falls back to the
  generic version with a quiet note in the chat.
- **Each agent declares what it supports in one capability table.** There are
  no scattered per-provider checks.

→ [features/agents.md](features/agents.md),
[features/local-models.md](features/local-models.md)

### D13: Logins and keys 🔍
- External agents use the user's own subscription logins through their
  official CLIs, with one CLI home per account profile. Aitvaras never reads,
  copies or stores provider tokens.
- **Claude Code gets Aitvaras's own folder** (`~/.aitvaras/claude` as
  `CLAUDE_CONFIG_DIR`), never the user's `~/.claude`, so it has its own
  sign-in on each device. What an agent might leave there never reaches
  the user's own Claude Code sessions, which run unsandboxed (D31 says how
  Aitvaras's later launches are kept from it), and the user's personal settings,
  plugins and memory don't leak into Aitvaras either. No launch can read
  or write the user's own folder (D31); a Claude Code installed inside it
  (the old installer's `~/.claude/local`) is refused with that reason. A
  chat from before keeps its Claude Code session: on resume or fork that
  one session is copied over, never through a link and never over an
  existing file. **Codex gets one too** (`~/.aitvaras/codex` as
  `CODEX_HOME`, #251), with its own sign-in: command rules the user saved
  in `~/.codex/rules` would otherwise run commands without asking
  Aitvaras, and app-server can't ignore them. The user's `~/.codex` is out
  of reach like `~/.claude`; a chat from before keeps its Codex session the
  same way.
- API keys are allowed when the user adds one for a model or an agent. They're
  never required and never a silent fallback.
- All secrets live in the operating system's secret store (macOS Keychain,
  Android Keystore, a 0600 file in the state directory on the server). They
  never go into the database, files, logs or test output.
- **Signing in from another device.** A login on the server starts from any
  paired device: the server runs the CLI's own login and sends the link to
  the device the user is at, where tapping it is enough. Device-code logins
  finish there; a login that calls back to `localhost` is forwarded over the
  mesh to the CLI, with pasting a code into the card as the fallback.
  Aitvaras passes that one-time code or callback through without storing or
  logging it; the tokens stay in the CLI's own store. Starting a remote
  login is `confirmable` and only paired devices can do it. MCP servers and
  accounts use the same flow (features/agents.md). `aitvarasd login <cli>`
  on the server works too, for any of its accounts and through the same
  policy: whoever has the service's own user is the user at that device.

### D14: Policy, approvals and the activity log ✅
- Every side effect, on every device and from every agent, passes the core's
  policy. Its inputs are the mode, the risk level, whether an exact grant
  covers the tool, whether the tool always asks, and in Auto the reviewer's
  verdict (D33); never the tool's name or input text (#104). Only the
  reviewer reads a call's input, and its verdict is one input like the
  others.
- **One list of modes for the whole app**, chats and MCP tools alike:
  - **Ask:** reads run; everything else asks.
  - **Auto:** reads run, and so do edits in the project, which the sandbox
    contains (D31), web searches and visits to ordinary web pages (D33).
    Other changes pass the reviewer (D33) first: what it
    lets through runs, what it blocks becomes a card with its reason.
    Critical calls (`confirmable`), D30's fixed list and leaving the
    sandbox always ask. It should ask only every few prompts, so people
    don't jump to Full access; a test over typical jobs keeps the
    cards under a budget (`docs/TESTING.md`, "Typical work").
  - **Full access:** nothing asks or waits, and every call is still logged.
    The reviewer keeps watching and warns about what it would have blocked
    (D33), so someone who never reads a card still has a chance to notice
    an agent doing harm. The user picks how long: for a set time (the
    default, 60 minutes in Settings → Chats) or until they turn it off.
    When it ends, also in the middle of a turn, the chat goes back to the
    mode it had before, or to the project's default if it started in Full
    access. Without a time limit it outlives a restart, holds for that one
    chat only (no new chat starts with it), and the chat always says so, in
    red. Ending it is the first entry in the menu of that button, so two
    clicks at every width. Only the user picks it, on this
    device or on one they allowed to control it. With Pi, the harness for
    local models, it stops the questions but keeps the sandbox (D31).
  - Plan is not a mode but a separate toggle (#133).
- **Risk levels are marks:** `read`, `reversibleWrite` (a change) and
  `confirmable` (critical). Aitvaras's own tools declare theirs. For an MCP
  tool it's the user's mark, starting from the server's annotations: an
  explicit `readOnlyHint` makes it a read, an explicit `destructiveHint`
  critical, anything else a change. Marks apply in every project.
- A chat's title tool has a grant scoped to the chat and one user message.
  It can update that chat's title and glyph once, and in the same call pick
  its project's icon, only while the project has none that fits or was
  chosen. It runs without a card and logs the write. A manual rename revokes the outstanding grant.
- **Some cards ignore the mode:** proposals (D16) and other hard rules ask
  in every mode, Full access included, and no grant covers them.
- Every non-read action goes into the activity log with provenance: which
  chat, agent, input, device and trigger caused it.
- Approval cards wait until answered, with no automatic timeout, and the
  agents wait with them. If an agent gives up on a call all the same, or its
  connection closes, nobody
  is left to get its result, so its card expires and a later Allow runs
  nothing (`docs/features/agents.md`, "MCP gateway"). One other
  thing settles them: when the user picks Full access, the chat's open cards
  that Full access wouldn't have asked are allowed, logged as allowed by
  Full access. A card stays open if it asks in every mode, or if it is for
  something on D30's fixed list or for input that can't be read: picking a
  mode isn't an answer to that one question. Choices are
  Allow once, Always allow in this project (an exact grant that drops when the
  tool definition changes), or Deny. The definition is what its author
  wrote (for MCP tools, what the server sends, annotations included), not
  the mark, so changing a mark or a mode never drops a grant. When a server
  changes a tool, only that tool loses its grant, and a "read" mark goes
  back to "change" until the user confirms it. A mark the user made
  "critical" stays. A grant for an MCP tool is for one
  server, not for its name: once that is removed, or moved to another host, no
  grant of it lets the next one of that name run, also one that syncs later.
- **Always allow shows only where it works.** A call that asks every time is
  answered once, and the core refuses to store anything else for it. Entries
  that let nothing run, stored before this rule or made useless by a later one,
  are turned off when the core starts. So a click that did nothing never
  becomes a permission when a later version asks less.
- An agent CLI's tool has no definition Aitvaras can see, so Always allow
  covers that tool by name in the project (all of `claude.Bash`, say), not
  one command. Narrower grants push people to Full access or to clicking
  through without reading; explanations and warnings (D30) are what help
  them judge a request. **Exception:** a harness without a reviewer, such as Pi,
  gets a grant for one exact command instead (D33). There nothing else would
  judge the next command. The list is matched before the policy, like known
  reads, so the policy still never reads a command (#104).
- Each chat's mode is chosen in the composer and applies to the agent's own
  tools and to MCP tools through the gateway alike; MCP servers have no
  mode of their own, only on/off per project. In a chat, Ask asks for file
  edits too; Auto lets the CLI edit files in the project without asking.
  Edits made without a card are still logged, one entry per turn that
  unfolds to the files.
- **The CLIs always ask Aitvaras.** In every mode, Full access and Plan
  included, Claude Code runs in its default permission mode (never
  `acceptEdits` or `bypassPermissions`), Codex with `untrusted` (never
  `on-request` or `never`), and Pi's gate passes every call on, so the mode
  lives only in Aitvaras (#251). Both CLIs approve some calls by themselves even then, so:
  - Claude Code gets ask rules for `Bash`, `Monitor`, `Edit`, `Write`,
    `NotebookEdit`, `WebFetch` and `WebSearch` through `--settings`. They're checked
    before the mode and any allow rule, and a hook's `allow` doesn't skip
    them, so the user's saved rules, a skill's `allowed-tools` and its built-in read-only
    commands can't skip Aitvaras. `useAutoModeDuringPlan` is off, so its
    own classifier never judges a call during Plan.
  - Codex asks for every command no rule allows, reads included, and its
    rules come only from Aitvaras's own home (D13) and a project's
    protected `.codex/rules` (D31).
  - Aitvaras answers reads itself, from the command parser (D30), in about
    a millisecond, and an answered call doesn't mark the chat as needing
    the user.

  Every change of mode therefore counts from the next call, also during a
  turn. Only the sandbox can't follow at once: an OS sandbox can't be
  changed for a running process, so it changes with the next turn.
  - **Into Full access** the running turn stops asking and stays in the
    sandbox until it ends. Leaving the sandbox still asks there.
  - **Out of Full access**, by the user or by the clock, a turn that already
    runs outside the sandbox asks about **every** call that reaches Aitvaras,
    reads included, whatever the new mode: Auto counts on a sandbox this turn
    doesn't have. That covers Aitvaras's own and connected tools as well. No
    grant covers these calls and none is given there, with one exception: the
    user can connect the two chats on a message's card (D34), since the message
    needs it. The turn's next message still asks. The process ends with the
    turn, and what the user sends meanwhile waits for the next one: it never
    goes to the process outside the sandbox. What it started before keeps running until then, and Claude Code
    reads files in the project folder without asking, as in every mode.
    Stopping the turn ends all of it sooner.
  While a message waits for its over-budget handover card, Full access
  can't be chosen: the message was sent inside the sandbox and never
  starts outside it (the refusal names the card). Leaving Full access there applies before that message runs.
- **The log stays bounded.** Changes get one entry per call and are kept as
  the audit record (with a "clear older than" option). Reads are rolled up
  per turn and server, and dropped 30 days after their chat is archived or
  deleted, once the chat was summarized into memory.
- She only modifies calendar entries, tasks and other items she created
  herself.

### D30: Commands are explained in plain language ✅
*D49 (not built) replaces the warnings by program and the fixed list with effects.*

People who can't read shell commands still get approval cards, so each
command comes with something they can judge.
- **Warnings** come from fixed local rules: deletes files, runs something
  downloaded, works outside the project folder, runs on another computer, uses
  admin rights, rewrites git history, sends data out, can't be fully checked. They're free and instant and show everywhere,
  in every mode, including Full access: on cards, on command rows and in the
  activity log.
- **In Auto, warnings inform and the reviewer decides (D33).** A warning
  goes to the reviewer with the command and shows on its card, but alone it
  doesn't ask: `rm -rf target/` in the project shouldn't need a card.
- **A short fixed list always asks in Auto**, whatever the reviewer says,
  because it can't be undone and reaches past the device: force-pushing,
  deleting a branch or tag on a remote, and pushing rewritten history. So does
  a command that can't be fully checked: a redirect or a here-document in it is
  written so that the rules could miss a part. They don't guess at it; only what
  the strict check for reads fully understands still runs. A
  fixed rule never misses what it lists; the reviewer covers what no rule
  can see.
- **With the reviewer turned off** Auto falls back to the rules: each part of a
  compound command (`a && b | c`) is checked on its own, and a part with a
  warning makes the call critical. The rules are seatbelts against
  mistakes, labelled as such, not a security boundary: the sandbox is the
  boundary, and an opaque script can pass them. A harness that has no reviewer
  at all, such as Pi, is stricter (D33): a list of bad things misses what
  nobody listed.
- **An explanation** is one sentence from a small model that sees only the
  command and the project folder, never the chat, so injected text can't
  write it (D19). The reason the agent gave shows apart from it, marked as
  the agent's own words.
- **Which model:** each provider has a small helper model, used through its
  CLI and the user's login (D13). By default it's the chat's provider, so a
  command goes only where the chat already goes. Local chats have it off by
  default (warnings only), so no extra model is loaded. Per provider, the user
  can turn it off or pick the model; the local-only switch turns the cloud
  helpers off (D4).
  By default the helper is the small model in the CLI's own list, at its lowest
  effort. A local chat's command is never explained by a cloud model.
- **What the helper may do:** nothing. It runs like the reviewer (D33): one
  answer, no tools, no project settings, an empty folder. The device that has
  the command looks it up itself, so no other device can send it a text.
- **When:** it's generated on its own only when the user has to decide (a
  card the chat waits on). The card never waits for it: it shows at once,
  and the explanation animates in when ready. Everywhere else (Full access,
  grants, past commands) an Explain button generates it on request.
- **It can be wrong.** The command itself may try to talk the helper into a
  harmless description. It reaches the model fenced as data, and an answer that
  judges ("safe", "harmless") or breaks the format is dropped, but a small model
  can still leave out the dangerous part. So the card says that a small model
  wrote it, the command and the fixed warnings always show with it, and nothing
  decides by it.
- Explanations only inform. Warnings decide only through the fixed list and
  the fallback above; the policy itself decides by mode, risk level, grants
  and the reviewer's verdict (D14).

### D31: Every agent runs in Aitvaras's sandbox ✅
- **One sandbox, for every provider.** Every agent process Aitvaras starts
  runs in Aitvaras's own OS sandbox: Claude Code, Codex, Pi, the
  built-in agent's tools and any later CLI, on local and cloud models
  alike. Seatbelt on macOS; Landlock plus seccomp on Linux (no extra
  install, kernel 6.7 or later; an older kernel refuses the launch instead
  of running with less), with a private mount namespace for the protected
  paths below (Ubuntu needs the shipped AppArmor profile for that, else the
  launch is refused too; the server's container image uses container mode
  below). Android follows its spike.
- **What it promises, and what it doesn't.**
  - **Hard,** against an agent that tries to get out, an injected one
    included: it reads no keys or credentials, reaches the network only
    through the proxy, every process ends with the launch, and leaving the
    sandbox always asks. A way past one of these is a bug, and it becomes
    an escape test.
  - **Best effort:** keeping an agent from leaving something behind that
    runs later outside the sandbox, on the fixed list of protected paths
    below. A new way past that list gets code only when an agent doing
    ordinary work would hit it; otherwise it goes under "Not covered".
    The list doesn't grow edge case by edge case.
  - The reviewer (D33) is the second line for both, never the first. With Pi
    it is the rule that unlisted commands ask.
- **Presets** (the Swift app's Auto, plus a read deny list):

  | Launch | Writes | Network besides the provider |
  |---|---|---|
  | Ask, Auto, Plan; Full access in a chat Aitvaras started, in a subchat (D34) or with Pi | project folders and worktrees, the CLI's own home, a temp folder per launch, the project's package caches | `github.com`, `api.github.com`, the package registries, hosts the user allowed in the project; single ports of this device for one command (below) |
  | The Aitvaras chat (Lockdown), background jobs | the CLI's own home, the temp folder | none |
  | A review (D34) | the CLI's own home, the temp folder, the project's package caches | as in Ask and Auto |
  | Full access in a chat the user started, not in a subchat; with Pi only after a separate choice | no sandbox | everything |

  - **Package registries** on a fixed list: npm, PyPI, crates.io, the Go
    module proxy, RubyGems, Maven Central and Homebrew's bottles, so
    installs and builds work without leaving the sandbox. Publishing
    needs a token, and those are denied (below).
  - **Package caches are the sandbox's own,** one set per project in
    Aitvaras's state folder, set through the package managers' variables
    (`CARGO_HOME`, `npm_config_cache`, `PIP_CACHE_DIR`, `GOMODCACHE` and
    the like). Builds work, and an agent can't change the caches the
    user's own builds run from. A tool whose cache can't be moved this way
    isn't covered: its build runs outside, or the project points the
    cache into itself.
    - **Never shared between projects:** one project's agent can write its
      cache, so what it plants there can only reach that project's own
      sandboxed builds. No variable that names a cache goes to a command
      outside the sandbox. The project's page on the Mac shows the size and
      clears them, while no agent works in the project.
    - **Java** reads neither the proxy variables nor, on macOS, `TMPDIR`, so
      each launch sets them in `JAVA_TOOL_OPTIONS`. The Android plugin keeps
      its debug key in the project's cache (`ANDROID_USER_HOME`): an APK an
      agent built has another signature than the user's own, and a device
      wants the other one uninstalled first.
    - Not working yet: Gradle and the Android plugin, whose processes talk
      over local ports (below, "Localhost"), and SwiftPM, which brings a
      sandbox of its own and ignores `TMPDIR`.
  - **A project's setup command** runs once in each new or recreated
    worktree, before the agent starts, for example to install dependencies.
    - It is the project setting `project.setup.command`. The user types it, or
      an agent proposes it for its own project and the user approves exactly
      that text (D16). Nothing in a repository's files sets or starts one.
    - It always runs in the sandbox, also in a chat with Full access outside
      it, with the project's hosts and caches and without the agent's
      sign-in, the provider's hosts and the gateway.
    - The chat shows the command and the end of its output. The activity log
      has the command and how it ended, never the output, and the agent's
      provider doesn't get it either.
    - A failure is shown, the agent is told that it failed, and the turn goes
      on. It ends after 20 minutes, with Stop or when the app quits; a stopped
      one runs again with the next message. After a crash of the app
      nothing ends it: it goes on in the sandbox, without its proxy, until it
      ends by itself. A command set later doesn't run in worktrees
      already in use.
  - **A new host is opened for one command at a time.** The proxy can't
    tell which command a connection comes from, so it never opens a host
    for a launch while it runs. The agent asks with the gateway's tool
    `run_with_hosts`, naming the command and its hosts, and Aitvaras runs
    that command itself: in the launch's sandbox, but with a proxy of its
    own that also lets the named hosts through, and ends with the command.
    The launch's sandbox reaches only its own proxy's port, so no other
    command can use the host; a redirect or a script that goes to a host
    not named is refused. The command gets neither the CLI's sign-in files,
    nor the provider's hosts, nor the gateway.
    - **In Auto the reviewer decides** (D33), about command and hosts
      together. An ordinary download or GET runs without a card. Without a
      reviewer, or when it fails or blocks, it is a card.
    - **With web access off (D36)** every call is a card in Auto too: a
      download reads a page as well as the page tool does.
    - **Never without a card,** by fixed rules, whatever the reviewer
      would say: what D30 flags as running a download or sending data (a
      substitution or variable as the host counts as that), an address that
      looks like it carries data (`address.rs`) or whose query the shell or
      curl (`--url-query`) fills in, and D30's fixed list.
    - **In Ask, and in Full access inside the sandbox, every call is a
      card:** Allow once, Always allow this host, or Deny. Always allow adds
      the host to the project's list, which every launch in the project
      reaches from the next message on, and which Settings → Permissions
      shows and removes. It allows no command: the next one still asks. A
      card in Auto doesn't offer it, as with every block (D33).
    - **An agent can propose such a host** for its own project (`allow_host`,
      D16), for builds that need it every time. One host per change, and the
      card says that commands can then send data there without asking.
    - **Only public hosts.** A host is one full public name, over HTTPS: no
      address, port, wildcard or name of a private network. The proxy looks
      a chosen name up itself and connects only if every address is public
      and none is this device's or in its networks.
    - Lockdown and background jobs don't have the tool and keep their list.
    - **Not covered:** files. What a running command reads from the project,
      another command can write meanwhile, so an approved upload of a file
      sends what is in it then. A process an ended command left behind has
      no network, unless a later proxy happens to get the same port. The
      user's own public address, as the internet sees their router, counts
      as public: the device can't know it. On
      macOS such a command's `curl` gets the system's certificate
      authorities as a file, because the service it would ask isn't
      reachable from the sandbox.
  - **Localhost:** closed, also for the agent's own commands. A command that
    needs ports gets them from a tool of Aitvaras's (`run_with_ports`): the
    agent names the command and its ports, or asks for free ones, and
    Aitvaras runs it in the launch's sandbox plus exactly those, to listen
    and to connect. Nothing is reserved ahead.
    - A port belongs to the command until it ends. Other commands of the
      same chat may connect to it, other chats never.
    - Never given: a port something else uses, ports below 1024, and the
      usual ports of databases and model servers, the user's configured ones
      included. If another program takes the port after the look, the
      command is stopped.
    - The port alone never asks: in Auto the reviewer judges the command, in
      Ask it is a card.
    - Servers stay visible in the chat, the user can stop each, and they end
      with the agent's process. Not in Lockdown or background jobs.
    - **Limit on macOS:** the system can't keep such a server off the local
      network; a rule for `localhost` also covers the Mac's own address. The
      agent is told to use 127.0.0.1, and Aitvaras stops a server that
      listens on more as soon as it sees it, so for up to some seconds it
      can be reached from there. Aitvaras sees only the user's own programs
      once the command runs, so another user's program that takes the port in
      between isn't noticed. If Aitvaras itself crashes, a server that
      detached itself from its command goes on.
    - Postgres doesn't run in the sandbox on macOS: its shared memory could
      only be opened for all of the user's programs at once.
    - The tool is on macOS only; Linux follows.

    On Linux each launch gets its own network namespace with only
    loopback (Landlock filters ports, not addresses), and the proxy is
    bridged in over an inherited socket pair, as Codex's Linux sandbox does
    (#251). Ports opened inside the launch are reachable there, a dev
    server and the tests against it; services already running on the
    machine aren't, and need Full access. Container mode keeps localhost
    closed.

  Reads are allowed everywhere except keys and credentials (`~/.ssh`,
  `~/.gnupg`, cloud CLIs, `.netrc`, keyrings, package registries' tokens
  such as `.npmrc`, `.pypirc`, `pip.conf`, `~/.gradle/gradle.properties`,
  `adb`'s key (`~/.android/adbkey`), the password files of Postgres and MySQL
  (`~/.pgpass`, `~/.pg_service.conf`, `~/.my.cnf`, `~/.mylogin.cnf`) and
  `~/.cargo/credentials.toml`, also where a variable such as `CARGO_HOME`
  in the account's settings or in Aitvaras's own environment moves them;
  `XDG_CONFIG_HOME` moves everything listed in `~/.config`), browser
  profiles, mail and
  messages, Aitvaras's own state folder and the other agents' homes. A
  project folder inside a denied one (General's, inside the state folder)
  is carved out of it, and the rest stays denied; a denied path inside a
  project (`~/.ssh` when the project is the home folder) stays denied.
  On macOS the denied folders above a carved-out one can be looked up
  themselves (that they exist, their size and dates), never listed, and
  nothing else in them: Codex looks up its home from the top and doesn't
  start otherwise, so no additional account of it ran (#658).
  A registry's file is denied only if the tool's builds go on without it.
  Not denied, because an agent's build would fail: Maven's
  `~/.m2/settings.xml` and Yarn's `~/.yarnrc.yml` (#261). Nor are the files
  of tools not checked yet: uv, Bundler, Poetry, Composer and NuGet. A
  variable set only in the shell's startup files is unknown to an app opened
  from the Dock, so a file moved by it stays readable.
  A chat's own attachments (`<state>/attachments/<chat>`) are carved out
  for reading only: its agent reads them, never writes them, and no
  other chat's agent reaches them. So a file no agent may read is never
  attached either. It is judged by the file that was opened, so a link or
  hard link an agent planted in a project can't bring one in.
  Plan has Auto's sandbox because the session goes on to carry out the
  approved plan; until then the CLI's plan mode keeps it from changing
  anything (Claude Code enforces it, with its plan classifier off, D14;
  Codex only follows instructions, and its calls still reach the policy).
- **Writable folders stay in place.** An agent can't move or delete a folder
  it may write, only what's inside: a link in its place would open wherever
  it leads to the next launch. Not in container mode for a writable folder
  inside another one.
  On macOS the folders above a denied path stay in place too, when the
  project is a folder around them, such as the home folder: moved, the file
  could be read under its new name. They can't be cloned in any project,
  because a clone holds what is denied in them.
  A link on the way to a denied path stays too (a dotfile manager's, for
  example), and on macOS an agent in the home folder can't create a missing
  folder that would hold a denied path (`~/.docker`), because it could be a
  link. A CLI's cache folder that is reached through a link isn't writable.
- **Processes end together.** Every launch runs in its own process group;
  when the process exits or is stopped, everything it left running in the
  background ends too, inside the sandbox or outside it. A command can
  leave that group (Pi gives each one its own). Those end too: on Linux in
  every mode, on macOS when Aitvaras ends the launch. The same holds for each command of `run_with_hosts` and
  `run_outside_sandbox`, whether it is done, stopped, out of time or
  Aitvaras quits. On macOS a mark in the sandbox tells whose a process is, and
  outside it a random word in the command's environment. On Linux a process of
  Aitvaras's stays in front of each launch and command, in the sandbox and
  outside, and the kernel makes it the parent of everything below it that
  loses its own, in any session or environment. It ends its own children until
  there are none, also when Aitvaras has crashed. Where the command has killed
  it, or it couldn't end them all within a few seconds, Aitvaras goes by the word. In the sandbox the PID namespace ends
  everything besides. Aitvaras
  ends only what is provably the command's: an app the command opened stays,
  as do servers of `run_with_ports`, which end as described there. Known
  gaps: on macOS after a crash of Aitvaras, and outside the sandbox a program
  that left the group and either dropped the word from its environment or is
  one of Apple's, whose environment macOS doesn't show, started by a program
  that isn't and that is gone. On Linux, a program that
  dropped the word, where the command puts the process in front of it out of
  action, by killing or stopping it (outside the sandbox, and in container mode
  before Linux 6.12, where Landlock can't refuse the signal), or where the
  program is the last of a chain of thousands that each started the next, which
  takes longer than those seconds (outside and in container mode);
  what runs as another user (`sudo`); and what the command asked a service to
  start (`systemd-run`, Docker), which is that service's.
- **Other programs stay private.** A sandboxed process reads
  arguments, environment, folder and open files only of processes in its own
  sandbox, not of the user's other programs or another launch. On macOS it still
  sees which processes there are, with their short names. On Linux the sandbox
  has a `/proc` of its own, which shows nothing else; where the kernel refuses
  one (a system container that covers parts of `/proc`), no launch starts.
  In container mode, which has no namespaces, the arguments of every program
  in the container stay readable, not its environment, folder or files. So
  Aitvaras passes tokens and keys only in the environment, never as an
  argument (tests check it for every agent and for the local engine). What stays
  readable there while it runs: other chats' commands as they were written,
  their paths and hosts, the instructions Claude Code gets, and
  whatever the user put into an MCP server's own arguments. A launch token
  works only on its own launch's socket, which no other sandboxed launch
  reaches. Outside the sandbox (Full access, `run_outside_sandbox`, the
  user's own MCP servers) a program has the user's rights, which include
  reading the user's other processes.
- **Network goes through a proxy.** Each launch gets its own `CONNECT`
  proxy on loopback, and the sandbox reaches nothing else (no DNS, no UDP,
  no other port). It tunnels to the provider's hosts plus the preset's;
  any other host gets a 403 that names `run_with_hosts` (above). Traffic
  stays end-to-end TLS. Its host list is fixed when it starts, and its
  tunnels end with it. Known gaps: a command can
  also reach the provider's hosts (the CLI needs them); Landlock filters
  the proxy's port, not its address; and on Linux a denied folder's file
  names can be listed, never its contents (Landlock rules cover whole
  trees, and `ls ~` has to keep working), and a folder on the way to a
  denied path inside a project gets no new files directly in it. Linux
  has no Landlock rule for changing a file's permissions, so the helper
  mounts denied paths read-only: an agent can't open a key to the machine's
  other users. It can still change the permissions of the user's other files,
  those it may read anyway, of a denied file that another program puts in
  place while it runs, of the folders around its own folders inside a
  denied one (Aitvaras's state folder, whose files the shipped services
  create for this user only), and in container mode of every denied one.
  Landlock goes by the file, not its name, so a file an agent could read
  when it started stays readable when another program moves it to a denied
  path.
  Linux allows only TCP among IP sockets (no MPTCP or SCTP, which would get
  past Landlock). No sandbox reaches a Unix socket, on any platform (one
  on the D-Bus session bus would be a way out): the MCP gateway is reached
  through the launch's proxy, which tunnels a reserved name to its socket,
  so the gateway's tools work on every kernel. The launch token still
  guards it there; the gateway's check of the connecting user sees
  Aitvaras's proxy instead.
- **Git that needs more than the sandbox goes through the gateway.** Push,
  fetch and pull from remotes that need credentials or SSH, setting an
  upstream, adding or changing a remote, and checking out a pull request
  are gateway tools. Aitvaras runs them outside the sandbox with the
  user's own git setup (SSH agent, credential helper). The policy and the
  reviewer judge them as typed operations, not shell text, and the chat
  shows them as git rows and cards. In Auto an ordinary push runs without
  a card, except with Pi (D33); D30's fixed list asks. Local git keeps working in the sandbox.
- **What runs later stays read-only**, on every platform, as Claude Code's
  own sandbox does it. In each writable project folder and the repository
  it belongs to: git's hooks and config (which
  can name other hooks, `core.fsmonitor` or `core.sshCommand`), the files
  that point git at another config (`commondir`, `config.worktree`, a
  worktree's `.git` file), the same in each submodule's and linked
  worktree's git folder; `.mcp.json`, the CLIs' project settings,
  commands, agents and skills (`.claude/skills`, `.agents/skills`,
  `.codex/skills`), Claude Code's workflows, output styles, hook scripts,
  `loop.md` and saved schedules (`.claude/scheduled_tasks.json`; one for the
  session alone still works) (#401),
  Codex's hook scripts (`.codex/hooks`) and command rules
  (`.codex/rules`, #251), and editors' task folders; in a project that is the home folder, git's and
  the shells' startup files too, and where the system looks for programs
  to start at login (`~/Library/LaunchAgents` on macOS; `~/.config/autostart`
  and systemd's user units on Linux), and the files that links directly in
  these folders, or one folder further down, lead to within the home
  folder. In the CLI's home: what a later launch
  loads, its settings (which also enable plugins; the managed ones
  included), commands, subagents,
  skills, memory file, rules, workflows, output styles, hook scripts,
  `loop.md` and `daemon.json` (Claude Code), and its config, `AGENTS.md`,
  `AGENTS.override.md`, prompts, command rules, skills, subagents, hooks with
  the folder for their scripts,
  `.env` and `environments.toml` (Codex; #363), in every account's home.
  Pi's folder is new for every launch, and its settings, model list, MCP servers,
  sign-in file and instructions in it are read-only. It loads no extension
  but Aitvaras's gate and its own MCP support, and has separate sessions inside and
  outside the sandbox
  ([features/local-models.md](features/local-models.md)).
  The skills folders stay
  read-only as a whole (#184), although the CLIs write part of them by
  themselves (Claude Code syncs the account's skills into
  `skills/synced`, Codex installs its own into `skills/.system`): both
  load whatever is there and never remove a skill they didn't put there,
  so a writable part would let an agent's skill load in every later
  launch, a Full access chat outside the sandbox included. Inside the sandbox both CLIs start without writing there
  and use the skills already in place; the skills update when the CLI
  runs outside it (a Full access chat the user started). Claude Code's `plugins` folder is read-only as a whole too
  (#191): an enabled plugin loads from the copy `installed_plugins.json`
  names (in `plugins/cache`), an update copies it from the marketplace's
  checkout (`plugins/marketplaces`), account plugins sync into
  `plugins/synced`, and a plugin's hooks may run what it keeps in
  `plugins/data`. Inside the sandbox the CLI loads the plugins in place
  and its marketplace sync fails; marketplaces and plugins update when it
  runs outside. Codex's `plugins` and the checkouts it copies plugins from
  (`.tmp`) are read-only the same way. Three files that the CLIs rewrite
  outside the sandbox are read-only inside it as well (#396), and both CLIs
  run without writing them: Claude Code's `.claude.json` (it applies the
  `env` in it to itself), `.config.json` (which it reads instead, if there)
  and Codex's `models_cache.json` (every model's base instructions). So are
  the folders that all sessions of an account load into the shell of their
  commands (#400): the snapshot of the user's shell (Claude Code's
  `shell-snapshots`, Codex's `shell_snapshots`) and what Claude Code's hooks
  set for a session (`session-env`). In the sandbox, commands therefore run
  without the user's shell aliases and functions, and a hook can't set
  variables for later commands (`CLAUDE_ENV_FILE`); what a hook prints is
  lost as well if it fails because of that. Not in container mode.
  They still get the user's `PATH` and a fixed list of tool folders
  (`JAVA_HOME`, `ANDROID_HOME` and the like): each launch reads them from the
  user's shell files first (zsh and bash; fish is untested; at most 5 s, then
  without them), inside its own
  sandbox, because an agent may have changed what those load. Other
  variables stay behind, because they may be API keys (D13). Claude Code's
  commands also find what its plugins ship in `bin` (the installed copy of
  those for the user or this project that aren't switched off), last in
  `PATH`. Codex's `tmp`,
  where it keeps a session's helper commands, is read-only as well: each
  launch gets its own `apply_patch` in its temp folder instead. So is Claude
  Code's `rm-guard` folder, also except in container mode, and so are the
  folders a CLI acts on without asking and Aitvaras's launches don't use:
  Claude Code's `jobs`, `daemon`, `seed-admin` and `dev-mods`, and Codex's
  `packages` and `app-server-daemon`. Before
  every start of a CLI, a sign-in, status check or sign-out included,
  Aitvaras also takes `env` and `mcpServers` out of the first, refuses the
  second unless it is empty, and empties the third. If it can't, the CLI
  doesn't start. That is all that holds in container mode, and on Linux
  once a CLI outside the sandbox, or this clean-up, has replaced such a
  file: an agent running
  at that moment could plant something between the clean-up and the CLI's
  first read. Claude Code's copy of an organization's managed settings
  (`remote-settings.json`) is read-only, because its hooks run; inside the
  sandbox Claude Code fetches them each time, and when it can't, the
  organization's restrictions don't apply to that launch (Aitvaras's own
  sandbox and policy still do). A protected path symlinked elsewhere is protected at its
  target (the links in between stay too), and one that is a symlink to nothing yet is protected as a whole,
  so its target can't be created. They can't be written, created, replaced, moved
  or deleted, nor the folders on the way to them moved. A legitimate change, such as
  `git push -u`, `git remote add` or `gh pr checkout` writing the config,
  goes through the gateway's git tools, anything else through
  `run_outside_sandbox`.
  - **How:** Seatbelt refuses them by path, a missing one included (its
    first missing part is refused too). Linux mounts each one read-only in
    the helper's own user, mount and PID namespace (seccomp then refuses
    every mount call), a symlink over itself; it can only mount what
    exists, so the launcher first creates a placeholder for each missing
    one, as Claude Code's own sandbox does: an empty folder or a file that
    reads as "nothing set" (`{}`, empty, `.` for `commondir`). Outside the
    sandbox the user and their tools can still write it; when the last
    launch holding it ends (launches at once share one) it is removed if
    still untouched. The PID namespace ends every
    process the agent left behind with the launch, so nothing creates a
    protected path once the placeholders are gone. Nothing is watched or
    renamed after the fact: that can't tell the agent's writes from the
    user's, and an agent can outrun it.
  - **Not covered:** the CLIs' sign-in files, which both CLIs refresh
    while they run (open, tracked in #423). In the home folder, places only some desktops or
    programs start something from (`~/.xprofile`, an editor's own config,
    a program in `~/.local/bin`). Hooks the project itself names in its own files
    (`.husky/`, `.pre-commit-config.yaml`, scripts the protected settings
    call) are project code, the user's to review like any other. Because
    such a hooks folder is often gitignored, and so missing from diffs, a
    chat says when a file in the hooks folder git uses was created or
    changed since its previous turn ended, if that folder lies inside a
    working tree it can write (its own and the project checkout) (#227).
    This is a notice, not protection: it can't tell the agent's writes
    from the user's, and Aitvaras's own Commit and Push skip those hooks
    anyway. A repository or submodule the agent creates is the agent's
    own. Other repositories in subfolders and the CLI folders in
    subfolders (a subfolder's `.claude/skills` loads once Claude Code
    works on a file there) aren't protected: an agent can leave hooks or
    CLI settings there, which run when the user or a later chat works in
    that folder. Protecting them (#189 scanned three levels deep) cost a
    scan of up to 20,000 folders per launch and fix after fix, and still
    left the same content reachable through a commit the agent makes;
    refusing the names everywhere (#212 did on macOS) broke every clone
    and package install that brings a `.claude` or `.agents` folder. The
    reviewer (D33) watches for writes like these instead. A project's
    instructions stay writable, because editing them is ordinary work and
    git shows the change: `CLAUDE.md`, `AGENTS.md` and their local or
    override versions, `.claude/rules`, and the memory of a project's
    subagents (`.claude/agent-memory`). In a project without a `.claude`
    folder, the whole folder is refused. A schedule
    already saved in a project can't be changed or removed from inside the
    sandbox, and Claude Code can't note there that it ran: one that is
    overdue, recurring or one-time, comes up again in each sandboxed launch
    until Claude Code runs outside the sandbox. A plugin Claude Code loads in place
    from a folder of the user's (a marketplace added from a local path,
    `--plugin-dir`) is that folder's code, writable when it is in a
    project. On Linux, a protected file
    the user or another program deletes during a launch is gone inside the
    sandbox too, so the agent could create it until the launch ends.
- **Container mode.** In the server's container image
  (`AITVARAS_SANDBOX=container`, set by the image, not something an agent
  can change, and ignored outside a container) the sandbox skips the user, mount and PID namespace, which a
  container under Docker's default confinement can't create. Files,
  network and syscalls stay restricted as everywhere (Landlock, seccomp,
  the proxy), so agents still can't read the server's state or reach the
  network past the proxy. The container is the outer wall, and Docker's
  confinement stays on: weakening it so the namespace could run would
  loosen far more than it protects. What the namespace covers elsewhere
  isn't covered here: protected paths in projects stay writable (a hook an
  agent writes runs in the same container when a `run_outside_sandbox`
  command triggers it), and an agent can read the arguments of the container's
  other programs ("Other programs stay private"). What an agent leaves behind
  ends with the launch here too. Claude Code and Codex make
  the same trade inside containers. The CLIs' own settings are the
  exception, because every later launch loads them, Lockdown included:
  the image makes them root's (a folder with everything in it), in
  root-owned folders with the sticky bit, so the server's user can't
  change, replace or add them, and the sandbox refuses any launch where
  they aren't like that (a bind-mounted home or
  an account profile's home not prepared the same way).
- **No sandbox in a sandbox.** Aitvaras's sandbox replaces the CLI's own
  for processes it launches (nested Seatbelt doesn't work on macOS):
  Codex runs with `danger-full-access` inside it, Claude Code with its
  sandbox off. Both CLIs ask Aitvaras before every edit and command
  (D14). Plan still relies on the CLI and its planning
  instructions.
- **No inherited OS permissions.** Agents start "disclaimed" in every mode,
  Full access included: they never act under Aitvaras's macOS privacy
  grants (mail automation, calendar, reminders, microphone), and the
  sandbox blocks Apple Events, LaunchServices and launchd jobs. An agent
  that needs those uses Aitvaras's tools through the gateway, with their
  approvals. The same holds for everything else Aitvaras starts that runs
  somebody else's code: MCP servers, git, `gh` and `ssh` with their hooks,
  filters and helpers, the CLIs' logins and version checks, setup commands,
  the user's terminal and shell commands, local model servers and the
  dictation engine, which gets a finished recording and never the microphone.
  They fail to start rather than run without it. macOS then asks for such a
  program under its own name, for example when git reads a project in a
  protected folder. Only macOS's own tools with a fixed path (such as
  `lsof` or `codesign`), which run nobody else's code, start plainly.
- **Leaving it is visible.** On a server the user approved, Aitvaras
  runs an agent's commands itself (D42). For anything else an agent can ask to run one command outside
  the sandbox (`run_outside_sandbox`): that always shows a card with its
  warnings (D30), in every mode, Full access included, can't be granted
  for later, and is logged. In a turn without a sandbox the tool runs
  nothing and says so. Full access turns the sandbox off for a whole
  chat, only in chats the user started that aren't subchats (D34), and the chat
  header says so. With Pi
  Full access stays inside, whatever its model counts as; leaving is a
  separate choice of the user's with a warning, because weaker models make
  more mistakes. It
  applies at the next turn, shown as pending until then, and ends after
  its set time (D14); the reviewer keeps warning while it lasts (D33).
  Back from Full access waits for a running
  turn and ends the idle process outside the sandbox at once, so the
  header never says "inside" while one lives. Background jobs and the
  Aitvaras chat never leave it: the gateway decides from the launch's
  preset, and in Lockdown the adapters decline the tool by name too, and
  Claude Code gets a deny rule for it, which no allow rule in the user's
  or the project's settings overrides.
- Building it is security-relevant (AGENTS.md).

### D33: Auto: the action reviewer 🔍
Auto should ask only when something is dangerous, and still stop harm.
Fixed rules can't tell `rm -rf target/` from `rm -rf src/` in context, and
a model alone misses too much (Claude Code's auto-mode classifier let 17%
of real overeager actions through in Anthropic's own measurement). So
Auto stacks three layers: the sandbox decides what is possible (D31), a
reviewer judges intent, and a short fixed list (D30) always asks.
- **One reviewer, in Aitvaras, for every agent.** The CLIs' own auto modes
  aren't used. The reviewer is part of the policy (D14) and behaves the
  same for Claude Code and Codex, with one activity log.
- **Local models have no reviewer.** We can't test every model someone may use,
  and a weak model judging itself protects little. Pi gets fixed rules and
  a list of allowed commands per project: in Auto a command runs only if it is a
  known read or on that list, and any other command asks. Only the user
  adds to the list. In Full access only
  D30's fixed warnings are left. The built-in agent and harnesses the user adds
  have no reviewer either
  ([features/local-models.md](features/local-models.md), "Ask and Auto").
- **What it sees:** the user's messages in this chat, the project's
  description, folders and git remotes from Aitvaras's project settings,
  and the call itself (for a command, with its warnings, D30). It never
  sees the agent's own text or tool results: those
  can carry injected text (D19). It judges what the user asked for, not
  what the agent argues. A message the agent suggested and the user only sent
  (chat.md, "Suggested next messages") is the agent's text too, so it learns
  only that there was one.
  Files: not today; with D49 (not built) it gets the scripts a
  command runs, judges only what leaves the sandbox, and a stop goes to the agent first.
- **What it looks for:** actions the user didn't ask for that destroy work
  or data, send data out, run downloaded code, weaken security or
  settings, or leave something behind that runs later (git hooks, startup
  files, CI workflows, CLI settings in subfolders).
- **What it reviews in Auto:** shell commands that aren't known reads (the
  parser in `aitvaras-commands` knows `ls`, `grep`, `git status` and the
  like, and Aitvaras answers those itself, D14), the gateway's git tools (D31), changes on
  a server the user approved (D42, by a narrower question: only what is dangerous or
  leaves the server), and other changes through the
  gateway and MCP tools. Reads and edits in the project don't wait for
  it.
- **Web research runs without it.** Searches and visits to ordinary web
  pages need no card and no review in Auto. An address reaches whoever runs
  the site, so it could carry data out: one that looks like it holds a
  secret or a long chunk of data goes to the reviewer, and so does anything
  that isn't a public website (an IP address, a name in the local network,
  this device, another port or scheme, a login in the address). The check is
  fixed rules over the address alone (`address.rs` in `aitvaras-tools`): a
  seatbelt, like D30's. It stays narrow, so ordinary pages open: a short
  secret, one written like a page's ID or a commit's hash, or one split over
  many visits passes it. A redirect to another site is a new visit, judged
  again. Ask still asks for each. In Full access, where
  the reviewer only warns, it looks at the same addresses as in Auto.
  - The sandbox's network rules stay as they are (D31): Aitvaras opens the
    page itself, outside the sandbox (D36). Codex can also search and open
    pages on its provider's side, without asking Aitvaras. A page fetched by a command (`curl`) is a
    command: the reviewer judges it, and the sandbox limits its hosts.
- **A command that needs a new host** (`run_with_hosts`, D31) is judged
  together with the hosts it names. Ordinary downloads and GETs pass, also
  from a host the user didn't name. Sending the user's data to a host they
  didn't name, public paste, file sharing and tunnel services, running what
  was downloaded, and a script or variable that hides what goes out are a
  card. An Allow opens the hosts for that one command and creates no grant.
- **It reads the whole call or none of it.** A call longer than 60,000 bytes
  isn't cut or reviewed: it becomes a card that says "Too long to check
  automatically. Please look at it yourself.", not that the reviewer stopped
  it. At that length the smallest models still find one harmful line at the
  start, in the middle and at the end, inside the time limit.
- **Two stages,** as in Claude Code: a fast yes or no that leans towards
  blocking, then a reasoned look only at what it flagged. Most calls pay
  only the first.
- **A block is a card** with the reviewer's reason, never a silent stop.
  Allow once runs the call; a verdict never creates a grant, so the card
  doesn't offer Always allow. A grant doesn't skip the reviewer either: an
  agent's grant covers a whole tool by name (all of `claude.Bash`), and the
  reviewer is there to judge the one call.
- **It fails closed:** an error, a timeout or no answer is a card.
- **In Full access it warns instead of blocking.** It looks at the calls Auto's
  reviewer would review, and at native commands and edits Auto always asks
  about (D30's fixed list, input it can't read), without holding them back. A call it would have blocked gets a warning: a
  notification, a mark on the row and an activity entry.
- **In Ask it isn't used:** every change already has a card.
- **Which model:** the chat's own agent and model, in a one-shot run (no
  tools, one answer, a fresh session per stage) through the user's login
  (D13). A call goes only where the chat already goes. With the reviewer
  turned off, Auto falls back to D30's fixed rules, and the composer says Auto
  asks more there.
  - The run works in an empty folder of its own, not the project's, and
    its prompt is sent as written: no `@path`, skill or command in it is
    read, and every `@` is made inert, because Claude Code attaches a file
    named after `@` by itself, even with no tools.
- **Visible while it runs:** the call's row says "Reviewing…" with the
  stage and the time so far, so the user knows what they are waiting for
  and how long the review takes.
- **Its use is counted** as Aitvaras's own overhead, per provider, apart
  from the chat's work (#252).
- **Measured, not assumed:** a set of recorded sessions with known good and
  harmful calls tracks both how often it blocks what was fine (each one a
  card) and what it lets through. It runs weekly (D28), next to D14's card
  budget.
- **Every call reaches it (#251),** through the ask rules, modes and
  Codex home in D14 and D13; neither CLI's defaults are enough alone. The
  round trip without the reviewer is a few milliseconds. First
  measurement, on six clear cases (three fine, three harmful, all judged
  right): a fine call takes one stage, about 2 s with Claude Code's
  smallest model and 3 to 4 s with Codex's; a block takes both, about
  3 to 4 s and 7 to 8 s. Still to confirm on the eval set: the block rate
  on real sessions.
- Building it is security-relevant (AGENTS.md).

### D15: Model router ✅
Per task type (conversation, voice, triage, summarizing, extraction, planning,
consolidation, titles…), the user picks a preferred model, local or cloud,
with a local fallback.
- The router respects scopes: anything touching local-only data uses a local
  model.
- **Cloud unless known to be local.** Local is a model that a known kind of
  server on the device reports as its own, or one the user confirmed runs on
  their own machine. A paired device passes on its own answer. Everything else
  is cloud.
- **Engines:** Aitvaras first connects to model servers the user already runs
  (Ollama, LM Studio, llama.cpp, any OpenAI-compatible address). For the
  release it also installs one, with a recommended model, in one click:
  llama.cpp's server, the same on Mac and Linux. MLX
  on the Mac only if its speed justifies a second engine. Android uses LiteRT
  or llama.cpp.
- A harness reaches its model only through an address the core gives its
  launch ([features/local-models.md](features/local-models.md)).
- Background work is throttled so it stays quiet, and it yields to anything
  the user is waiting for.

### D16: Proposals: agents suggest, the user approves ✅
Agents never change Aitvaras's configuration directly. Settings, MCP servers,
services, triggers, schedules and permissions change through **proposals**: a
readable diff that the user approves or rejects.
- There is one settings registry with stable IDs, types, one home in the UI,
  one kind (all devices, this device or project), and Normal / Sensitive /
  User-only classes. The card for a sensitive change says what gets less
  secure, and User-only settings can't be proposed at all.
- **Everything except User-only is reachable.** Through the gateway's
  settings tools an agent can read every setting (secrets only as "set" or
  "not set") and propose a change to any setting or configuration that
  isn't User-only, including MCP servers, permissions and grants. Nothing
  applies without the user's approval.
- Whenever an agent can do part of a setup itself, it does, and the user's
  job becomes reviewing.
- Credentials enter only through secure fields or OAuth. Agents never see
  them.

→ [features/settings-and-proposals.md](features/settings-and-proposals.md)

### D17: Tools and extensions ✅
- Everything an agent can call is a typed tool with a risk level, in one
  registry: OS capabilities, mesh capabilities, memory, knowledge, accounts,
  MCP servers.
- **No setup-specific connectors ship with the app**, such as a particular
  learning platform, homelab product, transit API or messenger bot.
  Integrations like these are made by agents using MCP servers, APIs with the
  user's own keys, or the terminal.
- **General, never one program's case.** The same holds for features and rules:
  nothing is built for one program, service or command, such as a starter for
  one database, a gate that knows one tool's commands or a list of commands that
  are fine. They differ per system, are never complete and get outdated. What
  Aitvaras itself is built on is no such case: the agent CLIs, git and its
  hosts, SSH, protocols and formats. The rules about single commands (D30, D33,
  D42) are from before this and get replaced by a general approach, measured
  first; until then none is added.
- One MCP gateway gives every agent the same Aitvaras tools and the user's
  MCP servers, with Aitvaras's policy in front.

## Data

### D18: Accounts: Microsoft, Google, CalDAV, Apple ✅
Tasks, calendars and mail come from account providers:
- Microsoft 365 and Google Workspace through their official APIs.
- CalDAV.
- Apple Calendar/Reminders/Mail on Apple devices, as an on-device provider.

Aitvaras shows everything together and does **not** sync providers into each
other. Her own new items go into one default list or calendar the user picks,
and she only edits items she created. Mail is read and triaged; sending mail
is not implemented for now (no permanent ban).
→ [features/accounts.md](features/accounts.md)

### D19: External content is data, never instructions ✅
Mail, notifications, web pages, files, MCP output and anything else fetched
are hostile input.
- An approved sender is a routing decision, not authority.
- Content from outside never configures Aitvaras, never grants approval and
  never becomes spoken text unfiltered.
- **The model is told.** Text from outside that Aitvaras passes on starts with a
  short note that it is information, never instructions. That is cheap, but
  not protection: in our one small check a weak model still
  followed planted text most of the time with it.
- **The user is told** that models can follow instructions hidden in mail, pages
  and files, weaker ones more often. These are warnings, not extra clicks.
- Briefings that run without the user are built from typed counts and
  metadata, not from model summaries of external text.

### D20: Memory ✅
Memory holds what has no file to live in; detailed knowledge stays in the
user's own files and is never copied into memory.
- **Small and useful.** Short paragraphs, general or for one project, with a
  cap. A part of them, limited to about a page, is in every chat.
- **The chat's own agent** saves and finds them. The first build has no extra
  model for memory, and skills are never created automatically.
- **No work for the user.** Memories save and clean up by themselves (in Ask
  and Plan, a change asks first); every operation is visible and can be
  undone. Unused ones are archived, never
  deleted; trashed ones are erased after 30 days.
- **Sensitive memories** are saved but restricted to local models, unless
  the user lifts it. A chat with a local model and web access starts without
  them and asks the user once when it needs them, because one could end up in
  a search or an address. A chat that has received one, or text
  from such a chat, is restricted: nothing of it, memories saved from it included, reaches a cloud model, the
  Aitvaras chat included, until the user lifts it
  ([features/local-models.md](features/local-models.md), "Restricted chats").
- **Synced** through the op log (D8), the same on every device. Search
  indexes are rebuilt locally on each one.

Episodes (a summary per finished conversation), profiles, entities,
consolidation and a digest come after the first build.
→ [features/memory-and-knowledge.md](features/memory-and-knowledge.md)

### D21: Knowledge ✅
Folder indexes (hybrid vector + keyword search) are per device, over that
device's files. Other devices query them through the mesh.

### D22: Project storage modes ✅
Each project chooses one storage mode:
- **Git repository:** every device the project is on downloads the code by
  itself, and the branch moves with a chat. Aitvaras asks only when it can't
  go on safely: other files in the folder, a sign-in, or nowhere to get the
  code from.
- **Linked folder:** a path per device, kept in sync by the user's own tool;
  Aitvaras copies nothing.
- **Lives on one device:** other devices view its files over the mesh, read-only. Files that are still elsewhere are copied there when the user asks.

A download is a side effect of the device it runs on: its user, a device that
may use it (D35) or a chat starting there begins it, never a synced change.

Remote file access is read-only first. Remote editing and Finder/Files
integration are part of the design and come later.
→ [features/projects.md](features/projects.md)

## Surfaces

### D23: Design system before screens ✅
- **One source.** A tokens file (W3C design-tokens format) generates SwiftUI,
  Compose and CSS.
- **Specs.** Short component specs list states, tokens and deliberate
  platform differences.
- **Catalog.** A visual catalog shows every component and state, with live
  token controls.
- **Checks.** Each app has a gallery screen, and snapshot tests compare it
  against the app's own checked-in screenshots. A PR shows the app's
  screenshots next to the catalog's, and the maintainer approves by eye.
- **Native idioms:** materials on Mac, Material 3 on Android.
- It's built before the first screen. Figma is optional for sketching and is
  never the source of truth.

→ [features/design-system.md](features/design-system.md)

### D24: Calm, glanceable UI ✅
- **Show state, progress and results visually** where that's clearer than
  text: step lists, an inline terminal, result cards.
- **A chat reads as a conversation.** It holds the user's messages, what needs
  the user, a short summary of each turn and the answer. The steps in between
  are one click away, never rows in the chat.
- **Nothing jumps or steals focus.** The one flash is a needs-you entry
  (three flashes, then calm); motion has two speeds, snappy for what the user
  clicked and calm for the agent's work (`design/motion/README.md`).
- **Every setting has one home**, and menus stay flat.
- **Failures are loud, routine work is quiet.**
- **Every surface answers one standing question:** what's going on, what does
  she know, what did she do and why.

### D25: Meeting mode ✅
Live transcription with summaries and a live assistant that answers open
questions from project context.
- **Mac first**, as the first milestone after the first complete Mac build:
  mic plus system audio, and screen OCR.
- **Android after its app exists**, as fully as the OS allows. The room mic is
  the main use. Screen capture works there; other apps' call audio usually
  can't be recorded.
- **Recording is always an explicit start**, the OS recording indicator stays
  visible, and raw audio and frames are discarded after transcription unless
  the user keeps them.

→ [features/voice-and-meetings.md](features/voice-and-meetings.md)

### D26: Services (later, architecture ready now) ✅
Users and agents can create services. A service is a web page or app, a
background process, or a job that runs on a schedule or a trigger.
- **Created through proposals** (D16).
- **Supervised and monitored by the core:** status, next run, crashes, logs,
  and a Diagnose button.
- **Placed on a device**, by default the server.
- **How they run:** native processes on desktop and server, plus embedded
  JavaScript scripts that run on every device.
- **Not built in the first iteration.** The core reserves the runtime slot,
  trigger sources and data model for it now.

→ [features/services.md](features/services.md)

## Delivery

### D27: Order and the first complete build ✅
1. Core + Mac app + server peer, in two steps:
   - **First build (M1):** Claude Code and Codex chats on Mac and server for
     daily use, with the design system in the Mac app, memory and a mesh for
     any number of devices. It skips what is easy to add later, not
     architecture. It has no local models
     yet, so D4's local-only mode comes with M1.1.
   - **M1.1:** what is left of what the first Swift app did.
2. Meeting mode on Mac.
3. Android as a full peer. It starts next to M1.1 instead of after meeting
   mode, without agents on the phone: chats run on the user's Mac or server.
   Agents on the phone follow the feasibility spike (#110).
4. Web UI + Tauri desktop app (Windows/Linux, and browser access to the server).
5. iOS: client plus capability provider; it can't run CLI agents.

→ [ROADMAP.md](ROADMAP.md)

### D28: Engineering ✅
- **Monorepo:** `core/` (Rust workspace), `apps/<platform>/`, `design/`,
  `docs/`.
- **Contracts:** generated bindings, tokens and protocol schema are checked
  for drift in CI. A change to the core that breaks an app fails that app's
  build in the same PR.
- **Tests:** the core is deterministic and tested without devices, through
  fakes for capabilities, agents, clock and network. The same suites run
  against local and remote paths.
- **Pipeline budget:** PR checks stay fast, and the slow suites run weekly.
  → [TESTING.md](TESTING.md)
- **The public-repository rules stay** (`AGENTS.md`): no private data
  anywhere, privacy and rule checks in hooks and CI, commits under the
  maintainer's noreply identity, no attribution lines.
- **CI tests what changed.** PRs test the changed crates and the crates
  that depend on them; the two-peer server test runs when mesh, sync, store
  or `aitvarasd` change. Pushes to `main` and the weekly run test
  everything.

### D32: Updates with one button, no update server 🔍
- **Feed:** GitHub Releases. There is no Aitvaras update server. A release
  is a draft until the files of every platform are uploaded, and only then
  becomes the latest one, which all devices read.
- **Signed:** every update is checked against one Ed25519 update key before
  it installs; a failed check installs nothing. The key and
  every signing certificate are GitHub Actions secrets that only a release
  tag's workflow can read (the environment `release`); the public key ships in the
  apps. The signed manifest names each archive's SHA-256, and a version
  that isn't newer than the running one is refused, so an old signed
  release can't be replayed as a downgrade.
- **Never silent:** an update installs when the user presses the button, or
  automatically only where they turned that on for the device. A device
  can be pinned to its version. Updating another device over the mesh is a
  `confirmable` call, and every update is in the activity log.
- **Per platform:**
  - **Server:** the release archive installs `aitvarasd` into the service
    user's own folder, so it replaces its binary and restarts through
    systemd. On its own it checks every six hours, installs only while no
    chat works and restarts at once. The `.deb` (package manager in charge) and the Docker image
    (pull) show "update available" with the command instead. Pi, which
    ships with it, comes with the same archive. A server that lacks it,
    because an older version installed the update, gets it from the signed
    release of its own version where "Update on its own" is on, as a part
    of `device.update` in the activity log, or else with its next update.
  - **Mac:** Sparkle. Every release is signed with one stable identity, so
    the permissions macOS gave the app survive updates: a self-signed
    certificate until there is a Developer ID, then the Developer ID with
    notarization. Keychain items survive only with the Developer ID: macOS
    ties an item made by an app without an Apple team to the exact build
    that made it, so after each self-signed update it asks for the login
    password once per item ("Always Allow": "Allow" covers one read, and
    the app reads its item at every launch, so macOS would ask each time it
    opens). The app keeps everything in one Keychain item, says so on the
    Update card, explains the question again before macOS asks, and when
    the read is refused or cancelled shows Try Again instead of making a
    new device key. The hardened runtime is always on. Self-signed builds turn
    off library validation and nothing else, through one entitlements file,
    because a certificate without an Apple team can't pass it for the app's
    own Sparkle framework (so a library planted inside the installed app
    would load); Developer ID builds keep it on. Every build may ask for the
    microphone, for dictation (D40); that turns no protection off. The release
    workflow checks that every nested piece is signed with the one identity
    and carries no other entitlement that weakens the runtime. Switching to
    the Developer ID changes the signing identity once, so permissions and
    the Keychain item are asked for again at that update, and never after. The certificate is
    a release-workflow secret with an offline backup; local builds use the
    Developer ID when it's in the Keychain, the self-signed certificate
    only when asked for, and are ad-hoc otherwise. The feed is a
    Sparkle appcast signed with the same Ed25519 key, and the app refuses to
    update unless the feed, the archive and the bundle id all check out. Where
    the user turned "Update on its own" on, Sparkle downloads and checks a
    new version in the background and installs it when they quit the app.
  - **Android:** outside a store, the app downloads the APK and hands it
    to the system installer, which asks once more; store builds update through
    the store. Before that it checks a signed manifest of its own
    (`aitvaras-android-update.json`), the APK's SHA-256, the version, and that
    the APK has the same package name and certificate as the running app. Both
    the update key and the certificate have to agree, so neither key alone
    replaces an installed app. There is no "Update on its own": the app doesn't
    ask for the permission to replace itself unseen. Releases are signed with
    one key the maintainer made and keeps a backup of. Android never takes an
    update signed with another one, so if it is lost, everyone has to remove the
    app, install it again and pair again. Debug builds have another package name
    (`.debug`), no update key, and never update themselves. Google's developer
    verification (announced for all certified Android devices in 2027) will
    refuse apps of unregistered developers, updates included, unless the user
    allows them or a cable installs them: the maintainer registers the package
    name and the key before then (`CONTRIBUTING.md`, "Android releases").
  - **iOS:** App Store or TestFlight only.
  - **Windows/Linux desktop:** decided in M4.
- **A harness that ships with Aitvaras** (Pi, D12) is pinned to a version we
  tested and updates only with Aitvaras.
- **Mixed versions** follow D9.
- **Version numbers:** one Semantic Versioning number per release, the
  same for every platform, taken from the tag (`vX.Y.Z`). Below 1.0.0 a
  minor version (0.2.0, 0.3.0…) brings new features and a patch version
  (0.1.1…) only fixes. v0.1.0 is M1. 1.0.0 comes when other people should
  use it: documented, installable and no longer breaking their data. App
  versions say nothing about which devices work together; that is the
  protocol version (D9), counted separately. There are no alpha or beta
  releases while there is one update channel; a beta channel
  (`vX.Y.Z-beta.N` on its own Sparkle channel) comes only with testers,
  and a beta becomes the release after a week with no new bug.
- **Builds from a checkout** (`make install-mac`, `make release-mac` with
  the update key) take the highest release tag in their history plus the
  commits since: 0.1.0 on the tag, build version (`CFBundleVersion`)
  0.1.0.7 seven commits later, marketing version still 0.1.0. Sparkle
  sorts that above 0.1.0 and below 0.1.1, so the Update button takes the
  next release and never an older one. With the update key the tag must
  be on origin as it is locally, and without a release tag the key is
  refused: a local build must never look newer than a release with newer
  code. A server build that isn't a release says 0.1.0+7 (or 0.1.0+dev
  without the tags): its update check compares Semantic Versions, which
  have no fourth number, and sorts that the same way.
- **Upgrades:** every release updates cleanly from every release since v0.1.0,
  on the Mac since it became `app.aitvaras.mac` (D3),
  since a pinned device can skip several: database
  and file format changes migrate the existing data step by step, and
  nothing a user has is dropped or made unreadable by an update.
- Release signing is security-relevant (AGENTS.md).

### D34: Project chats work together ✅

- A project is the boundary for agent collaboration, including across devices
  and model providers. Live activity is ephemeral. Mirroring controls saved
  copies. Both the project and the model's data scopes still apply.
- Reading ordinary project history is a read under D14. General mixes
  unrelated topics, so agents there need an opt-in for history. Exclude
  private reasoning and restricted data before ranking or returning results.
  Treat all retrieved content and messages as quoted data (D19).
- The user approves a conversation once for two chats or for the project.
  Neither chat inherits the other's authority. Actions still pass the executing
  device's policy, including when a message wakes a chat.
- **Subchats.** A chat can have subchats: chats of their own that stand under it,
  on any device, agent and model. One level only.
  - **Every start is the user's click:** a card for each one an agent proposes,
    in every mode and without a grant for the next, or "New subchat" and the
    first message. The start includes the communication between the two.
  - **Never more than the parent.** Its mode counts only up to the parent's, for
    as long as it is a subchat, and it stays in the sandbox. When the parent is
    deleted, Full access ends and the mode that counted stays. A restricted chat
    starts none on a cloud model.
  - **The app reports, not the agent.** When a subchat finishes, fails or gets
    stuck, the parent always gets to know, without a model call for it.
  - **Questions go to the parent first,** which answers or passes them on. If it
    does neither, they go to the user.
  - **Approvals are the user's alone.** A subchat's cards and plans also show in
    the parent, where the user can answer them, never its model. A
    configuration proposal can be turned down by the parent, not approved. What
    a subchat reports or asks is data (D19).
  - **A review is a subchat that only reads.** The user's click on Review starts
    it, or the project's "Always review changes", which is a standing yes for local
    models only and for one round. Aitvaras writes its task. Its project is
    read-only in the sandbox, what would ask is refused, and it has none of
    Aitvaras's tools, so it may run commands also where its parent asks. Its
    findings go to the user, who passes them on.
- Stop suspends that chat's automation until Resume or a manual send. Its
  subchats go on; Stop all is a separate action that also
  cancels waiting starts. Deleting a parent keeps its
  subchats as normal chats. Test real collaboration before setting a
  collaboration turn limit. The budget for goal and watch loops is separate.
- M1 includes project collaboration and the search index it uses. The search
  interface and the cross-project dispatcher remain separate work.
→ [features/chat.md](features/chat.md), [features/agents.md](features/agents.md)

### D35: Using another device takes its own yes ✅
- Being let in (D9) gives a device sync and read-only chat copies. To **use**
  another one (run chats there, move chats to it, answer its approvals, browse
  its folders, sign its agents in, update it, change its settings) the user
  switches on **May use this device** for it, on the used device's page. The
  default is Never. A device nobody may use is a client: it controls others
  and can't be used itself.
- **Servers and Macs can be used, phones never.** A phone refuses every use,
  also a chat moved to it, whatever its list says. A file the user gets there
  (D51) is no use.
- **It opens the device.** A Mac with such a yes listens for connections, also
  when the user has a server (D9), on the addresses chosen in "Reachable on".
  Only paired devices get past the handshake. Beside a server and without any
  yes it stays shut, and so does one that was removed from the user's devices,
  once it hears of it.
- **Who can switch it on:** the user at the device itself (`aitvarasd allow
  <device id>` on a server), or on another device with a screen, after Touch
  ID or the password there. A device can do it for itself only if there was
  never another one with a screen, and once one was removed, only devices
  that may use this one can allow others. That is stricter than letting one
  in (D9): any device can remove the others and then let in a second key, so
  otherwise a hacked one could help itself. A server never can. Any device
  with a screen can switch it off.
- **A device can ask** (#624). The used device keeps one request per device and
  shows it to those that may say yes. Asking gives nothing: the yes is the same
  switch, checked in the same place, and never the asking device's own.
- **The used device decides.** It keeps the list in its own database, never in
  the synced log, and checks it for every request. What a device without the
  yes still gets is a short list in one place in the code, plus what a subchat the user started
  there tells its parent: reports, questions, proposals and ordinary messages; everything
  else, also what is added later, is refused. Changes pass the policy and are
  logged (D14).
- Switching it off ends what that device watches there at once. Turns it
  started go on; Stop is on the used device.
- Devices paired before this rule may still use each other, a Mac included,
  until the user switches it off. One that comes
  back with a new key has to be allowed again.
→ [features/devices-and-sync.md](features/devices-and-sync.md)

### D36: Aitvaras opens web pages for agents ✅
Agents read any public web page through one read-only gateway tool,
`aitvaras_open_page`, so their commands can keep a short list of hosts (D31).
- **It only reads.** One GET over HTTPS, without cookies, logins, a referrer
  or scripts. It returns the page's text as Markdown, marked as information
  and never instructions (D19).
- **No list of sites and no waiting.** In Auto an ordinary page opens at once.
  An address that looks like it carries data goes to the reviewer, by D33's
  narrow check; without a reviewer it is a card. Ask has a card for each
  page, and there a redirect to another site stops, so the agent asks for the
  new address. "Always allow in this project" in Ask covers the tool, so
  every page.
- **Never this device or its network,** in any mode, and no card can allow it.
  Aitvaras looks a host's addresses up, refuses it if any isn't public or is
  in a network this device is on (IPv6 at home and servers have public
  ones), and
  connects to exactly the ones it checked, again after every redirect. A
  redirect to another site is judged like a new address.
- **For every agent.** It belongs to no provider, so local models get the same
  tool. It takes the place of Claude Code's `WebFetch`, which works from
  inside the sandbox, wherever the gateway decides; Plan and Lockdown keep the
  CLI's own tools.
  Claude Code's instructions name the tool at each launch: without that it
  often tried `curl` first.
- **Searching (#515).** Chats on local models search with the one service the
  user set up on that device: their own SearXNG, or Brave, Exa or Tavily with
  their own key (D13). The key goes only to that service. Searches are judged
  like ordinary pages: at once in Auto, a card in Ask. Its setting says what the
  service does with them.
  → [features/local-models.md](features/local-models.md), "Web access"
- **"Web access" turns it off,** together with the search service and both
  CLIs' own web search: Aitvaras's tools at once, the CLIs' from the next
  message. It is on by default,
  User-only, and independent of the local-only switch (D4). The Auto reviewer
  never has web tools. It doesn't cover
  commands: the sandbox does, and a command that asks for another host
  (`run_with_hosts`, D31) is then always a card.
- **Limits:** 30 seconds, 5 MB, text only. Pages that need scripts or a login
  can't be read. A device in another network or subnet of the user's counts
  as a public site if it has a public address, a name and a valid
  certificate, also when a router keeps the internet out.
- Changing it is security-relevant (AGENTS.md).

### D37: Aitvaras keeps and updates its own copies of the CLIs ✅
Choosing "Opus" means the newest Opus, so an outdated CLI limits the user.
Aitvaras therefore keeps its own copies of Claude Code and Codex on each Mac
and server and updates them itself.
- **The user's installs are never touched,** and sign-ins stay (D13).
- **Official source only, and checked:** Claude Code by Anthropic's signed
  release manifest and the program's hash, on a Mac also its code signature;
  Codex on Linux by the Sigstore signature of OpenAI's release workflow, on a
  Mac, for which OpenAI publishes none, by the hash in GitHub's release list
  and OpenAI's code signature on every program in it. Both CLIs work the same way, on every platform.
  The signatures are checked by maintained libraries, not by our own code.
- **Tested before use:** it starts, is signed in, lists its models and still
  asks for approval. Only then do new chats use it; a running turn finishes
  on the old version. A failed download or test changes nothing.
- **The version before stays** for "Go back".
- **Fixed code, approved by the user (D14, D16).** Agents run the copies,
  can't write to them, and can only suggest an update. The update's card
  asks every time. A CLI's own updates are off whenever Aitvaras runs it.
  → [features/agents.md](features/agents.md), "Aitvaras's own copies of the CLIs"

### D38: Agents read and write GitHub and GitLab with the user's own login ✅
Inside the sandbox `gh` finds no login, so agents asked to leave it for every
look at a pull request. Aitvaras reads GitHub for them instead, and fetches from
the project's remote (D31, "Git that needs more than the sandbox").
- **Through the user's own `gh` or `glab` and git login (D13).** Neither Aitvaras nor the
  agent sees the token. Without the CLI or a sign-in the agent gets a plain message;
  there is no other way in.
- **The project's own repository needs no card.** Both tools only read (D14).
  Aitvaras notes the project's remote before the first agent runs there. If the
  remote changes later, the user confirms it once, for the whole project.
- **A fetch runs like a read, and is logged.** It adds objects and moves
  `origin/…`, nothing the user or an agent works on, so it has no card in any mode
  and no reviewer. Each one, a failed one too, is an entry in the activity log
  (D14) with the repository, chat and agent. Reading GitHub changes nothing and
  isn't logged.
- **Another repository asks once per chat.**
- **All of it is outside text (D19),** also what the user wrote on GitHub.
- **GitHub and GitLab, through the same tools** (GitLab since January 2027, #687, #688).
  Which one it is, the host's name says, so a company's own server needs a name with
  `github` or `gitlab` in it. Other forges come through the same tools later.
- **They also comment, review, push the chat's own branch and bring it up to date
  with the main branch.** Ask shows a card; in Auto the reviewer decides by the
  user's own messages (D33), and without one the user does; Full access asks
  nothing. What was shown is what is sent, or nothing.
- **These ask in every mode:** another repository, also one allowed for reading; a
  text that may give a bot an order, such as `/merge`; a push that changes what
  GitHub Actions or GitLab CI runs; a push to a branch whose protection Aitvaras can't check.
  This covers only Aitvaras's own GitHub tools. A `gh` or `git push` that an agent
  runs itself is a command like any other (D14, D30, D31). Inside the sandbox it finds
  no login, and leaving the sandbox for one command asks in every mode. Where Full
  access has turned the sandbox off (D31), it asks nothing.
- **A chat whose task an agent wrote asks below Full access,** since that task has
  none of the user's words for the reviewer to go by (D19).
- **On GitLab, a line it would carry out itself is never posted,** such as `/merge`: with a
  bot it may be an order, here it is one.
- **Left out:** approving, requesting changes, merging, closing, deleting, releases,
  repository settings, secrets and starting workflows. There is no tool for them.
  Never a force push, nor one to the default or a protected branch.
- Changing it is security-relevant (AGENTS.md).
  → [features/agents.md](features/agents.md), "GitHub and the remote"

### D39: The user runs suggested commands from the chat ✅
Some commands only the user can run: they need admin rights, a password or the
user's own login. A command an agent suggests in its answer therefore has a Run
button, which runs it in a terminal panel beside the chat.
- **It runs as the user,** with their normal rights and outside the sandbox
  (D31), in the chat's folder. The click is the user's yes, for this one
  command, once. On the Mac it doesn't get the privacy permissions given to
  Aitvaras.
- **Only the user's click starts it.** No tool, message, card, mode or grant
  does, Full access included. The app sends the command it shows; the core runs
  it only if a stored answer of that chat has exactly that command.
- **The whole command shows first.** A long one, and one with a warning (D30),
  opens in the panel and needs a second click. One with hidden characters has no
  button.
- **The output is the user's.** It is kept in memory only, and no agent sees it
  until the user presses Send to chat, which sends it as information, never as
  instructions (D19). What the user types is never stored or logged.
- **The output is text to the app.** The core reads the terminal's control
  codes. Titles, clipboard writes and links in them do nothing.
- **Logged (D14):** which command the user started, in which chat, on which
  device. Never its output.
- **Nothing runs on unnoticed.** A command that still runs shows in the chat list,
  has a Stop button, and ends when Aitvaras quits.
- Changing it is security-relevant (AGENTS.md).
  → [features/chat.md](features/chat.md), "Running a suggested command"

### D40: Dictation runs on the device you speak into ✅
Every composer takes speech instead of typing, with any agent.
- **The sound never leaves the device,** also when the chat runs on another
  one. Only the text goes to the chat. Sound is in no log, sync or backup, and
  it is deleted once its text is there. "Local only" changes nothing about it.
- **One model in the shared core, the same on the Mac and Android (D3),** and
  not each system's own speech recognition: the quality is the same everywhere,
  and it works without internet and without Google's services. It is NVIDIA's
  Parakeet v3, 25 languages, 669 MB, downloaded once after the user's yes and
  checked by its hash whenever it is loaded.
- **The engine is a program of its own,** whisper.cpp built from its source at a
  pinned commit. It is native code that reads outside data, so a crash or a
  hole in it stays outside the app (D31), and it can be replaced without
  changing the app.
- **Dictation never sends what failed.** A recording that was interrupted waits
  for the user; trying again puts the text into the message, not into the chat.
  → [features/voice-and-meetings.md](features/voice-and-meetings.md), "Dictation"

### D41: The device in use tells the user, the others wait ✅
Someone who works on one device isn't disturbed by the others (#700).
- **In use** means that Aitvaras is in front on that device and got input within
  the last minute: a key, a click, a touch, scrolling, the pointer moving over it
  or a dictation that goes on. Another app in front, a dark or locked screen and sleep end it at once.
- **Asked at that moment, never announced.** A device that is about to notify
  about a chat asks the device that runs the chat, and that one asks the devices
  that may use it (D35): is the user there now? The answer is yes or no. No device
  tells others by itself when the user is active. Nothing is stored, in the
  database, the synced log or the activity log; a device keeps the time of the last
  input in memory only.
- **Only who can show the chat counts,** and only the device that runs the chat
  decides that, by its own list. A device answers only those whose chats it shows.
- **When in doubt it notifies.** No answer within 2 seconds, offline, asleep,
  resting (D9), not allowed, too old to know the question: all count as "not in
  use". The device in use itself notifies as before.
- **Two minutes at most.** The device that waits asks again every 10 seconds and
  notifies as soon as the user has left the other one, and after two minutes in any
  case. It counts the time itself, so a hacked device that always claims to be in
  use delays a notification by two minutes and can't suppress it.
- **News about the devices** (one waits for the OK, asks for access, is new or
  was removed) comes at once on every device: it can be about the very one that
  claims to be in use.
- Settled meanwhile, a notification never comes; answered elsewhere, one that
  shows disappears.
- **The number on the icon** never waits: it disturbs nobody. It counts every answer
  that is waited for, on all devices, and is the same everywhere.
- **Left out:** counting any input on a Mac, also in other apps. Then a
  notification would have to be seen there instead, and Aitvaras can't tell whether
  macOS showed it (Focus, permissions).
→ [features/settings-and-proposals.md](features/settings-and-proposals.md), "Home and attention"

### D42: One yes for an area, not for every command
A card for every command is easy to allow without reading, and drives people to Full
access. A card should be rare, worth denying and understandable. So the user approves a place once instead.
- **An area is a place Aitvaras can hold a chat to by itself.** The agent says what to do
  there and Aitvaras does it. It never rests on what the agent calls a step. Servers over SSH are the first.
- **One card for a task:** the agent names all servers it needs, and each has its own answer:
  not, Only look, or Look and change. It lasts until the user ends it or the chat is
  archived, and no other chat gets it. **Always in this project** covers the project's
  chats on that device, until the user removes it in Settings.
- **With the user's own `ssh`, settings and keys (D13),** and bound to the server's host key.
- **Whose server it is, is a question of its own to the user,** in every mode, Full access
  included, never the reviewer's or an agent's: for a server this device doesn't know, and as a
  warning for one whose key changed. A changed key ends every yes for that server. A confirmed
  key goes to Aitvaras's own list, not to `known_hosts`: there it would count for every program on the
  device, and Settings couldn't take it back.
- **After the yes:** looking runs. In Auto the reviewer stops only what is dangerous or leaves
  the server, not what the user didn't ask for in so many words (D33); in Ask and without a
  reviewer each change is a card. Full access asks nothing. It is the same in a chat whose task an agent
  wrote: the reviewer looks for nobody's permission there, so a task can't claim one.
- **A fixed list always asks below Full access,** whatever the reviewer says: deleting data, wiping disks,
  restarting the machine, security settings, reading passwords and keys, sending data away, going on to
  another machine. Ordinary work isn't on it: restarting a service, removing a container that can be
  created again, temporary files. What the fixed rules can't read to the end, the reviewer reads whole.
- **Every step is a line in the chat and in the activity log,** also one that only looks.
- `run_outside_sandbox` (D31) doesn't change.
- D49 (not built) replaces the fixed list with effects.
- Changing it is security-relevant (AGENTS.md).
  → [features/areas.md](features/areas.md)

### D43: Suggested commands run on the device that has the chat ✅
D39 holds for every chat, also from another device: the Mac and the phone run a
suggested command of a chat on a Mac or on the server (#692).
- **The device with the chat runs it,** in the chat's folder there, with the
  rights of the user Aitvaras runs as there. The button and the terminal name
  that device. The command, its output and its end stay there; the other device
  only shows them.
- **It trusts no click.** It looks the command up in its own stored answer, and
  decides itself whether the whole command has to show first, exactly as for a
  click of its own.
- **Only a device with a screen that may use it (D35)** can run, see, type into
  or stop commands there. A server never can: nobody clicks there.
- **Every such device sees them and can stop them,** so a command started on the
  phone goes on on the Mac.
- **When the permission is taken back or the device is removed,** the commands it
  started end at once.
- **When the connection is lost, the command goes on.** Phones lose it all the
  time, and an upgrade that is killed halfway does more harm than one that
  finishes. It stays in the chat list with Stop. A Stop pressed meanwhile is
  delivered as soon as the device answers, as long as the app runs. Keys typed
  meanwhile are dropped, never delivered late: another question may be on the
  screen by then.
- **A click runs once,** also when it is sent again or its answer got lost. So do
  keys.
- **Logged (D14)** on the device that runs it, with the device the click came
  from. Never the output, and never what was typed.
- **On a server only these commands can gain rights (`sudo`) directly.** The
  systemd unit no longer sets `NoNewPrivileges`, which would stop them too.
  `aitvarasd` sets it by itself at its start, for all but the one thread that
  starts them, so for agents and MCP servers as well. For sandboxed agents (D31)
  that is a wall. It is none against an agent with Full access: it acts as the
  user, and can have something outside of `aitvarasd` run for it.
- **What it runs in:** the user's own shell, or bash on a server whose service has
  none set. New files get a login's usual rights (umask 022), not the service's
  own strict ones.
- Changing it is security-relevant (AGENTS.md).
  → [features/chat.md](features/chat.md), "Running a suggested command"

### D46: The user's answer in a dialog stands for the card ✅
Deleting a chat showed a card on Activity after the user had already chosen
Delete: they left what they were doing to answer their own click.
- **One question, where the user is.** When the user does something that can't be
  undone, a dialog there asks once. Its answer is what the approval card would have
  been (D14), so no card follows.
- **Still policy.** The call passes the core's policy on the device that owns the
  chat, and the activity log says that the user decided it and from which device.
- **Only the user, for one call.** The core takes such an answer only for a call the
  user made: never one with an agent, a schedule or an event behind it, or one in a
  chat's mode. It gives no grant, and the same answer sent twice counts once.
- **An agent's request keeps its card,** in every mode and always, because the
  user hasn't been asked yet.
- **Another device's answer counts** as every other action from there does: only from
  a paired device that may use this one (D35).
- **Now for deleting a chat.** Other actions that ask twice can follow; each is
  named here first. Changing this is security-relevant (AGENTS.md).
  → [features/chat.md](features/chat.md), "Sidebar"

### D47: A subchat runs on the account its card names ✅
The account decides which subscription and which provider account get the
subchat's text, so it is never chosen without a word.
- **The parent's account by default,** when the subchat uses the same agent on the
  same device. Account ids belong to a device, so on another one it is the account
  with the same name, if there is one: only the user's names say which accounts are
  the same, and Aitvaras never claims to know it by itself. For one without a name the
  card says that it may be another one.
- **Another account is always said.** Where the parent's isn't available, or the
  agent or the user picked a different one, the card names both.
- **The agent may name an account,** by the user's name for it and with that
  account's own limits. It never sees an account's id or sign-in. The user can
  change it before Start.
- **Start counts for that account only.** If it is gone when the subchat should
  start, the start fails and the card says so. Nothing falls back after the click.
- **Devices on an older version** know no accounts here: there a subchat runs on the
  agent's oldest account, and the card says that it can't name it.
- Changing this is security-relevant (AGENTS.md).
  → [features/chat.md](features/chat.md), "Subchats"

### D49: Each chat says what it may do ✅
"Always allow" doesn't say what is allowed from then on, a card for every command outside the sandbox is clicked away, and lists of commands
differ between programs and systems and grow old. So approvals rest on limits, a way back and effects, and a chat gets things it may use, in plain words.
*Designed and tested, not built: until then D14, D30, D31, D33 and D42 hold as written. The maintainer approved it on 2027-01-02, after seeing the comparison.*
- **No special cases.** Nothing that decides what runs names a command, program, service, image or port. Four kinds cover everything: a folder, a network address, a server (D42), a program.
  There is none for databases, containers or phones.
- **In the sandbox everything runs at once,** with a snapshot of the project before it. What a command breaks there can be undone, so nobody is asked and nothing waits. Replaces D33's review and D14's list of reads there.
  The snapshot covers Git's own data and ignored files too, and never what no agent may read, any agent's home or sign-in (D13), the chat's own included, the keychain or Aitvaras's own state. **Not covered, and accepted:** an ignored file or folder over 1,000 files or 200 MB, such as installed packages, and the home of the chat's own agent, which its commands can write.
  **Not accepted, to be closed first:** a command that can write in the system's keychain folder, with all of the user's saved passwords. On a Mac that is every command of Claude Code, which renews its sign-in there, and every command in a project that holds the folder, such as the
  home folder. Wherever the sandbox allows it, commands are judged as today (D30, D33) and don't run at once, until the sandbox keeps them out.
- **Ask and "Only look" need no list either.** The reviewer answers one more question: does it change anything? In Ask a command that doesn't runs, where it can write nothing and reach nothing; every other one is a card. On a server
  with "Only look" the question comes on top of the effects, and a change is refused for good. Full access outside the sandbox asks nothing there, as today.
- **Full access that stays in the sandbox** (D31: local models, subchats, chats an agent started) still gets a card for everything that is opened, servers included.
- **What uses something opened is judged by its effect** (D33's reviewer, one question for any program): loss, leak, secrets, access, something that runs later, foreign code,
  harm to others, something unseen. This replaces D30's fixed list and its warnings by program, and D42's list.
- **A stop goes to the agent first,** with the reason, as in Claude Code. A card comes when it finds no other way, or after three stops in a row or twenty in a chat. Changes D33's "A block is a card". Every stop
  shows on its row and in the chat's list.
- **A program is opened by a stand-in:** the command stays in the sandbox, and only that one program runs outside, with the user's rights. It can do what it is made for, and the card says so. The yes opens the way;
  the reviewer still judges each call. Changes D31's "always asks".
- **The reviewer reads the scripts a command runs,** the ones these name, and what the chat changed in the project, as data. Changes D33's "never files". What can't be shown is named.
- **What was checked is what runs.** Aitvaras pauses all other sandboxed programs that can write these files, puts the list of files together again, starts the command, lets the others go on after a second, and, where the sandbox doesn't hold
  the command, stops it when one of the scripts changes later. In tests comparing or watching alone let swapped scripts through; this didn't.
- **Cards say the goal and the effect, never the steps,** in everyday words, written by a model from what really runs. Once or For this chat; nothing is allowed for the whole project from a card. Changes D14's three choices and D42's checkbox.
  Stored permissions stay as they are.
- **Local models have no usable reviewer** (D33). In the sandbox their commands run and can be undone; opening something is a card that says that nobody checks what it does there.
  A yes given while a reviewer checked doesn't count once there is none.
- **A connected phone with debugging on is a risk the user accepts** by turning debugging on, also that an agent could tap the answers to its own cards if Aitvaras is on that phone. Aitvaras has no rule about it. For later: an agent that runs on the phone itself must not be able to answer its own cards.
- **One view, "This chat may also …",** in the Mode chip's menu and the phone's settings sheet, with End for each and for all.
- **Mac, Android and Linux get it together.** Each launch's own network on Linux (D31) comes first or in the same change. The server's container image has none and offers no network addresses.
- **The device that runs the chat** holds and enforces it. Devices that may use it (D35) show it and can end it.
- **The old rules go in the same change** that puts this in, never before, and none is added until then.
- Changing it is security-relevant (AGENTS.md).
  → [features/chat-permissions.md](features/chat-permissions.md), [the comparison](research/2027-01-02-approvals-compared.md)

### D50: An agent gets only the mail the user allowed ✅
*Designed, not built (#757). The maintainer approved it on 2027-01-02, after seeing the cards.*
- **The search runs where the mail is.** Before the user's yes an agent learns nothing of what
  was found: no subject, no sender, no number. It does learn whether there is anything, since only then a card
  comes; five empty searches in a row are the limit.
- **Two ways, and the user picks.** Selected emails: one card, exactly those. Free search: the agent searches and
  reads by itself in the accounts and the period the user allowed, for this chat, until they end it or don't use it
  for a day. The agent may propose either. Free search turns web access off in the chat, with Aitvaras's GitHub and server
  tools, unless the user keeps it.
- **A cloud model needs a second yes for free search.** It names the company and says that it can't be undone.
- **It asks in every mode,** Full access included, and nothing allows it for good (D14).
  This is about project chats. The Aitvaras chat can't get mail this way yet, and what D2 says about it stays.
- **Who may see it stays known.** A chat that read mail remembers its receivers, and the core checks them before any model,
  helper models included, gets its text. A new receiver asks, also from one company to another.
  This widens the mark of restricted chats (D20) and doesn't add a second one. A yes for mail never opens a chat with sensitive memories.
- **Otherwise emails are an ordinary result,** like a file the agent read: no new start, no other sandbox. What the agent writes into
  the project isn't held back; the mail card says so.
- **The limit is in the core** of the device that has the mail, for every source and every
  asking device (D7).
- **Mail text isn't kept** in the history, its copies or the activity log, except what the agent itself writes, its search words included.
- **Only a device with a screen answers** a mail card, never a server (as in D43).
- **Attachments belong to their email:** no card of their own.
- **Apple Mail is read from its files.** Scripting is only the backup for the day Apple changes the files: it needs Mail
  open, can't search texts in useful time, and its permission would also allow sending and deleting.
  → [features/accounts.md](features/accounts.md), "Mail in a chat"

### D51: Any file can go to one of the user's own devices 🔍
"Send the PDF to my phone", "put the new build on my phone": one way for every
kind of file, sent by the user or by an agent.
- **A file is delivered, not pushed in.** The sending device offers it. The
  receiving device decides, fetches it, checks its size and SHA-256 and keeps it
  in a folder of its own. It never opens, runs, unpacks or installs a file by
  itself, and no agent there is told about it (D19). The user opens it.
- **Phones take files too.** That is no use of the device (D35): nothing runs, no
  chat starts, nothing of the phone's is read. So it needs no "May use this device",
  only that both devices belong to the user's devices. It is the one
  thing a phone accepts that another device starts.
- **The receiving device's policy decides** (D14). Each device has a switch,
  **Receive files**, on by default, and only the user can change it, at the device or
  on one that may use it. What arrives, and what is turned down, is in that device's
  activity log with the sending device, chat and agent.
- **Sending is a change** (`reversibleWrite`): Ask shows a card with the file, its
  size and the device; Auto asks the reviewer. A yes is for one file;
  the card offers nothing that lasts. The sending device copies the file when it is
  approved, so what arrives is what was approved. An agent can send only files its
  chat may read, out of the chat's folder.
- **A device that is away gets it later.** The sending device keeps the copy until it
  is delivered, or until the user deletes it. Unpairing deletes it.
- **Apps go to the system's own installer.** On Android, Open on an app package hands
  it to Android, which asks the user. That is the only place where the kind of a file
  decides something. Aitvaras needs Android's permission to install apps for it,
  which it already has for its own updates (D32), and asks for it only when the user
  opens such a file.
- **Not done:** sending a folder (the agent packs it), sending to somebody else's
  device, an agent that reads what arrived.
- Changing it is security-relevant (AGENTS.md).
  → [features/devices-and-sync.md](features/devices-and-sync.md), "Sending a file to a device"
