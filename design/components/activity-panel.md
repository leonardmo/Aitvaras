# Activity panel

The activity panel shows what the agent is doing on the current turn, from the
plan down to each tool call. It is the main way to follow and trust a run, so it
favors clarity over density, and its motion is slow enough to follow.

Catalog: section "Activity panel" (plays a scripted run; Replay restarts it).
Motion: `../motion/choreography.json`, entries `activity.*`.

## Place

The chat itself holds only the user's messages, what needs the user, the
answer and the box that ends it. Everything else a turn does is in the panel and
its details.

From top to bottom, a turn is:

1. the user's message;
2. its **details**, when they are open;
3. the **panel**, below all the work so far, so it is always at the end of the
   chat while the agent works;
4. when the turn is over, the **whole answer** in the panel's place, and the
   **box** below it: the last thing the turn says;
5. the **cards that need the user**, oldest first: approvals, questions and
   plans, and at the very end subchats to start, configuration proposals and what
   the policy asks about Aitvaras' own tools, then the cards of subchats.

- An answered card leaves the chat and goes to the details with its answer. A
  proposal that is still open when the turn ends stays at the end of the chat
  until it's answered.
- When more than one card waits, each says which one it is: "1 of 3".
- The panel keeps **one fixed size while the turn runs**; only the plan's
  arrival changes it. Live views, thinking and narration change inside fixed
  slots. It moves down the list with the work, and since the rows it stands for
  take no room, it stays where it is on screen.
- Everything that moves inside it is a **transform or an opacity change**. Those
  run on the compositor at the display's full refresh rate (120 Hz on ProMotion)
  even while text streams in. See "Frame rate" in `../motion/README.md`.

## What goes where

The core sorts a turn's work (`aitvaras-viewmodels`, `turn_activity.rs`): a row
says whether it belongs to the details (`details`), and the turn's activity says
which row the panel is below (`below`).

- Details: every call, also those with a warning (D30), the ones the reviewer
  would have stopped (D33) and those that use the memory; every message the
  agent writes before a later call, except the answer of a turn that is over
  (it may still save a memory after it); answered cards; proposals the
  user approved; the
  agent's steps once the turn is over; a request the Auto reviewer still
  judges, since it doesn't need the user.
- The panel: the plan, the current call, the newest sentence.
- The chat: open cards, "Stopped" and other markers, and the answer.
- The "In short:" paragraph that ends the answer shows in the box and nowhere
  else, in full. It never flashes in the chat while it streams in: the panel has
  it until the turn is over. Only the end of a reply counts. One that starts with
  "In short:" and goes on is an answer like any other.
- **After the answer, a call that only saves, updates or trashes a memory, or
  sends the step list, doesn't end it.** The text before it is still the answer,
  however short it is, and the turn doesn't say "Ended without an answer". Text
  before any other call may only have announced that call. The same holds for
  Claude, Codex and Pi.
- What the chat notes after a turn, such as a lost connection or another chat
  that edits the same file, stays below the box.
- Claude doesn't mark its narration: a sentence that a later call follows is
  narration. While the turn runs, the newest sentence waits in the panel; if
  the turn ends with it, it is the answer and moves to the chat.
- A turn with a plan, at least two calls, or one call and two sentences of
  narration has a panel. With one call, or none yet, it has only the pill. A
  finished turn without calls has neither.

## Open and compact

- While a run has a panel, it **opens by default**. When the run ends, the
  answer takes its place and the box comes below; there is nothing to open or
  close but the details.
- **The whole header is the toggle** (a collapse glyph at its right marks it):
  pressing it turns the panel into the **working pill** (the compact form): running dot, **Working**, the
  current narration sentence, the time, and an expand icon. The pill keeps
  updating while collapsed. Pressing the pill opens the panel again.
- Both react on **press**, not on release, so the panel answers the moment the
  mouse button goes down (on touch: on touch down). Controls inside the header
  keep their own action. Keyboard: the header and the pill are focusable, Enter
  or Space toggles, and both carry `aria-expanded`.
- A task too small for a panel (a single action) shows only the pill, without
  the expand icon. Pressing it opens the details.
