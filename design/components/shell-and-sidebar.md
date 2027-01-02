# App shell and sidebar

Catalog: sections "App shell and sidebar", "Sidebar in detail", "Chat header" and
"Chat states". Carry-over: #77.

## Window

- Minimum `layout.windowMinWidth` × `layout.windowMinHeight` (720 × 520 pt):
  every page still makes sense there, with the sidebar folded.
- **Folded sidebar.** Below `layout.contentMinWidth` (560 pt) of content
  beside the sidebar, or after a manual collapse, the sidebar becomes one
  floating Liquid Glass bar, `layout.railWidth` (44 pt) wide, inset by
  `space.sm` under the window buttons, with a faint backdrop tint. It is
  a capsule (22 pt) and keeps those corners when it opens. Its buttons and
  rows are inset by `space.sm` on every side and concentric with it (14 pt),
  which makes the icon buttons round. It holds
  New chat, search and Show sidebar (with room for it) on top; Memory, Activity and Settings at
  the bottom. The content starts beside it; the window buttons sit on the
  content.
- **Opening it.** The pointer on the bar opens it at once (no delay): its
  right edge moves out in one motion with `spring.fold`, without
  overshooting, and uncovers the projects and chats beside the icons, which
  never move. Leaving it closes it after a short beat, but not while a name
  is typed in it. New project is the last row of its list.
- **Show sidebar** (also ⌃⌘S) is in the bar only while the window has room
  for the full sidebar; it comes and goes as the window is resized. In a
  narrower window the shortcut opens and closes the bar, and the user's
  choice for a wide one stays.
- **The window's size is the user's.** Nothing pressed inside the app changes
  it.
- **Folding.** Sidebar and bar are one element. Its edges, its corners and
  the content beside it move together with `spring.fold`; only what is
  inside fades. The same when it folds by itself and by hand. Under Reduce
  Motion nothing moves.
- One **backdrop gradient** for the whole app, chosen in Settings > Appearance
  (presets `backdrop.*` or custom colors), shown at `color.backdropOpacity`
  behind the translucent sidebar.
- **Sidebar** (`layout.sidebarWidth`, min `layout.sidebarWidthMin`): the
  platform sidebar material over the backdrop (`surface.sidebarTint` where
  there is no material). **Content** is opaque (`surface.content`).

## Sidebar, top to bottom

1. **Aitvaras** button (the head-cut dragon in ember, the waiting count); see
   `aitvaras-chat.md`. After the first build; until then the waiting count
   sits on the Activity icon.
2. **New chat** (plain button) and a **search** icon button, which opens the
   quick-input capsule (the same one ⌘⇧F opens). It finds chats of every device in
   two groups. **Chats:** the title matches; a press opens the chat. **Messages:**
   how many match, and on a second line the text around the first, which starts
   shortly before the match and marks it; a press opens the chat there.
3. **Projects as boxes.** Each project is a box of its own
   (`surface.sidebarBox`, `space.sm` apart), so the list reads as projects
   and not as one block of text. On top its heading: the project's icon, its
   name in semibold and, next to it, how many chats run or wait (amber when
   one waits for the user). The chats below are indented: their glyphs start
   where the project's name does. Several can be open; a press on the heading
   folds the box.
   **A folded box has one circle** at its icon, where a chat's state dot sits
   and with the same looks and motion ("Chat row"): the most urgent status of
   its chats. The order is needs you, failed, not responding, running,
   finished but not seen; nothing when all are quiet. The core decides it
   (`project_status`), with the text on hover: "1 chat needs you", "2 chats
   are running". An open box has none, since its chats show theirs. The count
   stays beside the name. Archived chats, and chats whose device can't be
   reached, count for neither: what those say may have passed since.
   Each box shows its recent chats, then "Show more".
   **The user's order.** General is always first. The others can be dragged by
   their heading onto another box, whose place they take: a line at that box's
   edge shows where, and Escape or a drop elsewhere changes nothing. Move Up and
   Move Down in the project's menu do the same without dragging. Projects never
   put in order come after the others, by name. The order is the same on every
   device and in every list of projects.
4. **Bottom icon row:** Memory, Activity, spacer, appearance (sun/moon), New
   project, Settings. Settings is a cogwheel (`gear` in `design/glyphs.json`)
   here, in the folded sidebar, in a project's menu and in a new chat's header,
   on every platform. Plain icon buttons with tooltips. Every icon button in the sidebar, the
   header's two included, is `control.heightMd` with the same glyph size. Memory, Activity and
   Settings are toggles: the open one, pressed again, leads back to the chat
   that was open last (a new chat when there is none). The row stays where it
   is on every page, Settings included, whose list of pages takes only the
   projects' place. The chats are the default view. No Devices icon:
   devices are in Settings.
