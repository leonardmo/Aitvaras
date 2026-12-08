# Chat

Decisions: D2, D6, D11, D12, D14, D24. This doc carries over the chat
behavior the Swift app settled on, adapted to the rewrite, plus the open
issues from that app that are still wanted.

## Transcript

- **Aitvaras's transcript is the only record of a chat.** It's stored by the
  owning peer as typed entries: user, assistant, tool call/result, card,
  marker. Native agent session files are used only to resume and to fork
  natively, never to fill in or correct the transcript. Anything the
  transcript needs is captured from the live event stream.
- **Switching provider or account is free and sends nothing.** The next Send
  carries a **catch-up handover**: the completed messages that this backend
  hasn't seen, newest first within a byte budget, oldest first in the text,
  with a stated count of what was left out.
  - The handover is recorded exactly, and the transcript shows it as an
    expandable "Caught up on N messages" line.
  - **Commands stay commands** (#86). A command the CLI runs without the
    model (`/compact`, `/usage`) goes out alone, and the catch-up waits for
    the next message. A prompt command with a file goes out with the
    catch-up, as the full path of its file. One without a file goes out
    alone. A command is never wrapped into the handover text.
- **Commands and mentions anywhere in the text.** `/command`, `@file` and
  `$skill` work mid-sentence too. Mentions are sent as full paths (or as the
  agent's native mention items). Emails, system paths, URLs and code never
  count as mentions.
  - A backend's watermark advances only once the provider acknowledges the
    turn. An uncertain outcome repeats context rather than skipping it.
  - Edits and deletions after a handover send an explicit correction next time.
- **Long chats stay fast.** The transcript is paged and the UI only lays out
  what's visible. Send never re-reads native history. Find and search run on
  stored entries, not on views.
- **Following** (D29). At the bottom of a transcript or list, the app always
  follows: after every update, and through every resize, the newest content
  is fully visible. Scrolled anywhere else, nothing moves on its own, even
  while the agent keeps writing: the content on screen stays on the same
  pixel, and new content only raises a "Jump to latest (N new)" count. Only
  the user leaves or rejoins the bottom (trackpad, wheel, scroller,
  keyboard, or Jump to latest); a resize or an app-made scroll never does.

## Projects, sidebar and states

- Every chat belongs to a project. **General** is the default. The one
  exception is the Aitvaras chat, which sits above all projects
  ([dispatcher.md](dispatcher.md)). With nothing
  selected, Chat shows an empty transcript and a ready composer. The first
  Send creates the chat, so abandoned drafts leave nothing behind.
- **Sidebar.** Projects and their chats share one list.
  - Each project shows its five most recent chats, plus every running or
    waiting one, with Show more / Show less.
  - A project's + opens a new composer in that project.
  - The selected chat always stays visible.
- **One color and one shape per state:**

  | State | Look | Title |
  |---|---|---|
  | running | pulsing blue dot | normal |
  | needs you | orange bubble | bold |
  | finished, unseen | green check | bold |
  | failed | red octagon | bold |
  | stopped | grey pause | grey |
  | seen | nothing | grey |

  A collapsed project shows its most urgent hidden state. The Chat tab gets a
  badge when any chat needs the user.
- **Archive** moves a chat into a collapsed "Archived (n)" row at the end of
  its project. The open chat stays put until the user leaves it.
- **Titles.** On first Send, a placeholder from the first meaningful words
  appears. A small model then replaces it with a 2–4 word title, fading in
  without a layout jump. Users can rename any time.
- **Several chats at once.** Chats can open side by side (split) or pop out
  into compact windows, so the user can watch agents run while working in
  another chat. There's no second full main window.

## Composer

- **One rounded card.** The input sits on top, with one control row below it:
  attach, project, then four chips, context gauge, Send/Stop. The chips
  read like `Server · Sonnet 5.5 · Auto · Plan`:
  - **Device:** where the chat runs (agent, commands, files). Each entry
    shows what that device can run. It starts at the project's "New chats
    run on"; changing it in a running chat is a Move
    ([devices-and-sync.md](devices-and-sync.md)). Built: the device picker
    for new chats and, in an open chat, a device chip whose menu moves it;
    the combined chip row with Model and How comes with the composer
    redesign.
  - **Model:** agent, account, model and effort. It lists the cloud agents
    installed on the chosen device plus local models on every device (D7).
  - **Mode:** Ask / Auto / Full access.
  - **How:** Plan today; goals and later ways of working go here.
  - A chip with only one possible choice is hidden. The exact look is
    designed in the design system (catalog component and screenshots)
    before it's built, so the row never feels crowded.
  - At narrow widths, controls collapse into icon menus. They never wrap or
    scroll.
  - Unsupported controls keep their space empty, so nothing jumps.
- **The agent switcher scales** to any number of account profiles. Recently
  used ones stay one click away, and the rest sit behind "More".
- **The mode is saved per chat:** Ask / Auto / Full access (D14), the same
  modes as everywhere in the app; Plan is a separate toggle (#133). The mode
  covers the agent's own tools and MCP tools alike. A change applies at the
  next turn boundary. The last manual choice in a project preselects new
  chats there; a project without one starts in Auto.
  - Ask uses Claude Code's default permission mode and Codex's untrusted
    approval policy. Edit requests go through the ordinary approval card
    with Allow once, Always allow in this project, and Deny. The CLIs also
    honor their own existing allow rules.
  - Successful native file edits without a card appear as a single Activity
    entry per turn. Its details list the distinct paths reported by the CLI.
  - Full access skips routine confirmations. It never drops project instructions,
    skills or MCP servers.
  - Full access in a chat the user started also runs the agent without
    Aitvaras's sandbox (D31); the chat header shows "Outside the sandbox".
    In chats Aitvaras started it stays inside.
- **Queue.** While a turn runs, Send queues the message, pinned above the
  composer with "Send now".
  - Queued messages go out in order as separate turns, also in the
    background.
  - Editing holds a message and everything behind it.
  - A failed, interrupted or waiting turn pauses the queue.
- **Attachments:** paste images, add files. Dictation and voice mode are in
  [voice-and-meetings.md](voice-and-meetings.md).

## Turns, activity and cards

- **Live work is visual and calm:**
  - a step list (from the agent's plan/todo events),
  - one activity panel per turn with the latest tool call and counts,
  - an inline terminal for the running command,
  - result cards for finished work.
  Final answers and approval cards stay directly visible. Nothing jumps,
  flashes or steals focus. Reduce Motion is respected.
- **Approval cards** show the full request and reason, with Allow once,
  Always allow in this project, and Deny. They wait until answered (D14).
  Plans and questions from agents render as their own cards.
  For an agent's tool, Always allow covers that tool by name in the project
  (all of `claude.Bash`, say), not one command: CLIs don't describe their
  tools, and narrower grants push people to full access or to clicking
  through without reading. Plain-language explanations and warnings on
  commands are what help people judge a request (D30, #126).
- **Memory and knowledge cards:** "Recalled 3 memories", "Saved: …",
  "Searched knowledge (5 passages)". They expand to show details, and saves
  offer an undo.
- **Readable answers:**
  - Markdown, tables, code, and LaTeX math (inline and display).
  - A comfortable reading width for prose.
  - Links open on click.
  - Images, diagrams and charts render when an answer includes them.
  The agent's instructions say what the chat can display.
- **File previews** use the platform's native previewer (Quick Look on Mac).
  Diffs stay in the Changes view.
- **Stopped turns** leave a compact row with the reason: Stopped, Connection
  lost, Usage limit reached, or "Aitvaras error · category" (Copy details
  copies only the category).
  - **Continue** sends exactly "Continue where you stopped." to the same
    session.
  - **Retry** resends the original input.
  - Each click creates one journaled attempt, so repeats can't double-send.
- **Usage limits.** "Auto-continue when the limit resets" is on by default for
  a usage-limit stop. It authorizes exactly one continuation and no further
  approvals. On a laptop, "keep awake until it continues" is offered; moving
  the chat to the server is the better answer.
- **Turns the agent starts itself** (a wake-up, a finished background task, a
  monitor) get a compact marker instead of a user bubble, and are recorded as
  autonomous with their reason.
- **Wake-ups and schedules** an agent sets are stored in the core's trigger
  system. They survive restarts and Move. Archiving a chat clears them.

## Editing, forking, compaction

- **Edit a sent message** and continue from there in the same chat. The
  generic version starts a fresh session caught up from the kept messages; a
  native fork is an upgrade.
- **Compaction.**
  - **Agents with native compaction** compact themselves. Aitvaras shows a
    "Context compacted" marker and resets the gauge.
  - **Where Aitvaras owns the context** (built-in agent, agents without native
    compaction): real compaction. A model summarizes the older part into a
    structured summary, recent messages stay verbatim, and the same marker
    shows.
  - **Nothing is silently cut.**
  - The gauge suggests "Compact now" at about 70%.
- **Context use is measurable.** The gauge breaks down where context goes
  (base setup, tools, history, tool output), and Aitvaras keeps its own
  additions small.

## Find and search

- **⌘F in a chat** searches the stored entries, including unloaded history,
  with "3 of 12", next/previous, and options for tool output, thinking and
  attachment names. Jumping unfolds a folded row while it's selected.
- **Search across all chats** uses a full-text index over transcripts.

## Chats in one project know about each other

- **Agents in a project can see:** which other chats are running and on what,
  and which files they're changing.
- **Before touching a file** another running chat is editing, an agent is told
  so.
- **Sharing a decision or result** with another chat is an explicit action,
  by the user or by the agent with a card.

## Git, worktrees, forge

- **Worktrees per chat** are optional and off by default. They're created
  outside the user's checkout on `aitvaras/chat-…` branches.
- **The Changes view** shows status and diffs.
  - **Commit** uses the user's identity and native hooks, with no attribution.
  - **Discard** asks for confirmation.
  - **Push** is an outbound action with a visible confirmation: current branch
    to the same name on origin, never force and never the default branch.
- **Pull/merge requests** go through the installed, signed-in `gh` or `glab`.
  Aitvaras stores no forge tokens. Creating one previews title, description,
  base and draft, and needs confirmation.
- **PR Auto-fix (opt-in per PR).** The watcher batches new failing checks, a
  new merge conflict, and new comments and reviews into one autonomous turn
  in the owning chat. It runs best on the server.

## Looping chats

A chat can work toward a **goal** or keep **watching** something:
- **Goal:** a verifiable completion check, judged by a separate evaluator
  model.
- **Watch:** self-paced sleeps between rounds.
- **Always a hard budget:** turns, tokens or time.
- **Visible state:** the chat shows that it's looping, its goal, and the next
  wake-up, with a kill switch.

## Later ideas

An optional minigame while waiting for a long turn, which pauses the moment
the chat needs you ([../IDEAS.md](../IDEAS.md)).
