# Design system

Decisions: D23, D24.

## Sources (in `design/`)

| Piece | Format | Generates / used by |
|---|---|---|
| Tokens | W3C design-tokens JSON: color (light/dark), type, spacing, radii, elevation, materials, motion | Style Dictionary → SwiftUI, Compose, CSS |
| Choreography | `motion/choreography.json`: what moves, how and in which order | SwiftUI, Compose (`AitvarasMotion`), the catalog |
| Component specs | one short Markdown file per component: anatomy, states, tokens used, platform differences | humans and agents building any app |
| Catalog | web page: every component in every state, light and dark, with live token controls that save back to the tokens file | the user's single place to look and adjust |
| Reference screenshots | PNG per component state, rendered from the catalog | comparing with an app by eye |

**Rules:**
- **Apps never hard-code** a color, size, radius or duration. They use
  generated tokens. `make design` and CI count the hard-coded values left in
  each app per file (`design/scripts/hardcoded.mjs`) and fail when a file
  gains one; after removing some, lower the baselines
  (`design/hardcoded-baseline*.json`) with
  `node scripts/hardcoded.mjs --update`.
- **A new component starts as a spec.** Then the catalog, then the apps.
- **Platform differences are written into the spec once**, for example:
  translucent material on Mac; solid surface on Android unless blur is
  available. Nobody re-decides them per app. Each has a token with a name and
  a reason; the phone's are in `design/components/android.md`, "Different from
  the Mac on purpose".
- **Figma is optional**, for sketching new screens. If used, its variables
  sync with the tokens file, which stays the source of truth.

## Checks

- **No ignored core state.** `design/scripts/core-state.mjs` (`make design`, CI)
  compares which fields of the core's view models each app reads. One that an
  app shows and another never reads fails, unless
  `design/core-state-baseline.json` names its issue or the reason it doesn't
  apply. An entry goes away with its gap
  (`node scripts/core-state.mjs --update`). It reads source text, so it is
  quiet rather than complete; the top of the script lists what it can't see.
- **Gallery.** Each app has a gallery screen rendering every component state
  from the specs. A component is added when its first screen is built.
- **Snapshot tests** compare the gallery against the app's own checked-in
  screenshots, so they catch unintended changes. A change that should be
  visible updates those screenshots in the same PR.
- **Approved by eye.** A PR that changes what an app looks like shows its
  screenshots next to the catalog's, and the maintainer approves them.
  Nothing compares an app with the catalog automatically: a browser and a
  native app never draw the same pixels.
- **Every platform.** A PR that changes one app's UI, a component spec or the
  catalog changes the other apps and the spec too, or its description names the
  spec's section that gives the reason (different on purpose). An issue for
  later is not enough. A PR that changes the product's code says what was built
  and tested on Mac, Android and the server (`AGENTS.md`, "One design, every
  app"; `scripts/check-both-apps.py`). It sees which files change, not whether the
  apps end up the same; that is for the review.
- **Side by side.** Both apps draw the states named in `design/samples.json`,
  light and dark, with the same contents. `make samples` writes the pictures
  to `design/.samples/` (not checked in); with `make catalog` running,
  `/catalog/side-by-side.html` shows Mac, Android and the catalog next to each
  other. A PR that changes one of these parts looks at them. A state one app
  doesn't draw fails that app's tests; how it looks is for the eye only.
- **The same transcript.** `design/turns.json` has what a chat shows: which
  rows and panels in which order, "1 of 3" on the cards that wait, which
  proposals still wait, and what a turn's summary says. Each app's tests run every case (`SharedTurnsTest.kt`,
  `SharedTurnsTests.swift`), so an app that shows something else fails.
- **Generated code drift.** Generated token code is checked in, and CI fails
  if regenerating it changes anything.

## First components

App shell and sidebar (projects, chats, state icons), composer, message,
activity panel with step list and inline terminal, approval/plan/question
card, proposal card, memory card, stopped row, result card, empty states,
settings page layout, device and service rows. Every other screen of the first
build is in the catalog's "Every screen" list.

## Direction (settled in #106)

The rules from the first design session are in `design/PRINCIPLES.md`; the
motion spec is `design/motion/README.md`; each component has a spec in
`design/components/`. In short:

- A translucent sidebar over one app-wide backdrop gradient (presets or custom
  colors); an opaque transcript; glass for floating surfaces and cards.
- Dusk (blue to violet) is the accent for the primary action, focus, selection
  and links; Ember (amber to red) is brand only; state colors mean one thing
  each.
- Radii 8 and 16 plus capsules; four button kinds.
- A chat is recognized by a monochrome glyph with a state dot; no emoji.
- An 800 pt prose column at 13 pt, sized in em so ⌘+ scales it.
- Two motion speeds: snappy for what the user clicked, calm for the agent's
  work. Motion is defined once as springs and choreography data.
- The reference screenshots are rendered from the catalog
  (`design/scripts/references.mjs`) into `design/catalog/references/`; their
  text is read back with macOS text recognition and must pass the privacy
  check.
