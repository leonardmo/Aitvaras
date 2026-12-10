# Transcript, messages and cards

Catalog: sections "Message and prose column", "Rows in a chat" and "Approval, plan,
question, proposal, memory and result cards".

## Prose column

- One centered column, `chatRatio.columnWidth` em of the chat text (800 pt at
  13 pt), so it grows with ⌘+ / ⌘−. Prose, lists, tables and code share it.
- Chat text size: `chat.size` (13 pt), ⌘+ / ⌘− / ⌘0 in View, from
  `chat.sizeMin` to `chat.sizeMax`. The rest of the interface follows system
  text scaling, not this setting.
- Rhythm in em of the chat text: line height `chatRatio.lineHeight`, paragraph
  spacing `chatRatio.paragraphSpacing`, heading spacing
  `chatRatio.headingSpacing`; code at `chatRatio.codeSize`. On the web these
  round to whole points.
- **User message:** a bubble (`surface.userBubble`, `radius.lg`) on the right,
  at most 80% of the column.
- **Agent reply:** plain prose, no bubble.
- **Working:** the activity panel when the run has one, otherwise the working
  pill (`activity-panel.md`).

## Cards

All cards are glass on the transcript: `surface.card`, `radius.lg`, a rim light
on top, a gloss fading down, a hairline inner edge, `shadow.card`. No border
line. 14 pt below each card.

A card that **needs you** gets the quiet amber tint (`state.needsYouCard` to
`state.needsYouCardEnd`) with the row's slow drift and breathing, no entry
flashes, and "Needs you" with an amber dot in its header. Its text is in the
contrast check at the breathing's brightest moment.

| Card | Content | Actions |
|---|---|---|
| Approval | what runs (a mono detail block), the agent's reason, and a warning in the risk color for each thing that makes it risky | Always allow in this project (plain; left out where it must ask every time), Deny (secondary), Allow once (primary) |
| Plan | the steps as a pending step list, in full-contrast text | Keep planning (secondary), Approve plan (primary) |
| Question | the question; options as selectable rows (selected: selection tint and a 1.5 pt focus ring), and "Something else…" | Answer (primary) |
| Proposal | what changes, as old → new pairs; for an MCP server, its name, command and the proposed icon with alternatives; a secret goes into a secure field only the user sees; a change that makes something less secure says so in the risk color | Reject (secondary), Approve (primary) |
| Memory | one quiet line in the chat (Saved, Changed, Moved to trash) with Undo; in Ask an approval card comes first. The full card: the fact, where it came from and when; "Only local models" when it's sensitive | Forget (plain), Edit (secondary) |
| Result | what changed in one or two sentences, file chips | none |

Once decided, a card collapses into a quiet **resolved line**: a check glyph and
"Allowed: …" in secondary text; the same line says Denied, Answered on another
device, or No longer waiting.

**Ask every time** (no Always allow): outside the sandbox, push, opening a pull
request, deleting a chat, anything the Auto reviewer stopped.

## Stopped row

A row between dashed hairlines: a glyph (pause when the user stopped it, an
exclamation mark for a failure), the reason in secondary text ("Stopped by you
after N steps", "Connection lost"), then Retry and Continue (plain small).
Signed out: Sign In… instead.

## Quiet rows

Everything that isn't an answer or a card stays on one line in secondary text:

- **Tools:** glyph, name, target in mono. Running: the running dot. Waiting:
  "Waiting for you". Failed: "Failed" in the destructive color with the output
  below. Denied: "You denied it".
- **Notes:** Context compacted; Caught up on N messages (Show); Started on its
  own; another chat edits the same file; new git hooks appeared; a message from
  a newer version can't be shown.
- **Progress text** of the agent is quieter than its answer.

## Your message

Sending: half-transparent. Waiting for a device: outline only, with "Queued,
delivers when Home server is online".

## Code and pictures

A code block shows its language and a Copy button. A missing picture keeps a
placeholder with its name. While new text arrives above the fold: the **Jump to
latest** glass capsule.
