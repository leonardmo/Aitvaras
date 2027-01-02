# Agent capability tables

Generated from the adapters' capability tables in
`core/crates/aitvaras-agents` (D12, [agents.md](agents.md)). The chat layer
and the UI read only these tables. "generic" means the agent uses the
generic version in the last column; "—" means the feature has no generic
version and its control stays empty.

A test keeps this file in sync with the code. After changing a table, run
`UPDATE_DOCS=1 cargo nextest run -p aitvaras-agents docs_table` in `core/`.

<!-- capability-table:start -->
| Feature | Claude Code | Codex | Pi | Generic version |
|---|---|---|---|---|
| Attachments | native: image and PDF content blocks | native: image input items | native: images inline where the model takes them | files are saved to the project's attachment folder and referenced by path |
| Resume | native: --resume | native: thread/resume | native: --session, once the file names the chat's folder | a fresh session with a catch-up of the messages it hasn't seen |
| Fork (edit a sent message) | native: --resume with --fork-session | native: thread/fork with lastTurnId | native: --fork, then fork before a message | a fresh session caught up from the kept messages |
| Compaction | native: /compact, compact_boundary events | native: thread/compact/start | native: compact, and by itself near the limit | Aitvaras summarizes the older part and continues in a fresh session |
| Plan mode | native: plan permission mode; ExitPlanMode is the plan card | generic | generic | a read-only turn that asks for a plan, shown as a plan card |
| Questions | native: AskUserQuestion through can_use_tool | generic | generic | questions arrive as assistant text; the user answers with the next message |
| Approvals | native: --permission-prompt-tool stdio (can_use_tool) | native: command, file change, permission and MCP approval requests | native: Aitvaras's gate extension, before every tool call | the MCP gateway's approval cards in front of Aitvaras tools |
| Usage and context | native: last assistant input, cache and output counts; matching result model window; no context breakdown; get_usage (experimental), else rate_limit_event | native: thread/tokenUsage/updated last total and model context window; no context breakdown; account/rateLimits/updated | native: each answer's usage; the launch's context size | the gauge stays empty |
| Wake-ups | native: wake-ups, cron, Monitor and background tasks start turns | generic | generic | Aitvaras's trigger system starts the turn and marks it autonomous |
| Live command output | generic | native: item/commandExecution/outputDelta | native: tool_execution_update | output shown when the command finishes |
| Effort | native: --effort | native: turn/start effort | — | the control stays empty |
| MCP servers | native: --mcp-config with --strict-mcp-config; plugin servers off through mcp_toggle | native: -c mcp_servers.aitvaras; the home's servers and plugins off per thread | native: mcp.json with only the gateway, through builtin:mcp | Aitvaras tools through the MCP gateway |
| Interrupt | native: interrupt control request | native: turn/interrupt | native: clear_queue and abort | stop the CLI process; the next Send resumes the session |
| Slash commands | native: commands and skills from init, sent as typed | native: /compact; skills from skills/list | native: /compact; skills from the project's .agents/skills | the command's file is resolved and its instructions sent as text |
| In-text commands and mentions | generic | native: $skill and @file as skill and mention input items | generic | mentions are replaced by the full path of the file or skill |
| Message into a running turn | native: user frames during a turn join the session queue | native: turn/steer | native: prompt with streamingBehavior steer | queued and sent as the next turn |
| Concurrent file edits | native: PreToolUse callback with advisory context for native edits | generic | generic | transcript marker and a reminder on the next turn |
| Tool lockdown | native: --tools WebSearch, --restricted, --strict-mcp-config | native: shell tools off, read-only sandbox, edits and permissions declined by the adapter | native: --no-builtin-tools: only the gateway's tools, and the gate declines any other | the dispatcher runs on the built-in agent |
<!-- capability-table:end -->

## Models

