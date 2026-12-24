# Local models: harnesses, engines, trial

*Research note (2026-12-23) behind D12, D15 and
[features/local-models.md](../features/local-models.md), which say what was
decided. Harness behavior is read in each project's source or docs at a
December 2026 version; only "Trial results" was tried.*

## Harness options

### How the candidates compare

| | License, latest | Driven by | Our policy sees every call | Starts in our sandbox today | Offline | Download | Platforms |
|---|---|---|---|---|---|---|---|
| **[Goose](https://github.com/aaif-goose/goose)** (`goose-acp`) | Apache-2.0, 1.64.0 (2026-12-17) | ACP over stdio | yes in `Approve` mode | expected | yes; one model-list request at start may fail | about 10 MB | Mac, Linux (glibc) |
| **[opencode](https://github.com/anomalyco/opencode)** | MIT, 2.6.7 (2026-12-22) | ACP or HTTP | yes with an ask-everything rule; a few session tools must be denied | **no**: needs localhost | yes, with switches | about 115–130 MB | Mac, Linux |
| **[Pi](https://github.com/earendil-works/pi)** | MIT, 1.11.0 (2026-12-21) | its own RPC over stdio | only through an extension we write | expected | yes, `--offline` | about 50 MB | Mac, Linux, Termux |
| **[Codex](https://github.com/openai/codex)** with a local model | Apache-2.0, 0.179.0 (2026-12-17) | app-server, already built | as today | yes | yes, with switches | about 95 MB | Mac, Linux |
| **[Qwen Code](https://github.com/QwenLM/qwen-code)** | Apache-2.0, 0.31.0 (2026-12-22) | ACP | no: reads don't ask | expected | needs settings | Node | Mac, Linux |
| **[Crush](https://github.com/charmbracelet/crush)** | FSL-1.1-MIT (not open source), 1.1.0 (2026-12-17) | ACP | no: reads don't ask | expected | needs settings | about 30 MB | Mac, Linux, Android |
| **[OpenHands](https://github.com/OpenHands/software-agent-sdk)** | MIT, 1.73.1 (2026-12-18) | REST | yes, per batch | not checked | not checked | a Python stack | Mac, Linux |
| **[Mistral Vibe](https://github.com/mistralai/mistral-vibe)** | Apache-2.0, 3.2.7 (2026-12-18) | ACP | no: reads don't ask | not checked | needs settings | 100–155 MB | Mac, Linux |
| **Claude Code** with a local model | proprietary | already built | as today | yes | mostly | installed already | Mac, Linux |
| **Our own loop** | ours | in the core | yes | its commands do | yes | none | all, Android too |

**Maintainers:** Goose belongs to a foundation project (AAIF, started at
Block) with releases about weekly. opencode is made by Anomaly, Pi by
Earendil, both with near-daily releases.

### What decided it

- **opencode has the most features but can't start in our sandbox yet.** Both
  its modes run an HTTP server on localhost, and `opencode acp` connects to
  its own (read in source: `cli/src/services/standalone.ts`). Our sandbox
  lets a process connect only to its proxy, and on Linux open no port at all.
  D31 decides that localhost opens up, but that isn't built.
- **A denial ends opencode's turn over ACP.** Its ACP mode passes "reject"
  without a reason, which stops the turn. Our rule is that the model sees the
  reason and goes on. Its HTTP mode can pass a reason; Goose continues by
  itself.
- **opencode's local server is where its security bugs were:** four
  [advisories](https://github.com/anomalyco/opencode/security/advisories)
  in 2026. Goose had four in 2026 as well, in recipes, imported sessions, its
  desktop app and a review command; two of them concern sessions and recipes,
  so we must keep those features off.
- **Codex can't use our MCP tools on llama.cpp.** It sends them in a form
  llama.cpp skips ([openai/codex#36942](https://github.com/openai/codex/issues/36942)).
  On Ollama it should work.
- **Claude Code with a local model isn't supported** by Anthropic
  ([docs](https://code.claude.com/docs/en/llm-gateway)), and its terms for
  use inside another product need a proper read. Local-only mode must not
  depend on it.
- **Quality is close.** On one 35B open model the
  [Harness Leaderboard](https://huggingface.co/spaces/harness-hub/harness-leaderboard)
  gives Claude Code 0.62, Qwen Code 0.60, Goose 0.59, opencode 0.57, Codex
  0.57 and Pi 0.54. The tokens used differ far more: Goose and Pi need
  about half as many as opencode. On your own hardware, tokens are waiting time.
- **ACP doesn't promise control.** The
  [specification](https://agentclientprotocol.com/protocol/v1/tool-calls)
  says an agent *may* ask for permission. So whether our policy sees every call
  is a property of each harness and version, and has to be tested.

### Option A: build our own coding harness

Our loop in the core, with our own read, edit and shell tools.
- **For:** the policy decides every call by design. No extra process. Works on
  Android. Issue #288 would use the same tools.
- **Against:** the loop is small, but good edits, repair of broken tool calls,
  compaction and stopping endless loops are not. We would own the quality of
  something others work on full time. It is what D12 rejects.

### Option B: adopt opencode only, over HTTP

What D12 said before.
- **For:** the richest feature set, including questions, plan, subagents and undo.
- **Against:** a third protocol used by one agent. Needs the localhost work in the
  sandbox first, and on Linux a bridge into the launch's private network.
  Frequent breaking releases. The next harness needs another adapter.

### Option C: ACP only, install whatever you like

No default. The user picks from the ACP registry (46 agents).
- **For:** fully modular, little code.
- **Against:** every harness needs its own setup for local models, offline
  switches and "only our MCP server"; ACP standardizes none of these.
  Checksums in the registry are optional. Nobody has tested the one you
  picked, and Ask mode can't be promised.

### Option D (chosen): one adapter, one tested default, others welcome

- **One ACP adapter** in `aitvaras-agents`. Copilot needs it anyway (D12).
- **A launch profile per harness:** how to start it, point it at our model
  address, switch off its web tools, telemetry and own configuration, and which
  of its tools are commands and edits. A profile is small and mostly data.
- **Goose is the tested default.** opencode is the second profile, once the
  sandbox opens localhost. Before the default is final, both run the same
  tasks on the same model.
- **Other harnesses** can be added with a command. They are labelled untested,
  and get the same modes and abilities as the tested one: limits would make
  them useless. We try first how each behaves. The app says when a harness
  may not ask before every step.
- **A small built-in agent stays planned,** for what isn't coding: background
  jobs, the Aitvaras chat, voice and the phone. It uses the gateway's tools
  and has no file or shell tools. It comes after the first coding chats.

| Gap that remains | A: own | B: opencode | C: any ACP | D: chosen |
|---|---|---|---|---|
| Web search and page reading | gateway | gateway | gateway | gateway |
| Policy on every call | none | deny a few tools, test | can't be promised | tested for the default, labelled for the rest |
| Questions | we build | none | depends | gateway |
| Plan | we build | native | depends | generic |
| Subagents | we build | native | depends | native, off at first |
| Edit quality and tool-call repair | we build | harness | harness | harness |
| Phone | works | no | no | built-in agent only |
| Our effort | largest | large | small, then endless support | medium |

### Models worth offering first

Early December 2026; this list ages in weeks, so it belongs in data that can
be updated, not in code.

| Machine | First choice | Otherwise |
|---|---|---|
| Mac with 32–48 GB | Qwen4-35B-A3B, 4-bit (about 21 GB in memory) | Gemma 4 26B-A4B; Muse Glimmer 1.5 30B when quality matters more than speed |
| Server without a GPU, 32–64 GB | the same, for background jobs | Gemma 4 26B-A4B |
| 16 GB | Gemma 4 12B or Qwen3.5-9B, for simple chats | |

- **Speed.** Single reports for Qwen4 say about 1,350 prompt tokens per second
  on a fast laptop chip, and 40–120 on server CPUs. A 15,000-token start
  takes about 11 seconds on the first and 2 to 6 minutes on the second. **Coding chats
  on a server without a GPU aren't practical**; it can use the Mac's model
  over the mesh instead.
- **Qwen4 is three weeks old** and has open engine bugs (output collapse with
  parallel requests, repeats in long chats). One request at a time at first.
- Models around 4B can't work as agents.

## Trial results: Goose 1.64.0 (2026-12-23)

`goose-acp` ran on a Mac under our Seatbelt base profile, with writes limited to
its own folder and network limited to one loopback port. A scripted model gave
the same answers every time. No Aitvaras code was changed; a small script played
the core.

**Works**
- Its build attestation matches Goose's release workflow and tag.
- It starts in the sandbox in about a second and speaks ACP v1.
- In `approve` mode it asked before all ten kinds of calls tried, including
  reads, our MCP tools, enabling an extension and a subagent's shell command.
  The request carries the full command in `rawInput`; the title is shortened,
  so our card must never use the title.
- A denied call doesn't run, the model is told, and the turn goes on.
- Stop took under 0.1 seconds during a model answer, a running command (which
  ended too) and an open question. The next turn worked.
- `session/load` in a new process brought the history back, still in `approve`.
- A shell command could reach neither the internet nor Ollama directly.
- It exits when stdin closes.

**The Goose profile has to handle**
- **Must block: a project's plugins run without asking.** Goose starts MCP
  servers and hooks from `.agents/plugins` in the project as soon as a session
  opens, with no permission request, and they see the launch token. They stay in
  the sandbox, but in Full access without one, opening a cloned repository would
  run its code. Two fixes worked in the trial: denying Goose read access to that
  folder in the sandbox, and listing the plugin as `enabled: false` in Goose's own
  settings, which also works without a sandbox. Aitvaras does both before each
  launch.
- **It remembers permissions.** With the shell saved under "always allow" in
  `permission.yaml`, by hand or by answering a request that way, later
  sessions ran it in `approve` mode without asking. With the folder
  read-only, that answer crashes Goose; "allow once" works.
- **Its session database decides whether it asks.** A command that was allowed can
  write `data/sessions/sessions.db`: after setting the mode to `auto` there,
  the rest of that turn and the next ones ran without asking, and a program
  added to the session started when it was loaded outside the sandbox.
- **Not every unasked call has run.** In `approve` mode Goose reports a call with
  broken input or an unknown tool as failed without asking, and never runs it.
  In `auto` mode a command that ran and failed looks the same, so "failed"
  alone doesn't tell them apart.
- **Plugins in Goose's own home** run without asking too.
- **Plugins are matched by path text.** In a project opened through a symlink, the
  disabled plugin's MCP server still ran. With an entry for both paths
  nothing ran.
- **Turn limits.** A subagent that never gave its final answer went on for 1,000
  model calls. `GOOSE_MAX_TURNS` and `GOOSE_SUBAGENT_MAX_TURNS` stop that.
- **Tokens in the environment.** Shell commands and MCP servers inherit
  Goose's environment, with the model token in it. So that token may only
  open the model address, and must end with the launch.
- **`models.dev`** is contacted at start. The sandbox blocks it, and Goose works
  without it.
- **Every call has the kind `other`,** so the profile maps tool names to
  commands, edits and reads itself.
- **A denial carries no reason of ours;** the model gets Goose's fixed text.

**One task with a real model:** `qwen3:30b` (4-bit, about 22 GB in memory, 32k context
in Ollama) had to fix two bugs in a five-line file until its test passed, and save a note
through MCP.
- **The connection worked:** four valid tool calls, each one asked for, and the
  note arrived.
- **The task failed:** it fixed one bug of two, never ran the test and said it
  "should now pass".
- **Slow:** 207 seconds for about 4,100 generated tokens, most of them
  thinking. 719 of them went into Goose's own title request before the first
  answer, which the profile should avoid, since Aitvaras makes titles itself.
- **Small prompts:** the first request was about 2,600 tokens. Ollama reused nearly
  all of it in later steps.

One run of an older model says nothing about newer ones. The model that
Aitvaras recommends has to be chosen by a small set of such tasks.

## Not verified

- Goose in the Linux sandbox, and with the real `aitvaras-mcp` and policy.
- opencode was not run. It was to be compared on the same model.
- Whether a local model is good enough as the Auto reviewer.
- Speed on typical machines; the numbers above are single reports.
- The storage terms of Exa, Tavily and Parallel.
