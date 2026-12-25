# Design principles

Rules for building any new element so it fits the rest of the app without
another review round. Each rule says what the catalog or the build checks; the
rest is for review. Details live in the tokens, `motion/README.md` and the specs
in `components/`.

## Look

- **Native, quiet, crisp.** Chat names and labels use the primary text color;
  secondary text is for metadata only. No transforms or opacity on text at rest.
- **Surfaces.** The transcript is opaque. Floating and card surfaces are glass:
  a light tint, a rim light on the top edge, a shade on the bottom edge, a gloss
  that fades down, a soft shadow. No border lines around cards; no colored focus
  border on large surfaces (the composer shows focus by its caret).
- **Radii.** `radius.sm` (8) for controls and rows, `radius.lg` (16) for cards,
  panels and the composer, capsules for chips, pills and dots. Anything smaller
  is derived (inline code uses half of sm); nested shapes are concentric. Phones
  have rounder tokens of their own (`components/android.md`).
- **Dark mode** separates layers clearly: content, cards and sidebars must be
  told apart at a glance.

## Color

- **Dusk** is the accent for the primary action (Send, Approve, Start, the one
  primary button on a surface), focus, selection and links. It does not mark
  "clickable" in general: chips, pickers, pills and plain buttons are neutral.
- **Ember** is brand and warmth only (the dragon, empty states, recording),
  never a control's color.
- **State colors mean one thing each:** running (the flowing gradient), needs
  you (amber), finished (green), failed (red), stopped (gray). Never reuse them
  for anything else, including brand or provider colors.
- **Risk** (full access and other risky grants) has its own color.
- **Gradients only within the budget:** backdrop, primary buttons, state dots
  and rows, the tile of a card that waits or reports, gauges, brand marks, the agent and working washes, empty states.
  Never on text, glyphs in lists, borders, bubbles or headers.
- **Contrast is checked for every new pair**, over everything beneath it:
  translucent layers, the brightest frame of an animation, every stop of a
  gradient behind text. *Checked by `scripts/contrast.mjs`; add the pair when
  you add the element.*

## Glyphs and pixels

- **Centered on what it draws.** A glyph inside a shape (dot, mark, bubble,
  round or square button, tile) is centered on its drawing, not its design box.
  *Checked in the catalog.*
- **Dots draw their own glyph.** Glyphs inside state dots and step marks are
  dot glyphs, drawn in the dot's own box; never a general icon scaled down. A dot
  that carries a glyph uses the regular size.
- **Whole pixels at rest.** Every small shape and every text-sized control sits
  on whole device pixels once motion stops: line heights and spacing round,
  text-sized controls round their width. *Checked in the catalog.*
- **Labels are centered on their capitals** in chips, pills and buttons.
- **Marks always have their name next to them.** Agents and services get a
  neutral mark that says where they run (cloud, this device, server), with a
  user-settable color and icon. Aitvaras never ships third-party logos. No emoji
  in the interface.

## Layout

- **Controls never shrink or squeeze.** When a row runs out of room, it steps
  down to a compact form that fits (the usage capsule folds into the mini
  capsule, then chips drop their labels). Pick the first layout that fits, not
  fixed breakpoints. The one exception is a name that may be long, such as a
  device's or a model's: it is shortened first, down to a width that still
  tells it apart, and the tooltip has it in full.
- **Nothing jitters.** Text that changes while visible (timers, a narration
  sentence in a pill) gets fixed-width slots; numbers use tabular digits.
- **Streaming regions keep a fixed size** while they stream (the activity panel
  during a run); new content slides in by transform instead of reflowing.
- **Things that need you come to you:** approvals and questions are cards with
  the quiet needs-you tint and also appear in Waiting for you.
- **Tooltips are short.** One line of a few words, fragments are fine
  ("Has a session, 12 new"), in the system tooltip's text size. A tooltip
  never carries the only way to learn something essential.
- **No divider lines on the page.** A gray line on a white or black page
  looks plain. Space, a card or a fade separates instead: what scrolls under
  a header fades out. Lines stay where rows sit close together inside one
  surface: the sidebar, a card's rows, menus and tables.
- **Structure comes from the interface, not from punctuation.** No "·"
  separators: a second piece of information is a chip's detail, a hint line,
  a column or a tag. Show what the user needs at that moment and leave out
  the rest; short labels beat sentences.

## Motion

- **Two speeds.** *Interface* motion answers a click and never makes the user
  wait: `spring.snappy` and fades of 120 to 200 ms. *Agent* motion is what the
  user watches while the agent works: slower, up to `spring.calm`, satisfying
  and easy to follow. If a click started it, it's interface motion. *Checked by
  the build: every choreography entry declares its class.*
- **Toggles react on press**, not on release; a whole header or row can be the
  toggle. Controls inside it keep their own action. Enter or Space toggles from
  the keyboard; `aria-expanded` stays in step.
- **One movement, one animation.** A shape that changes width and height does
  both from the same animation, so its corner moves in one straight diagonal.
- **Outline, never scale.** Shapes change their outline and corner radius;
  they are never scaled unevenly, so nothing turns into an oval. A box that
  shrinks into a circle ends as a square whose radius is half its side.
- **Nothing pops.** Shadows, colors and content fade with the shape they belong
  to. Two texts in one slot never overlap: the old one leaves before the new one
  arrives. There's never a blank moment: something already sits beneath.
- **Loops are seamless.** A looping gradient starts and ends on the same color
  and moves by exactly one repeat; soft gradients get a faint grain against
  banding.
- **Full frame rate.** Moving things use transform and opacity; layout isn't
  animated while content streams.
- **Reduce Motion** turns movement instant but keeps fades; one setting brings
  all animation back.
- **Everything is defined once**, as tokens and `motion/choreography.json`,
  and each platform implements it from there.

## Process

- New components get a catalog entry and a spec in `components/` before they
  are built in an app; the catalog checks must stay clean in light, dark and
  side by side.
- New colors, sizes and timings are tokens first (`make tokens`), never literal
  values in a component.