- The change is `activity.compact` / `activity.expand`, interface motion
  (`spring.snappy`, most of the way in about 0.2 s): **one shape** changes width,
  height and corner radius together, so its corner travels in a single diagonal
  line, never vertically first and then horizontally. The shape is as
  flat as the other cards in the chat: the same hairline border and their barely
  visible shadow, the same when open, folded, finished or waiting, so nothing
  changes when it switches. The floating shadow is for what hovers over other
  content, such as the composer and menus. The panel
  inside keeps its size and is clipped by the shape; its content fades out
  first (or in last) and the pill fades in (or out). The chat below follows the shape's height.
  The pill is as wide as the panel. The sentence takes the room that is left,
  so the time and the expand icon stay at the trailing edge.

## Structure, top to bottom

1. **Header.** Activity tile, "Working", `<done> of <total>`
   steps and the elapsed working time (`m:ss`, tabular digits).
2. **Progress.** A 3 pt bar: done steps over all steps, in the Dusk gradient.
   Moves as `scaleX` with `spring.smooth`.
3. **Steps.** The agent's plan. Every mark is `icon.stepMark` (12 pt): done is a
   green dot with a check, active is the running dot on a selection-tinted row,
   pending is a ring, failed is a red dot with an exclamation mark (dot glyphs,
   see "Glyphs in shapes"). A 2 pt line joins the marks.
   - The agent is asked to keep a plan on longer tasks. Codex has a tool for
     it; Claude Code and Pi have none, so they get Aitvaras's own
     (`aitvaras_set_steps`). The panel looks the same for all of them, and the
     call itself shows nowhere. Aitvaras never invents steps: a run without a
     plan shows no steps and no progress bar.
4. **Tool bar.** A capsule row; each tool call (or batch, below) adds a 28 pt
   bubble with the tool's symbol at the right end. It keeps the ground its live
   view had: `surface.terminal` with the symbol in `text.terminal` for a
   command, `surface.code` with the symbol in the primary text color for
   everything else, also when the call was too short for a live view. A failed
   call has the red dot (or a red count) at its corner on either ground. Its
   tooltip names the
   call ("Terminal: cargo test sync"). When it overflows it scrolls and stays
   pinned to the newest bubble. Empty: "Tool calls land here".
5. **Stage.** A fixed area: the live view of the current action; between
   actions, the model's thinking (below).
6. **Narration.** One sentence (below) in a fixed two-line slot, with a Details
   button.

## The box

When the run is over, the panel is gone. The answer is there in full, and below it
a box as high as what it says. There is no extra model call: the agent writes the
sentences, Aitvaras adds what it knows from the calls.

- **Head:** state dot, title, the number of commands, the working time, and
  **Details**. The title is "In short", or "Stopped" or "Failed" for a turn that
  ended so. When there is nothing more to say, the head is all, and its title is
  "Finished". The last answer's box has **Review** (plain, small) before Details when
  the chat changed files (chat.md, "Review with fresh eyes"). It is greyed with its
  reason while no review can start: the tooltip on the Mac, a line of text after a
  press on the phone. It is gone while one runs.
- **The agent's two or three sentences** (the paragraph that starts with "In
  short:" or "Still open:"), in full, selectable, and with its formatting
  ("Formatting", below). "In short:" is the title already and left out; "Still
  open:" stays, so the color isn't all that says it.
- **Files changed:** the count and `+added −removed`, then each file. A number
  that isn't known is left out, and so is a total with an unknown part.
- **Checks:** each test, lint or build command that was recognized, with
  passed or failed, failed ones first. When the result can't be told (a pipe,
  a background run), it says so instead of "passed".
- **What needs a look**, in the risk color: a call that the reviewer would have
  stopped (D33), with its reason, and how many commands with a warning failed
  ("1 command with a warning failed: Deletes files").
- **Other commands with a warning** (D30) in one quiet line: "2 commands deleted
  files, 1 ran on another computer". They ran because the user allowed them, by
  a card, an Always allow or the chat's mode, so they aren't red. No command
  text here: each one with its warning is in the details.
- **Not done:** steps of the plan that are still open.
- **Memories changed**, as a count.

Each kind shows at most four lines, the last one saying how many more there
are.

