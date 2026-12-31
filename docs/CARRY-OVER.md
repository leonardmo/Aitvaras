# Carry-over checklist from the Swift app

Every useful piece of feedback from the Swift app's issues, sorted by the
feature it belongs to. The full discussion stays on GitHub; each entry links
its source.

**How to use it**
- **Before building a feature,** read its section here next to its feature
  doc. Every entry must end up in one of three states:
  - ✅ built: tick it and add the PR (`✅ #123`);
  - moved to its own issue: replace the box with the issue number;
  - dropped: move it to "Dropped" with a reason. Only the maintainer drops
    entries.
- **Nothing is deleted from this file** until its entry is built, moved or
  dropped. The Swift app itself is only in git history (at `f7ab356b`).
- **Regression checks** (bottom) are bugs the Swift app had. The new app gets
  a test for each one in the matching feature's PR.

Issue links: `https://github.com/leonardmo/Aitvaras/issues/<n>`. Entries
marked `→ #n` moved into a new issue for the rewrite.

## New issues for the rewrite

| Issue | Covers |
|---|---|
| #106 | Design system v1 (from #77, #34, #35) |
| #107 | Agent adapters against recorded CLI sessions (from #94, #95; regressions #23, #86, #43, #57) |
| #108 | Spike: pairing and transport (D9) |
| #109 | One-time import from the Swift app: dropped, nothing is imported (D3) |
| #110 | Spike: CLI agents inside the Android app |
| #111 | Self-hosted runner for the weekly suites |
| #118 | Core skeleton: store, policy, screen protocol, FFI and the new Mac app |
| #123 | MCP gateway for every agent, profile and device (from #97, #53, #48, #72, #89) |

## Chat ([features/chat.md](features/chat.md))

- ✅ #127 **Ask, Auto, and Full access in the composer.** Ask routes native
  edit requests through policy, and Activity lists the files changed without
  a card in one entry per turn.

- ✅ #115 **Transcript is the only record** (#95): never read native session
  files for display or correction. Capture everything from the live stream.
  Native files only for resume and fork.
- ✅ #122 **Long chats stay fast** (#88): no history re-read on Send, a paged
  transcript, layout only for visible rows. The window resize must stay
  smooth with 1,500+ entries and multi-MB payloads (the measured worst case).
  Send writes only the new and changed rows; the transcript is a window of
  at most a few hundred rows whatever the chat's length; a row shows at
  most 16 KB of tool output; a resize measures each windowed row once. A
  changed row in a 502-row chat reads and sends one row (counted in the
  view-model tests).
- ✅ #202 **Turn flow** (#27, #42): the queue (in order, editable, paused by
  a failed or stopped turn, kept here for an offline device), the stopped
  row's journaled Continue and Retry, auto-continue exactly once after a
  usage limit, keep-awake, Continue with…, and wake-ups that survive a
  restart and a Move.
- ✅ #207 **Context use is measured and visible** (#87): the composer shows
  reported totals and the exact size of Aitvaras's additions. The breakdown
  (agent baseline, tools including gateway upstreams, history, tool output)
  depends on the CLI exposing it in the turn stream. Native compaction adds a
  marker and resets the gauge.
- → #201 **Real compaction where Aitvaras owns context** (#103, after M1): a
  structured model summary of the old part, recent messages verbatim, a
  "Context compacted" marker and a gauge reset. Add native compaction markers
  for future adapters when their events are available (including opencode's
  started/delta/ended/failed).
