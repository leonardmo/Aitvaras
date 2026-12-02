# Agents and models

Decisions: D4, D12, D13, D14, D15, D17.

## The agent list

| Agent | Interface | Runs on |
|---|---|---|
| Built-in agent | in-core loop, any model through the router | every peer |
| Claude Code | `claude` stream-json + control protocol (permissions, MCP, plan, questions) | peers with the CLI |
| Codex | `codex app-server` | peers with the CLI |
| GitHub Copilot | Copilot CLI over ACP | peers with the CLI |
| opencode (local coding) | `opencode serve` HTTP API, local models only | peers with the CLI and a local model server |
| Other agents | ACP | peers with the CLI |

- **Each agent declares a capability table**, with one entry per feature:
  attachments, native resume, native fork, native compaction, plan mode,
  questions, approvals, usage, wake-ups, live command output, effort, MCP,
  and **tool lockdown**: whether the adapter can restrict the agent to
  Aitvaras's tools plus its own web search. Only agents with lockdown may
  power the Aitvaras chat ([dispatcher.md](dispatcher.md)).
  The UI and chat layer read only this table; adding an agent never means
  hunting through view code. Missing entries use the generic version
  (D12), and unsupported controls keep their space empty. The current tables
  are in [agent-capabilities.md](agent-capabilities.md), generated from the
  code.
- **Account profiles.** Users add named accounts per agent, for example two
  Claude accounts and one Codex account.
  - Each profile has its own CLI home (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, …)
    and signs in with the CLI's own browser flow.
  - One profile per CLI can reuse its default home.
  - Removing a profile keeps its chats readable.
  - Switching between two profiles of the same agent is a handover like any
    other switch.
- **Setup help.**
  - **CLI missing:** show the official install instructions and a Check
    again button.
  - **Signed out:** offer inline sign-in.
  - **Incompatible version:** say so (older than the version the adapter
    was recorded against).
  - The check runs only the CLI's own `--version` and login-status
    commands in the profile's environment, never reading credential files.
  - **Signed in with an API key:** say so; Aitvaras uses API keys only when
    the user added one (D13).
  An agent can do this setup through a proposal (D16).
- **Child environments** inherit only what the CLI needs. Credential and
  endpoint overrides are stripped unless the user configured them for that
  profile.
- **Concurrency.** Up to eight chats per peer can have a turn in progress.
  Idle agent processes are evicted (least recently used first, chats with
  pending wake-ups last) and resume their native session on the next Send.
- **The built-in agent** handles assistant work, voice, background jobs and
  devices without CLI agents. It is not a coding harness: local coding goes
  through opencode, sandboxed to the project folders and loopback-only.

## Background jobs

Jobs nobody watches use **one-shot isolated runs**: memory consolidation,
title generation, routine review, drafting a proposal, and the like.
- **The backend** is whatever the user picked for that job, falling back to
  the built-in agent.
- **The run** asks once, gets one answer, uses no tools, and works in a
  temporary folder that's deleted afterwards.
- **Choosing a cloud backend for a job shows what leaves the device**, for
  example "conversation summaries and relevant facts".
- **Background work on local models is throttled** so the fans stay off: one
  job at a time, paced decoding, backing off when the device runs hot. It
  yields immediately when the user is waiting.

## Model router

- Per task (chat, voice, triage, titles, extraction, consolidation, planning,
  embeddings), the user chooses a provider + model with a local fallback.
- **Local model sources:** the built-in MLX engine on the Mac, plus Ollama, LM
  Studio and llama.cpp servers on loopback. On Android, LiteRT or llama.cpp.
  - Each source reports its models and status.
  - Nothing is downloaded or bundled without the user asking.
- **The router enforces scopes:** a task that touches local-only data never
  goes to a cloud model. The global local-only switch (D4) disables every
  cloud model and agent at once.
- **Every routing decision is logged** (model, reason, latency, cost), so
  defaults can be tuned from evidence later.

## MCP gateway

- **Set once, reaches every agent and every account.** Aitvaras owns the
  MCP servers: HTTPS servers go through the gateway, stdio servers into each
  launch's config, secrets into the secret store. A server signs in once, at
  the gateway, not once per CLI home.
- **Strict by default.** Every account profile launches with only
  Aitvaras's MCP servers (`--strict-mcp-config` for Claude; for Codex, the
  home's own servers and its built-in apps server are switched off per
  thread). Servers found only in a CLI's own config get a one-time "Bring
  these servers over?" card. Each adapter reports the servers its CLI
  actually loaded, so differences between accounts are visible.
- **One gateway per peer** serves every agent it launches. The gateway
  exposes:
  - **Aitvaras tools**, scoped per project: memory, knowledge, calendar/tasks,
    mail read, activity, settings proposals, mesh capabilities.
  - **The user's MCP servers** (stdio and HTTPS), with secrets in the secret
    store.
- **Policy sits in front of every call.**
  - Tools without read-only annotations need approval.
  - "Always allow in this project" creates an exact grant for that tool
    revision, which drops when the definition changes.
  - Per server and project, an approval mode can make a trusted server
    hands-free.
- **MCP servers an agent already has** in its own config don't load while
  strict (the default). "Use for all agents" copies one into Aitvaras once,
  and Aitvaras shows the command that removes the agent-side copy.
- **Agents set servers up.** From a name, a URL or a README, an agent drafts
  the complete definition: transport (stdio or HTTPS), command, arguments,
  environment, headers, which values are secrets, and scope. That's one
  proposal card (D16). Secrets go into secure fields or an OAuth sign-in,
  never to the agent, and a connection test shows the tools found.
- **Agents can propose new MCP servers** (name, URL or catalog entry, scope).
  After approval, the OAuth sign-in runs in the browser, and the agent never
  sees credentials.
- **A reach overview** shows which agents and accounts get which servers.

## Icons for agents, services and MCP servers

- **Every agent, service and MCP server has an icon and a color**, both part of
  its configuration. The name is always shown next to the icon.
- **Defaults say where it runs:** a cloud glyph for cloud agents, a chip for
  local models on this device, a server for models on the user's server peer.
  The color starts neutral.
- **The user can set any icon**: a symbol from the app's set, or an image of
  their own. Aitvaras never ships or suggests third-party logos; whatever the
  user picks stays on their devices (D4).
- **The configuring agent can source an icon when the user asks** ("use the
  provider's logo"): it fetches the image the user means and proposes it as the
  icon, like any other setting change (D16). The fetched file is data, not
  instructions (D19). No dedicated feature is built for this; it is part of the
  agent's normal settings work.
- Design: `design/components/agent-identity.md`.

## Terminal and SSH (later)

- **A shared terminal** that the user and a chat's agent both type into, for
  example after the user logged in to a remote machine.
- **Agent SSH keys** held in hardware-backed storage, with in-app grants like
  "this chat may use key X on host Y for 2 hours", and every use logged.