5. **Notice line** when something needs attention outside a chat (an
   update, a device asking to pair): one line with an icon above the icon
   row.

No pinned tiles, search field or attention strip in the sidebar.

## Chat row

`layout.rowHeight` (30 pt), `radius.sm`. Glyph (20 pt frame, 15 pt symbol)
with the small state dot (`icon.badgeSm`) on its corner, the title in primary
text, optional metadata in secondary text (age). Selected: `surface.selection`.

| State | Indicator |
|---|---|
| Running | flowing running gradient in the dot (seamless loop) |
| Not responding | orange dot (`gradient.stuck`) with an ellipsis dot glyph (regular dot size), nothing moves: a running turn without a sign of life, a network or its provider |
| Needs you | amber dot, and the row's amber background: three strong flashes on entry, then a slow drift and breathing, with grain against banding |
| Finished, unseen | static green dot |
| Failed | red dot with an exclamation dot glyph (regular dot size) |
| Stopped | gray dot with a pause dot glyph (regular dot size) |
| Seen | no dot |

Titles keep full contrast in every state, including on the amber row.

**Subchats.** A chat's subchats stand below it in the same box, one step in:
their glyphs start where the parent's title does. They are ordinary rows with
their own status, marks and menu, the oldest first. There is one level.

- The parent has a chevron at the right end of its row, after its marks; it folds
  and opens them. A press on the row itself opens the chat. The choice is kept
  per device, and they start open.
- **Folded,** the parent's dot shows the most urgent status of itself and its
  subchats, in the order of a folded project, and the number of subchats stands
  beside the chevron. The tooltip says whose it is: "Subchat needs you: Check the
  migration". The amber ground of "Needs you" applies too. Open, each row shows
  only its own.
- The status comes from the core, for every app the same.
- Archived subchats are in "Archived (n)" like any chat. A parent whose row is
  hidden there, or on no device in reach, doesn't hide its subchats: they stand
  as normal rows.

**Marks** at the right of a row, 12 pt, secondary, each with a tooltip:

| Mark | Meaning |
|---|---|
| pencil on a line | an unsent draft |
| the device's glyph | runs on another device |
| copy | a copy of another device's chat; the row dims while that device is offline |
| shield with an exclamation mark, in `risk.text` | Full access is on; the tooltip says until when, or "no time limit" |
| lock | only local models may read the chat ("Restricted chats" in `local-models.md`) |
| two arrows | moving |
| terminal | a command the user started still runs (`terminal-panel.md`) |
| cup | keeps this Mac awake until a usage limit resets |

**Inline editing.** Rename and New project turn the row into a text field.
Return keeps the text, Escape drops it. No pop-up.

**Two versions that don't fit.** The notice line names the side that has to
update: "Home server needs an update", or "This Mac needs an update to sync with
Home server" when this one is older. Two that fit, where one sends something the
other can't read, are the same line with less weight: "Update this Mac to see
everything from Home server". The device's page says it too, on a Mac with Update This
Mac….

**Menus.** A chat: New Subchat (not in a subchat), Stop All (while a subchat runs),
Rename, Choose Glyph…, Move to, Allow Cloud Models… (only in a restricted chat),
Don't Start by Itself (not in an archived chat), Archive, Delete… (a dialog asks, [launch-and-notices.md](launch-and-notices.md),
"Before something can't be undone"). A copy: Continue Here, Delete…. A project, from its "…" on hover: New
Chat, Rename, Choose Icon…, Project Settings…, Show in Finder; its + starts a chat, and the cogwheel next to it, on hover too, opens
Project Settings in one click. Archived
chats are the collapsed "Archived (n)" row at the end of their project.

**Don't Start by Itself** has a check mark while it is on. Then no wake-up, no finished
subchat and no message from another chat starts a turn, until the user resumes the chat
or sends it a message (`composer.md`, "Starts by itself"). It is greyed while a turn runs,
because Stop does the same then.

## Chat header