- [ ] **Generic fallbacks for every agent** (#96): edit in place, compaction
  and "use only this project's config" work everywhere. A failed native
  version falls back with a quiet note ("Caught up from kept messages"). A
  kept `/compact` stays a marker, never replayed as text.
- [x] **Short automatic titles** (#100, #122, #208): an instant placeholder without
  filler words ("can you", "please", "bitte"), then a 2–4 word model title
  with a calm fade. Wait for real text if the first message is only a command
  or attachment. Manual rename stays.
- [x] **Find in chat and search across chats** (#84, #206): search stored entries,
  not views. Options for tool output, thinking and attachment names. Case and
  diacritic insensitive by default. Unfold a folded match while it's
  selected. Don't move the reading position until the user jumps, and don't
  fight auto-scroll while streaming.
- [x] **Live project activity** (#85, #302): running chats and files changed
  this turn, including across paired devices.
- [x] **Find earlier project work** (#85, #303): index chat history, search
  across devices and read permitted entries in pages. See #206 for the Mac controls.
- [x] **Concurrent edits** (#85, #304) include live project facts, the
  running chats tool and advisory same-file warnings.
- [x] **Conversations** (#85, #305) connect pairs or whole projects and
  deliver messages between chats.
- [x] **Collaboration wake-ups** (#85, #306) include persistent Stop and Resume.
- [x] **Independent chats an agent proposes** (#85, #307) start from an editable
  approval card. Since #595 they are subchats under the chat that proposed them.
- [ ] **Several chats visible at once** (#60; after M1): split view and/or pop-out
  compact windows. Explicitly not wanted: a second full main window, tabs
  alone.
- [ ] **Less text-heavy turns** (#61): a live step list from plan/todo
  events (Codex `turn/plan/updated`, Aitvaras's own tool for the others, #680),
  an inline terminal
  with streamed output where the agent provides it, result cards, a "files
  touched" pile, calm cues. Nothing jumps or steals focus.
- ✅ #218 **Readable answers and visuals** (#49): more line height and spacing
  (text size unchanged), about 70–80 characters for prose, full width for
  tables, code and visuals. Images, diagrams and charts render. Agent
  instructions say what the chat can display. Rendering, math, pictures and
  the instructions are in #218; the prose width came with the design in
  #176. Closing tests and the live screenshot check: #203.
- ✅ #280 **File previews with the platform previewer** (#62): Quick Look panel
  on Space for file references, attachments and touched files. Diffs stay in
  Changes. Attachments, pictures, file references in answers and tool rows,
  and the turn panel's touched files open in Quick Look (click or Space).
- ✅ #106 (spec `design/components/composer.md`) **Composer controls friendlier** (#35): fewer, clearer controls in the
  control row. Follows the design system.
- [ ] **Looping chats** (#26; after M1): a goal with a verifiable check judged by a
  separate evaluator, or self-paced watching with sleeps. Always a hard budget
  (turns, tokens, time), a visible loop state with the next wake-up, a kill
  switch. A goal must survive compaction.
- → #199 **Wake for auto-continue** (#28; after M1; keep-awake is in #202): with a server peer, the better answer
  is "move it to the server". Keep an opt-in laptop wake only if still
  wanted (needs privileged scheduling on macOS).

## Agents ([features/agents.md](features/agents.md))

- ✅ #115 **One capability table per agent** (#94): no scattered per-provider
  checks for attachments, native history, fork/resend, wake/cron, usage, PDF
  rules, follow-ups, icons and colors.
- → #123 **MCP gateway for every agent** (#97): the only MCP path for every
  agent and profile, strict by default; agent-own servers come over through a
  one-time card or "use for all". Reach view per server, agent, profile and
  device.
- → #648 **Copilot gaps** (#97): approvals, plan mode and token usage as far as
  ACP allows. Anything it can't do is marked unsupported in the table.
- [ ] **Background jobs as one-shot isolated runs** (#98): no tools, a temp
  folder deleted afterwards, the job's chosen backend and account profile.
  Replaces the separate binary lookup, sign-in check and flags.
- [x] **Account profiles that scale** (#9): any number of named profiles per
  agent, each with its own CLI home. Recent ones inline, the rest under
  "More". Switching profiles is a handover. Usage and sign-in per profile.
  Built with #344: each account is a row of its own in the model picker.
- [ ] **First-time CLI setup** (#82): install instructions linked, Check
  again without restart, detected version, sign-in, distinct messages for
  missing / signed out / incompatible. Local chat stays usable meanwhile.
  Tests with fake binaries.
- [ ] **Per-task model assignment and local model sources** (#20): Ollama,
  LM Studio, llama.cpp as sources. Assign provider + model per task (local
  coding, assistant and routines, embeddings, voice). Avoid holding the same
  model twice in two formats where possible.
  Built with #511: the sources, and a local model per chat and project. Still
  open: a model per other task, and the note about holding one twice.
- [ ] **Quiet background work** (#13): on by default. Duty-cycled decoding,
  prefill in chunks, one background job at a time, back off on thermal
  pressure and Low Power Mode, yield immediately to chat and voice.
- → #123 **Gateway "Always allow in this project"** (#53): exact grant per
  tool revision, dropped when the definition changes. Per-server approval
  modes. Changes are logged.
- → #123 **Agents propose MCP servers** (#48, #72): the complete definition,
  stdio included, as one card; OAuth after approval; new tools reach a
  running session without a restart. Decided: free-form URLs and commands,
  no curated catalog.
- [ ] **Chat safety by capability, not word filters** (#104). Grill first;
  the issue lists the questions.
  - **What to enforce:** a chat is limited by what it can reach (processes,
    OS permissions, files, network, tools), never by scanning tool names or
    command text.
  - ✅ **OS permissions** (#150): agent CLIs are spawned so they never
    inherit Aitvaras's OS privacy grants (mail automation, calendar,
    reminders, microphone). A probe test proves it per preset.
  - ✅ **Shell sandbox per preset** (#150, D31).
  - **MCP tools:** decided by their annotations plus per-project grants.
  - **Shell:** destructive-command approvals are optional seatbelts at
    most (#126).
  - **A denial is a proper deny:** the tool doesn't run, the model sees the
    reason, and the turn continues. A blocked tool shows "Blocked by
    Aitvaras: <reason>", never "Succeeded".
  - **Silent stops get a note:** a turn that ends after a tool without an
    answer gets "The agent stopped without answering" with Continue.
- [ ] **Shared terminal and agent SSH keys** (#71): a terminal both the user
  and the agent type into; agent-only keys in hardware-backed storage with
  in-app grants per chat, host and time. Doesn't loosen any rule for tools
  without a shell.

## Settings and proposals ([features/settings-and-proposals.md](features/settings-and-proposals.md))

- [x] **Agents help set up Aitvaras** (#72, #233): read settings and draft
  settings, project and MCP setup changes as one card for the user to
  approve. New servers have a separate tool-permission review after their
  connection check. Browser sign-in works at the gateway; its card and
  shared servers remain in #123.
- [x] **One home per setting, flat menus** (#16, done in #232): no hidden pickers inside
  tabs, no duplicate entry points (project settings had four), no overlapping
  pages ("cloud agents & privacy" vs. providers).

## Projects ([features/projects.md](features/projects.md))

- [ ] **Manage folders after creation** (#6): add and remove folders (built, one
  per device) and per-agent read switches (open) from the one project page. Running chats keep their
  folder, and the UI says changes apply next turn.

## Voice and meetings ([features/voice-and-meetings.md](features/voice-and-meetings.md))

- [ ] **Voice in chat** (#25): dictation in every composer (built on the Mac and
  Android, D40), and voice mode
  with the chat's selected model, with replies shaped for talking. VAD,
  sentence-wise TTS and barge-in carried over.
- [ ] **Recordings belong to any chat** (#75): any chat or a new one as the
  target, reassignable later (logged), project vocabulary, precise
  transcription by default, the language detected rather than fixed, sent to
  the chat when ready.
- [ ] **Live meeting assistant** (#78): a fast model spots answerable open
  questions, the chat model answers from project context, one chat per
  meeting, earlier questions recoverable from the transcript, findings into
  the summary and knowledge.

## Design system ([features/design-system.md](features/design-system.md))

- ✅ #106 **Design session and system** (#77): palette and background, the
  thinking indicator's colors, consistent radii and buttons, an Arc-like
  sidebar with customizable gradients, recognizing a chat at a glance (for
  example a content-matched icon).
- → #106 **Both appearances verified** (#34): every component is checked in
  light and dark at default and minimum window sizes. Screenshots come from
  real windows, not cached views. Catalog references for both appearances
  at both sizes are in `design/catalog/references/` (#106); the real-window
  check stays open for the new Mac app's gallery screenshot tests.

## Testing and CI ([TESTING.md](TESTING.md))

- [ ] **No hanging test runs** (#12): per-test time limits (done for the
  core via nextest), a watchdog for any non-Rust suite, no tests that depend
  on what's installed on the machine.
- [x] **Fast CI** (#10): docs-only and path-filtered jobs, caches refreshed
  by main and read by PRs. Carried into the core job.

## Ideas ([IDEAS.md](IDEAS.md))

- [ ] **Minigame while waiting** (#101): only after ~20 s of a running turn
  or while a model loads, never while the chat needs the user. Inline above
  the composer, off in focus sessions, original game.

## From the Swift app's code

Read once more before its removal. What wasn't written down anywhere is now
in the feature docs, in the section it belongs to:

| Where | What |
|---|---|
| [accounts.md](features/accounts.md), "Lessons from the Swift app" | senders, links, dates, taking in mail |
| [voice-and-meetings.md](features/voice-and-meetings.md), "Lessons from the Swift app" | turns, speakers, recordings that are never lost |
| [local-models.md](features/local-models.md), "Harnesses" | small models in our own loop, opencode, ACP |
| [memory-and-knowledge.md](features/memory-and-knowledge.md), "Later" and "Knowledge" | consolidation, folder index |
| [chat.md](features/chat.md), "Git, worktrees, forge" and "Later ideas" | PR Auto-fix, side questions |
| [agents.md](features/agents.md), "Setup help" and "Background jobs" | sending after a sign-in, unusable answers |
| [settings-and-proposals.md](features/settings-and-proposals.md), "Home and attention" | held and urgent notifications |
| [IDEAS.md](IDEAS.md) | shortcuts, companion, focus coach, notifications of other apps |

New issues: #647 (pushed branch in a single-branch clone), #648 (Copilot), #649
(recordings of stopped and signed-out sessions), #650 (memory search in German),
#653 (tool calls sent twice).

## Regression checks (from fixed Swift-app bugs)

Each becomes a test in the matching feature's PR:

- ✅ #115 **Multi-tool turns survive** (#23): a Claude turn with several tool
  calls, where tool-result frames carry their own UUIDs, must not rebind the
  user input or kill the turn.
- ✅ #115 **Slash commands stay commands** (#86): with a pending catch-up, a
  slash command is sent as a command, never wrapped into the handover text.
- ✅ #115 **Local commands render as commands** (#43): `/usage`-style command
  echoes show as the command plus its attached output, never raw markup.
- ✅ #115 **Approved calls stay visible** (#57): a tool or MCP call that needed
  approval keeps its row after approval.
- [ ] **Archive moves the chat** (#66): archived and auto-archived chats leave
  the active list and the recent five.
- ✅ #202 **Auto-continue works for a signed-in account** (#79): a usage
  limit on the CLI's own login offers auto-continue; without a reset time
  the row says the agent didn't say when, and Continue, Continue with… and
  Move stay offered. (Per-profile accounts come with #9.)
- [ ] **Undo can't crash** (#83): undo and redo in every text surface,
  including after edits made by the app itself.
- ✅ #118 **No word-filter false positives** (#104): a command or tool whose
  text merely contains words like "mail" or "post" runs normally. A real
  denial never lets the tool run and never ends a turn silently. (Policy
  level in #118; the agent-turn half in #122: a denied agent tool goes back
  to the agent with the reason, and the turn continues.)
- ✅ #118 **Following never jumps** (old app's autoscroll bug): at the bottom,
  the newest content is always fully visible, through updates and resizes;
  scrolled anywhere else, nothing on screen moves while new content
  arrives (chat.md, "Following"). Tested pixel-exact on the activity list
  and, since #122, on the transcript, including rows that grow in place and
  streaming text (`TranscriptScrollTests`).
- [ ] **Full access keeps project setup** (#91): no permission preset may
  drop project instructions, skills, commands, subagents or MCP servers. Only
  confirmations are skipped.

## Already settled and carried into the docs

Done in the Swift app; their outcome is now part of the feature docs. Listed
so nothing looks lost:
- #7 unified chat
- #14 project agent setup
- #18 Home attention
- #27 usage-reset continue
- #42 queue
- #45 / #51 / #89 MCP gateway and reach
- #56 sidebar states
- #59 composer permissions
- #93 Aitvaras keeps only its own chats

## Dropped

- **#40 Telegram/WhatsApp chat.** Replaced by Aitvaras's own phone app (D1);
  no messenger bot ships (D17). Two parts carry over to the phone app: voice
  notes and photos as chat input, and streaming replies. Photos and streaming
  are in the Android app; voice notes come with "Voice in chat" (#25).
- **#76 Edit a sent message and continue in the same chat.** Dropped by the
  maintainer in the chat-finish grilling: a wrong message is fixed by Stop
  and sending the right one, and rewinding adds a second path through the
  transcript, the op log and native forks for little gain. Queued messages
  stay editable (#202).