What the Model chip offers comes from each CLI, never from a list in
Aitvaras (#282). A run with no tools in an empty folder starts the CLI,
reads the list and ends without a turn; it runs again at start when the
CLI's `--version` changed.

| | Claude Code | Codex |
|---|---|---|
| Where | the `initialize` control answer's `models` | `model/list` on the app server (every page, `hidden` ones skipped) |
| Model id | `resolvedModel` (aliases such as `opus` and the `default` entry are pinned to it) | `model` |
| Default | the model the `default` entry resolves to | `isDefault` |
| Effort levels | `supportedEffortLevels` per model; none for some older models | `supportedReasoningEfforts[].reasoningEffort` |
| Default effort | not reported: the CLI picks | `defaultReasoningEffort` |
| Older models | `overflow: true`, shown under "More" | — |
| Signed out | not checked | not listed (the start stops at `account/read`) |

Values that start with `-` or contain anything but letters, digits and
`-_.:/[]` are dropped. With no list, a chat runs the CLI's own default.
A read that fails, even on a later page, keeps the last list.

A device's status report carries the lists of the CLIs its probe found
(peer protocol 1.7), so another device can offer them. One that may not
use the device (D35) hears of no CLIs. That device drops any value that fails the
same check, and the device that runs the chat checks the choice against
its own list.

## Concurrent edits

- Claude Code 2.1.347 accepted a `PreToolUse` callback in the stream-json
  initialization request. The adapter matches Write, Edit, MultiEdit and
  NotebookEdit. Its reply contains only `additionalContext` for the event,
  with no permission decision. The callback times out after 650 ms with
  an empty response. The ignored `live_overlap` test exercises Write and
  Edit in two real sessions using the recording profile.
- Codex 0.172.0 lists hook notifications in the schema from
  `codex app-server generate-json-schema`. Its server requests have no
  per-launch pre-edit callback for returning context. Aitvaras uses native
  file change events and the next-turn reminder. It leaves the user's
  hook configuration alone. The ignored `live_overlap_mixed` test checks
  the transcript marker after Codex edits a file Claude Code wrote.

## Strict MCP

Every launch loads only the gateway (`aitvaras`), plus whatever the profile
allows: agent built-ins (on by default), account connectors (off) and, with
the Sensitive setting, the CLI's own servers (off). Lockdown and one-shot
runs load only the gateway. Checked live with Claude Code 2.1.337 and Codex
0.172.0 against a probe server.

| Agent | What the CLI's own strict mode drops | What the adapter adds |
|---|---|---|
| Claude Code | `--strict-mcp-config` drops servers from the CLI's config files. It does **not** drop servers from plugins installed in the CLI home. | After `initialize`, `mcp_status` lists every server with its scope; the adapter switches off what the profile doesn't allow with `mcp_toggle`, before the first turn. The plugin's skills and commands stay. `ENABLE_CLAUDEAI_MCP_SERVERS=false` unless account connectors are on. Stdio servers inherit the CLI's environment, so the token reaches the helper; the gateway's entry has a `timeout` of 24 days, which covers calls without a sign of life too and which no variable lowers (`MCP_TOOL_TIMEOUT`, for all servers, is the same), and `MCP_TIMEOUT` (start) is 90 s. In a chat `permissions.allow` lists `mcp__aitvaras`, so the gateway's policy alone asks. |
| Codex | Nothing by itself. A per-thread `mcp_servers` table **replaces** the launch's table, so it must repeat the gateway entry; a `plugins` table merges. | `config/read` lists the home's servers and plugins; `thread/start` switches off the ones the profile doesn't allow. Plugins from Codex's own marketplaces (computer use, browser, documents) are built-ins; any other plugin is the user's setup and goes off with its skills. `features.apps` (the `codex_apps` connector server) follows the account-connector switch. Stdio servers start with a minimal environment, so `env_vars` passes the token by name; `tool_timeout_sec` is 24 days and `startup_timeout_sec` 90 s. In a chat `default_tools_approval_mode="approve"` leaves asking to the gateway's policy. `mcpServerStatus/list` reports what the thread loaded. |

Not verified yet: claude.ai connectors (the recording account has none),
and Claude Code's built-ins (`ide`, `claude-in-chrome`), which didn't load in
`-p` runs.

## Sandbox

Inside Aitvaras's sandbox (D31) each CLI's own sandbox is off, because
nested Seatbelt fails on macOS. Checked live with Claude Code 2.1.337 and
Codex 0.172.0: every fixture is recorded inside the sandbox.

| Agent | Own sandbox | What else it needs |
|---|---|---|
| Claude Code | `--settings '{"sandbox":{"enabled":false}}'` | `CLAUDE_CODE_TMPDIR`: it uses `/tmp` and ignores `TMPDIR` otherwise. Its login lives in the macOS keychain, so `~/Library/Keychains` is writable (their own access lists keep others from reading the items, not from deleting or overwriting the file). No other agent may change that folder, whatever its project is. Auto still asks before shell commands. |
| Codex | `danger-full-access` (Lockdown keeps `read-only`: its shell is off) | A Plan turn uses the `untrusted` approval policy instead of the read-only sandbox. In Auto it asks nothing; its approval requests come back with Ask (#127). |

## Tool lockdown

The Aitvaras chat (dispatcher) may run on an external agent only if its
adapter can restrict it to Aitvaras's MCP tools plus the agent's own web
search, with the dispatcher workspace as working folder: no shell, no file
edits elsewhere. Otherwise it runs on the built-in agent.

| Agent | Lockdown | How |
|---|---|---|
| Claude Code | native, verified live | `--tools WebSearch` (only built-in tool), `--restricted` (no code-running tools, user and project settings ignored, file tools confined to the working folders), `--strict-mcp-config` with only the gateway. The adapter itself declines every permission request outside the gateway's tools (`mcp__aitvaras__*`) and web search. In the recorded run the agent reported web search as its only tool. |
| Codex | native, verified live | `-c features.shell_tool=false -c features.unified_exec=false`, read-only sandbox, `web_search="live"`, only Aitvaras's MCP servers. The adapter itself declines every command, file-change and permission request. In the recorded run the shell call failed and nothing was written. |
| GitHub Copilot | expected native (adapter not built) | ACP with `--available-tools` limited to the gateway's tools and its web tool, `--disable-builtin-mcps`, `--deny-tool shell --deny-tool write`, `--disallow-temp-dir`. |
| Pi | expected native (adapter not built) | `--no-builtin-tools` with the gateway as the only MCP server and only the gate and Pi's own MCP support as extensions ([local-models.md](local-models.md)). No web search of its own; the gateway has one. |
