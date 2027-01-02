# Settings, device and service rows, empty states

Catalog: sections "Settings" and "Empty states".

## Settings

- In the main window (⌘,), never a window of its own; `layout.settingsWidth`
  for the page body.
- **One sidebar.** While Settings is open, its pages take the place of the
  chats in the app's sidebar: Back (to what was open before), search, then the
  pages, as rows at `layout.rowHeight` with a glyph and label; selected:
  `surface.selection`. Folded, the floating bar opens with the same list. The
  chats' folders and scroll position stay as they were.
- **Page:** a title (`text.title2`), then groups. A group title in secondary
  footnote text, then a glass group (`surface.card`, `radius.lg`, rim light,
  hairline) with rows at least 44 pt high, divided by `line.separator`.
- **A row:** label in primary text, an optional hint in secondary footnote
  text below it, the control on the right.

### Pages

The sidebar says where a setting applies. A search field is on top; a result
jumps to its setting.

- **All devices:** Chats, Dictation, MCP servers (`mcp-servers.md`), Permissions (what was
  allowed for good, per project, each with Remove). A command allowed for chats
  on Pi is a row with the command in mono, exactly as it is stored, and "For
  chats on Pi, in" its folder as the hint. While there is one, the page says
  "An allowed command can still do anything the sandbox allows: the agent can
  change the files it runs." **Allow Command…** adds one: a popup (on
  the phone a sheet) with the project, the device whose folder it is for, and the
  command. The devices are those that can be reached, run chats and have a folder
  for the project; with only one, it is a line of text. If
  the device shown goes out of reach, no other takes its place: the popup asks
  for one ("Choose a device"), and Allow is greyed until then. With none, it says "No
  device that can be reached has a folder for this project." An older version is
  left out. A refused command says why there, and what was typed stays.
  Chats ends with **Explain commands** (transcript-and-cards.md, "Cards"): one menu
  per agent, which holds on, off and the model, so there is no switch beside it: "Off",
  then "Small model" (for local models "The chat's own model", so none is loaded for
  it), then the models the agent has here. A model picked on another device that this
  one doesn't list shows by its id. Local models start off.
- **All devices, Dictation** has one group, **Words**, with one setting, "Your
  words": "Names and terms. What sounds like one is always written like this." The
  words are a list, each with **Remove** (a ✕ on the Mac, which shows on hover and
  with the keyboard), and a field below it, "Add a word", that Return adds. A word is
  2 to 60 characters, a list has at most 200; the field says why it refuses one: "This
  word is there already.", "At most 200 words." Empty, only the field shows. The
  project's page has the same in its group **Dictation**, "Words for dictation":
  "For this project, on top of your words for all projects." They add up, so it
  shows no "Default".
- **This device** has the group **Dictation** with one row, the speech model:
  "Parakeet v3" with "669 MB, by NVIDIA (CC BY 4.0). Speech becomes text on this
  device only." as the hint, and at its end **Licenses…** (the model's and the
  engine's, as Pi's) and Download, Pause, Resume or **Remove**; while it loads, the hint is how far it is. On the
  phone the buttons stand below the words, and **Licenses…** is the last. Remove asks nothing: it can be
  downloaded again. Another device's page has no such group.
- **Devices:** This Mac with Appearance as its own line below it, one page per
  paired device, Add device (`devices-and-sign-in.md`).

### Rules for every setting

Read these before adding a setting. Tests check rules 1, 3 and 8.

1. **One place per setting.** Anything else only links there.
2. **Two levels at most:** the sidebar, then one scrolling page. Opening one
   item of a list (an MCP server) is the only step deeper.
3. **At most about 10 settings on a page,** in small groups with headings.
4. **No Save button.** Changes apply at once.
5. **A popup only** to add something or to confirm what can't be undone.
6. **The current value is always visible,** and a greyed-out control says
   why.
7. **What is used often** belongs where it's used, not in Settings.
8. **Search finds every setting** and jumps to it. A project's setting opens
   General's page, which shows them all; the setup command opens a project with a
   repository, which the hit names, and isn't found while there is none.
   Groups the apps fill themselves (Agents, Agent versions, Model servers, Web
   search, Dictation) are found by their heading and open their page. Agents
   don't run on a phone, so there those open the page of the first device it may
   use, which the hit names, and aren't found while there is none; Dictation is
   on the phone's own page.

And before adding one at all: pick a good default first. It becomes a
setting only if people really want different things.

The rules follow these guidelines, which help with questions the rules
don't answer. On a Mac, Apple's wins; on Android, Google's.

- Apple: [Settings](https://developer.apple.com/design/human-interface-guidelines/settings)
- Google: [Android settings](https://source.android.com/docs/core/settings/settings-guidelines),
  [Settings pattern](https://developer.android.com/design/ui/mobile/guides/patterns/settings)
- Microsoft: [App settings](https://learn.microsoft.com/en-us/windows/apps/design/app-settings/guidelines-for-app-settings)

## Device and service rows

- **Device row:** the device glyph with the regular state dot (`icon.badge`):
  finished (green) = connected, running = busy, stopped (gray) = offline. Name,
  then a status hint: "Running 2 chats", else how it is reached ("Online",
  "Offline", "Syncs through Home server"). Since when it is offline isn't said,
  because no device keeps that. An action
  on the right when there is one (Remove, plain small).
- **Service row:** the service's icon in a 28 pt neutral circle (chosen when the
  service was added; see `agent-identity.md`), name, kind ("MCP server, read
  only", "Built in"), Change icon (plain small).

## Empty states

Centered: the dragon mark at 64 pt in the ember gradient (the master artwork;
grayscale and faded where nothing is wrong but nothing exists yet, for example
Memory), a title (`text.title3`), one sentence in secondary text (at most 320
pt wide), and at most one primary action. Ember artwork is allowed here; nowhere
else in content.
