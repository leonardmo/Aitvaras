# Settings, device and service rows, empty states

Catalog: sections "Settings page layout" and "Empty states".

## Settings window

- Its own window (⌘,), `layout.settingsWidth` for the page body.
- **Sidebar** with the same translucent material over the same app backdrop
  as the main window; rows at `layout.rowHeight` with a glyph and label;
  selected: `surface.selection`.
- **Page:** a title (`text.title2`), then groups. A group title in secondary
  footnote text, then a glass group (`surface.card`, `radius.lg`, rim light,
  hairline) with rows at least 44 pt high, divided by `line.separator`.
- **A row:** label in primary text, an optional hint in secondary footnote
  text below it, the control on the right.
- Every setting has one home; menus stay flat.

## Device and service rows

- **Device row:** the device glyph with the regular state dot (`icon.badge`):
  finished (green) = connected, running = busy, stopped (gray) = offline. Name,
  then a status hint ("Running 2 chats", "Offline since yesterday"), an action
  on the right when there is one (Remove, plain small).
- **Service row:** the service's icon in a 28 pt neutral circle (chosen when the
  service was added; see `agent-identity.md`), name, kind ("MCP server · read
  only", "Built in"), Change icon (plain small).

## Empty states

Centered: the dragon mark at 64 pt in the ember gradient (the master artwork;
grayscale and faded where nothing is wrong but nothing exists yet, for example
Memory), a title (`text.title3`), one sentence in secondary text (at most 320
pt wide), and at most one primary action. Ember artwork is allowed here; nowhere
else in content.
