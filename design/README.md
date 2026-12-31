# Design system

Source of truth for how Aitvaras looks and moves (D23, D24;
`docs/features/design-system.md`). Start with `PRINCIPLES.md`.

| Path | What |
|---|---|
| `tokens/` | W3C design tokens; `make tokens` regenerates `generated/` (CSS, SwiftUI, catalog data) |
| `motion/` | springs and choreography, the motion spec |
| `components/` | one spec per component |
| `glyphs.json` | the fixed glyph set for chats, services and MCP servers, with each platform's symbol name |
| `catalog/` | the web catalog (`make catalog`, http://127.0.0.1:4600/catalog/), starting with a list of every screen (`?section=<id>` shows one section alone), with live token controls that save back, and the reference screenshots in `references/` (`node scripts/references.mjs` renders them and reads their text back through the privacy check) |
| `samples.json` | the sample states every app draws; `make samples`, then http://127.0.0.1:4600/catalog/side-by-side.html shows the apps and the catalog next to each other |
| `turns.json` | what a chat shows for a turn: the order of rows and panels, the count on waiting cards, what a message the user didn't type says, what a turn that doesn't get on says, the lines of a summary, and what a waiting message says and offers. Every app's tests run these cases |
| `scripts/`, `test/` | generator, contrast and pixel checks, composer sizing rule and its tests |

`make design` (part of `make check`, and the CI "Design system" job) fails when
generated code drifts from the tokens, a contrast pair fails, a choreography
breaks its motion class, or a test fails.
