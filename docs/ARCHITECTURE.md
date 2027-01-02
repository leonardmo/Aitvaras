# Architecture

Target architecture of the rewrite (D3, D5). The first Swift app's module
map is in git history (`docs/ARCHITECTURE.md` at `d89a81e`).

## Shape

```
  Mac app (SwiftUI)     Android app (Kotlin)    Tauri app (web UI)     iOS app (later)
  renders view models   renders view models     renders view models    renders view models
  + Apple capabilities  + Android capabilities  + desktop capabilities + iOS capabilities
        │ UniFFI               │ UniFFI                │ Rust                 │ UniFFI
        └──────────────────────┴───────────┬───────────┴──────────────────────┘
                                    Rust core (embedded)
                                           │  QUIC + mutual TLS, pinned device keys (D9)
                     ┌─────────────────────┴─────────────────────┐
              other peers (phone, Mac…)                aitvarasd (server, Linux)
                                                        same core, headless
```

Every box with a core is a **peer**. A peer owns its chats and local data,
shares replicated data with the other peers, and offers its capabilities to
them (D7, D8).

## Repository layout

```
core/                     Rust workspace
  crates/
    aitvaras-contain/     keeps an error in the part it belongs to: caught panics, tasks that start again
    aitvaras-model/       IDs (UUIDv7), records, operations, capability and tool types
    aitvaras-store/       SQLite schema, migrations, op log, FTS5 + sqlite-vec
    aitvaras-sync/        hybrid logical clock, operation merge, replication protocol
    aitvaras-mesh/        device identity, pairing, Mesh trait, quinn/rustls transport, in-memory mesh
    aitvaras-peer/        what peers say over the mesh: version exchange, op-log sync, remote calls
    aitvaras-commands/    warnings about shell commands (D30)
    aitvaras-policy/      risk levels, grants, approvals, activity log, proposals
    aitvaras-tools/       tool registry, capability routing (local or remote), MCP gateway
    aitvaras-agents/      agent trait, built-in agent loop; adapters: claude, codex, pi, acp (Copilot, harnesses the user adds)
    aitvaras-models/      model servers the user runs, what counts as local, the address each launch reaches its model at, the llama.cpp server Aitvaras installs and runs itself with its models; later the model router and engine trait
    aitvaras-dictation/   recordings, the speech model, and the engine program that turns them into text (D40)
    aitvaras-memory/      (later) episodes, profiles, entities, consolidation; the
                          memories themselves are in aitvaras-store
    aitvaras-knowledge/   folder indexing, chunking, retrieval
    aitvaras-accounts/    Microsoft, Google, CalDAV providers (Apple is an app capability)
    aitvaras-chat/        projects, chats, transcript, handover, queue, worktrees, forge
    aitvaras-services/    reserved: service runtime, triggers, supervision (D26)
    aitvaras-viewmodels/  screen state, actions, incremental updates (D6)
    aitvaras-ffi/         UniFFI surface for Swift and Kotlin
    aitvaras-testkit/     fakes: capabilities, agents, clock, network, CLI recordings
  bins/
    aitvarasd/            headless peer (server, Linux service)
apps/
  macos/                  Mac app (arm64): AitvarasMac package (bindings, screens,
                          Apple capability implementations) + XcodeGen entry point
  android/                Kotlin/Compose app + Android capability implementations
  desktop/                Tauri app + the shared web UI
  ios/                    later
design/
  tokens/                 W3C design tokens (source of truth)
  components/             one short spec per component
  catalog/                visual catalog (web) + reference screenshots
deploy/                   systemd unit, .deb packaging, optional Dockerfile
docs/
```

The crate list is the intended split, not a contract. Crates get merged or
split when the code says so. The dependency direction stays fixed:
`model` → `store`/`sync` → domain crates → `viewmodels` → `ffi`/`aitvarasd`.

## Core ideas

**Capabilities are traits implemented by the app.** The core defines
interfaces such as `CalendarProvider`, `TaskProvider`, `MailReader`,
`Notifier`, `SecretStore`, `LocationSource`, `SpeechToText`, `TextToSpeech`,
`InferenceEngine`, `ScreenCapture`, `AudioCapture`, `FileAccess` and
`ProcessRunner`.
- **The app implements the ones its OS has**, and the core advertises them to
  the mesh.
