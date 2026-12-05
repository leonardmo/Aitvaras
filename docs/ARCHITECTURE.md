# Architecture

Target architecture of the rewrite (D3, D5). The frozen Swift app's module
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
              other peers (phone, Mac…)                aitvarasd (server, Docker)
                                                        same core, headless
```

Every box with a core is a **peer**. A peer owns its chats and local data,
shares replicated data with the other peers, and offers its capabilities to
them (D7, D8).

## Repository layout

```
core/                     Rust workspace
  crates/
    aitvaras-model/       IDs (UUIDv7), records, operations, capability and tool types
    aitvaras-store/       SQLite schema, migrations, op log, FTS5 + sqlite-vec
    aitvaras-sync/        hybrid logical clock, operation merge, replication protocol
    aitvaras-mesh/        device identity, pairing, Mesh trait, quinn/rustls transport, in-memory mesh
    aitvaras-policy/      risk levels, grants, approvals, activity log, proposals
    aitvaras-tools/       tool registry, capability routing (local or remote), MCP gateway
    aitvaras-agents/      agent trait, built-in agent loop; adapters: claude, codex, copilot, opencode, acp
    aitvaras-models/      model router, engine trait (local engines are app capabilities)
    aitvaras-memory/      facts, episodes, profiles, entities, recall, consolidation
    aitvaras-knowledge/   folder indexing, chunking, retrieval
    aitvaras-accounts/    Microsoft, Google, CalDAV providers (Apple is an app capability)
    aitvaras-chat/        projects, chats, transcript, handover, queue, worktrees, forge
    aitvaras-services/    reserved: service runtime, triggers, supervision (D26)
    aitvaras-viewmodels/  screen state, actions, incremental updates (D6)
    aitvaras-ffi/         UniFFI surface for Swift and Kotlin
    aitvaras-testkit/     fakes: capabilities, agents, clock, network, CLI recordings
  bins/
    aitvarasd/            headless peer (server, Docker)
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
deploy/                   Dockerfile and compose file for aitvarasd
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
  CLI installed.

**Triggers are shared infrastructure.** The core has one trigger system:
schedule, file change, app event, device event and incoming HTTP. Chat
wake-ups, looping chats, PR watching, memory consolidation and, later,
services (D26) all use it. Wake-ups survive restarts because they're stored
like any other owned state.

## Server peer

`aitvarasd` is the core without a UI. It runs in Docker with volumes for
state, agent CLI homes and projects.
- **Setup.** Pairing works by code (logged once at start). Agent sign-in is
  done once, inside the container, through each CLI's own login.
- **Users.** One container serves one user. Several containers can share a
  host, and ideally one local model server.
- **Web UI.** From milestone 4, it also serves the web UI (D9).