One line: glyph, title, then in secondary text what differs from the usual
(agent, project with a cogwheel for its settings, "on Home server", "continued from …"). A subchat has its parent's
title there as a link, "in Fix flaky sync test". A chat with its own
worktree shows its branch as a neutral chip. **Outside the sandbox** is a chip
in the risk color, shown as long as it applies. A chat of a git project has the
Chat / Changes switch at the right (`changes-and-worktrees.md`).

**A click on the title renames the chat.** Under the pointer the title gets the
hover fill of a plain button and the tooltip "Rename". The click turns it into the
text field of the sidebar ("Inline editing"), with the whole name selected: Return
keeps the text, Escape drops it, and so does a click elsewhere. An empty name or
the same one changes nothing. It is the menu's Rename: the agent doesn't name the
chat any more. A copy, and a chat that moves, can't be renamed. Screen readers
hear a heading that is a button, with "Rename" as its hint. On the phone:
`android.md`, "Chat".

**Local models only** is a neutral chip with a lock, the same words and glyph as
the tag of a sensitive memory, shown while a chat is restricted
(`local-models.md`, "Restricted chats"). It protects the user, so it never has
the risk color. A copy has it too.

- A press on it, or **Allow Cloud Models…** in the chat's menu, opens a dialog:
  "Let cloud models read this chat?", "It contains something from a sensitive
  memory. Cloud models may then get its text. If web access was off only because
  of this, it comes back. The next sensitive memory restricts the chat again.",
  Allow Cloud Models (destructive) and Cancel.
- During a turn and while the chat moves, neither can be used. The chip's tooltip
  says why it is there, and then "You can change this once the turn has ended."
- On a copy the chip can't be pressed: the device that runs the chat decides.

## Chat glyph

A glyph from the fixed set in `design/glyphs.json`: 62 symbols in 14
categories (code; Git and GitHub; writing; planning; research and data;
learning; home and devices; people; money; travel; outdoor; health and food;
media; general). Chats, services and MCP servers share the set and the picker.
Catalog: section "Chat glyphs". No emoji in the interface.

- **Look:** outlined and monochrome in the primary text color, 15 pt in a
  20 pt frame, centered on its drawing. Never a filled variant, so the state
  dot stays the only color on a row. A few symbols are drawn solid by their
  platform (figures, device screens); they stay as the platform draws them.
- **Each platform draws its own symbol:** `sf` (SF Symbols, Apple platforms
  only), `material` (Material Symbols Outlined, Android and the web/desktop
  UI), `web` (the Lucide icon the catalog shows). Nothing is drawn by us.
  Generated: `AitvarasGlyph` (Swift, with `sfSymbol`), the catalog data.
- **Fallback:** `chat` (a plain chat bubble), shown before a glyph is picked
  and for any name outside the set. No agent can pick it, nor `folder`, which
  no chat has: it is a project's.
- **Picking** (`scripts/glyph-pick.mjs`, tested): in its first turn the
  chat's own agent calls `aitvaras_set_title` with a title and one name from
  the list (`pickInstruction`: every name with its use), so title and glyph
  come in one call. If it doesn't, Aitvaras names the chat after the turn
  (`docs/features/chat.md`, "Titles"). For a name outside the set, the words
  of the title decide: `words` in `glyphs.json` lists some for each glyph, in
  English and German. **Once set, a glyph never changes on its own**, even when the
  topic drifts, so a chat stays recognizable. It changes only when the user
  picks another or asks the agent for one.
- **Projects** have a glyph from the same set. Aitvaras picks it: one whose
  words the project's name uses, else the one the agent that names the
  project's next chat picks along with it (no run of its own), else `folder`.
  The user changes it with Choose Icon… or on the project page, and Automatic
  goes back. The user's choice always wins, on every device.
- **Picker:** a glass popover with a search field and the set as a grid grouped
  by category (34 pt cells, selected: selection tint and focus ring). Search
  matches the beginnings of words in the name, use and category ("hike" finds
  hiking, "git" the Git category).
- **Checks:** `make design` fails on a duplicate or malformed name, an unknown
  category, a missing mapping, a missing Lucide icon or a fallback outside the
  set; on macOS it also checks every SF Symbol exists. Material names were
  checked against Google's Material Symbols metadata when the set was made;
  re-check when adding one.
- **Adding a glyph:** only when a real topic has no fitting one. Check it at
  sidebar size on Retina and at 1× before adding (busy symbols turn to noise).

## Appearance switch

The sun/moon button and ⇧⌘L (View > Switch Appearance) flip light and dark at
once; Settings > Appearance has Match system / Light / Dark.
