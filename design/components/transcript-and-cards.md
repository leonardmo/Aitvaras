# Transcript, messages and cards

Catalog: sections "Message and prose column" and "Approval, plan, question,
proposal, memory and result cards".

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
| Approval | what runs (a mono detail block) | Always for this project (plain), Deny (secondary), Approve (primary) |
| Plan | the steps as a pending step list, in full-contrast text | Revise (secondary), Start (primary) |
| Question | the question; options as selectable rows (selected: selection tint and a 1.5 pt focus ring) | Answer (primary) |
| Proposal | what changes, as old → new pairs; for an MCP server, its name, command and the proposed icon with alternatives | Decline (secondary), Apply / Add server (primary) |
| Memory | the fact, where it came from and when; "Only local models" when it's sensitive | Forget (plain), Edit (secondary) |
| Result | what changed in one or two sentences, file chips | none |

Once decided, a card collapses into a quiet **resolved line**: a check glyph and
"Approved: …" in secondary text.

## Stopped row

When the user stops a run: a row between dashed hairlines, the pause glyph,
"Stopped by you after N steps" in secondary text, and Continue (plain small) on
the right.