**Color.** A finished turn has a light green tint (`color.state.finishedTint`).
It is **amber** (`color.state.needsYouCard`, with the needs-you dot) when
something is open or waits for the user:

- the agent says so, with "Still open:", in a paragraph of its own or inside "In short:";
- a step of the plan isn't done, or the last run of a check failed;
- something in the box needs a look (the risk color);
- a proposal or a subchat to start waits below the chat's last turn. The box
  turns green when it is answered.

A screen reader hears "In short, something is open". A stopped or failed turn has
the neutral fill (`color.surface.cardWell`).

**Two replies with such words**, when only a memory was saved or the steps were
updated in between: the box has the newest one that says something is open,
unless the user answered a card after it, otherwise the newest. The other one
stays in the chat in full. A card for saving, changing or trashing a memory doesn't
count: the user's answer to it settles nothing else.

**Older chats** have a "Finished:" paragraph at the start of the answer. It shows
in the box the same way, and the rest is the answer.

## Formatting

The agent's sentences in the box and in the panel, and the model's thinking, show
Markdown as far as it fits: bold, italic, code, links, and lists. A heading is a
bold line, a code block is code in the line, a table is lines of text. The pill,
notifications, steps and the sidebar show the words without any marks. A progress
note without code, bold or a link stays as it was written, so a name like
`__init__` keeps its own.

- **Nothing loads.** A picture is its name, and one on the web a link.
- **A link says where it goes.** Its host stands after it in parentheses ("the
  guide (example.org)") unless its words are that address. Words that name another
  address, or letters that only look like the real ones, never count as it. Only
  `http`, `https` and `mailto` open, and files inside the chat's folder, as in
  answers (chat.md, "Readable answers").
- **What a tool returns stays plain text**, as do commands, file names and the
  lines Aitvaras writes itself. It is data (D19), and its marks mean nothing here.

## When nothing happens

`docs/features/chat.md`, "Is it really working?", says when. The panel and the
pill then show, at the same size as before:

- the reason as the title: "No sign of life for 2:14" (counting), "No network.
  Continues when you're back online" (the device is offline), "No network.
  Waiting to reconnect" (only the agent says so) or "Anthropic isn't responding,
  retrying";
- `gradient.stuck` (orange) as the wash, the tile and the active step's mark,
  and **no animation at all**: what moves says that something happens;
- no working time and no narration in the pill, so two clocks never compete;
- **Stop and continue**, only for silence, beside the collapse or expand icon.

It goes back to the working look at once with the agent's next sign of life.

After an outage the chat goes on by itself. The turn that was cut off then ends
with the quiet info line "Connection was lost, continued automatically", in the
place and look of every other note, and never with "Stopped by you".

A call that runs for 10 seconds or more shows its running time: "running for
0:55" in its live view, and its name and time in the pill in place of the
narration.

## Live views

The panel shows only what the CLI reports. A part a CLI doesn't report (a
summary, a line range) is left out, never guessed. So are steps the agent
didn't list.

| Tool | Live view |
|---|---|
| Terminal | dark terminal in both appearances (`surface.terminal`, a soft dark gray in light mode; the command in `text.terminalCommand`, its output in `text.terminal`): the command at once; its output when the CLI reports it, sliding the block up (transform) without reflow. Claude Code reports it only when the command ends |
| Read | file name, line range, the lines read; nothing is highlighted, since no CLI says which line matters |
| Search | query, match count, matches as file:line |
| Edit | see below |
| Web | page title and host, the passage used |
| Batch | see below |
| Other tools, MCP | the service's icon and name, an arguments summary, a result summary |

**Edits.** Line diffs don't scale, so an edit shows a per-file summary: file
name, `+added −removed`, and a five-box change bar (green for added, red for
removed share), with the total in the title ("Edited 2 files +14 −6"). The
changed lines themselves appear only for a small edit (6 changed lines or fewer
in all). The full diff lives in the result card and the review view, not here.

**Calls that wait for the user** give their view up while they wait, so others can
show. Once allowed, the call has a live view again and then lands in the bubble it
already had. Thinking is counted from the end of the last call.

