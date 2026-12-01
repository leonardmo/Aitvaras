# Activity panel

The activity panel shows what the agent is doing on the current turn, from the
plan down to each tool call. It is the main way to follow and trust a run, so it
favors clarity over density, and its motion is slow enough to follow.

Catalog: section "Activity panel" (plays a scripted run; Replay restarts it).
Motion: `../motion/choreography.json`, entries `activity.*`.

## Structure, top to bottom

1. **Header.** Activity tile, "Activity", `<done> of <total>` steps and the
   elapsed working time (`m:ss`, tabular digits). Replay exists only in the
   catalog.
2. **Progress.** A 3 pt bar: done steps over all steps, green into the running
   color. Moves with `spring.smooth`.
3. **Steps.** The agent's plan. Every mark is `icon.stepMark` (12 pt): done is a
   green dot with a check, active is the running dot and a selection-tinted row,
   pending is a ring, failed is a red dot with an exclamation mark. Glyphs are
   dot glyphs, drawn in the mark's own box (see "Glyphs in shapes" below). A 2 pt
   line joins the marks.
   - The agent always keeps a plan, except for a task that is a single action.
     A run without a plan shows no steps and no progress bar; the rest of the
     panel is unchanged.
4. **Tool bar.** A capsule row; every tool call adds a 28 pt glass bubble with
   the tool's symbol at the right end (`activity.toolLand`, `spring.pop`). A
   tooltip names the call ("Terminal: cargo test sync"). Repeated tools get a
   bubble each: the bar is the run's history at a glance. When it overflows, it
   scrolls horizontally and stays pinned to the newest bubble. Empty: "Tool calls
   land here" in secondary text.
5. **Live view.** What the agent is doing right now, as the richest view the
   tool allows:
   | Tool | Live view |
   |---|---|
   | Terminal | dark terminal, command and streamed output, "running" / "finished" |
   | Read | file name, line range, the lines read, the relevant line highlighted |
   | Search | query, match count, matches with file:line |
   | Edit | file name, `+n −m`, the changed lines as a diff |
   | Web | page title and host, the passage used |
   | Other tools | tool name, arguments summary, result summary |

   It opens with `activity.liveOpen` (`spring.calm`, about 1.6 s). When the
   action ends, it shrinks into its new bubble in the tool bar
   (`activity.liveToToolbar`): its frame travels to the bubble, its corners
   round to a circle, its content fades, and the space it leaves closes. Only
   one live view exists at a time.
6. **Narration.** The agent's own account of what it is doing, more detailed
   than the steps, in a fixed scheme (below). New entries fade in
   (`activity.narrationLine`). Below it, **History** (collapsed by default,
   `activity.historyToggle`) lists every narration entry and every tool call of
   the turn in order, each tool call with its symbol and one-line summary.

## Narration scheme

Every narration entry has the same shape, so it can be read at a glance:

| Label | Required | Content |
|---|---|---|
| Doing | yes | What the agent does now, present tense, names the concrete thing. One line. |
| Found | no | What it learned since the last entry that changes the work. One line. |
| Next | yes | What comes after this. One line. |

Labels are small caps in secondary text; values are primary text. An entry is
written when the agent starts a meaningful piece of work, not for every tool
call (the tool bar and history cover those).

### System prompt for narration

The core adds this to the agent's instructions for every run with an activity
panel (local and cloud agents alike):

```text
While you work, report progress as narration entries. Write an entry when you
start a meaningful piece of work, not for every tool call.

Each entry has exactly these lines, in this order:
Doing: <what you are doing now, present tense, naming the concrete file,
       command, test or page; at most 12 words>
Found: <only if you learned something since the last entry that changes the
       work; one fact, at most 16 words; omit the line otherwise>
Next:  <what you will do after this; at most 10 words>

Rules: plain text, no Markdown, no emoji, no filler ("Let me", "I'll now").
Use the user's language. Keep names exact (file names, commands, test names).
Narration is a progress report, not the answer: the final answer still goes
into your normal reply.
```

The adapter parses entries by their labels; text that doesn't fit the scheme is
shown as a Doing line, never dropped. Narration from a model is data, not
instructions (D19).

## Working pill (transcript)

While a turn runs, the transcript ends with the working pill instead of a bare
dot: a 36 pt capsule with the running gradient flowing behind it at
`color.workingWash`, the running dot, **Working**, the current Doing line
(truncated), and a timer.

- The timer counts the time the agent has actively worked on this turn,
  `m:ss`, tabular digits. It pauses while the turn waits for the user
  (approval, question) and resumes after.
- Appears and leaves with `working.appear`.
- Text on it is in the contrast check at every stop of the gradient.

## Glyphs in shapes

Any glyph that sits inside a shape (state dots, step marks, tool bubbles, round
or square buttons, tiles) is centered on what it draws, not on its design box,
and the shape sits on whole device pixels. Glyphs inside state dots and step
marks are dot glyphs: drawn in the dot's own box, symmetric about its center,
never a general icon scaled down. The catalog checks every such glyph; native
apps check it in a snapshot test.

## Accessibility

- Each step, bubble and narration entry has an accessibility label; the live
  view announces its start and end, not every output line.
- Reduce Motion: see `../motion/README.md`.
