# Composer

One Liquid Glass panel over the transcript. Catalog: section "Composer".
Carry-over: #35.

## Anatomy

- **Glass panel** (`radius.lg`): light tint over a strong blur, a rim light on
  the top edge, a shade on the bottom edge, a gloss that fades down, a soft
  shadow. No border line; focus shows only as the caret (no colored ring).
- **Grip** (36 × 4 pt capsule) at the top center for manual resizing.
- **Editor** in the chat text size (`chat.size`, ⌘+ / ⌘−).
- **Controls row**, directly on the glass (no inner bar), left to right:
  attach (plain icon button) · agent chip (agent mark, "Agent · model ·
  effort", picker chevron) · access chip ("Ask first" neutral, "Full access" in
  the risk color with a shield-alert glyph) · spacer · context pill · usage
  capsule · Send (36 pt Dusk capsule) or Stop (36 pt secondary) while running.
- **Width:** at most `chatRatio.composerWidth` em of the chat text (about
  700 pt at 13 pt), centered under the 800 pt prose column.

## Usage capsule

One capsule, two segments: the 5-hour window and the weekly window, each with
its gauge gradient (low, elevated, high) under one gloss, divided by a straight
full-height line (no rounded inner corners). In each segment the window name is
small and medium weight ("5h", "W"), the number is bold with tabular digits.
The weekly segment carries the chevron that opens usage details.

The **context pill** (44 pt) fills from the left with the share of the context
window used. The **mini capsule** (52 × 28 pt, the chip height) shows both in
one: the two windows on top, the context fill below.

## When the row runs out of room

Nothing in the row shrinks; only the spacer gives way. When the row doesn't fit,
it steps down to the first layout that fits (measure and choose, not fixed
breakpoints; SwiftUI `ViewThatFits`, a measuring row on Android):

1. the context pill and the usage capsule fold into the mini capsule;
2. the agent and access chips drop their labels (icon only, with a tooltip).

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

## States

Empty (Send disabled), typing, running (Stop replaces Send), narrow (folded per
above). Text is in the contrast check on the glass over blurred text, and the
risk chip on the glass.

## Platform differences

- **Mac:** real Liquid Glass material where the OS offers it, otherwise the
  tinted blur above.
- **Android:** a solid `surface.glass`-tinted surface where blur isn't
  available; the rim light and shadow stay.
