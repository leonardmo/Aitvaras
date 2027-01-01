# Documentation

The first version of Aitvaras, a Swift app for the Mac, was replaced by a
rewrite (D3). Its docs are in git history at `d89a81e`, its code at
`f7ab356b`.

## Core references

| Doc | Role |
|---|---|
| [DECISIONS.md](DECISIONS.md) | Source of truth: numbered decisions, short. |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Core, apps, peers, repository layout. |
| [ROADMAP.md](ROADMAP.md) | Milestones and their scope. |
| [INSTALL.md](INSTALL.md) | Installing the Mac app and `aitvarasd` on a server, pairing, sign-ins, updates. |
| [TESTING.md](TESTING.md) | Test layers, CI gates, weekly suites, time budget. |
| [IDEAS.md](IDEAS.md) | Kept ideas that aren't scheduled. |
| [CARRY-OVER.md](CARRY-OVER.md) | Every useful item from the first Swift app's issues and code, per feature, to tick off while building. |

## Feature docs

One level below the decisions: how each feature behaves. Issues link here.

| Doc | Covers |
|---|---|
| [features/dispatcher.md](features/dispatcher.md) | the Aitvaras chat: cross-project reading, delegation, proposals, warnings |
| [features/chat.md](features/chat.md) | transcript, sidebar, composer, cards, queue, stop/continue, compaction, find, git and forge, looping chats |
| [features/agents.md](features/agents.md) | agent list, capability tables, profiles, background jobs, model router, MCP gateway |
| [features/areas.md](features/areas.md) | one yes for a place outside the sandbox: the user's servers over SSH |
| [features/chat-permissions.md](features/chat-permissions.md) | what a chat may use beyond its sandbox, for how long, and the view to end it (designed, not built) |
| [features/local-models.md](features/local-models.md) | local models: harnesses, model access, engines, web search |
| [features/projects.md](features/projects.md) | projects, storage modes, remote files, agent setup |
| [features/devices-and-sync.md](features/devices-and-sync.md) | pairing, capability mesh, sync, chats across devices |
| [features/memory-and-knowledge.md](features/memory-and-knowledge.md) | memory records, learning, recall, Memory page, folder knowledge |
| [features/accounts.md](features/accounts.md) | Microsoft, Google, CalDAV, Apple; mail triage; message trust |
| [features/settings-and-proposals.md](features/settings-and-proposals.md) | settings registry, proposals, Home attention, notifications |
| [features/voice-and-meetings.md](features/voice-and-meetings.md) | dictation, voice mode, meeting mode |
| [features/services.md](features/services.md) | services and self-hosted pages (later) |
| [features/design-system.md](features/design-system.md) | tokens, specs, catalog, screenshot tests |

## Background

- [AITVARAS.md](AITVARAS.md): where the name comes from.
- [research/](research/): earlier research notes, kept for reference only.

## Conventions

- A decision changes only through `DECISIONS.md`. A feature doc may refine
  behavior within its decisions.
- Feature docs describe behavior, not implementation diaries. Progress notes
  and checkpoints go into the PR or issue.
- No private data in any doc (`AGENTS.md`, "Public repository hygiene").
