# Composer

One Liquid Glass panel over the transcript. Catalog: sections "Composer" and
"Composer: menus and special states". Attachments: `attachments.md`.
Carry-over: #35.

## Anatomy

- **Floating:** the transcript runs under the panel, and its last row stops
  above it. Below the panel the text fades out.
- **Glass panel** (`radius.lg`): light tint over a strong blur, a rim light on
  the top edge, a shade on the bottom edge, a gloss that fades down, a soft
  shadow. No border line; focus shows only as the caret (no colored ring).
- **Grip** (36 × 4 pt capsule) at the top center for manual resizing. A
  double-click goes back to the height of the text.
- **Editor** in the chat text size (`chat.size`, ⌘+ / ⌘−).
- **Controls row**, directly on the glass (no inner bar), in two groups with the
  spacer between them. The order never changes.
  - **Left, what the chat runs with:** attach (plain icon button), **Device** chip,
    **Model** chip (agent mark, model, effort), **Mode** chip (Ask, Auto, or Full
    access in the risk color with what is left of it), **How** chip (Plan; after the
    first build).
  - **Right, status and sending:** context pill, usage capsule, the **mic** (plain
    icon button; below, "Dictation"), Send (40 pt Dusk capsule). While a turn
    runs, Stop (40 pt secondary) has Send's place, right after the mic, and Send
    appears between the two once there is text (below, "Sending during a turn").
    Its room is kept free before the mic until then, so typing never changes the
    chips or the usage, and Stop never moves.
  - **Calm:** everything but Stop and Send is `control.heightMd` high, with
    `space.s` between two controls. Each chip has the same inner spacing.
  - **Device chip:** on the device the user sits at ("This Mac") it is the icon
    alone, with the name in its tooltip. Another device has its name.
  - No two controls open the same menu.
- **Own worktree:** in a new chat of a git project, on any device, a chip that
  is on or off, gone once the chat started.
- **Full access** is one chip in the risk color: "Full access 42m", or "Full
  access ∞" without a time limit. Its tooltip and VoiceOver say it in words ("Full
  access until you turn it off"). Its panel starts with **End Full access**, so it
  ends with two clicks at every width.
- **Room for a dot:** the Mode chip's icon keeps room for a 6 pt dot at its top
  right in every mode, so the chip doesn't change its width when it gets one. The
  dot is for the list of what the chat may do, which is still to come.
- **Width:** as wide as the prose column, `chatRatio.columnWidth` em of the
  chat text (800 pt at 13 pt).

## Usage capsule

One capsule with a segment per limit: the 5-hour window, the weekly window, and
the chosen model's own limit if it has one. Each has its gauge gradient (low,
elevated, high) under one gloss, divided by a straight full-height line (no
rounded inner corners). In each segment the limit's name is small and medium
weight ("5h", "W", "Opus"), the number is bold with tabular digits.
Both stay tight (6 pt beside the divider, 10 pt at the round ends, 3 pt between
name and number) and there is no chevron: the whole capsule opens the details.
Low is below 50%, high from 85%.

A limit the CLI doesn't report has no segment.

**Which limits there are** is what the CLI says, not a fixed list:

- An account's window is named by its length: "5h", "W", "3 days". The shortest
  comes first.
- A limit for one model carries the CLI's name for it. The capsule has only the
  one of the model the chat uses; with several windows for that model, the
  fullest. Another model's limit is in the usage details alone.
- A limit Aitvaras doesn't know is in the usage details under the CLI's name,
  never left out. Such a name is outside text: one plain line, at most 40
  characters, in the capsule 12.
- The capsule has at most two windows, the 5-hour and the weekly one before
  others. An account with other limits only has its fullest one there, so that
  the details can always be opened.
- A device with an older version tells the 5-hour and the weekly window only.

It shows the limits of the account the Model chip would use, from the last
numbers that CLI reported. A limit whose reset time has passed since shows "–"
until new numbers arrive. With no numbers yet there is no capsule.

