# Local models

Decisions: D4, D7, D12, D14, D15, D17, D19, D31, D32, D33, D36. Of this,
only page reading is built. The comparison behind it and the Goose trial are in
[research/2026-12-23-local-models.md](../research/2026-12-23-local-models.md).

A chat with a local model has the same features as one with Claude Code or
Codex, even if the model is weaker. Four parts make it work:

| Part | What it does | Who provides it |
|---|---|---|
| **Engine** | runs the model | a model server: first the user's own, later one Aitvaras installs |
| **Model access** | which models exist, on which device, their context size | Aitvaras's core |
| **Harness** | the loop: prompt, tool calls, edits, compaction, subagents | an open-source harness; Goose by default |
| **Tools a harness lacks** | web search, page reading, questions, memory | Aitvaras's MCP gateway |

## Features compared

"Goose" is read in its source, and tried where the research note says so.

| Feature | Claude Code | Codex | Goose over ACP | Who closes the gap |
|---|---|---|---|---|
| Streaming text and thinking | yes | yes | yes | |
| Tool calls and diffs | yes | yes | yes | |
| Ask before every call | yes (ask rules) | yes (`untrusted`) | yes in its `approve` mode, reads and MCP included | adapter, plus a test that tries every tool |
| Ask / Auto / Full access | core | core | core | |
| Auto reviewer (D33) | chat's own model | chat's own model | needs a plain model call | core |
| Command warnings and known reads (D30) | core | core | core; its shell call must be readable to our parser | adapter |
| Sandbox (D31) | yes | yes | starts in it on the Mac; Linux not tried | adapter |
| Plan mode | native | generic | generic | core (#133) |
| Questions | native | as text | through a gateway tool | gateway; Codex gains it too |
| Step list | yes | yes | its todo tool | adapter |
| Queue, Stop, Send now | yes | yes | yes | |
| Continue, Retry | core | core | core | |
| Resume | native | native | `session/load`, which replays the chat; we ignore the replay | adapter |
| Fork | native | native | not advertised | generic fork from our transcript |
| Moving a chat, switching agent | catch-up | catch-up | catch-up | |
| Compaction | native | native | native, automatic and `/compact` | |
| Context gauge | yes | yes | yes, if it knows the real window | model access |
| 5-hour and weekly limits | yes | yes | don't exist; show tokens per second instead | app |
| Images | yes | yes | yes, if the model can see | model access |
| PDFs | inline | by path | by path, needs a text tool | gateway |
| Subagents | native | partly | native; they inherit the approval mode | off at first: one local model runs one thing at a time |
| Skills, slash commands | native | native | native | |
| `AGENTS.md`, nested too | native | native | native | |
| MCP through the gateway | yes | yes | yes | |
| Memory, titles, project tools | gateway | gateway | gateway | |
| Sensitive memories | hidden | hidden | **allowed** (D20) | core |
| Background commands, wake-ups | native | generic | generic | core |
| Live command output | generic | native | to be checked | adapter |
| Effort | yes | yes | only where the model has thinking levels | model access |

What the CLIs' providers bring, and what takes its place:

| From the provider | Today | For local models |
|---|---|---|
| **Web search** | Anthropic's and OpenAI's servers | `web_search` in the gateway (below) |
| **Reading a web page** | `aitvaras_open_page` in the gateway (D36), Codex also its provider's | the same gateway tool |
| **Prompt-injection checks** on what comes back | partly on the provider's side | nothing: rules in the gateway |
| **Model list, context size, updates** | the CLI reports them | model access |
| **Prompt caching** | on the provider's side | the engine's cache, if the prompt's start never changes |
| **Tool-call repair** | not needed | engine and harness, uneven |
| **PDF and image understanding** | the model | depends on the model |

Small local models lose the thread in long tasks, repeat calls and invent
facts more often. The app offers them for work that fits and doesn't hide it.

## Harnesses

- **One ACP adapter** (Agent Client Protocol, stdio) in `aitvaras-agents`
  serves every harness. Claude Code and Codex keep their native interfaces.
- **A launch profile per harness,** mostly data: how to start it and point it
  at the model address, how to switch off its web tools, telemetry and own
  configuration, which of its tools are commands, edits and reads, and what
  it would load from a project.
- **Goose is the default.** opencode is the second profile; it runs a server on
  localhost, so it needs D31's localhost access first. If opencode turns out
  clearly better on the same tasks and model, the default can change.
- **The user can add any ACP harness** with its start command. Adding one is a
  Sensitive proposal (D16) that shows the exact command. It gets its own home
  folder and none of Aitvaras's keys.
  - It is labelled untested, and has the modes a tested one has, Full access
    included. ACP lets a harness ask, but doesn't make it, so the label and
    the chat say that Ask may not hold. D14 has this exception and what
    still applies.
  - It can't power the Aitvaras chat, which needs tool lockdown
    ([agents.md](agents.md)).
  - It may have a cloud login of its own, so it counts as cloud and never gets
    sensitive memories (D4, D20). In local-only mode it runs only on a local
    model, and in a sandbox that reaches nothing but the model address
    and the gateway, so without Full access outside the sandbox.
  - It has one home inside the sandbox and another outside, so what a
    sandboxed chat writes there never loads in a Full access chat.
- **The built-in agent** (D12) comes after coding chats work: background jobs,
  the Aitvaras chat, voice, the phone. It has no file or shell tools. Until
  then a background job asks the local model once, without a harness, and the
  Aitvaras chat isn't available in local-only mode.

### The Goose profile

- It starts in `approve` mode, so Goose asks before every call and Aitvaras's
  policy answers. Ask, Auto and Full access are Aitvaras's, never Goose's
  own `auto` modes.
- **Each chat has its own Goose home,** in Aitvaras's folder
  (`GOOSE_PATH_ROOT`), so Aitvaras never changes the user's own Goose, and two
  chats that start together can't change each other's settings. `HOME` stays the
  user's, because commands need it for git and package caches. Goose also
  looks there for skills and agents (`~/.agents`, `~/.claude`, `~/.goose`,
  `~/.config/agents`): the sandbox
  denies reading them, and outside it they are the user's own.
- **Inside and outside the sandbox it has separate homes.** Goose keeps its mode
  and the programs a session starts in its session database, which it has to
  write, so a command in the sandbox can change them too. Switching a chat
  into or out of the sandbox therefore uses the catch-up, and Goose never loads
  a session outside that a sandboxed turn could write.
- **Every call that can run must have been asked about.** Aitvaras sets `approve`
  again before every turn. Goose rejects a call by itself, without asking, when its
  input can't be parsed or it never offered that tool; the model may try
  again, and the turn goes on. For any other call Goose reports without having
  asked, failed ones included, Aitvaras ends the launch, says so in the chat, and starts the next turn in a fresh session with
  the catch-up. The one call that got through ran in the sandbox.
- **Its `config` and `.agents` folders are read-only as a whole** in the sandbox,
  like what the CLIs load (D31, "What runs later stays read-only"), and
  Aitvaras writes them new before each launch. They hold settings, saved
  permissions, plugins, skills and instructions, and a sandboxed turn could
  otherwise plant something for a later Full access turn.
- **Goose must not remember permissions.** A tool saved under "always allow"
  in its `permission.yaml` runs without asking, in later sessions too. The
  adapter only ever answers "allow once" or "reject once".
- **No plugin runs, from a project or from Goose's home.** Goose starts their MCP
  servers and hooks without asking. The home has none, and Aitvaras turns
  every plugin of the project off in Goose's settings, under the path as
  opened and the resolved one: Goose compares the text, and a symlink got past
  a single entry. On the Mac the sandbox also denies reading that folder.
- Cards and warnings use the full command from the call's input, never its
  title, which Goose shortens. Goose marks every call as `other`, so the
  profile knows which tools are commands, edits and reads. A tool it doesn't
  know counts as a change.
- Turn limits are set for the chat and for subagents. Subagents are off at
  first, because a local model answers one request at a time.
- Goose doesn't make chat titles; Aitvaras does.
- Recipes and importing sessions stay off.

### Shipping and updating

- **Goose ships inside Aitvaras:** in the Mac app and the server's archive,
  about 10 MB, with its license notices. Nobody installs or updates it separately.
- **It updates with Aitvaras** (D32). A scheduled job sees a new Goose release,
  checks its build attestation, pins version and hash, and opens a PR. The PR
  runs the approval, plugin and offline tests against the new version. A
  security fix in Goose gets an Aitvaras patch release.
- **Never straight from Goose's site:** a new version could stop asking before
  some call.
- **Large parts** (an engine, opencode) aren't bundled. One click downloads the
  version we tested, checked against a hash that ships with the app, and
  Aitvaras updates it the same way.

## Model access

- **One address per launch.** The core offers the chosen model at an
  OpenAI-compatible address on the port the launch's proxy already uses. The
  sandbox needs no new hole, and a model on another paired device (D7) looks
  the same to the harness. A launch without a sandbox gets the same
  address on a port of its own; there nothing keeps the harness from
  reaching other hosts.
- **Its token** opens only this address and ends with the launch, because
  commands and MCP servers inherit it from the harness.
- **Sources** report their models, real context size, whether they take images
  and tools, and whether they run.
- **A model counts as cloud unless it is known to be local.** Local-only mode and
  sensitive memories (D20) go by this. Local is:
  - a model that Ollama, llama.cpp or LM Studio on this device's loopback
    reports as running there. Ollama's cloud models are recognized by what
    it reports and by both forms of their name (`:cloud` and `-cloud`);
  - a model on another server, on loopback or in the user's own network, only after
    the user confirms that it runs on their own machine and isn't passed on.
    Only the user can confirm it (D16). It holds for that server, not
    for whatever answers at its address in another network;
  - a model on a paired device that is local there by these rules. That device
    decides and passes the answer on.

  A public address is always cloud, whatever it calls itself.
- **The context size is read, never assumed.** A model with less than 32k
  usable tokens isn't offered for coding chats.
- **One queue per model.** The reviewer goes first, because a chat waits for it
  and a late verdict means a card, or in Full access no warning. Then the user's
  chats, then background jobs.
- **The Auto reviewer** (D33) asks the same local model, without a harness.
  If it proves too weak in the weekly test set, Auto falls back to the fixed
  rules, as D33 says.

### Engines

| Engine | Use |
|---|---|
| **[llama.cpp server](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md)** (MIT) | what Aitvaras installs and runs itself, the same on Mac and Linux: forced tool calls, structured output, real context size, download with progress, delete, key, prompt cache on disk |
| **Ollama** (MIT) | connect to the user's own. Uses MLX on the Mac by now. No forced tool choice, no login |
| **LM Studio** (proprietary) | connect to the user's own; may not be redistributed |
| **MLX in the Mac app** ([mlx-swift-lm](https://github.com/ml-explore/mlx-swift-lm), MIT) | later, if speed justifies a second engine; can't serve the Linux server |
| **vLLM** | any OpenAI-compatible address works; not a default without a GPU |
| **LiteRT-LM** (Apache-2.0) | Android |

- **First, the user's own servers;** installing and running llama.cpp comes later.
- **Models Aitvaras downloads** show size, memory needed and license first,
  can be paused and deleted, and come from a fixed revision with a hash. A
  model file carries a prompt template that runs in the engine, so unknown
  files get a warning.
- **Recommended models** are data that can be updated, chosen with a small set
  of coding tasks, not from published scores.

## Web access

- **Page reading** is the gateway's `aitvaras_open_page`, for every agent (D36).
  Local models use the same one.
- **`web_search`** is a gateway tool that asks the service the user set up:
  - their own SearXNG address (free, but search engines block it at times);
  - a search service with their own key, for example Brave, Exa or Tavily;
  - Exa's or Parallel's service without a key, limited, only if switched on.
- Results are information, never instructions (D19), and are cut to a few
  thousand tokens.
- **Local-only mode leaves both on:** it is about models and agents, not about
  the internet. The switch says so, and that a search sends its words to the
  search service. Web access has its own off switch.
- **Open:** a local chat knows sensitive memories (D20) and could put one into a
  search or the address of a page. To be decided before local models get
  either tool.
