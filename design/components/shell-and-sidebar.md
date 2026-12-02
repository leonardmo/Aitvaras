# App shell and sidebar

Catalog: sections "App shell and sidebar" and "Chat states". Carry-over: #77.

## Window

- Minimum `layout.windowMinWidth` × `layout.windowMinHeight` (800 × 500 pt).
- One **backdrop gradient** for the whole app, chosen in Settings > Appearance
  (presets `backdrop.*` or custom colors), shown at `color.backdropOpacity`
  behind the translucent sidebar. The settings window uses the same backdrop.
- **Sidebar** (`layout.sidebarWidth`, min `layout.sidebarWidthMin`): the
  platform sidebar material over the backdrop (`surface.sidebarTint` where
  there is no material). **Content** is opaque (`surface.content`).

## Sidebar, top to bottom

1. **Aitvaras** button (the head-cut dragon in ember, the waiting count); see
   `aitvaras-chat.md`.
2. **New chat** (plain button).
3. **Projects as folders.** Several can be open; a collapsed folder shows the
   loudest state inside it (needs you > failed > running > finished). Each
   folder shows its recent chats, then "Show more".
4. **Bottom icon row:** Memory, Activity, spacer, appearance (sun/moon), New
   project, Settings. Plain icon buttons with tooltips.

No pinned tiles, search field or attention strip in the sidebar.

## Chat row

`layout.rowHeight` (30 pt), `radius.sm`. Glyph (20 pt frame, 15 pt symbol)
with the small state dot (`icon.badgeSm`) on its corner, the title in primary
text, optional metadata in secondary text (age). Selected: `surface.selection`.

| State | Indicator |
|---|---|
| Running | flowing running gradient in the dot (seamless loop) |
| Needs you | amber dot, and the row's amber background: three strong flashes on entry, then a slow drift and breathing, with grain against banding |
| Finished, unseen | static green dot |
| Failed | red dot with an exclamation dot glyph (regular dot size) |
| Stopped | gray dot with a pause dot glyph (regular dot size) |
| Seen | no dot |

Titles keep full contrast in every state, including on the amber row.

## Chat glyph

A monochrome symbol from a fixed set of about 60 symbols (bug, document,
calendar, branch, chart, terminal, …), each mapped to an SF Symbol on Apple
platforms and a Material Symbol on Android. The agent proposes one from the
chat's content; the user can change it. No emoji in the interface.

## Appearance switch

The sun/moon button and ⇧⌘L (View > Switch Appearance) flip light and dark at
once; Settings > Appearance has Match system / Light / Dark.