**A local model has no limits.** In the capsule's place stands how fast it
answered last, in a pill of the same height: "42 tok/s", tabular digits, no
gauge. Until something was measured it says "– tok/s", so the pill keeps its
place. Where the row folds, the mini capsule shows the context alone, and the
speed is in its tooltip and in the details ("42 tokens per second", "Speed: not
measured yet"). On the phone it is in the details only. An answer too short to
measure keeps the last figure.

Pressing it opens **usage details**: every limit of the account, the account's
windows first, each with the share used, a bar in its gauge gradient and when it
resets. A model's limit has its window after the name ("Opus, week"). The mini capsule opens the same with the
context below.

A **pace marker** on each bar, a tick (2 × 11 pt, primary text color), stands
at the share of the window's time that has passed: 2 of 5 hours is 40%. A fill
past it says enough: each limit has its name, the percentage, the bar with the
tick, and when it resets, and no sentence about the pace. In words it is the
bar's tooltip on the Mac, and what VoiceOver and TalkBack read with the limit:
"Ahead of pace: at this rate the limit is reached at about 15:20", with the day
when that isn't today. The time is an estimate from the use since the window
began, rounded down to 5 minutes (another day: to the hour). The details update
every minute while they are open.

- No reset time, or a window whose length isn't known: no tick and no words.
- Before a tenth of the window has passed: the tick, but no words, because a few
  messages would decide the estimate.
- Limit reached: the tick, but no words.
- The capsules themselves have no tick.

The **context pill** (44 pt) fills from the left with the share of the context
window used. Every open chat has it from the start, empty at first.

**Both change after every step of a turn,** not only at its end: a local model can
work for an hour in one. They keep their last figures between turns, through a
restart and when a step reports none. Another model keeps the tokens in use,
with its own window, and starts with no speed; where more is in use than it has
room for, the context is unknown until it reports. Another agent has a session
of its own: its size shows at once, and the tokens with its first report. While a
turn runs, the figures are of the model it runs on, also when another was picked. After a compaction the tokens
in use are unknown until the next answer. How large a local model's context is
shows as soon as its server said it. Claude Code reports its context only when
its turn ends. The details say it in tokens, too: "2k of 128k tokens".

The **mini capsule** (64 × 28 pt, the chip height) shows both in one: the
capsule's limits on top, the context fill below.

## When the row runs out of room

First the spacer gives way. Then the Model chip drops its effort, then the
account's name. Then the device's and the model's name are
shortened with an ellipsis, only as much as needed and never below
`composer.nameMin` (64 pt); the tooltip has the full name. Nothing else in the
row shrinks. When it still doesn't fit, it steps down to the first layout that
fits (measure and choose, not fixed breakpoints; SwiftUI `ViewThatFits`, a
measuring row on Android):

1. the context pill and the usage capsule fold into the mini capsule;
2. the chips drop their labels (icon only, with a tooltip).

The layout depends on the row's width and what is in it, never on the layout
before, so dragging an edge in one direction passes each step once.

## Editor height

`scripts/composer-size.mjs` is the rule, with tests in
`test/composer-size.test.mjs`; apps port it as is.

- Empty: one line (`composer.editorMin`, 38 pt).
- **Auto-grow** with the text up to a limit that depends only on the
  transcript's height: `composerRatio.autoGrow` (30%) of it, clamped to
  `composer.autoGrowMin` … `composer.autoGrowMax` (94 … 320 pt). A new chat and
  a long chat get the same room in the same window; nothing starts "compact"
  because the chat is new (the old app's bug).
- **Manual:** dragging the grip sets the height, beyond the auto-grow limit,
  until `composer.transcriptReserve` (168 pt) of transcript is left.
- Size changes are interface motion: only the editor height moves
  (`composer.resize`, `spring.snappy`); the controls row stays attached to the
  bottom.

## Pickers

Device, Model and Mode open the same panel, always above their chip. The chips
themselves are plain chips. The **panel** is glass: `surface.glass` over a blur
of what is behind it, no lines inside, `space.s` of padding.

A **row** is one line (`control.heightMd`): a small icon, the name and a
checkmark when chosen. What more there is to say (what a mode does, which agents
a device has, a model's description) is the row's tooltip, not a second line.
Rows are `space.xxs` apart, so two fills never touch. Their corners are
concentric with the panel's: the Mac popover's 20 pt minus the padding gives
14 pt, a capsule at this height. The chosen row has `surface.selection`. Color is kept
for meaning: only a risky choice has one. One-column panels have no heading (the
chip says what they are); arrow keys and Return work in them.

- **Device:** this Mac and the paired ones; offline ones greyed, and one that
  doesn't let this device in says "Not allowed". In a git project also the Own worktree switch.
- **Model:** three columns divided by lines: agent, model, effort. The panel has
  one fixed size (five rows tall), so it doesn't jump while choosing; a longer
  list scrolls in its column. An agent row ends in its usage as a small capsule
  (the mini capsule's colours, the numbers in the tooltip) and an arrow instead
  of a checkmark, and the column beside it is named after it ("Claude Code
  models"): the agent is the category, its models are what is chosen. The CLI's
  default model and the default effort say "Default"; an effort level has its
  bars; a model without levels leaves "No levels" in the last column. In a running
  chat every row but the running one says after its name what switching to it
  does, each account by itself: "12 new" or "Up to date" when it has a session
  here, "New here" when it starts one; the tooltip has it in full ("Starts
  fresh, 212 messages"). A device with an older version knows its sessions per
  agent only, so there additional accounts have no note. An agent that is "Not installed" or "Signed out" on the
  chat's device says that in place of its usage; every device, this one
  included, reports it through the core's one check. A model's context size ("200k", "1M")
  stands at the end of its row once a turn on it reported one; the CLIs don't
  list it.
- **The newest model by default** (#637). A CLI names the newest model of a
  kind itself: Claude Code offers "Opus", "Sonnet" and "Haiku", and where a CLI
  names no kinds, as Codex, its default model stands for one. Picking such a
  row means "the newest of this kind", for the chat and for what the project
  remembers: once the CLI offers a newer one, new chats start on it. A row the
  CLI doesn't name that way is one version, and who picks it keeps it. Aitvaras
  has no list of its own.
  - **A newer model the chat's device can't offer** stands as the last line of
    the model column, in secondary text, and says why: "Home server needs a
    Claude Code update for Opus 6". It is there when another of the user's
    devices has a newer version of the same CLI that names a model this one
    doesn't list. One line per model, at most two; it can't be picked.
- **An account offers only the models its own CLI listed.** The picker, the
  check of a choice and what a paired device is told use that one list; another
  account's, also a removed one's, never stands in for it. Where only an agent
  is named (a project's default), it is the list of the agent's oldest account
  in use. Without a list the only choice is **Default model**, the CLI's own;
  why there is none stands on the device's page ("Signing in an agent").
- **The Model chip says who answers,** the same in every app and in every place
  that shows a chat's or a default's model: the glyph for where it runs
  (`agent-identity.md`), then the model's name. When no model is named, it is
  the name of the model the CLI calls its default, and where that isn't known
  (no list, or another device picks), the agent's name: "Codex". Never only
  "Default model" or "Device's choice", which don't say who answers; those
  words stand in the picker and the tooltip. A local model not picked yet is
  "Local models".
- **The Model chip names the account** where a device has several of one agent
  and the chat uses an additional one: "Opus 5.6 · Work", then the effort, both
  in secondary text. It is the name the user gave it, never "Claude Code
  (Work)", and cut with an ellipsis after
  `composer.accountMax` (96 pt). The agent's main account adds
  nothing, so no name means the main one. With one account left there is
  nothing to tell apart and no name, also when the main one was removed. The
  tooltip and VoiceOver always have all of it: agent with account, model,
  effort. The same for new chats, running chats, subchats and a project's
  default model. That default is an agent, not an account, because accounts
  belong to a device and the setting to all of them: it names an account only
  while it shows what was used last.
- **Local models** are one row in the agent column, after the cloud agents, with
  the chip glyph instead of the cloud. It is there wherever Pi came with
  Aitvaras; the user picks a model, never "Pi".
  - While no agent is set up on the chat's device it is the only row, and a new
    chat starts there, also while no server answers: never on an agent nobody
    set up. Once a server answers, the chip moves to its model.
  - A local model as the default for new chats is one of the device it was used
    on. On another device that has an agent but no local model, the new chat
    starts on that device's agent.
  - What the user picked for a new chat (device, agent, model) is kept with its
    draft, also when the app is closed, and changes only by what they do. A
    local model never becomes a cloud agent, or another model, by itself: when
    the device no longer has it, the chip says that it is gone, and the message
    isn't sent. While the picked device can't take the chat, it stays the
    chat's device, a line says why ("Server can't be reached now."), and
    nothing is sent.
  - Where no model is named, a remembered one that counts as cloud isn't used.
  - The mode chosen for a new chat stays with its draft, also when the app is
    closed or ends, except Full access, which is chosen again then.
  - What the user didn't choose follows the defaults for new chats, also ones
    that change while the text waits. But text written while a local model was
    the default stays with a local model, also when the app is closed or ends.
  - Where the default's account isn't set up on the chat's device, the chat
    starts on the same agent there under another account, and only without one
    on another agent.
  - A project whose files stay on one device waits for that device like for a
    picked one. The line suggests another device only where there is one.
  - Full access chosen for a new chat goes when the user changes the device, or
    between a local model and another agent, because only there it keeps the
    sandbox. Ask and Auto stay, and the one chosen before Full access comes back.
  - The model column has a heading per **model server** (`PickerTitle`, the
    server's name), in the order of the device's list. Only the servers of the
    device that runs the chat are listed.
  - A row ends in the context the model runs with now ("32k"). A model that
    isn't loaded says "Not running" there; it can be picked and is loaded with
    the next message. Never its maximum.
  - A model's name is always readable in full: a long one goes on in the next
    lines.
  - A model that counts as cloud (`local-models.md`, "Model access") has a small
    cloud glyph after its name, and the tooltip says "Counts as cloud".
  - Under its name a model says what is wrong and what to do; then nothing
    stands at its end. One whose size nobody could read can be picked: "Couldn't
    read its size. Load and check". The next message loads it, and the chat says
    so if it turns out too small. One that can't run a chat is greyed: "Has 8k
    of context, a chat needs 32k. Pick another model", "Runs with 4k of context,
    a chat needs 32k. Give it more in its server", "Can't use tools, which a
    chat needs. Pick another model". A model that runs elsewhere isn't loaded to
    find out, and one that was loaded and still didn't say isn't loaded again
    for an hour: without a size they are greyed too.
  - A server without an answer keeps its heading, with one quiet line below:
    "Checking…", "Can't be reached", or "No models". The reason is the tooltip.
  - No server at all: "No local models found" and **Add Server…**, which opens
    the device's page.
  - The effort column says "No levels". It gives the model column
    48 pt, so that names such as "qwen3:30b" fit next to "Not running".
  - The chip shows the model's name with the glyph of `agent-identity.md`. While
    its server can't be reached it has the warning glyph and says so in the
    tooltip; Send isn't held, because the server may be back, and the chat says
    "The model server can't be used right now". When the server answers without the model, or was removed,
    it is "gone" like a retired model: Send waits for another one.
  - **In a restricted chat** (`local-models.md`, "Restricted chats") every cloud
    agent and every local model that counts as cloud is greyed and says "Local
    models only" at its end; the tooltip says "This chat contains something from
    a sensitive memory". The agent column ends in **New Chat**, whose tooltip is
    "Starts without this chat's text". It opens a new chat in the same project
    and hands nothing over. A cloud model that waited for the next turn when the
    chat became restricted isn't used; the chat says so.
- **A retired model** (no longer in its CLI's list) shows "‹id› is retired" with
  the warning glyph, and a removed account "Pick an agent". Send waits for another
  choice in a chat that exists, and the text stays. Without a list, or while the device can't be
  reached, nobody knows, so nothing is held.
- **Mode:** Ask, Auto, Full access in the risk color. Choosing Full access
  opens its two lengths under it in the same panel, "For an hour" (the time
  from Settings, chosen when Return is pressed) and "Until I turn it off";
  nothing changes before one is chosen. While it is on, the panel's first entry is
  **End Full access**, and it ends with "Ends in 42 min", Add an Hour and No Time
  Limit; without a limit with "No time limit".
  - A mode counts from the agent's next step, so the chip never waits. What
    can't follow at once is one quiet line in the panel: "This turn stays in
    the sandbox. The next one runs outside it." after choosing Full access,
    and "This turn still runs outside the sandbox, so it asks about
    everything." after ending it.
  - **On a local model** (`local-models.md`, "Warnings") the panel says what can
    go wrong, and Full access is two choices:
    - Auto and Full access have a permanent line under their name, in secondary
      text. Auto: "Asks more here, such as before commands you haven't allowed.
      Text it reads can mislead it." Full access: "Only the sandbox limits it.
      Text it reads can mislead it.", and once outside "No sandbox limits it.
      Text it reads can mislead it." Ask has none, and nothing calls it safe.
    - Choosing Full access closes the panel and asks in a dialog, which has the
      two lengths as its buttons, so it takes no more clicks than elsewhere:
      "Use Full access?", "The chat stops asking before it runs commands, edits
      files or uses tools. Models can follow instructions hidden in web pages,
      mails and files, and weaker ones do it more often. The sandbox stays on.",
      For an Hour, Until I Turn It Off, Cancel. Changing the length later
      doesn't ask again.
    - While Full access is on, the last row of the list is **Leave the
      sandbox…** in the risk color, only in a chat the user started. Its dialog
      is the stronger one, with a destructive button and Cancel: "Let this chat
      leave the sandbox?", "It can then read, change and delete everything your
      account can on this Mac, other projects and saved logins included, and
      send it anywhere, without asking. This ends with Full access.", Leave the
      Sandbox. It names the device that runs the chat.
    - Outside, the row is **Back into the sandbox**, without a question. The
      header says "Outside the sandbox" meanwhile.
    - The sandbox changes only between turns, so during one the row is greyed
      and its tooltip says "Once this turn has ended". A new chat has no such
      row: it starts inside.
    - No warning holds a turn or a message back.

The **context pill** and the **usage capsule** open upward on the same surface.
Context: the share used, what Aitvaras added, and Compact Now.

## Sending during a turn

`docs/features/chat.md`, "A message into the running turn".

- **Return and Send** put the message above the editor, where it waits for the
  turn's end. The empty editor says "Message for after this turn". There is no
  other way to send: what else can happen is on the waiting message.
- **The waiting message** has the clock, its first line, below it "Sends when the
  turn is done", and two buttons with words, always visible, one click each:
  - **Send in between:** the agent reads it after its current step, without
    stopping. From then on the message has an arrow glyph instead of the clock
    and says "Waiting for the agent's next step", and this button is gone.
  - **Interrupt now:** stops the turn and sends it right away.

  Edit and Delete are icons after them. On the phone the two buttons stand below
  the text, and Edit and Delete beside it. "Interrupt now" moves to the place of
  "Send in between" there, so for half a second after that tap it does nothing.
- **After a stopped or failed turn** the queue stays paused through a turn the
  agent starts by itself, and after the user's Stop also through Continue's. A
  message in it says "Paused until you send it", with the same buttons. The next
  message the user sends lifts the pause.
- **At the card about a catch-up that is over budget** a message says "Waits for
  your answer", and "Sends when the summary is written" while the old agent writes
  it. Until it goes out, it has only Edit and Delete. When the chat was stopped or
  failed there, it has "Send now".
- The cases are in `design/turns.json`, "waiting".
- **Without "Send in between":** a message the running turn can't take. Its agent
  takes none during a turn, it starts with `/`, or it is for the next turn
  because another agent, model or the sandbox was picked, or because the chat
  became restricted during a turn that runs on a cloud model or has web access
  without the user's yes.

## Dictation

`docs/features/voice-and-meetings.md`, "Dictation". The mic is in every
composer: a chat, a new chat, a new subchat. A copy of Aitvaras without the
speech engine has none.

- **The first press** asks before it downloads anything: "Download the speech
  model?", "Dictation needs a speech model of 669 MB on this device. It is
  downloaded once. The recording never leaves this device.", and below it
  "Parakeet v3 by NVIDIA, licensed under CC BY 4.0, converted by ggml-org.",
  Download, Cancel.
  Then one quiet line above the editor says how far it is, "Speech model: 210 of
  669 MB", with **Pause**; paused or cut off, it says why and has **Resume**.
  The line is in every composer until the model is there; then "You can dictate
  now." for four seconds.
- **Recording:** the editor's place shows, left to right, the ✕ ("Discard
  recording"), the sound wave and the time in tabular digits ("0:12"), which stands
  at 0:00 until the microphone listens, also while the system asks for it. The text
  written before is hidden, not gone. The editor keeps its height. The mic
  becomes a secondary button, "Stop and insert text"; Send is active, also with
  no text yet. The row's other controls stay as they are.
- **The sound wave** is a row of bars (2 pt wide, 2 pt apart, round ends,
  `text.secondary`), a new one at the right every 50 ms, as high as it was loud,
  at least 2 pt. The bars only show the level. With Reduce Motion the row stands
  still and one bar in five changes.
- **Mic again** stops. The text goes into the message at the cursor, or over
  what was selected, with a space where two words would touch. The cursor stands
  after it.
- **Corrected terms:** a word that was written as a term of this chat
  (`docs/features/voice-and-meetings.md`, "Terms") has a dotted underline in
  `text.secondary`. A click on it opens a small popover: "Heard: Uni FFI" and
  **Undo**, which puts that back. On the phone the underline is plain and in the
  text's color, because Android's text field draws no other; while the cursor
  stands in the word, "Heard: Uni FFI" and Undo are a line above the field, where a
  popover would cover the text and fight with the keyboard and the cursor's handle.
  The underline goes when the word is edited or its change undone, and with the
  message when it is sent. It isn't kept when Aitvaras closes. A screen reader
  offers "Undo UniFFI, heard Uni FFI" as an action of the field.
- **Send** stops, turns it into text and sends the whole message, to the chat,
  agent and device chosen when Send was pressed. Return does the same on the Mac.
  Terms are corrected there too, but the message is gone at once, so nothing is
  underlined. Whoever wants to check presses the mic again instead.
- **Transcribing:** the editor's place says "Transcribing…" with the ✕ before
  it, from the moment the recording ends, so nothing is sent without what was
  said. The user can go to another chat and isn't pulled out of it; the text still goes to the message where
  they started, and a chat with it gets the pencil of an unsent message. When
  the message field comes back, it takes the keyboard only if no other field has
  it: a password being typed in the terminal never ends up in the message.
- **Nothing said:** "Nothing was said." as a quiet line for four seconds. Nothing
  is sent, also when there was text before; it stays.
- **It didn't work:** the text field is back, and a quiet line above it says why
  and how long the recording is, with **Try Again** and **Delete**: "The recording
  was interrupted (0:42).", "Aitvaras closed before this recording was text
  (0:42).", "This recording couldn't be turned into text (0:42).", "The speech
  model is missing or damaged (0:42)." The last one has **Download** instead of
  Try Again until the model is there; a damaged one is deleted first. Trying again never sends: the text goes into the message.
- **No microphone:** "Aitvaras isn't allowed to use the microphone." with **Open
  Settings**; "No microphone found."; "The microphone delivers no sound." when
  nothing came for two seconds, also after a second start. On the phone also
  "Another app is using the microphone.": Android gives it to one at a time, the
  Mac to all.
- **One recording at a time.** Leaving the chat, or the app on the phone, while
  it records is like pressing the mic: nobody is recorded where they don't see
  it. After 30 minutes a recording ends the same way.
- **Mac:** ⇧⌘D is the mic, and Esc the ✕ while it records. Over an open card from
  another chat, Esc first closes that one.

## On top of the editor

Attached to the panel's top, under the grip, so it is where the user acts next:

- **Queue:** the waiting messages, in the order they go out ("Sending during a
  turn"). When no turn runs, one has "Send now" instead of the two buttons.
  After a stopped turn the queue says it is paused. A message sent in between
  comes first.
- **Running server:** one caption line per server the agent started, also
  while no turn runs: a server glyph, "Server on port 3000", its command (cut
  first when there is no room) and the time it runs ("4:12"), then **Stop** as a
  plain text button. The line goes when the server ends.
- **Usage limit:** which limit it is and when it resets, with the day when that
  isn't today ("Weekly limit reached. It resets on Friday, 8 January at
  15:01."), or "It isn't known when it resets." Then Move to another device,
  Continue with another agent, a switch to continue then, a switch to keep this
  Mac awake. The cases are in `design/turns.json`, "limits".
- **Starts by itself:** when something is planned, one quiet line says what, with
  **Don't Continue** (plain):
  - "Continues by itself at 14:30", for a wake-up its agent set; with the day when
    that isn't today. Once it is due and can't start yet: "Continues by itself
    soon". A usage limit has its own row with the time and the switch (above).
  - "Waiting for a subchat" ("Waiting for 2 subchats"), while no turn runs here and a
    subchat works on something whose end wakes this chat. Not for one the user
    wrote to: its end wakes nobody.
  - With both, the wake-up's line, because its time is known.

  Don't Continue stops no subchat. After it the chat doesn't start by itself, and
  the line says "This chat doesn't start by itself." with **Resume**. The same line
  stands there after Stop, and in a chat that was switched off in its menu
  (`shell-and-sidebar.md`, "Menus"). Resume or the user's next message ends it.
  None of these lines shows while a turn runs. All of it works for a chat on another
  device; one with an older version tells of the wake-up, not of the subchats.
- **First local model:** one quiet line with **Got It**, from the first time the
  composer stands on a local model until the user clicks it: "Models can follow
  instructions hidden in web pages, mails and files, and weaker ones do it more
  often." It never comes back on that device, and Send doesn't wait for it. Each
  device the user looks from says it once, the phone too.
- **Newer model:** a chat that follows a kind keeps the model it started with
  when the CLI offers a newer one. One quiet line says so, with two buttons:
  "Opus 6 is available." **Switch to Opus 6** (from the next turn, like any
  model change) and **Keep Opus 5.6**, after which the chat stays on its version
  and the line doesn't come back. Send never waits for it. The device that runs
  the chat decides this, so a chat on a paired device shows it only when that
  device tells.
- **Servers:** while the chat may work on the user's servers
  (`docs/features/areas.md`), one quiet line for each: a server glyph, "home: look and
  change" or "home: only look", and **End** (plain). End closes it at once,
  without a question, because the agent can only ask again. It ends it for this chat only, also
  when the project always allows the server.
- **With D49 (not built) the lines for servers go:** they are in the Mode chip's menu (`transcript-and-cards.md`,
  "What a chat may do"), and in a copy under the title.
- **Catch-up:** while a switch to another agent is pending, one quiet line
  (secondary text, no buttons): "Codex catches up on 212 messages (about 80k
  tokens) with your next message", and ", more than it takes at once" when
  the handover is over its budget. The choice comes as a card at Send
  (`transcript-and-cards.md`).

## Subchats above the composer

While a chat has subchats that run, wait for the user or have something new, one
glass strip stands above the composer, below the queue. It comes from the app and
costs no tokens.

- **A row per subchat** (`layout.rowHeight`): glyph with its state dot, title, the
  current step in secondary text ("Running the sync test 20 times", "Wants to run a
  command", "Finished"), and the running time in tabular digits. A press opens the
  chat. The step is one line, cut at the end; only its text changes, never the
  row's height.
- **At most three rows,** the most urgent first; then "2 more" opens the rest in
  place. The order changes only when a status does.
- **Folded** to one line by its chevron: "3 subchats, 2 running, 1 needs you", in
  the order running, finished, failed, needs you, without what is zero. The choice
  is kept per chat.
- **Stop All** (plain, at the right of the strip's first line) while one runs or waits for the user. It
  stops this chat too and cancels starts that still wait for a device. The composer's own Stop stops this chat only.
- A finished one leaves once the user opened it, or with the ✕ on its row. When the
  last one leaves, the strip goes.
- A subchat whose device is away keeps its last step, dimmed, with "Home server is
  offline".
- A subchat has no strip.

## Instead of the composer

A glass bar with one sentence and at most one button: a copy whose device is
offline (Continue Here), online (Open on that device) or online without
allowing this device (Allow…), an archived chat
(Unarchive), a chat being moved (no button).

## States

Empty (Send disabled), typing, running (Stop replaces Send until there is text),
narrow (folded per above). Text is in the contrast check on the glass over blurred text, and the
risk chip on the glass.

## Platform differences

- **Mac:** real Liquid Glass material where the OS offers it, otherwise the
  tinted blur above.
- **Android:** a solid `surface.glass`-tinted surface where blur isn't
  available; the rim light and shadow stay. The "Newer model" line has its
  two buttons below the sentence, where a phone's width has room for both
  names, and the reason a device can't offer a newer model stands below the
  model tiles of the settings sheet.