- **A capability call goes through `aitvaras-tools`.** If the capability is
  local, it's called directly. If it lives on another peer, the call is sent
  over the mesh and that peer's policy decides.

- **A source of mail is different only in where it runs:** Apple Mail is a
  `MailReader` in the Mac app, Microsoft, Google and IMAP will be ones in the
  core. Cards and limits are above it, once ([accounts.md](features/accounts.md)).

**Policy is enforced where the effect happens.** Every tool call passes
`aitvaras-policy` on the peer that executes it. A peer never accepts another
peer's approval for its own data. It shows its own card, on whichever device
the user is at.

**Two kinds of state:**

| Kind | Examples | Mechanism |
|---|---|---|
| Replicated | memory, projects, settings, pairings, grants, service definitions | append-only operations with hybrid logical clocks, deterministic merge, tombstones |
| Owned | chats, activity entries, indexes, embeddings, service runtime state | single writer (the owning peer); others read through the mesh or keep read-only mirrors |

**View models are the app API.** An app subscribes to a screen, for example
`ChatScreen(chat_id)`. It gets a snapshot plus incremental patches, and sends
actions back (`send`, `approve(card)`, `stop`). For a chat owned by another
peer, the same subscription is served over the mesh. The Swift and Kotlin
apps wrap the generated types in a thin observable adapter, written once per
app.

**Agents are adapters behind one trait.**
- The trait covers start, send, stream events, approvals, interrupt, resume,
  fork, compact and usage.
- Each adapter declares a capability table (D12). The chat layer reads it to
  pick the native or the generic version of each feature.
- CLI adapters run on peers that have the `ProcessRunner` capability and the
  CLI installed; Pi comes with Aitvaras (D12).

**Triggers are shared infrastructure.** The core has one trigger system:
schedule, file change, app event, device event and incoming HTTP. Chat
wake-ups, looping chats, PR watching, memory consolidation and, later,
services (D26) all use it. Wake-ups survive restarts because they're stored
like any other owned state.

## Server peer

`aitvarasd` is the core without a UI, installed natively (D5): one Linux
binary (amd64, arm64) running as a systemd user service, ideally under a
dedicated Linux user, which limits what its agents can reach. Agents use the
machine's own toolchains. A Docker image is optional, built only by the
release workflow (or a manual run), with pinned CLI versions.
- **Install and update.** A release archive into the service user's own
  folder (updates itself, D32), or a `.deb`, or the image
  ([deploy/README.md](../deploy/README.md)). An update is a `confirmable`
  call (`device.update`): a paired device asks, the server shows a card,
  and only after a paired device approves it does the server download the
  release, check it against the update key built into the binary,
  replace itself and exit with code 75 so systemd starts the new binary.
- **When it fails.** An error inside stays in its part, as in the apps, and the
  journal names the place in the code, never what it was working on. After a
  crash or a failed start systemd starts it again after five seconds, however
  often. When an update of the database fails, the next try comes after an
  hour, because each one copies all of it. If the database couldn't be
  restored either, there is none (exit code 78): a person has to look, and the
  journal names the backup and says how to put it in place. A later try never
  deletes that backup.
- **Setup.** Pairing by QR code or link (D9; the server prints both). The
  user installs the agent CLIs with their official installers; the server
  checks for them and shows the install command when one is missing.
  Signing in starts from any paired device (D13).
- **Configuration** comes from the paired apps; flags and environment
  variables cover only the state directory, the port and the log level.
  `aitvarasd pair`, `status` and `unpair` reach the running service
  through a socket in its state directory that only its user can open.
- **Sync.** Peers talk through `aitvaras-peer`: a `Hello` with protocol
  versions first (and the version on every request, D9), then each device
  pulls what its version vector lacks and pushes what the server lacks.
  The server is the meeting point (D8).
- **Projects** are linked folders, git clones or folders that live on the
  server. The user can pick the path for each, with defaults under
  `~/Aitvaras/Projects`, through a folder picker that browses the server
  over the mesh.
- **Operations.** One UDP port, reached over the LAN or a VPN, never meant
  to be public. The database is backed up before each migration (last 3
  kept), as in the apps. Status shows on the Devices page; logs go to the journal (or
  `docker logs`) and hold no chat content.
- **Users.** One Linux user (or container) per person. Several can share a
  host, and ideally one local model server.
- **Web UI.** From milestone 4, it also serves the web UI (D9).
