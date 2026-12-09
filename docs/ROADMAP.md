# Roadmap

Milestones of the rewrite (D27). A milestone lists what must work, not every
task. Tasks become GitHub issues that link back to a feature doc. Order
changes only through a DECISIONS entry.

The frozen Swift app gets bugfixes only until M1 replaces it.

## M0: Foundation
- Monorepo layout, Rust workspace, CI and test harness ([TESTING.md](TESTING.md)).
- Design system v1: tokens, the first component specs, the catalog, generated
  SwiftUI code ([features/design-system.md](features/design-system.md)).
- ✅ #118 Core skeleton: store with the op log, policy and activity log,
  view-model plumbing through UniFFI into a minimal Mac window
  (`apps/macos`, runs next to the Swift app as "Aitvaras Next").
- Spike: `claude` and `codex app-server` adapters against recorded fixtures.

## M1: First complete build (Mac + server)
Replaces the Swift app. In scope:
- **Core:** v2 store and sync log, policy, approvals, activity log,
  proposals, settings registry, model router (MLX on the Mac, cloud models).
- **Chats:** project-first, the built-in agent, Claude Code, Codex, Copilot,
  opencode; approvals, permission policy, worktrees, git and forge, queue,
  stop/continue, usage limits, wake-ups, compaction markers and the context
  gauge, find and search, titles, readable answers and attachments, chats in
  a project knowing about each other. After M1: split view and pop-out
  windows, looping chats, PR Auto-fix. Editing sent messages is dropped.
  ([features/chat.md](features/chat.md), [features/agents.md](features/agents.md))
  - Started in #122: Claude Code and Codex chats in the new Mac app, every
    agent tool through the policy, stored windowed transcripts, sidebar
    states, stop. Not yet: queue, worktrees, model titles, find, the
    context gauge, compaction UI.
- **The Aitvaras chat (dispatcher):** cross-project reading, answers,
  delegation cards, project and settings proposals, the waiting count,
  share sheet and overlay entry ([features/dispatcher.md](features/dispatcher.md)).
- **Memory and knowledge:** the new model, search UI, chat cards, review
  digest, markdown export.
- **Accounts:** Apple Calendar/Reminders/Mail, Microsoft 365, Google
  Workspace, CalDAV, mail triage.
- **Server peer:** native `aitvarasd` with self-update, pairing, sign-in
  from another device, Move to server, read-only mirrors, remote file
  browsing, memory sync through the server. The Docker image is optional.
- **Mac app:** design system, minimal overlay, notifications, voice
  conversation and dictation.
- **Data import:** a one-time script from the Swift app's database
  (projects, chats, memory facts). Best effort.

Not in M1: services, meeting mode, the companion character, focus coach,
Android, web/desktop, iOS.

## M2: Meeting mode on Mac
Recording, live transcription, the live assistant, summaries into the
project's chat and knowledge, and the handoff of finished meetings to the
Aitvaras chat ([features/voice-and-meetings.md](features/voice-and-meetings.md)).

## M3: Android
- **Spike first:** on-device CLI agents (Codex static build; Claude Code
  through a bundled loader), plus size, login and store-policy checks. The
  result decides whether the first Android release offers on-device agents.
- **A full peer:** the Aitvaras chat as the start screen, chats (local and remote), approvals, accounts, memory,
  notifications, Android capabilities for the mesh (location, notifications,
  files, system triggers).
- **Meeting mode** on Android, as fully as the OS allows.
- The [Android assistant experiments](IDEAS.md#android-assistant-experiments)
  require a `grill-me` design session before implementation.

## M4: Web UI and desktop
Shared web UI; a Tauri app for Windows and Linux as a full peer; browser
access to a peer's web UI with passkey login (D9).

## M5: iOS
Client and capability provider, without CLI agents. Apple push wakes it for
mesh requests.

## Later (unordered)
Services and self-hosted pages ([features/services.md](features/services.md)),
the ideas in [IDEAS.md](IDEAS.md), `iroh` transport, remote file editing,
Finder/Files integration.
