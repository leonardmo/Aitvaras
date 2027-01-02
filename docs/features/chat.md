# Chat

Decisions: D2, D6, D11, D12, D14, D24, D34, D39. This doc carries over the chat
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
  - **Switching the agent in a running chat** (#282). A backend is an agent
    plus its account profile (one default profile per agent until profiles
    exist); everything below is per backend.
    - Each backend keeps its own native session and its own watermark (the
      last transcript row it saw) in the chat, out of sight. Switching back
      resumes that session, and the handover holds only what it missed. A
      session that can't be resumed is replaced by a fresh one with a full
      handover (not built yet: #351). A backend that left without a
      session starts fresh on the whole chat.
    - A restricted chat (it received a sensitive memory) isn't handed to a
      cloud model ([local-models.md](local-models.md), "Restricted chats").
    - The handover holds user messages and answers in full and one line per
      tool call ("Edited src/a.rs", "Ran cargo test: failed"); tool output
      and thinking stay out. **Budget:** a quarter of the new model's
      context window, at most about 50k tokens. Tokens are estimated as
      UTF-8 bytes ÷ 4 for every agent (no CLI counts them, and an API count
      would need a key and a cloud call); the window is the last one the
      CLI reported for that model on this device, else unknown and the cap
      applies.
    - Each handover rewrites `transcript.md` in the chat's own folder, next
      to its attachments: messages in full, tool calls with their target
      and stored output, attachment paths, no thinking. The handover names
      it. It's deleted with the chat.
    - A switch picked during a turn applies from the next Send. The running
      turn and its cards finish on the old agent; a message sent meanwhile
      queues. Wake-ups the old agent set are fired by the core on the new
      one. Mode, Plan, the chat's folder or worktree, attachments, grants,
      the sandbox and the gateway's MCP servers stay with the chat.
      Exception: Pi keeps the sandbox in Full access and other agents don't,
      so changing between Pi and another agent in Full access must never
      leave it without the user's own choice
      ([local-models.md](local-models.md), "Full access").
    - While a switch is pending, a quiet line above the editor says how
      much the new backend catches up on, and whether that is over budget.
      The Model chip's menu marks backends with a session in this chat
      with a dot. The context gauge is empty after a switch until the new
      backend reports.
    - **Over budget,** Send leaves the message waiting with a card below
      it, and the chat waits for the user: **Summarize with the old agent**
      (one turn there writes a structured handover: task, done, open,
      decisions, files touched; the Move "prepare handover" turn; then the
      message sends by itself; greyed with the reason when that agent
      can't run, for example at its usage limit; a failed or stopped
      summary, or one lost to a restart, brings the card back with the
      reason, and any answer then resumes a stopped chat), **Shorten** (the first user message
      in full, cut in the middle if it alone exceeds the budget, then one
      line per left-out stretch, then every file touched in the chat, then
      the newest messages filling the rest), **Send everything** (only
      while it fits in 75 % of a known window), and **Cancel** (the message
      goes back into the editor, with its attachments; from a card on
      another device only the text does, and the app says that the files
      stayed there; what waits behind it goes on, also after a summary
      that failed, whose CLI ended or didn't start, but not after the
      user's Stop). A slash command
      sent alone (`/compact`, not a message that starts with a path) never
      raises it: it runs on the agent the chat still runs on, and the
      switch waits for the next message.
    - Going back to the agent the chat still runs on (in the Model chip, or
      with "Continue with" on a stopped chat) takes the switch back, so the
      card goes too and the waiting message is sent as it is: at once, after
      the continued turn, or after a turn this agent has open at the card
      (one of its own, or the summary), never into it. Going back is the
      user's word that this message goes, so a Stop or a paused queue ends
      for it; a card whose message was deleted leaves a Stop alone and ends only the pause the core set for a summary. The card's answers and picking an agent
      go one after the other: once an answer is switching the chat, the
      message goes to the new agent, and picking the old one then is a
      switch back from the next message.
    - A waiting message that is deleted while its switch is under way
      takes its card along and leaves the switch waiting: the chat doesn't
      go to the new agent with nothing sent, and the next message gets its
      own card.
    - The old agent can still start a turn of its own while the card is
      open (a wake-up, a finished background task). Until that turn has
      ended the card can't be answered ("The agent is still working"):
      the answer would end the agent in the middle of it. That turn is
      the agent's own: if it fails, Retry never resends the user's
      message from before the card (a wake-up's prompt can be retried, as
      everywhere), and the held message keeps waiting for its card.
    - The "Caught up" line is stored with the turn's start and sits above
      its message; Show expands the exact text sent and links the file. It
      says "Shortened" or "Summarized by ‹agent›" when so. A Send the
      provider didn't acknowledge is replaced by the next one's handover.
    - A new CLI that is missing, signed out or fails fails the turn with
      its reason and Retry; nothing switches back on its own, and the
      watermark stays. The chip offers only agents installed on the chat's
      device.
    - It works the same for a chat on another online device: the device
      that runs the chat builds and checks the handover, and the card's
      answer travels with the message. An offline device's chats and
      copies can't switch.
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
  When the width changes (the window, the sidebar, a side panel) the text
  wraps anew; the line at the top of the view then stays where it is, not
  only its row, and the same line through a whole drag.
  Reaching the end by scrolling moves nothing either: the chat stops there
  without bouncing. Every step of the wheel moves the text by the same
  distance, and a trackpad by exactly what it reports. Rows load ahead of
  the reader by distance, not by count, since calls inside a panel take no
  room.
- **Selecting text** works like in one document: from any point of the
  transcript to any other, across paragraphs, tables, code and messages, and
  while an answer streams. Double-click takes a word, triple-click a
  paragraph, ⇧-click extends, and dragging past an edge scrolls. The
  selection stays with its text when rows change, scroll away or arrive.
  Copying gives plain text: paragraphs a blank line apart, table cells
  separated by tabs, list markers kept and formulas as LaTeX in `$`; buttons and
  labels are left out.
- **Calls read as plain words**, never as JSON: "Searched the web: tomatoes",
  or a tool's inputs as "name: value". The full input is in the call's
  details.

## Projects, sidebar and states

- Every chat belongs to a project. **General** is the default. The one
  exception is the Aitvaras chat, which sits above all projects
  ([dispatcher.md](dispatcher.md)). With nothing
  selected, Chat shows an empty transcript and a ready composer. The first
  Send creates the chat, so an abandoned draft never leaves an empty one.
- **Sidebar.** Projects and their chats share one list.
  - Each project shows its five most recent chats, plus every running or
    waiting one, with Show more / Show less.
  - A project's + opens a new composer in that project.
  - Subchats stand under their parent and don't count towards the five. The
    parent shows as long as one of them runs or waits.
  - The selected chat always stays visible.
  - Another device's chat shows live while that device is online. While
    it isn't, or for a device this one isn't paired with, the copy kept
    here stands in, marked with a copy icon and dimmed while its device is
    offline ([devices-and-sync.md](devices-and-sync.md), "Mirrors").
  - A chat's context menu: Delete Chat… for a chat this device or a
    paired one runs and for a copy (a dialog asks), Continue Here for a copy.
- **One color and one shape per state:**

  | State | Look |
  |---|---|
  | running | dot with the flowing running gradient |
  | not responding | orange dot with three dots in it, nothing moves |
  | needs you | amber dot, and the row's background in amber |
  | finished, unseen | green dot |
  | failed | red dot with an exclamation mark |
  | stopped | grey dot with a pause mark |
  | seen | nothing |

  Titles look the same in every state
  ([shell-and-sidebar.md](../../design/components/shell-and-sidebar.md)).

  A collapsed project shows its chats' most urgent state as one circle at its
  icon: needs you, failed, not responding, running, finished but not seen. The
  core decides the order. The Chat tab gets a
  badge when any chat needs the user.
- **Archive** moves a chat into a collapsed "Archived (n)" row at the end of
  its project. Archive is available between turns, and the open chat stays
  put until the user leaves it. Unarchive restores the chat to the active list.
  Archiving ends the idle agent, clears pending wake-ups and auto-continue,
  and removes an eligible worktree as described under "Git, worktrees, forge".
- **Delete** asks in a dialog where the user is, then removes the chat on its
  owning device, together with its mirrors on every device
  ([devices-and-sync.md](devices-and-sync.md)). The dialog's answer is the only
  question (D46); the owner's activity log says that the user deleted it, and from
  which device. A chat that works is stopped first ("Stop and Delete"); when it
  doesn't stop within 20 seconds, it stays and the user reads why. What the dialog
  says: [launch-and-notices.md](../../design/components/launch-and-notices.md),
  "Before something can't be undone".
- **Titles.** On first Send, a placeholder from the first meaningful words
  appears. The chat's own model replaces it: its first turn's instructions
  ask it to call the gateway tool `aitvaras_set_title` once, with a 2–4 word
  title and a glyph name (`design/components/shell-and-sidebar.md`).
  - **An agent can skip the call,** so after a turn that left the chat
    unnamed Aitvaras names it, by what it turned out to be about: it asks the
    chat's own agent once more, on the chat's model, in a run without tools
    that gets only the messages as data. Without a usable answer (offline, a limit, a small local
    model) the words used most name the chat, with no model at all. This is
    the only separate run for titles, and a chat that has a name never
    causes one.
  - The call needs no card. It changes the chat's own label and, where the
    project has no icon of its own yet, that icon.
  - The tool is scoped to the chat and the first meaningful user message.
    A command or attachment alone leaves the title at "New chat" until
    there is text to use, from the user or in the agent's answer. After a turn that failed or was stopped, Aitvaras
    names the chat at the end of the next one.
  - A title or glyph the user sets while the chat is being named stays.
  - No chat has the folder glyph, which would look like a project.
  - Once set, title and glyph don't change on their own. A rename by the user
    always wins. The user can rename from the sidebar or send
    `/rename <request>` to let the agent choose a new title and glyph.
  - The new title fades in without a layout jump.
- **Several chats at once** (after M1). Chats can open side by side (split) or
  pop out into compact windows, so the user can watch agents run while
  working in another chat. There's no second full main window.

## Composer

- **One rounded card.** The input sits on top, with one control row below it:
  attach, project, then four chips, context gauge, Send/Stop. The chips
  read like `Server`, `Sonnet 5.5`, `Auto`, `Plan`; with no room they fold into
  one pill of icons:
  - **Device:** where the chat runs (agent, commands, files). Each entry
    shows what that device can run. It starts at the project's "New chats
    run on"; changing it in a running chat is a Move
    ([devices-and-sync.md](devices-and-sync.md)). Built: the device picker
    for new chats and, in an open chat, a device chip whose menu moves it;
    the combined chip row with Model and How comes with the composer
    redesign.
  - **Model:** agent, account, model and effort. It lists the cloud agents
    installed on the chosen device plus local models on every device (D7).
    Built (#282): the agent, model and effort, grouped by agent, then
    Effort. The lists come from the CLIs themselves
    ([agent-capabilities.md](agent-capabilities.md), "Models"), read at
    start when a CLI's version changed and kept per device. A chat stores a
    concrete model, never an alias, so it keeps its model when the CLI's
    default moves. The effort follows the model: one the new model doesn't
    accept falls back to its default. A CLI that lists no models runs its
    own default, and the chip says so. A change in a running chat applies
    from the next turn (the agent starts again on its session) and shows a
    clock until then. A chat whose model is gone from its CLI's list shows
    a warning chip, and Send waits until another model is picked. Values
    that start with `-` or aren't in the list are refused. A message from
    another device that didn't know the model is gone (an old list, an
    older version, or sent while offline) runs on the CLI's default
    instead of waiting. Retry, Continue and
    messages already queued here don't wait either: the CLI itself refuses a
    model it no longer runs, and the chat shows that. "Continue with…"
    starts the other agent on its own model. The Model setting also takes
    the CLI's aliases (`opus`), pinned when a chat starts.
    **Newest by default** (#637): a model the CLI offers under such a name
    ("the newest Opus"), or its default model where it has no such names, is
    followed, not fixed. The project remembers the name, so its next chats
    start on whatever the CLI offers under it then; a chat keeps its model and
    offers "Switch to" the newer one once, with "Keep" to stay
    (`design/components/composer.md`, "Newer model"). A moved chat keeps its
    model, its effort and the name it follows, as far as the other device's
    CLI offers them: without that model it starts on the newest of its name
    there, else on the CLI's default. A local model stays behind. A model without such a
    name is one version and stays. A device whose CLI is older than another
    device's and lacks a model that one names says "<device> needs a <CLI>
    update for <model>" in the picker. Switching the agent
    in a running chat carries a catch-up handover (Transcript, above).
    Accounts have a row each (#344). Local models are one entry, by model
    server ([local-models.md](local-models.md), "Model servers", #511);
    the local-only switch, which hides what counts as cloud, is #516, and
    models of a paired device in a chat that runs here are #519.
  - For a chat on another device, the chip offers that device's lists:
    the status report of a device that runs chats for others (a server, or
    a Mac that others may use) carries the models of the CLIs it found, and
    this device checks them on receipt (only values a chat could pass on,
    at most 64 models and 12 efforts each, names shortened). The device
    that runs the chat checks every choice against its own list again.
    Unless the user picks, a new chat there starts with that device's own
    choice (its project's model, or the last one picked there): the chip
    names the agent, its tooltip says "Device's choice", and its menu has
    that row to go back to. While
    the device is offline its chats' models can't be changed, and a model
    that is gone doesn't hold Send. A device on an older version reports
    no lists; there the menu offers only "Device's choice", and a running
    chat's chip stays hidden.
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
- **New chats** start with the agent and account, model, effort and mode last
  chosen in that project on this device, unless the project page fixes them. A project
  without a choice uses the defaults in Settings → Chats; the mode there is
  Auto until it's changed. On Pi it is Ask
  ([local-models.md](local-models.md), "Ask and Auto").
- **The mode is saved per chat:** Ask / Auto / Full access (D14), the same
  modes as everywhere in the app; Plan is a separate toggle (#133). The mode
  covers the agent's own tools and MCP tools alike. Every change counts from
  the next call, also during a turn (D14).
  - **Into Full access during a turn:** it stops asking, and the open cards
    Full access wouldn't have asked are allowed at once, also a call the
    reviewer is still judging or has stopped. Cards that ask in every mode
    (a new host, a command outside the sandbox, a proposal, a connection
    between chats) stay open, and so do cards for D30's fixed list and for
    input that can't be read. The turn stays in the sandbox; the next one
    runs outside it where Full access does.
  - **Out of Full access during a turn:** the next call is judged by the new
    mode. A turn that runs outside the sandbox asks about every call until
    it ends, reads and Aitvaras's own and connected tools included, and
    offers only Allow once and Deny. A message to another chat needs the two
    to be connected, so its card offers that; the turn's next message still
    asks. Its process ends with the turn, before anything queued or a turn the CLI starts itself runs. The
    header says "Outside the sandbox" for as long as that is true.
  - After a crash, a usage limit or a restart the chosen mode stays.
  A message that waits for its handover card (over budget, below) was sent
  in a sandboxed mode and never starts outside the sandbox: from Send until
  it is sent on or given back, also while its summary is written or after that failed, choosing
  Full access is refused with "Answer the card first".
  At the open card no turn runs, so for Full access the chat counts as
  idle: leaving Full access applies at once and ends the agent outside the
  sandbox, and Full access whose time is over ends there like in an idle
  chat, also right before a turn the old agent starts itself, which then
  doesn't run. The card and its message stay. A turn the old agent did
  start itself at the card, inside its time, is a running turn like any
  other.
  - Ask, Auto and Plan use Claude Code's default permission mode with ask
    rules for commands and edits, and Codex's untrusted approval policy in
    its own home, so the CLIs ask Aitvaras and the mode is decided in the
    core (D14, #251). In Plan, Claude Code's own plan classifier is off
    too, and Codex runs in Aitvaras's own home in every mode. Edit
    requests in Ask go through the ordinary approval card with Allow once,
    Always allow in this project, and Deny. The CLIs' own allow rules don't
    skip Aitvaras (D14).
  - Auto runs reads, edits in the project, web searches and visits to
    ordinary web pages at once. Other changes of the
    agent's own tools pass the reviewer (D33): what it allows runs, what it
    blocks becomes a card with its reason, offering Allow once and Deny
    (a verdict never creates a grant, and a grant doesn't skip the
    reviewer). D30's fixed list, leaving the sandbox and input that can't
    be read always ask, and no grant covers them, not even one for the
    agent's whole shell. Changes through Aitvaras's gateway (its own tools
    and the MCP servers the user added, `call_tool` included) pass the same
    reviewer, with their whole input: a field such as `description` is part
    of what such a call does. Reads run, and a tool marked destructive or
    always asking gets its card without a review. The agents' other native
    tools ask as before.
  - A command that needs a port comes through the gateway's `run_with_ports`
    (D31). In Auto the reviewer judges it like any other; D30's fixed list is
    a card. In Ask each is a card, without "Always allow". Servers that run
    stand above the composer with **Stop**.
  - A command that needs a host the sandbox keeps closed comes through the
    gateway's `run_with_hosts` (D31). In Auto the reviewer judges command and
    hosts together; sending data, running a download and D30's fixed list are
    cards by fixed rules, and with web access off every one is. In Ask each is a card titled "Run a command with
    access to <host>", with "Always allow this host" in place of "Always allow
    in this project": it opens the host for the project's commands, and the
    next `run_with_hosts` still asks.
  - While the reviewer runs, the call's row says "Reviewing" with the stage
    (quick check, then taking a closer look) and the time so far, and the
    chat isn't waiting for the user: only a block's card makes it wait. A
    blocked card says "The reviewer stopped this" with the reason, above
    the call. A call too long for the reviewer has a card with a quiet note
    instead ("Too long to check automatically. Please look at it
    yourself."): nothing was judged, so nothing was stopped. In every mode a
    command over 64 KB has it too, since the fixed warnings read only that
    much. A waiting card
    holds the whole call, so there is something to look at. A gateway call's row comes from the CLI, so its review shows
    above the composer instead: "Reviewing Save a memory, quick check" with
    the time so far.
  - Each request is judged on its own (`bridge::judge`). A command that
    only reads (`aitvaras_commands::is_read`: known readers without their
    writing options, `printf`, `test` and `[` only in forms that can't set or
    evaluate a variable, no substitutions or redirects except to `/dev/null`,
    git only in the project's own repository; text that bash and zsh could
    split differently never counts) is a read: it runs without a
    card in every mode and isn't logged as an effect. A native edit whose
    files all lie in the chat's folder is an edit in the project. Claude Code's
    web search, and a visit to an ordinary public address
    (`address::is_ordinary`), run in Auto and ask in Ask. An address that looks
    like it carries a secret or a lot of data, or that isn't a public
    website, is a change like any other command or native edit, which the
    reviewer judges in Auto; the agent's own explanation in the call
    (`reason`, `description`) never reaches it. A command on D30's fixed
    list (`aitvaras_commands::always_asks`), `run_outside_sandbox` and
    input it can't read are critical: they always ask, on a definition no
    grant covers. Any other tool asks, and a project grant covers it as
    before. Where the launcher has no reviewer, a change that is a command
    with a warning, or isn't a command, asks the same way (D30's
    fallback). On Pi every command that isn't a known read or on the project's
    list asks (D33).
  - Successful native file edits without a card appear as a single Activity
    entry per turn. Its details list the distinct paths reported by the CLI.
  - Full access skips routine confirmations. It never drops project instructions,
    skills or MCP servers. The reviewer still warns about what it would have
    blocked (D33): each call it would review in Auto (a native change as
    the call starts, a change through the gateway as it arrives) and each
    native call Auto always asks about (D30's fixed list such as a force
    push, and a call whose input can't be read) gets a
    review in the background, at most two at a time per chat, and nothing
    waits for it. Deleting the chat or quitting ends the reviews still
    waiting. Only the model's own block warns: a review that fails (an
    error, a timeout, no clear answer) says nothing about the call, where
    in Auto it would be a card. A block becomes "The reviewer would have stopped this"
    with the reason under the call's row (a gateway call's row is the
    CLI's, so it gets none), an activity entry with that mark and the
    reason, and a notification. For a memory call the reason is replaced
    by a fixed one, as it may quote the memory (D20).
  - **How long:** choosing Full access offers "For an hour" and "Until I
    turn it off". The first is the default and lasts as long as
    "Full access ends after" in Settings → Chats says (60 minutes, only the
    user changes it); then the chat goes back to its previous mode (Ask or
    Auto), also during a turn. A turn never starts in ended Full access,
    whether the user sent it, it was queued, or the CLI started it itself (a
    background task that finished). The Mode chip counts the minutes
    down, in the needs-you color from 5 minutes, and its menu has Add an
    Hour, which extends from the later of now and the current end, and No
    Time Limit.
  - **Without a time limit** it goes on until the user turns it off, also
    after the app or server restarts and in turns the chat starts itself.
    It holds for this chat only: the project doesn't remember it for new
    chats, and forgets an hour it remembered (new chats start in what was
    chosen there before Full access), and a Move doesn't take it along. The composer says
    "Full access ∞"; End Full access is the first choice in that chip's menu. The chat has a
    mark in the sidebar. Switching between Pi and another agent ends it like any Full
    access.
  - Full access in a chat the user started also runs the agent without
    Aitvaras's sandbox (D31); the chat header shows "Outside the sandbox".
    In chats Aitvaras started and in subchats it stays inside, and with Pi too, unless
    the user makes that separate choice (never in a subchat)
    ([local-models.md](local-models.md), "Full access").
- **A message into the running turn.** While a turn runs, Send (Return) queues
  the message (the queue below): it reaches nobody until the turn is done.
  "Send in between" on the waiting message gives it to the agent without
  stopping it. The agent reads it at its next step, usually after the tool call
  that runs.
  - It waits above the composer as "Waiting for the agent's next step". Once
    the agent has it, it moves into the transcript, marked "Delivered", and
    the turn's work goes on below it.
  - If the turn ends first, it goes out as the next message, before those
    that wait for the turn's end. It is stored until the agent has it, and
    leaves the queue in the same write that puts it into the transcript, so
    it is never lost and never sent twice. After a stop, a failure or a
    restart it waits in the paused queue like the others.
  - A click that comes as the turn ends or is being stopped changes nothing: the
    message goes out next, or waits in the paused queue.
  - It never answers an open approval card, question or plan, and neither does a
    message that waits for the turn's end. The card stays, and the agent reads
    the message after the answer.
  - Edit, Save and Delete take it back from the agent first. Claude Code gives it
    back until it reads it. Codex and Pi don't: there the app says that the
    agent already has the message.
    Each time a message is given to the agent it has a new ID, because Claude
    Code drops one it has seen, also after giving it back.
  - Always after the turn: a message that starts with `/` (a command needs a
    turn of its own, also one that an edit turned into a command), any message once the user picked another agent or model
    during the turn or ended a Full access that runs outside the sandbox, one in
    a restricted chat whose turn runs on a cloud model, or with web access and
    without the user's yes to that
    ([local-models.md](local-models.md), "Restricted chats"), and
    messages for an agent that takes none during a turn. A message sent into
    the turn before the chat became restricted goes in after a yes. The old
    model or the process outside the sandbox never gets what was sent for the
    next one. Such a message has no "Send in between".
  - What the agents do (tested live with Claude Code 2.1.358, Codex 0.172.0,
    and Pi 1.11.0 with a scripted model): Claude Code reads it after the running tool call. While it only
    writes text, it finishes that answer and reads the message right after,
    as the next turn. Codex reads it at once: it breaks off a text it is
    writing and starts it again. Pi reads it after the running tool call or
    before it would end the turn. What Codex hasn't read when its turn ends
    it drops, so sending it again doesn't repeat it.
- **Queue.** A message sent during a turn waits, pinned above the composer:
  "Sends when the turn is done".
  - "Interrupt now" stops the running turn and sends that message as the next
    one. Without a running turn the button is "Send now".
  - Queued messages go out in order as separate turns, also in the
    background.
  - Queued messages can be edited or deleted while they wait. Editing holds
    that message and everything behind it, so a half-edited message never
    goes out, even when the edit starts the moment a turn ends. A command's
    output (D39) can only be sent or deleted, so it stays apart from what the
    user wrote.
    The hold lasts while the editor is open: the app renews it every 20
    seconds, and an edit without a renewal for a minute ends like Cancel
    (the app was closed or killed, its device is out of reach or asleep,
    or the phone kept the app in the background). An editor that is still
    open when its message went out puts what was typed into the message
    field. No edit outlasts a restart of the device the chat runs on; a
    queue that was held then waits as paused. While a chat moves its queue
    can't change, so an edit left then ends when the Move has failed.
  - A failed, interrupted or waiting turn pauses the queue, and the queue
    says so ("Paused. Send one now, or send a message to go on."). A turn
    the agent starts itself doesn't resume it, even once it completes and
    the chat looks idle; the user's next message, Send now, Continue or
    Retry does. Send now sends the message it's on, even past one being
    edited. An explicit Stop also suspends automation. Continue or Retry
    can run that one turn while automation remains paused.
  - For a chat that runs on another device, messages queue there. While that
    device is offline they wait here as "Queued, delivers when ‹device› is
    online" and go out in order once it's back, after a turn that runs there.
    Each carries its ID, so a
    resend after a lost answer never sends twice. Only Delete works on a
    message waiting here. A message the other device would refuse (over
    the size limit) isn't kept, so it can't hold up the ones behind it. If
    the chat's project was deleted meanwhile, the message shows as "Not
    delivered: the project was deleted" and isn't sent again. Delete removes
    it.
  - Sent messages can't be edited. A wrong message is fixed by Stop and
    sending the right one.
- **Attachments**, screenshots first:
  - ⌘V pastes from the clipboard; dragging works from the screenshot
    thumbnail, Finder or any app. (The composer's part is #245.)
  - An image shows as a thumbnail in the composer before sending and in the
    sent bubble after; Quick Look opens it on Space.
  - A file is copied when it's attached, so it may move or change
    afterwards. A message may be only attachments. What a file is comes
    from its contents, never its name.
  - **Images** (PNG, JPEG, GIF, WebP) are scaled down to the model's
    native resolution: the long side at most 2576 px and at most 4,784
    visual tokens of 28 × 28 px (Claude from 4.7 on). They are never
    enlarged. Claude would shrink them to that size itself, so it costs
    nothing extra and the upload is smaller. Codex gets the same size: a
    Retina screenshot costs it about 5,000 tokens instead of about 9,000.
    Size in bytes doesn't change the cost, only pixels do, so screenshots
    stay PNG (JPEG would blur small text) and photos stay JPEG. The copy
    that's sent is upright, carries no metadata (no location), and stays
    under 5 MB in base64, the lowest limit on Claude's platforms. The
    original is kept, and the agent is told where, for detail. HEIC is
    converted to PNG by the app first (ImageIO on the Mac).
  - **PDFs** go to Claude inline up to 20 MB, and by path beyond that. Codex
    gets them by path.
  - **Other files** go by path: the agent reads them from the chat's
    attachment folder, which is inside Aitvaras's state, not the project.
    The project and its git history stay clean, and the chat's agent can
    read its own folder only, never another chat's (D31). A file agents
    may not read (keys, mail, Aitvaras's state, a CLI's login) can't be
    attached, even through a link.
  - **Limits**, checked when a file is attached, with the file and the
    limit in the message: 100 MB for any file, 64 MB and 64 megapixels for
    an image.
  - **Cleanup.** Deleting a chat deletes its attachments. Attached but
    never sent: removed when taken off the message, and at the next start
    unless a draft has them. Archived chats keep theirs, like their
    transcript.
  - Attachments enter the chat's folder when its owner queues or starts the
    message. A queued file survives a restart and is removed if the message
    is deleted. Retry uses the attachments from the original message.
  - For a chat on another device, the owner pulls staged originals over the
    encrypted mesh in 512 KiB chunks, checks their size and SHA-256, then
    applies its own attachment rules. While the owner is offline, the files
    wait with the message in the sender's outbox. A remote message can carry
    up to 32 attachments totaling 400 MiB.
  - A new chat on another device can start with attachments and in its own
    worktree. The owner fetches the
    files first, checks again that the other device may use it, and then makes
    the chat. A start it refuses leaves neither a chat nor a worktree, and the
    files stay with the message being written. A chat whose agent then can't
    start stays, like one started there.
    An owner on an older version refuses such a start.
  - When the answer to such a start is lost, the message stays in the draft.
    Sending the same one again within an hour opens the chat the other device
    already started, instead of starting a second one, unless that chat was
    deleted meanwhile. If it moved to another device, the message says so. This needs the app to stay open, and an owner on an older version starts another chat.
  - Mirrors keep references. Opening a file fetches the original directly
    from the owner while the project permits sharing. The signed row supplies
    the expected size. A verified copy can be reopened while the owner is
    offline. The preview cache is cleared at the next app start.
  - Move carries originals, scaled copies and queued attachments. The target
    verifies all files before it tells the source to commit. Once the source
    gives up ownership, it removes its copy. A peer that cannot move the files
    cannot take over a chat that has attachments.
- Dictation and voice mode are in [voice-and-meetings.md](voice-and-meetings.md).

### Drafts

What is written and not sent yet belongs to its chat, with its attached files.

- **One per chat**, one per project for a new chat, and one per chat for a new
  subchat of it. Switching away keeps
  it, switching back shows it again; a chat without one has an empty field.
  A chat's copy from another device and the chat itself share one, and a
  chat that moves keeps it.
- **Only a sent message leaves its draft.** One that fails stays in its chat
  with its files, also when another chat is open by then. What was typed
  while it went out stays too; while a new chat starts, it goes along into
  that chat's field. Emptying the field removes the draft.
- **Kept across closing, updating and a crash of the app.** The core stores drafts within
  a second of a change, on leaving the chat and on quitting. A file that was
  refused isn't kept. A new chat's draft includes what the user picked for it
  (device, agent, model, and the mode except Full access).
- **Only on the device they are typed on**: in its database, never synced,
  in a copy, moved along with a chat or logged. (Syncing them is a later
  idea.)
- **Archiving** a chat keeps its draft. **Deleting** a chat or project
  deletes its draft, that of its new subchat, and the drafts' files, also when another device deleted
  it, as soon as this one hears of it.
- The sidebar, on the phone the list of chats, shows a pencil on a chat with a
  draft.

Both apps do all of this. On the phone the project of a new chat is chosen next
to its text, so what is written goes along to the project the user chooses, in
front of a draft that is there already, and what was picked for that one then
counts for both. With an empty field, the project's own draft shows. The start
page opens with a draft if there is one: the last one, or after the app ended
that of the project used last.

## Turns, activity and cards

- **A turn is easy to read.** The chat holds only the user's messages, what
  needs the user, a summary and the answer. The rest is one click away.
  - **While the agent works,** one activity panel is always at the end of the
    chat: the step list, the current action (an inline terminal for a
    command), the progress and the time. Commands, searches and results are
    not rows in the chat; they're in the turn's **details**, closed until the
    user opens them from the panel. The agent's short messages in between go
    there too, and show in the panel as what it does now.
  - **What needs the user** (approvals, questions, plans, configuration
    proposals) is directly below the panel, at the most recent place. When
    several wait, each says "1 of 3". An answered card moves into the details,
    with the answer. A proposal still open when the turn ends stays at the end
    of the chat until it's answered, and the chat keeps saying "Needs you".
  - **After the turn** the whole answer shows, and below it a short box: what
    was done, which files changed with + and − lines, what was checked, what is
    open. It is green, or amber when something is open or waits for the user.
    Saving a memory after the answer doesn't change that it is the answer.
  - **Facts come from Aitvaras, words from the agent.** Files, lines, checks,
    commands and the time are read from the calls; the agent writes two or
    three sentences, the "In short:" paragraph at the end of its reply, which
    shows only in the box. There is no extra model call. What isn't known isn't claimed: a
    test whose result can't be told is never "passed".
  - **Steps are the agent's.** Aitvaras asks it for a step list on longer
    tasks and never invents one. Claude Code and Pi have no tool for it, so
    Aitvaras gives them one ([agents.md](agents.md)). Without a list the panel
    shows the current action alone.
  - Nothing jumps, flashes or steals focus. Reduce Motion is respected. Look
    and behavior: `design/components/activity-panel.md`.
- **Approval cards** show the full request and reason, with Allow once,
  Always allow in this project, and Deny. They wait until answered (D14). If
  the agent stopped waiting for a tool of Aitvaras or an MCP server, the card
  goes and a line in the chat says that it didn't run.
  Plans and questions from agents render as their own cards.
  For an agent's tool, Always allow covers that tool by name in the project
  (all of `claude.Bash`, say), not one command: CLIs don't describe their
  tools, and narrower grants push people to full access or to clicking
  through without reading. On Pi, which has no reviewer, it covers the one
  command shown ([local-models.md](local-models.md), "Ask and Auto").
  Where the policy would ask again anyway, the card has no Always allow, so
  no button stores something that does nothing (D14).
  Plain-language explanations and warnings on
  commands are what help people judge a request (D30, #126).
- **A command's card starts with the agent's reason**, marked as the agent's own
  words that nobody checked. A long command shows its first lines with Show all;
  its warnings always show (`design/components/transcript-and-cards.md`).
- **A decided card says how, and on which device:** the core keeps the answer with
  the card and words its one line, "Allowed on Phone: npm test"
  (`design/components/transcript-and-cards.md`, "Once decided").
- **Command warnings** (D30) come from fixed rules in the core
  (`aitvaras-commands`) that parse the command as a shell would, so
  `grep rm` raises nothing and `sh -c "rm …"` does. They're found when the
  command arrives and stored with it, so past rows keep theirs.
  - They show on approval cards, on command rows and in the activity log, in
    every mode. Commands that ran without a card share one entry per turn
    ("Ran 14 commands", "1 deleted files") that unfolds to the ones with a
    warning; a command with a card has its own entry.
  - A command that runs over `ssh` says "Runs on another computer" instead of
    "Works outside the project folder". It names the computer only when the whole
    command is one plain `ssh [user@]host …`: no options, nothing before or
    beside it, no variables. In any other form the name could be wrong, and the
    agent writes the command. A plain `ssh localhost …` "Works outside the
    project folder".
  - "Can't be fully checked" stands on a command with a redirect or a
    here-document written so that the rules could miss a part of it, such as
    `rm 2>/dev/null -rf x`. It always asks, in Auto too, and can't be on Pi's
    list of allowed commands. A command that certainly only reads never has it.
  - A finished turn's summary counts them in one quiet line, without the
    commands. Red there is only what the reviewer would have stopped, and
    commands with a warning that failed. A command the reviewer would have
    stopped is only in that line, not counted again.
  - Temporary folders don't count as outside the project. Uploads to this
    machine itself don't count as sending data out. A script's contents, or
    a command a program only builds while running, can't be seen.
  - They only inform. In Auto they go to the reviewer (D33); alone they ask
    only for D30's fixed list, or when the reviewer is turned off. On Pi a
    command with a warning can only be allowed once. The
    one-sentence explanation of a command is in agents.md, "Explaining commands".
- **Memory and knowledge cards:** "Recalled 3 memories", "Saved: …",
  "Changed: …", "Moved to trash: …", "Searched knowledge (5 passages)". They
  expand to show details. Every memory operation has one, and changes offer
  an undo. The row stores only which memories it was about, so an erased
  memory's text is gone from the chat too.
- **Readable answers:**
  - Markdown, tables, code, and LaTeX math (inline and display).
  - A comfortable reading width for prose.
  - Links open on click.
  - Images, diagrams and charts render when an answer includes them.
  The agent's instructions say what the chat can display.
  - The core parses Markdown once into typed blocks (paragraph, heading,
    code, math, table, image, rule, with list and quote depth); each app
    draws them natively. Raw HTML shows as its source.
  - A picture inside a link (a badge) opens the link, not the picture.
    A local picture the agent creates after writing its answer appears as
    soon as the chat changes again; until then the row says it isn't there.
  - Math is drawn natively (SwiftMath on the Mac, the app's own small
    renderer on Android, which has no maintained library for it; no WebView). A formula
    that can't be drawn shows as its LaTeX source in mono, never as a gap.
  - Links open on click only for `http`, `https` and `mailto`. A link to
    a local path, or a code span that is a path (`src/main.rs`, also with
    `:line`), becomes a file link when the core finds an existing file
    inside the chat's folder (after symlinks, "Where files are looked for"); it opens in Quick Look,
    never in its app. Any other target keeps its text without the link.
  - Pictures (PNG, JPEG) show only from inside the chat's folder, at a
    size the core reads first, so the row never jumps when the picture
    loads. A picture over 64 million pixels doesn't show, and the app
    decodes pictures at display size, never at full size. Pictures on
    the web are never fetched by themselves: they show as a link.
  - **Where files are looked for.** The chat's folder is its worktree, or its
    project's folder, or General's own. A name in an answer counts from there
    first, then from the folders the agent's commands ran in during the same
    turn, the newest first (`cd site && make shots`, then
    `![](shots/a.png)`). A new turn starts at the chat's folder again, as in
    the activity panel. Wherever it counts from, the file must really be inside
    the chat's folder. A picture that isn't shown says why
    (`design/components/transcript-and-cards.md`, "Code and pictures").
    A copy says that the picture is on the device that runs the chat.
  - **Pictures of a chat on another device** come over the mesh when the app
    asks for one (#698). When they load by themselves is in
    `design/components/transcript-and-cards.md`, "Code and pictures".
    - Only a device that may use the one with the chat gets them (D35).
    - The other device names the chat, the row and the picture as the answer
      calls it, never a path. The device with the chat reads its own stored row
      again, and gives the picture out only if that row shows it: the same
      search, limits and folder as on its own screen. A file put in its place
      afterwards doesn't arrive.
    - Giving a picture and receiving it pass both devices' policies and are
      logged. What arrives is checked against its hash and has to be a picture
      within the limits before the app decodes it. The agent chose its name,
      so the copy always ends like a picture (`setup.apk.png`), and nothing
      opens it as a program.
    - At most three come from one device at a time; the others wait.
    - An app from before this can't read a row with such a picture. So an app
      says when it can, and one that doesn't gets the words "is on the device
      that runs this chat" in the picture's place (D9).
    - It is kept as a read-only copy in a cache of at most 256 MB, the oldest
      go first, and the next start empties it.
  - A code block has a Copy button and shows at most 64 KB.
- **Streaming answers** flow in instead of jumping in bursts:
  - **Checkpoints.** The core cuts the streaming text at the start of each
    top-level block that follows a blank line, once that block's first
    line is complete. Markdown has closed every paragraph, list, quote,
    fence and table there, so formatting never crosses a checkpoint and the
    blocks before it are final: the core parses them once and sends them
    once, and each update carries only newly finished blocks plus the last
    block (the tail). The cost of an update doesn't grow with the answer.
    One block that keeps growing (a long list or code block) is still
    parsed whole on each update. Link definitions carry across
    checkpoints; a link defined after its use resolves when the message is
    stored.
  - **Formatting shows early.** In the tail, open markers count as closed:
    `**bol` shows as bold "bol", `` `cod `` as code, an open `$$` as math
    (or its source until it can be drawn). A marker with nothing after it
    yet is left out. A table line waits until its `|---|` row has every
    column. Money (`$5`) and intraword `_` are left alone. If the message
    ends with a marker that never closes, the stored row shows it as text.
  - **Reveal.** The app shows characters at a smoothed pace, fast while
    far behind and never crawling, about 0.2 seconds behind what arrived.
    The newest characters fade in; the word being written is laid out whole,
    so words never jump to the next line. Code shows line by line, tables
    row by row, formulas and pictures fade in whole. Progress notes
    animate too. A window that can't be seen draws nothing; an answer
    that hadn't fully appeared shows whole once the next one comes.
  - **End and Stop.** When the message is stored (or the turn is stopped
    and its text stored), the row finishes the reveal within 0.3 seconds
    and then looks exactly like the stored row, height included.
  - **Gliding.** A growing row eases toward its new height, so the list
    glides along while following; scrolled back, nothing on screen moves.
    With Reduce Motion on, the height changes at once while the fade and
    reveal still play. Settings → Motion → "Play animations even with
    Reduce Motion" brings the gliding back on that Mac.
  - The app measures a finished block once per width and keeps its view;
    only the blocks at the frontier are rebuilt each frame.
- **File previews** use the platform's native previewer (Quick Look on Mac),
  on click or on Space: attachments, pictures in answers, file links in
  answers, and the files of Read, Edit and Write calls (their transcript
  rows and the turn panel's history). The core checks every path first:
  only an existing file inside the chat's folder opens. A tool row opens
  the path its call names, not the shortened line it shows; a file Codex
  renamed opens under its new name. A path is tried as written before it
  is read as a link (without `#fragment` or `?query`, `%20` decoded), so a
  name that holds `#`, `?` or `%` opens too. Copies of chats
  from other devices and chats running elsewhere have no file here: the
  core names no file for their tool rows and panels, so
  their paths stay text. Diffs stay in the Changes view.
- **Thinking.** Aitvaras asks both CLIs for summaries of the model's thinking,
  since neither sends any otherwise (Claude Code: `showThinkingSummaries`;
  Codex: `model_reasoning_summary="auto"`, its models default to none). Claude
  writes sentences, Codex short headings. The panel shows them while the agent
  thinks, and the last calls with their results when none come: a model may
  answer without thinking. Background jobs don't ask.
- **Is it really working?** A running turn that doesn't get on says so in its
  panel, in the sidebar and, when it lasts 2 minutes, in one notification.
  - **Silence** under 2 minutes looks like work: no time, no hint. From then
    on the animation stops, the panel turns orange and counts: "No sign of life
    for 2:14". The only button is **Stop and continue**: it ends the turn and
    its agent process, which may hang, and goes on in the same session. A
    message the agent never took is sent again instead, and a handover
    summary is asked for again. The user's own Stop in between wins.
  - Anything the CLI sends is a sign of life, also what the chat doesn't show.
    The next one turns the panel back to normal by itself. The notification goes
    then too, or when the turn is stopped; about a chat that failed it stays
    until the user goes on with it.
  - **Not silence:** a running command (from 10 seconds on, its running time
    shows beside its name), a card that waits for the user, the Auto reviewer,
    a compaction, and the time the device sleeps.
  - **A local model that loads or reads a long chat** can say nothing for many
    minutes, and that is no silence either: while its request is open, Aitvaras
    asks the server every 20 seconds whether it is still there. Any answer
    counts, so it works with every server. That holds for a chat that waits behind
    another one's request, too. A server that doesn't answer for 2 minutes is
    silence, and a broken connection ends the request with an error.
  - **What the agent's CLI knows shows at once:** "No network. Waiting to
    reconnect" and "Anthropic isn't responding, retrying" (or OpenAI). Both
    CLIs report each retry (Claude Code as `api_retry`, Codex as an `error`
    with `willRetry`) and go on by themselves, so there is no button. A retry
    is no sign of life. An agent process that ends is "Stopped unexpectedly",
    with Retry.
  - **Silence alone never stops a turn:** the agent may be thinking. Only a lost
    or changed network does (next point).
- **After a network outage** a chat with Claude Code or Codex goes on by itself.
  The device that runs it watches its own network while a turn runs: whether it
  has a way to the internet, and which one. It sends nothing to find out. A chat
  on a local model isn't affected, and neither is one whose screen is on another
  device: the chat keeps running, and the screen reconnects.
  - **Offline**, a running turn that got silent says "No network. Continues when
    you're back online". A running command or an open card keeps its own look.
  - **Back online, or in another network** (Wi-Fi, a VPN): the model has 20
    seconds to say something. What the agent's process says by itself, such as a
    retry, doesn't count. If nothing comes, Aitvaras does what **Stop and
    continue** does: text that arrived stays, and only a message the agent never
    took is sent again.
  - **Never** while a tool call runs (a subagent is one), a card waits, the Auto
    reviewer decides or the context is summarized. The 20 seconds begin again
    after it.
  - **Work in the background** (a command or subagent that goes on after its
    call or its turn) ends with the agent's process. So the chat doesn't go on by itself:
    after the 20 seconds the panel shows "No sign of life" with **Stop and
    continue**, and one notification says why. A turn that failed keeps its
    stopped row.
  - **An agent that gave up** during the outage ended its turn with "Connection
    lost". It goes on in the same way, and until then its row says "Connection
    lost. Continues automatically". The user can go on earlier.
  - **Three tries**, each with 20 seconds more than the one before. After the
    third the panel shows "No sign of life" with **Stop and continue** (or the
    stopped row its buttons), and one notification says so. An answer from the
    model or a new message starts the count again.
  - **The user's Stop always wins**, also while Aitvaras is at it.
  - The stopped turn ends with a quiet note instead of "Stopped by you":
    "Connection was lost, continued automatically".
  - The new turn has the chat's limits as they are then: its mode (Full access
    only as long as it lasts), "local models only", and what its project allows.
  - **Parents and subchats** (#595) go on each for itself. A chat between its
    turns has nothing to go on with, so a parent that only waits for its
    subchats isn't restarted, nor is a subchat that waits for its parent's
    answer. A subchat's limits are its parent's as they are then.
  - Not noticed: a router that lost its own connection. The device still has a
    way out, so the agent's own retries or "No sign of life" show it.
- **Stopped turns** leave a compact row with the reason: Stopped by you,
  Connection lost, "Weekly limit reached" (the limit by its name, "Usage limit
  reached" where the agent didn't say which), or "Aitvaras error: category" (Copy details
  copies only the category). An agent process that ends without a word is
  "Stopped unexpectedly".
  - **Stop always works.** An agent that refuses to stop ends at once, and one
    that doesn't answer, or says yes and goes on, after 5 seconds: its process
    ends with the turn, and the next message starts it again in the same
    session. A Stop before the agent got the message leaves the agent running.
  - **Continue** sends exactly "Continue where you stopped." to the same
    session.
  - **Retry** resends what the stopped turn started with: the user's
    message, a wake-up's prompt (whoever fired it), or Continue's text. A
    note from Aitvaras, a compaction and a turn the agent started itself
    for its own work offer no Retry. Background work that shows up during
    the user's turn keeps that turn's Retry.
  - Each click creates one journaled attempt, so repeats can't double-send.
    The attempt is stored in the same write that starts the turn, so a
    crash between the two never sends twice either.
- **Usage limits.** "Auto-continue when the limit resets" is on by default for
  a usage-limit stop. It authorizes exactly one continuation and no further
  approvals. The stopped row also offers:
  - **Keep this Mac awake until it continues:** a plain power assertion,
    shown in the sidebar while it holds, ending when the continuation starts
    or the user cancels. It doesn't stop sleep with the lid closed on
    battery, and it never wakes a sleeping Mac (that is #199, after M1).
  - **Move to server**, the better answer when there is one.
  - **Continue with…**, the Model chip's choices (other accounts, providers,
    local models). The chat switches from then on, exactly like a switch in
    the Model chip, and the Continue carries the catch-up (over budget, the
    card first, with Summarize greyed). Auto-continue is cancelled, and
    nothing switches back when the limit resets. Until
    profiles and models exist in the core, the choices are the other agent
    CLIs.
  - Auto-continue fires at the limit's reset, plus 30 seconds and never
    sooner than a minute. When the agent doesn't say which limit it was,
    Aitvaras asks it for new figures and takes the fullest limit that counts
    for the model, if at least 90% of it is used; of several that are used
    up, the last to reset. A limit the agent named isn't swapped for a guess. Newer
    figures correct the limit and the time while the chat waits, to a later
    one only when that limit is used up. A reset that
    has passed is never used, and without a known one the chat waits for the
    user and says so. It stays with the device where the limit was hit: a
    Move doesn't take it along.
- **Turns the agent starts itself** (a wake-up, a finished background task, a
  monitor) get a compact marker instead of a user bubble, and are recorded as
  autonomous with their reason.
- **Wake-ups and schedules** an agent sets are stored in the core's trigger
  system. They survive restarts and Move. Archiving a chat clears them.
  - A wake-up is stored once the CLI accepted the call. One the user or
    the policy denied, or that failed, never fires.
  - While the CLI process that set it still runs, it fires its own
    wake-up, and the stored copy is dropped when that turn starts. Any
    other process (after a restart, a Move, or Continue with…) never
    fires it, so the core starts the turn itself, marked as a wake-up.
  - If the process that set it hasn't fired it 10 minutes after it was
    due, it never will (a CLI may not fire wake-ups in the mode Aitvaras
    runs it in), and the core fires it. If that process ends sooner, the
    core fires it at once.
  - A due trigger that can't fire yet (the chat runs a turn, is moving, or
    runs elsewhere) waits for the chat to change, or a minute, before it
    tries again.
  - The chat says when it continues by itself, above the message field, and the user
    can turn that off there. What the line says comes from the core for every app
    (`next_start`), from the chat and its subchats on all devices. Of a device that
    can't be reached now, it counts what was last known: its subchat still reports
    once it is back.
  - A wake-up's delay is clamped to between 1 minute and 1 hour, as the CLIs
    do.

## Suggested next messages

Below the last answer stand up to three short messages the user could send next.
A tap puts one into the message box. It is never sent by itself.

- **They come from the agent's own answer.** It may end its reply with a list
  after "Suggested next messages:", and the core cuts that out of the answer. So
  there is no extra model call, and the cost is the few tokens of the list. It
  works the same with local models, and in a reply without tools. Nothing runs
  when the agent writes none, and Aitvaras adds none of its own.
- **None is fine.** The agent is told to write one only when it is likely the
  user's next wish, and no filler. More than three, or anything but a list after
  the marker, is an ordinary part of the answer.
- **They go** when the user types, sends something or a new turn starts. They don't
  come back in that chat until the next answer.
- **They are never an approval.** The agent may have read a web page, a mail or a
  file that wants one (D19), so:
  - none shows while something in the chat waits for the user (a card, a proposal,
    a subchat to start, a message in the queue), after a turn that stopped or
    failed, or when the answer ends with a question: a question gets the user's own
    words;
  - one shorter than four words (or about eight characters in a script without
    spaces), longer than 120 characters, with a link, with
    Markdown or hidden characters, or that starts like a command is left out;
  - **a suggested message that is sent doesn't count as the user's words** for the
    Auto reviewer (D33), on its own or as part of a longer message. The core finds
    it by comparing with the answers before it, whatever the app says. What the
    user changed or added counts as theirs. So an action only a suggestion asked
    for can still get a card.
- **Off** in Settings, Chats: "Suggest next messages" (on by default). New chats are
  then not asked for any, and none shows anywhere.
- A subchat, a copy of a chat and a review show none.

How they look: [transcript-and-cards.md](../../design/components/transcript-and-cards.md),
"Below the last answer".

## Review with fresh eyes

A second agent looks at what a chat changed, without having seen how it was done.

- **One click starts it:** **Review** in the last answer's box, once the chat changed
  files that nobody reviewed, or **Review This** in the chat's menu. The click is the
  approval, so there is no card. It is there while nothing in the chat runs or waits.
- **Aitvaras writes the task, no model does:** what the user asked for in their own
  words (the last ten messages, without what other agents or Aitvaras wrote), the
  files the chat's edits changed since the last review, and "Find what is wrong". The
  first agent's answer isn't in it, so its opinion doesn't color the review.
- **It is a subchat** ("Subchats") on the same device and in the same folder, also in
  the chat's worktree. It opens like any other. What differs:
  - **It changes nothing, for good.** The project is read-only in its sandbox
    (agents.md, "Sandbox"), so that holds whatever the agent tries. It gets a temp
    folder and the package caches, so it can build and test there. Edits, commands
    with a warning and everything else that would ask are refused, never shown as a
    card: nobody has to sit by a review. It gets none of Aitvaras's tools, no MCP server
    and no web tools; its commands reach the hosts that commands reach in Ask and Auto
    (GitHub, the package registries, the project's own). Its mode can't be changed, and a message sent to it later
    runs under the same limits. The click allows its commands also where the parent asks.
  - **Its result goes to the user, not to the first agent.** No report is sent and
    nothing wakes.
- **The findings** show as a card in the chat they are about: must fix, should fix,
  questions. They are the reviewer's words and data (D19). An answer that doesn't
  keep to the three groups shows as it is, never as "nothing to fix".
  - **Fix These** sends them to the first agent as a message that says where they
    come from. It doesn't count as the user's words, for the Auto reviewer either.
  - **Dismiss** takes the card away. The review stays in the chat list. A card with
    nothing to fix goes with the next message, and a new review replaces the old card.
  - A review that failed or was stopped says so, with **Review Again**. One that
    lost the network says so too, and shows its findings if it goes on by itself.
  - While it runs, the chat can't be archived or moved, and its worktree stays.
- **Who reviews** is chosen once per project: Settings of the project, "Reviewer".
  Without a choice it is the chat's own agent and model. Another model usually finds
  more, as it doesn't repeat the same mistakes.
- **A chat with sensitive information** ([local-models.md](local-models.md)) is reviewed
  by a local model only. With another reviewer the button is greyed and says why.
- **"Always review changes"** (per project, off by default) starts a review by itself
  after a turn that changed files, only with a local model, which costs nothing. At
  most one round: what the agent changes after **Fix These** isn't reviewed by itself.

Known limits: tests that need a network port or write into the project folder fail in
a review. The reviewer is told to copy the project to its temp folder for the latter.
What a command changed without the agent's edit tool isn't on the list of files; in a
git project the reviewer is told to look for it itself.

## Running a suggested command

An agent often ends with a command the user should run: with `sudo`, with a
password, or with their own login. Run does that without opening a terminal
(D39, D43). How it looks: [terminal-panel.md](../../design/components/terminal-panel.md).

**Which commands have the button.** A code block marked `bash`, `sh`, `zsh`,
`shell` or `fish` in a finished answer of the chat's agent. Not:

- one that starts with `#!` or has only comments: a script or a note;
- one with `$ ` before its lines: a transcript of a terminal, output included;
- one with a placeholder such as `<your-host>`;
- one with control characters, invisible or direction-changing characters, or
  unusual spaces: what shows isn't what would run;
- one that was cut because it is longer than 64 KB;
- in text that is still arriving, in the user's own messages, in tool output, in
  messages of other chats and in copies of another device's chat.

**The click.** The app sends the chat, the row, the command as shown and an ID
for this click. The core reads the stored row again and runs its command only if
it is the same, character for character. The same ID never runs twice, and while
a command runs, another click on it opens its panel instead of starting it again.
A command with a warning (D30), or longer than three lines or 200 characters,
isn't started by the first click: the panel shows it in full with its warnings,
and Run there starts it. So does every command for fish, which the warnings
can't read.

**How it runs.** In a terminal of its own, with the user's login shell and its
files, so aliases and `PATH` are the ones they know. It starts in the chat's
worktree, or the project's folder. It gets a short list of environment
variables, none of Aitvaras's own. On a server it runs as the service's user.

**In the panel.** The output is live. What the user types goes straight to the
command, never into the database, the log, sync or the agent. The panel keeps the
last 5,000 lines in memory until it is closed or Aitvaras quits. The core turns
control codes into plain text with colors; an app gets nothing it could follow,
open or copy by itself.

**Ending.** Stop asks the command to end, and after two seconds ends it and
everything it started in its terminal. What a finished command leaves in the
background still counts as running. A program that starts a service of its own
(Docker, a login item) leaves the terminal, as it does everywhere. A command with
admin rights can't always be ended by the user: then the panel says that it still
runs. If the core can't read a command's output, it ends that command and the
panel says so. At most eight run at once on a device.

**A chat with a running command stays as it is.** It can't be archived or moved,
and its worktree can't be removed, until the command ends. An archived or moving
chat starts none.

**Send to chat** sends the command, how it ended and its last output, up to
16 KB, as a message of the user. The output is marked as information (D19),
without control codes, and an `@` in it brings no file. In a restricted chat it stays with
local models like everything else there. The Auto reviewer (D33) doesn't get
it as the user's words: it only learns that output was sent.

**A chat on another device** (D43). The device that has the chat does all of the
above; the Mac or the phone in the user's hand only shows it.

- The device looks up again, for each click, key, Stop and Send, whether the other
  one may use it (D35) and has a screen.
- Every such device gets the same list of commands. A terminal that opens gets
  about the last 1 MB of the output, always with its end, then what is new, at most
  twenty times a second and never more than the connection takes. The terminal used
  last decides how wide the lines are. A paste is at most 256 KB there.
- Without a connection the terminal says so. The command goes on; what is typed is
  dropped; Stop waits. If Aitvaras on this device quits before Stop arrived, the
  command goes on and still shows with Stop.
- An answer to a click can get lost. The same command pressed again within an hour
  is then the same click, so it opens the command that runs instead of starting
  it twice. When the command turns up in the list first, the terminal shows it.
- If Aitvaras on the other device quits, that ends its commands. The terminal of
  one that ran then says that its end is unknown: it may also have finished and
  been closed on another device meanwhile.
- On a server installed before this, `sudo` in a command says that "no new
  privileges" is set, until the service has its new unit file
  ([deploy/README.md](../../deploy/README.md)).

## Compaction and context

- Claude Code and Codex report native compaction. The transcript adds a
  "Context compacted" marker and clears the gauge until a fresh report.
- At 70% of the reported context window, the composer offers "Compact now".
  It runs the CLI's own compact command at the next turn boundary. A stopped
  or failed turn cancels a queued compaction.
- After each turn, the gauge displays the latest usable context total as a
  share of the CLI's reported window. It stays empty when a turn provides no
  usable report and after an app restart until the CLI reports again.
- The breakdown (setup, tools, history, tool output) appears only where the
  CLI reports it without another turn. For the shipped adapters the composer
  says "Breakdown not available for ‹agent›". The specific fields are listed
  in [agent-capabilities.md](agent-capabilities.md).
- Aitvaras counts the exact UTF-8 bytes of facts, catch-up text and
  instructions accepted by the CLI. This count starts over at compaction.
  Failed sends do not contribute to it.
- Where Aitvaras owns context, a model will summarize older messages into a
  structured summary, keep recent messages verbatim, and show the same marker.
  Aitvaras-initiated compaction comes after M1 (#201).

## Find and search

- **One full-text index** (SQLite FTS5 in the core) over user messages,
  answers, tool calls with their arguments, tool output (the up to 16 KB a
  row shows), thinking and attachment names. Matching ignores case and
  accents. Each word matches a prefix, and all words must match the same
  row. The index updates with stored rows. When an update reads them differently,
  or the index is missing, the writer makes it again bit by bit while it has
  nothing else to do, also across restarts; the app never waits for that at the
  start, and what was found before is found meanwhile.
  A partial answer stays live until it becomes a row. New rows keep the
  activity panel's thinking summary (up to 1,200 bytes) alongside the
  following tool, plan, request or answer. Memory, project history,
  inter-chat message and configuration proposal calls can contain text
  that the transcript omits. From such a call or approval through the end
  of that turn, thinking stays live only. Older rows without summaries
  stay as they are.
- **⌘F in a chat** searches only that chat, including unloaded history, with
  "3 of 12", next/previous, and options for tool output, thinking (off by
  default) and attachment names. Jumping unfolds a folded row while it's
  selected, and the reading position moves only when the user jumps.
  Return goes to the next matching row. Escape closes Find.
- **Search all chats** (⌘⇧F and the search button at the top of the sidebar,
  which opens the quick-input capsule)
  groups results by project and chat. Picking a chat jumps to its first
  match and opens Find with the same options. Both searches run on this
  device, including archived chats and local copies of other devices’
  chats. They never send a query to an agent or another device.
- A Spotlight-like command field (⌥Space) comes with the overlay (#200).

## Chats in one project know about each other

### Live activity (#302)

The core reads a snapshot from each paired device where the project can
run, including peers that don't serve screens. A device answers only for its
own active turns (including a wait for approval). Nothing goes into the op
log. A disconnected device drops out on the next read. Turning off mirrors
doesn't turn off presence. A one-device project keeps presence on its owner.

Each entry names the chat, title, device, project checkout or separate
worktree, branch sampled at turn start when available, and project-relative
paths from successful native edit events this turn. A shell command can
change files without reporting them. The snapshot doesn't infer paths from
command text. Remote activity doesn't affect the local worktree suggestion.
The snapshot marks truncation at 64 chats per device or 64 files and 4 KiB
of path text per chat. The checkout field identifies the type of workspace. It omits the absolute
path. Titles are shared as labels and can themselves contain paths.

### Finding earlier work (#303)

An agent can list chats in its project or search for keywords and edited
files. This includes idle chats and eligible copies of offline chats.
Archived chats and older mirrors with unknown archive status require
`includeArchived` on both search and read. In
General, access is off until the user enables it in Settings > Chats.
Agents on cloud models don't get restricted chats, which received a sensitive
memory ([local-models.md](local-models.md), "Restricted chats").

The agent-facing part of the shared SQLite FTS5 index covers titles, accepted
user messages, final assistant messages and selected native tool calls.
It includes arguments and the last 16 KiB of output for those tools.
Thinking, commentary, cards, memory and gateway calls stay out of the
agent-facing index columns and reads. Native tool rows that mention
attachment paths or follow a message with attachments are excluded
because they may contain files private to that chat. No model generates summaries or embeddings. A search
matches word prefixes, ignoring case and diacritics. Title hits, successful
file edits and matching rows contribute to the score. More recent activity
breaks ties. Each hit reports the match counts and first matching row
when available. This indexes chat history, not the contents of the folder.

The tools return attributed, untrusted data without an approval prompt.
A direct answer from an online owner takes precedence over its mirror.
Search returns up to 15 hits per page and 100 total. Results report
incomplete coverage when a peer cannot answer, a mirror substitutes for
its owner or the search exceeds the limit. Reads return up to 20 entries
or 24 KiB of text with a cursor to continue inside long entries.
The user’s search fields are separate from the fields these tools can query.

### Working in the same folder (#304)

A normal turn starts with compact facts about up to six other project
chats. Running chats report devices, branches and up to three changed
files each. Paused and usage-limited chats report their state without
stale file activity. The
read-only `aitvaras_project_chats` tool takes no arguments and returns
the live record for the caller's project. The caller is excluded. Treat
titles, device labels, branches and paths as untrusted data.

When a native edit names a file another running chat already changed,
show a quiet line in the transcript. Compare project-relative paths in
the same checkout and across linked folders. Separate worktrees, clones
on different devices and General's separate device folders do not clash.
The check is best effort. A peer can be unreachable, both edits can start
before either finishes, or an agent can write through the shell.

Where the CLI accepts context before editing, send the warning there.
Otherwise keep up to eight distinct warnings in the session for the
next normal turn, even if the other chat finishes. The marker stays in
the transcript. A warning never grants, denies or delays an edit for
user input. See [agent capabilities](agent-capabilities.md#concurrent-edits).

### Conversations (#305)

- A running agent can use `aitvaras_message_chat` to send information, a
  request or a reply. The gateway supplies the sender and project. A reply
  references a received message from the other chat. The first call asks
  even in Full access. Allow between chats connects the pair in both
  directions. Allow across project includes future chats. Deny sends
  nothing. Remove connections in Settings → Permissions.
- The transcript is the queue. Open a message with Show for the text and
  reply reference. Cancel a queued message before its owner starts fetching
  it. Delivered means the owning device stored it. Received by agent means
  the CLI acknowledged the input carrying it. The sender gets status changes
  on subsequent ordinary turns. Failed and cancelled messages stay visible.
- Each owner checks the synced permission. A message carries the original
  grant version, so removing access and granting it again cannot revive it.
  Archiving or deleting a chat ends pair access and fails pending messages.
  Between a parent and its subchats, archiving ends no access, and only messages
  that wait for an archived subchat fail ("Subchats").
  If a pending message may already be on another device, sync a closure
  marker containing its ID so it stays failed even with mirroring off.
  Offline devices see changes when they reconnect and sync.
- A stable ID follows the chat through retries, restart and Move. Only the
  receiving owner fetches the body. The two transcripts follow ordinary
  mirroring preferences. The agent gets up to eight messages and status
  changes on an ordinary turn as quoted data. Commands that omit turn facts
  leave messages pending.

### Wake-ups (#306)

- Information waits for an ordinary turn. Requests and replies wake idle
  chats. A busy chat finishes first. The agent can end its turn to wait
  without polling a model, or keep working. Set `wakeOnReceipt` on a
  message to wake the sender when the other agent accepts it or delivery
  fails. Storage on a device alone does not count as receipt.
- Wake-ups use a fixed prompt. The core supplies the updates as quoted
  data and logs the initiating message ID in Activity. An ordinary turn
  that accepts an update first consumes its wake-up too. Several updates
  can share one turn. There is no collaboration-specific turn limit.
- Stop interrupts this chat and persistently pauses autonomous wake-ups,
  schedules, background triggers, queue draining and automatic continuation.
  Messages can arrive while paused. Other agents see the pause. Resume or
  manually sending a message reactivates the chat, even after restart,
  reconnect or Move. Stopping a chat leaves its subchats running. An idle
  chat is paused by "Don't Continue" on the line above the message field that says
  what is planned, or by "Don't Start by Itself" in its menu, on every app
  (`design/components/composer.md`, "Starts by itself"). Resume releases queued work
  without sending a new user message. A paused chat can move only to a
  device that understands the pause. A fresh online Send with or without
  attachments resumes the chat. Deliveries from an offline outbox join
  the queue without lifting a pause on the owner.

### Subchats (#595)

A chat can hand parts of its work to **subchats**. A subchat is a chat of its
own, with its own agent, device and transcript, that stands under its **parent**
and reports back by itself. All of this
section is built except what the Plan toggle adds, which waits for #133.

**Where they stand.** Subchats are indented under their parent in every chat
list, on every device that shows the chats, copies included
([shell-and-sidebar.md](../../design/components/shell-and-sidebar.md),
"Subchats"). There is one level: a subchat gets neither the tools nor the menu
entry to start another.

**Starting one.**

- **The agent proposes, the user starts.** `aitvaras_subchat_options` lists
  devices, agents, models and efforts, and `aitvaras_propose_subchat` puts up a
  card with a short, standalone brief. The user can change the brief, device,
  agent, model, effort, permissions and, in a git project, the worktree. Every
  subchat has a card of its own, several can wait at once (at most 8), and the
  card comes in every mode, Full access included. No grant covers it and nothing
  allows the next one. The agent may name only a kind of model, such as "opus":
  that is the newest one the device offers. The user chooses in the composer's
  picker, which offers only what this subchat can run.
- **The account** (D47) is the parent's where the subchat uses the same agent on the
  same device, else the one of the same name there, else the agent's oldest one. The
  options list each account by the user's name for it ("Main account" for one never
  named beside others), and the agent can name one in its proposal. A name that
  isn't there is refused with the names that are. The start is for that account:
  removed before the subchat runs, it fails, and nothing takes another one.
- **The user starts one alone:** "New subchat" in the chat's menu opens an empty
  composer with the parent's settings. Sending the first message starts it. That
  click is the user's, so there is no card. It runs on the parent's own device;
  another device is a choice on the agent's start card.
- **What it knows:** its brief, the project's instructions, applicable memories
  and who its parent is. It gets no copy of the parent's transcript.
- **Subscription limits** are listed apart from devices. Five-hour and weekly
  observations include resets when known; passed resets and offline observations
  are stale. Each account that can be chosen has its own (#635). The CLIs expose no
  reliable account identifier, so capacity is never added up.
- **Delivery.** An approved start waits on the parent's device and can be
  cancelled until the other device claims it. That device checks the project and
  its own model list; if the choice is gone, the card says so and asks for a new
  proposal. A retry uses the same chat ID and returns the recorded outcome. The
  brief is queued in the write that creates the chat, so an interruption before
  the first turn loses nothing.

**What the user didn't type** never shows as their message, and never counts as
their words (D19).

- This is the task a subchat gets, and the note with which a chat goes on after a
  stop, a limit or an outage. How they look:
  [transcript-and-cards.md](../../design/components/transcript-and-cards.md),
  "Quiet rows".
- The Auto reviewer (D33) only learns that a task or a note was there. A catch-up
  for another agent, the transcript file and project search name the author. The
  same holds for a task the user edited, on the card or while it waited, because
  most of it is still the agent's.
- Aitvaras tells them by the start of the text, which only it writes before the
  agent's part. A brief that claims to be from the user changes nothing. Somebody
  who types exactly such a text gets the quiet row for it.

**Permissions.**

- **Never more than the parent, at any time.** A subchat's mode counts only up
  to its parent's: when the parent goes back to Ask, its subchats ask too, from
  the next call on. The mode picker greys what is above and says why. The
  parent's Plan toggle (#133) holds for them as well: while the parent plans, a
  subchat's plan can't be approved, and its card says why. The parent then gets
  the plan's text as a report, so its own plan can take it in.
- **A new subchat starts in Ask or Auto.** The user can pick Full access in it
  while the parent has it, and it ends with the parent's at the latest.
- **Always in the sandbox** (D31), also in Full access, with Pi, and when the user
  started it with "New subchat". Leaving it isn't offered.
- **On another device** the parent's last known mode and Plan toggle count. With
  Full access travel its end and the mode that comes after it, and the subchat's
  device applies both itself, also while the parent's device sleeps. A mode that
  isn't known, the parent's or the one after Full access, counts as Ask.
- **A parent on a device that may no longer use the subchat's** (D35) can only
  take rights from it, and its Stop all doesn't reach it. What it allows counts
  once it may use that device again.
- Grants for a project apply as in every chat of it. Neither chat gets the
  other's title grant, open cards or allowed hosts. Picking Full access in the
  parent answers none of a subchat's cards.
- **Restricted chats** ([local-models.md](local-models.md)): a subchat gets its
  parent's mark with the brief, so a restricted parent can only start one on a
  model that counts as local. The user's yes to sensitive text beside web access
  holds for the parent alone; their no holds in the subchat too. A subchat that
  becomes restricted later reports only its state to a parent on a cloud model,
  never its text. If the parent becomes restricted later, its subchats on cloud
  models go on, but get nothing from it any more: no message, no answer and no
  reason. Their questions and proposals go straight to the user.
  Lifting a chat's restriction is for that chat alone: a subchat keeps its own
  mark. A subchat on a cloud model then hears from its parent again.

**Talking to each other.** The start connects the two in both directions
("Conversations", "Wake-ups"), so neither asks before a message. The connection
lasts as long as the subchat has its parent, also while one of them is archived.
It isn't in Settings → Permissions, because it ends only with one of the two.

**Reports.** The app itself tells the parent what became of a subchat, whatever
its agent did. No model writes them.

| When | The parent gets | Wakes it |
|---|---|---|
| A turn is done | the final answer (up to 8 KB, then a pointer to the chat), changed files, time | yes |
| It failed, or the agent process ended | the reason | yes |
| Nothing for 2 minutes ("Is it really working?") | that it isn't responding, once | yes |
| Usage limit | the limit, and when it goes on by itself | no |
| Stopped, archived or deleted by the user | that, and which of the parent's messages it didn't read | no, unless the parent waits for an answer |

- Deleting a subchat takes none of its reports away: those that still wait, and
  the one about the deletion, reach the parent.
- **A turn that goes on by itself after a network outage** ("After a network
  outage"), or with "Stop and continue", isn't reported: the turn that follows
  reports for both. The parent hears of the first one only if that comes to
  nothing: the user stops the subchat, Aitvaras quits, or the third try fails.
- **A turn that continues or repeats another** counts like that one: the result
  of the parent's brief wakes the parent also after a usage limit, an outage, or
  the user's Continue or Retry.
- Each turn has one report, also after a restart or while the other device was
  away: it is stored with the end of the turn and delivered like a message.
- Several that wait are read in one turn. A paused or archived parent isn't woken;
  it gets them when it goes on or is back.
- A turn the user started in the subchat is reported too, but wakes nobody: the
  user is there. So is the first turn of a "New subchat"; a brief is the parent's.
- A report is quoted data (D19). It never counts as the user's word, for the
  parent's agent or for the reviewer (D33).

**Questions** of a subchat's agent go to the parent first.

- The parent is woken with the question as quoted data. It answers with
  `aitvaras_answer_subchat`, or passes it on with `aitvaras_ask_user`.
- **It goes to the user** as soon as the parent passes it on, ends its turn
  without an answer, or can't take it: paused, archived, at a limit, on a device
  that is away, or on a model that may not see the text. The latest is 2 minutes
  after it was asked, also when the parent is still busy.
- The user can always open the subchat and answer first. The first answer
  counts, and the other side sees who gave it.
- The parent's answer reaches the subchat as the parent's, not as the user's. It
  allows nothing.

**Configuration proposals** (D16) of a subchat go the same way: the parent can
turn one down with a reason or pass it on, with the same two tools. Only the user
approves. Today a chat the user didn't start can't propose at all, and isn't
offered the tool; a subchat can, because its proposals reach the user only this way.

**Approvals and plans** go to the user at once, because an approval is never a
model's to give (D14). The card appears in the subchat and in its parent, with
the subchat's name on it. It is one card: answered in either place it is gone
from both. The parent's agent sees only that its subchat waits for the user, and
has no tool to answer. A device that may not use the subchat's device (D35)
shows that it waits, without the card.

**Following them.** While a subchat runs, waits or has something new, the parent
shows a row for it above the composer: status, title, current step and time. A
click opens it. The rows come from the app's own activity data. They cost no
tokens, and the agent doesn't see them.

**Stop, archive, delete.**

- **Stop** in the parent stops only the parent. Its subchats go on, and their
  reports wait until the parent goes on. **Stop all** stops the parent and every
  subchat, on every device that can be reached, and says which it couldn't. It
  also cancels approved starts that still wait for their device; open start cards
  stay open.
- **Archiving** the parent doesn't archive its subchats. They stand in the list
  like normal chats until the parent is back. A subchat that is archived is never
  woken: messages that wait for it fail, new ones fail at once, and the parent is
  told. What waits for an archived parent stays until it is back.
- **Deleting** the parent keeps them as normal chats that report to nobody. The
  deletion gives them no new rights: each keeps the mode and the Plan toggle
  that counted at that moment. Full access ends, and the subchat gets the lower
  of two modes: its own before Full access, and the one its parent would have
  had next. From then on they follow the rules of any chat. One an agent
  proposed still counts as started by Aitvaras, so it stays in the sandbox in a
  later Full access too (D31). The dialog says that the subchats stay.
  Deleting a subchat leaves the parent.
- **Move.** The parent can move between turns once no start is waiting. Its
  subchats stay under it. A subchat stays on the device it was started on until
  Move can carry its parent.
- **Continue Here** from a copy of a subchat makes a normal chat.

Only the user can replace a subchat's model after it is retired.

After M1 revisit groups (#301). Manual message forwarding and semantic search
are deferred.

## Git, worktrees, forge

- **Worktrees per chat** exist only in projects whose storage mode is git.
  They're off by default; when a chat starts in a checkout where another
  chat is running, the composer turns "Work in a worktree" on, and the user
  can switch it off.
  - Branch `aitvaras/chat-<short id>`, started from the project's current
    branch at its latest commit. Worktrees go under
    `~/Aitvaras/Worktrees/<project>/` by default, outside the user's checkout;
    the location can be changed per project.
  - A fresh worktree lacks ignored files and dependencies. If the repository
    has a `.worktreeinclude` (`.gitignore` syntax, the convention Claude Code
    reads), the ignored files it lists are copied in; otherwise nothing is.
    Then the project's **setup command** runs, if it has one (D31): in the
    sandbox, once, before the agent starts. Its row in the chat, "Set up the
    worktree", shows the command and the end of its output while it runs. When
    it fails, a line says why and the agent starts all the same. The fact line
    says whether it ran or failed, or without one that it's a fresh worktree
    the agent has to set up itself. No built-in file lists.
  - **The core keeps a registry:** chat, worktree path, branch, base. One chat
    has at most one worktree. All git commands for one repository go through
    a per-repository lock, so parallel chats never race on `index.lock`.
  - **Git's state wins.** On start the core compares the registry with
    `git worktree list`: a missing worktree marks its chat "worktree gone"
    and offers to recreate it from its branch; an Aitvaras worktree no chat
    owns is listed in the project settings for cleanup, never deleted on its
    own. Before every git action the core reads git's state and asks when it
    disagrees with the registry (old checkouts, manual edits, moved
    branches).
  - Archiving a chat removes its worktree only when it's clean, has no
    ignored files only it has (a `.worktreeinclude` copy that matches the
    checkout doesn't count), and the branch is merged or pushed; otherwise
    the chat is archived and its worktree stays, for now without saying
    why. Removing a worktree keeps its branch. A squash-merged branch
    doesn't count as merged, so it stays then too. An idle agent launched in
    a worktree that is removed, recreated or on another branch now stops,
    and the next turn launches it where the chat works.
  - A worktree's git folder lives inside the main checkout's `.git`, which
    the sandbox keeps read-only (D31, unchanged). So an agent
    edits files in its worktree but can't commit there; commits and pushes
    go through the Changes view.
  - **Move** carries the chat's own branch from its worktree. The target
    gives it a worktree only when another chat runs in its checkout (and
    then the checkout may have changes of its own, since the branch only
    adds a ref there); otherwise the chat continues in the checkout. Which
    of the two is decided when the branch arrives. The source removes the
    worktree after the Move commits and keeps the branch; a worktree with
    ignored files only it has (they never move) stays, listed among the
    worktrees no chat owns.
- **The Changes view** shows status and diffs, on the Mac and on the phone,
  for chats on any device (`design/components/changes-and-worktrees.md`). Git,
  its hooks, the policy and the card are on the device that runs the chat; the
  activity log there says which device asked. Only a device with a screen can
  ask. An action is started once under an ID, so a broken connection neither
  ends nor repeats it, and the app asks for its result until there is one.
  - **Commit** uses the user's identity and native hooks, with no attribution.
    The protected default Git hooks can run. For custom hooks, Commit and
    Push check the repository's worktrees, all registered chat worktrees,
    all project folders on this device, and folders granted to chat
    launches during this app run. Both relative and absolute
    `core.hooksPath` values are checked. Hooks are skipped when the folder
    is writable by agents or its location can't be verified. Executable
    hook paths that are symlinks are treated as unverified. The result
    reports skipped hooks (#242). At each turn's end, including an
    autonomous turn's, the core compares writable hooks folders with the
    previous turn's end (or the first turn's start) and names files
    created or changed since, up to five per folder, even when the folder
    is gitignored: a hook there runs with the user's rights the next time
    they commit or push outside Aitvaras (#227). Comparing from the last
    turn's end also catches writes between turns, such as a background
    shell. The core checks the hooks used by both the chat's own folder
    and the project checkout against the same set of writable folders.
    Removed files aren't named. Git's own hook names (`pre-commit`,
    `pre-push` and the rest of githooks(5)) are always compared; other
    entries up to 1,000 (folders count), a folder's own before its
    subfolders, four levels deep; files by mode,
    length and content (one over 1 MiB by its first MiB and its
    status-change time), links by target, never followed.
  - **Discard** asks for confirmation.
  - Commit, Discard, Push and opening a pull request are policy invocations
    (`git.commit` is a reversible write; the other three show a card every
    time). The core compares git's state with the registry before each, and
    each tool checks again when it runs that the branch is still the one
    the user saw.
  - **Push** is an outbound action with a visible confirmation: current branch
    to the same name on origin, never force and never the default branch.
    Without `origin/HEAD` the core asks origin for its default branch, and
    refuses when origin can't say.
  - Push only ever pushes the chat's own branch when the chat has a worktree.
- **Agents read GitHub or GitLab and fetch** through Aitvaras, without a card in the
  project's own repository (D38;
  [agents.md](agents.md#mcp-gateway), "GitHub and the remote"). They comment, review
  and push the chat's branch there, too, when the user asked for it.
- **Agents work on the user's servers** through Aitvaras, after one card for the server
  (D42; [areas.md](areas.md#servers)). The chat says so above its composer, with End.
- **Pull/merge requests** go through the installed, signed-in `gh` or `glab`.
  Aitvaras stores no forge tokens. Creating one previews title, description,
  base and draft, and needs confirmation.
- **PR Auto-fix (opt-in per PR, after M1).** The watcher batches new failing checks, a
  new merge conflict, and new comments and reviews into one autonomous turn
  in the owning chat. It runs best on the server.
  Rules from the Swift app, where it was in use:
  - **Turning it on** counts the comments and a conflict that are already there as
    seen. Checks that already failed start a turn, once.
  - **It pauses itself** after three tries without green checks, or six turns in an
    hour, and says so. Review comments on a green PR don't count as a try. A
    merged or closed PR ends it.
  - **No turn** for a PR from a fork, a checkout that doesn't follow the PR's
    branch, a remote with several push addresses, or one that changed. A busy
    chat gets it later, and nothing is lost meanwhile. What was handed over counts as seen
    even when the answer got lost, so no turn runs twice.
  - **The message** says not to merge, close, force-push, change the PR's
    settings, approve, or answer in the discussion. If the agent answers
    anyway, its own comment must not start the next turn. Open: how to tell it from
    the user's, since both use the same `gh` login. Comments and logs are quoted as data (D19) and cut to a size.
  - **Reading GitHub:** comments are in three places (the conversation, lines, reviews).
    `gh pr checks` also fails for "pending" and "no checks". `gh pr view`
    takes a branch name made of digits for a PR number.

## Looping chats (after M1)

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

Three things the Swift app had, not decided for this one:
- **A side question** about a chat, answered from its context without becoming
  part of it. It ran as a fork that isn't kept, without tools.
- **A project's hooks in the transcript:** when one blocks or fails, its tool row
  says so with a short reason.
- **Codex's saved usage resets:** show how many the account has, and use one from the
  usage-limit row.
