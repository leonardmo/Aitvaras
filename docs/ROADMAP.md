# Roadmap

Milestones of the rewrite (D27). A milestone lists what must work, not every
task. Tasks become GitHub issues that link back to a feature doc. Order
changes only through a DECISIONS entry.

The frozen Swift app gets bugfixes only until M1.1 replaces it.

## M0: Foundation
- Monorepo layout, Rust workspace, CI and test harness ([TESTING.md](TESTING.md)).
- Design system v1: tokens, the first component specs, the catalog, generated
  SwiftUI code ([features/design-system.md](features/design-system.md)).
- ✅ #118 Core skeleton: store with the op log, policy and activity log,
  view-model plumbing through UniFFI into a minimal Mac window
  (`apps/macos`, runs next to the Swift app as "Aitvaras").
- Spike: `claude` and `codex app-server` adapters against recorded fixtures.

## M1: First build (Mac + server)
Claude Code and Codex chats good enough for daily use, with regular updates.
The Swift app stays installed for everything else. M1 skips features that
are easy to add later, never architecture that would have to be redone. In
scope:
- **The design system in the Mac app** (#176). It comes first, so new screens
  aren't built plain and then redone: first the window, sidebar and settings,
  then the chat. Screens for git (#235), attachments (#245), memory (#224) and
  settings (#232) are built in the final design. Their core work doesn't wait.
- **Chats with Claude Code and Codex:** turn flow (#202), readable answers
  and attachments (#203), git and worktrees (#204), project collaboration
  (#205, D34) including the index from #206 and independent workers, titles and archiving (#208), context
  gauge, 5-hour and weekly usage limits in the composer, command warnings
  (#126, the fixed rules), model and effort per chat and switching the agent
  mid-chat with a catch-up handover (#282), several accounts per agent CLI
  (#344).
  ([features/chat.md](features/chat.md), [features/agents.md](features/agents.md))
- **MCP gateway in every chat launch,** so Aitvaras's own tools reach agents
  (part of #123).
- **Server and mesh:** `aitvarasd`, Move, mirrors (#161), and a mesh built
  for any number of devices (#159).
- **Memory** (#224): the memory database and its sync, agent tools, chat cards and
  the Memory page ([features/memory-and-knowledge.md](features/memory-and-knowledge.md),
  "The first build").
- **Settings** (#232, #233): one registry and the Settings page, before more features
  add settings their own way, and agents proposing changes to settings,
  projects and MCP servers
  ([features/settings-and-proposals.md](features/settings-and-proposals.md)).
- **Auto reviewer:** Auto asks only about dangerous actions. One reviewer for
  Claude Code and Codex, a sandbox with a smaller scope, and gateway tools for git that
  needs credentials (#253). The spike (#251) comes first.
- **Safe daily use:** a database backup before the Mac app migrates, and
  one-button updates on the Mac (#148).
- Basic notifications when a chat needs the user.

The first build has no local models, so it can't work in local-only mode.
Nothing may be built in a way that prevents them (D4).

## M1.1: Replace the Swift app
Order decided as it starts:
- **The Aitvaras chat (dispatcher):** cross-project reading, answers,
  delegation cards, the waiting count, share sheet and overlay
  entry ([features/dispatcher.md](features/dispatcher.md)).
- **Local models** ([features/local-models.md](features/local-models.md)): the
  user's own model servers, Pi for coding chats, web search, the local-only
  switch, then llama.cpp and a recommended model installed with one click. Later the
  `inference` capability, the built-in agent and harnesses the user adds.
- **Local-only projects** ([features/projects.md](features/projects.md), "Linked
  projects"; linking itself came right after 0.1.0, #225).
- **Copilot.**
- **Accounts:** Apple Calendar/Reminders/Mail, Microsoft 365, Google
  Workspace, CalDAV, mail triage.
- **Mac app:** overlay, the rest of notifications, voice conversation and
  dictation.
- **Chats:** Plan (#133), the rest of the MCP
  gateway (#123), remote file browsing; split view and pop-out windows,
  looping chats, PR Auto-fix.

Not in M1 or M1.1: services, meeting mode, the companion character, focus
coach, Android, web/desktop, iOS. Editing sent messages is dropped.

## M2: Meeting mode on Mac
Recording, live transcription, the live assistant, summaries into the
project's chat and knowledge, and the handoff of finished meetings to the
Aitvaras chat ([features/voice-and-meetings.md](features/voice-and-meetings.md)).

## M3: Android
- **The first app** shows what the first build shows on the Mac, for chats
  that run on the user's Mac or server (`design/components/android.md`).
- **Spike before agents on the phone** (#110): on-device CLI agents (Codex
  static build; Claude Code through a bundled loader), plus size, login and
  store-policy checks.
- **A full peer:** the Aitvaras chat one tap away from everywhere, chats (local and remote), approvals, accounts, memory,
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
