# Agent capability tables

Generated from the adapters' capability tables in
`core/crates/aitvaras-agents` (D12, [agents.md](agents.md)). The chat layer
and the UI read only these tables. "generic" means the agent uses the
generic version in the last column; "—" means the feature has no generic
version and its control stays empty.

A test keeps this file in sync with the code. After changing a table, run
`UPDATE_DOCS=1 cargo nextest run -p aitvaras-agents docs_table` in `core/`.

<!-- capability-table:start -->
| Feature | Claude Code | Codex | Generic version |
|---|---|---|---|
| Attachments | native: image and PDF content blocks | native: image input items | files are saved to the project's attachment folder and referenced by path |
| Resume | native: --resume | native: thread/resume | a fresh session with a catch-up of the messages it hasn't seen |
| Fork (edit a sent message) | native: --resume with --fork-session | native: thread/fork with lastTurnId | a fresh session caught up from the kept messages |
| Compaction | native: /compact, compact_boundary events | native: thread/compact/start | Aitvaras summarizes the older part and continues in a fresh session |
| Plan mode | native: plan permission mode; ExitPlanMode is the plan card | generic | a read-only turn that asks for a plan, shown as a plan card |
| Questions | native: AskUserQuestion through can_use_tool | generic | questions arrive as assistant text; the user answers with the next message |
| Approvals | native: --permission-prompt-tool stdio (can_use_tool) | native: command, file change, permission and MCP approval requests | the MCP gateway's approval cards in front of Aitvaras tools |
| Usage and context | native: result usage, context per message, rate_limit_event | native: thread/tokenUsage/updated, account/rateLimits/updated | token counts estimated from the transcript |
| Wake-ups | native: wake-ups, cron, Monitor and background tasks start turns | generic | Aitvaras's trigger system starts the turn and marks it autonomous |
| Live command output | generic | native: item/commandExecution/outputDelta | output shown when the command finishes |
| Effort | native: --effort | native: turn/start effort | the control stays empty |
| MCP servers | native: --mcp-config with --strict-mcp-config | native: -c mcp_servers.*; the home's own servers disabled per thread | Aitvaras tools through the MCP gateway |
| Interrupt | native: interrupt control request | native: turn/interrupt | stop the CLI process; the next Send resumes the session |
| Slash commands | native: commands and skills from init, sent as typed | native: /compact; skills from skills/list | the command's file is resolved and its instructions sent as text |
| In-text commands and mentions | generic | native: $skill and @file as skill and mention input items | mentions are replaced by the full path of the file or skill |
| Message into a running turn | native: user frames during a turn join the session queue | native: turn/steer | queued and sent as the next turn |
| Tool lockdown | native: --tools WebSearch, --restricted, --strict-mcp-config | native: shell tools off, read-only sandbox, edits and permissions declined by the adapter | the dispatcher runs on the built-in agent |
<!-- capability-table:end -->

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
| opencode | partly (adapter not built) | Workspace `opencode.json` with `bash`, `edit`, `write`, `patch` off and the gateway as the only MCP server. Web search depends on its provider; with local models only, "MCP tools only". |
