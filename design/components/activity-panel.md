# Activity panel

The activity panel shows what the agent is doing on the current turn, from the
plan down to each tool call. It is the main way to follow and trust a run, so it
favors clarity over density, and its motion is slow enough to follow.

Catalog: section "Activity panel" (plays a scripted run; Replay restarts it).
Motion: `../motion/choreography.json`, entries `activity.*`.

## Placement and size

- The panel sits **in the chat, right after the user's message**, in the prose
  column. When the run finishes, the agent writes its summary **below the
  panel**, and the panel stays in the chat as the record of the run.
- It keeps **one fixed size for the whole run**. Live views, the thinking
  stage, history and narration change inside fixed slots, so the panel never
  resizes and nothing above or below it in the transcript moves while it works.
- Everything that moves inside it is a **transform or an opacity change**. Those
  run on the compositor at the display's full refresh rate (120 Hz on ProMotion)
  even while text streams in. See "Frame rate" in `../motion/README.md`.

## What goes into the panel

The core groups a turn's work (`aitvaras-viewmodels`, `turn_activity.rs`):

- Into the panel: tool calls, the plan, narration of one sentence, and the
  "Finished:" paragraph that starts the answer.
- Claude doesn't mark its narration: a sentence that a later call follows is
  narration. While the turn runs, the newest sentence waits in the panel; if
  the turn ends with it, it is the answer and moves to the chat.
- In the chat as before: cards, calls with a warning (D30), calls the reviewer
  would have stopped (D33), calls that use the memory, longer messages between
  calls, and the answer.
- A turn with a plan, at least two calls, or one call and two sentences of
  narration has a panel. With one call, or none yet, it has only the pill. A finished turn without calls has neither.

## Open and compact

- Whenever a run has a panel, it **opens by default**. A run that was already
  over when its chat opened starts as the pill.
- **The whole header is the toggle** (a collapse glyph at its right marks it):
  pressing it turns the panel into the **working pill** (the compact form): running dot, **Working** (later **Finished**), the
  current narration sentence, the time, and an expand icon. The pill keeps
  updating while collapsed. Pressing the pill opens the panel again.
- Both react on **press**, not on release, so the panel answers the moment the
  mouse button goes down (on touch: on touch down). Controls inside the header
  keep their own action. Keyboard: the header and the pill are focusable, Enter
  or Space toggles, and both carry `aria-expanded`.
- A task too small for a panel (a single action) shows only the pill, without
  the expand icon.
- The change is `activity.compact` / `activity.expand`, interface motion
  (`spring.snappy`, most of the way in about 0.2 s): **one shape** changes width,
  height and corner radius together, so its corner travels in a single diagonal
  line, never vertically first and then horizontally. The shape carries the
  floating shadow, which shrinks and fades with it (no popping). The panel
  inside keeps its size and is clipped by the shape; its content fades out
  first (or in last) and the pill fades in (or out). It is the same whether the
  run is still going or finished. The chat below follows the shape's height.
  The pill is as wide as the panel. The sentence takes the room that is left,
  so the time and the expand icon stay at the trailing edge.

## Structure, top to bottom

1. **Header.** Activity tile, "Working" (later "Finished"), `<done> of <total>`
   steps and the elapsed working time (`m:ss`, tabular digits).
2. **Progress.** A 3 pt bar: done steps over all steps, in the Dusk gradient
   while it fills; when the run finishes it fades into the finished (green)
   gradient. Moves as `scaleX` with `spring.smooth`.
3. **Steps.** The agent's plan. Every mark is `icon.stepMark` (12 pt): done is a
   green dot with a check, active is the running dot on a selection-tinted row,
   pending is a ring, failed is a red dot with an exclamation mark (dot glyphs,
   see "Glyphs in shapes"). A 2 pt line joins the marks.
   - The agent always keeps a plan, except for a task that is a single action.
     A run without a plan shows no steps and no progress bar.