**Lifecycle.** A live view enters with `activity.liveOpen`: the thinking layer
steps back (`duration.fast`), then the view fades in and rises (`spring.calm`).
It stays at least `duration.liveMinDwell` (1.2 s). When the action ends it
shrinks into its new bubble in **one continuous move** (`activity.liveToToolbar`,
`spring.glide`, about 0.75 s):

- the view's outline shrinks to the bubble's: all four sides move in evenly and
  the corner radius grows in real points. It is never scaled, so it never turns
  into an oval: it stays a rounded rectangle, becomes a capsule, and lands as a
  28 pt square with 14 pt corners, which is the bubble's circle;
- its content fades in the first 30% of the move;
- its own color (dark for a terminal) stays, since the bubble has the same one.
  Only when a batch of different tools lands does it cross-fade into the
  bubble's color, from 10% to 55%;
- the bubble's icon fades in from 45%, under the landing view, which then
  dissolves into it;
- the thinking layer fades back in at once, so the stage is never blank.

### Faster than the animation

A run can make calls much faster than views can open and close. The panel never
queues animations behind the agent:

- A call shorter than `duration.iconOnlyBelow` (400 ms) with nothing worth
  showing (a search with few results, a stat, a list) skips the live view and
  only lands its icon (`spring.pop`).
- Calls that arrive while a live view is open or moving are **batched**: when
  the current view ends, one batch view lists them ("Reading 5 files", the
  names appearing one by one) and lands as **one bubble with a count** per tool.
  Mixed tools in one batch: one view, one bubble per tool, each with its count.
  A batch of commands only is a dark view, as one command is.
- The details always list every call individually.

### Once, and only while it is watched

What happened while nobody looked isn't played back. A panel that comes on
screen (coming back to its chat, scrolling to it, a jump with Find) shows its
current state at once: the bubbles, the live view, the plan and the sentence
are simply there. An action or bubble that is new while the chat is on screen
animates in, once.

While a turn runs, its chat remembers whether the panel is open or the pill,
also when the user looks at other chats in between. The next turn starts as
every turn does: open on the Mac, as the pill on the phone (`android.md`).

## Between actions: thinking

When no tool runs, the stage shows the model's thinking instead of an empty
box: a soft wash of the running gradient (`color.workingWash` at 55%, drifting
slowly), the running dot, **Thinking** with the time since the last action, and
the model's reasoning summary as the provider streams it. Without a summary the
box is never empty: it lists the last four calls, each with what came of it
("Grep: merged … 8 results", "failed"), or before the first call the plan's next
step. The agent's newest sentence is right below, in the narration slot. The box
has the same size either way. Live views are opaque and cover it.

## Narration

One sentence per entry, always the same shape, so it reads at a glance while
leaving the model room to say what matters:

> **What it is doing now** (present participle, naming the concrete file,
> command, test or page), **then why, or what it found**.

Examples: "Reading the failing sync test to see what it waits for." "Running
the sync test 20 times to check the fix holds on slow runners." The final entry
is two or three sentences in the past tense. It ends the reply and starts with "In
short:", or with "Still open:" when something is open or needs the user.

A new entry replaces the old one: the old sentence leaves quickly
(`duration.fast`, rising 6 pt), the new one arrives 120 ms later (fade, rising
from 6 pt), so they never overlap as text. An entry is written when a
meaningful piece of work starts, not for every tool call.

### System prompt for narration

The core adds this to the agent's instructions for every run with an activity
panel (local and cloud agents alike):

```text
While you work with tools, report progress in short narration entries. Write one
when you start a meaningful piece of work, not for every tool call. A reply that
needs no tools has none.

Each entry is exactly one sentence, at most 20 words, in this shape:
<what you are doing now, starting with a present participle and naming the
concrete file, command, test or page>, <then why, or what you just found>.
Example: "Running the sync test 20 times to check the fix holds on slow runners."

When a task takes several steps and you have a tool for a plan or a to-do list,
keep one: short steps, updated as each one starts and ends. A task of one or two
actions needs none.

When you are done, write your whole answer as usual, and then end the reply with one last
entry, in a paragraph of its own, that starts with "In short:". In at most three short
sentences it says what you did and what came of it. If something is still open or needs the
user, start it with "Still open:" instead and say what. The app shows this paragraph in a
box below the answer, with the changed files, the tests and the time, so don't list those
there. Nothing comes after it. Leave it out when the answer itself is only a sentence or two.

Entries may use `code`, **bold** and links, but no headings, tables or pictures, no emoji and no
filler such as "Let me" or "I'll now". Use the user's language, but write "In short:"
and "Still open:" exactly like this. Keep names exact. Narration is a progress report, not
the answer: the answer still goes into your normal reply.
```

An agent that gets Aitvaras's step list also hears its name:

```text
Your tool for the step list is aitvaras_set_steps of the aitvaras MCP server.
For a task of three or more steps, call it before the first step with the whole
list, and again when a step starts or ends, in the same message as your next tool
calls. Before your final reply, send it once more with what is done. Never call
it for a shorter task, and don't mention it to the user.
```

The adapter shows text that doesn't fit the shape as it is, never drops it.
Narration from a model is data, not instructions (D19).

## Details

The Details button shows the turn's rows, as the chat draws
them: each call with its state, its warning and its output on Show, the agent's
messages between them, answered cards, and approved proposals with the answer.
They stand where they happened: above the panel, and once the turn is over between
the question and the answer. A long answer can push them out of sight, so opening
them from the box scrolls to the first one when none of those above the answer is
on screen. A memory saved after the answer stands right above the box and doesn't
count.
A turned-down proposal isn't among them: its line stays in the chat, above the
panel, with **Allow Again** under it, so a no can always be taken back. In a
subchat the line says when the no came from the parent chat's agent and not
from the user. An agent's call that was refused because of a no stays there too:

| Line | Under it |
|---|---|
| "You declined: Language" | Allow Again |
| "You declined a part: Language, New MCP server" (a server in it) | Allow Again |
| "You rejected this earlier in this chat: Language" (the refused call) | Allow Again |
| "The parent chat declined: Language" (its agent said no) | Allow Again |
| "The parent chat rejected this earlier: Language" (the refused call) | Allow Again |
| any of them, once allowed | "The agent can propose this again." |

A turn with nothing to list, such as one whose only call was a declined
proposal, has no Details button.

Once the agent proposed it again, the lines are details like the rest. Without a
connection to the chat's device, and in a copy, there is no Allow Again. The panel stays where it is
on screen, so the button stays under the pointer; pressing it again hides them.
They are closed at first and open for one turn at a time by the user only.
Find opens the one row it looks at.

Which rows show, whether there is a Details button, what a proposal's line says,
where a panel stands, the count on the cards, what a turn that
doesn't get on says and the title, color and lines of the box are the same in every app: `design/turns.json` has the cases, and
each app's tests run them. A change here starts with a case there.

## Service and MCP icons

Every service and MCP server has an icon from the fixed symbol set (the same set
as chat glyphs). It is chosen when the server is added: the add-server proposal
shows the icon the agent proposes, with the alternatives to pick from, and
Settings > Services lets the user change it later. Tool bubbles, live views and
details for that service use its icon. Built-in tools have fixed icons.

## Working pill

The pill is the panel's compact form (above) and the whole indicator for tasks
without a panel: a 36 pt capsule over the full width with the running gradient flowing behind it at
`color.workingWash`, the running dot, **Working**, the current narration
sentence (truncated), and the active-time timer. The timer counts the time the
agent has actively worked on this turn, `m:ss`, and pauses while the turn waits
for the user; only then does it say **Waiting for you**, in place of Working and
the sentence. When the run finishes, the answer
takes its place, with the box below. Text on it is in the contrast check at every stop of the
gradient.

## Glyphs in shapes

Any glyph inside a shape (state dots, step marks, tool bubbles, round or square
buttons, tiles) is centered on what it draws, not on its design box, and the
shape sits on whole device pixels at rest. Glyphs inside state dots and step
marks are dot glyphs: drawn in the dot's own box, symmetric about its center,
never a general icon scaled down. The catalog checks every such glyph after each
animation settles; native apps check it in a snapshot test.

## Accessibility

- Each step, bubble and narration entry has an accessibility label; the live
  view announces its start and end, not every output line.
- Reduce Motion: see `../motion/README.md`.