4. **Tool bar.** A capsule row; each tool call (or batch, below) adds a 28 pt
   glass bubble with the tool's symbol at the right end. Its tooltip names the
   call ("Terminal: cargo test sync"). When it overflows it scrolls and stays
   pinned to the newest bubble. Empty: "Tool calls land here".
5. **Stage.** A fixed area: the live view of the current action; between
   actions, the model's thinking (below); the history when that is open.
6. **Narration.** One sentence (below) in a fixed two-line slot, with a History
   button that swaps the stage to the history and back.

When the run finishes, the panel takes a light green tint
(`color.state.finishedTint`), the tile and bar turn green, the stage shows a
summary (time, tool calls, files changed, tests) and the narration says what
was done.

## Live views

The panel shows only what the CLI reports. A part a CLI doesn't report (steps, a
summary, a line range) is left out, never guessed.

| Tool | Live view |
|---|---|
| Terminal | dark terminal: the command at once; its output when the CLI reports it, sliding the block up (transform) without reflow. Claude Code reports it only when the command ends |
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
- its own color (dark for a terminal) cross-fades into the bubble's color from
  10% to 55%;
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
- The history always lists every call individually.

## Between actions: thinking

When no tool runs, the stage shows the model's thinking instead of an empty
box: a soft wash of the running gradient (`color.workingWash` at 55%, drifting
slowly), the running dot, **Thinking** with the time since the last action, and
the model's reasoning summary lines as the provider streams them (Claude and
Codex both offer reasoning summaries). Without a summary it shows only the
heading and the timer. Live views are opaque and cover it; the finished panel
replaces it with the run summary.

## Narration

One sentence per entry, always the same shape, so it reads at a glance while
leaving the model room to say what matters:

> **What it is doing now** (present participle, naming the concrete file,
> command, test or page), **then why, or what it found**.

Examples: "Reading the failing sync test to see what it waits for." "Running
the sync test 20 times to check the fix holds on slow runners." The final entry
is past tense and starts with "Finished:".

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
When you are done, start your reply with one last entry, in a paragraph of its
own, starting with "Finished:" that says what changed.

Entries are plain text only: no Markdown, no emoji, no lists, no filler such as "Let me" or
"I'll now". Use the user's language. Keep names exact. Narration is a progress
report, not the answer: the answer still goes into your normal reply.
```

The adapter shows text that doesn't fit the shape as it is, never drops it.
Narration from a model is data, not instructions (D19).

## History

The History button swaps the stage to the history (a cross-fade, same size):
one line per entry, oldest first, scrolled to the newest.

| Column | Content |
|---|---|
| time | elapsed `m:ss` since the turn started, secondary, tabular digits |
| mark | a small Dusk dot for narration, the tool's icon in a 16 pt circle for a call |
| text | narration in primary text; calls in monospace secondary text, for example `Read sync.rs, merge.rs` |

## Service and MCP icons

Every service and MCP server has an icon from the fixed symbol set (the same set
as chat glyphs). It is chosen when the server is added: the add-server proposal
shows the icon the agent proposes, with the alternatives to pick from, and
Settings > Services lets the user change it later. Tool bubbles, live views and
history lines for that service use its icon. Built-in tools have fixed icons.

## Working pill

The pill is the panel's compact form (above) and the whole indicator for tasks
without a panel: a 36 pt capsule over the full width with the running gradient flowing behind it at
`color.workingWash`, the running dot, **Working**, the current narration
sentence (truncated), and the active-time timer. The timer counts the time the
agent has actively worked on this turn, `m:ss`, and pauses while the turn waits
for the user; only then does it say **Waiting for you**, in place of Working and
the sentence. When the run finishes, the pill turns green: a static finished
dot, the finished gradient behind it at the same strength as the working wash
(`color.workingWash`), **Finished** and the final sentence. Text on it is in
the contrast check at every stop of the gradient.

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
