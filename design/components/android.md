# Android

How the app looks and moves on a phone. Everything not mentioned here follows
the component's own spec; colors, sizes and motion come from the same tokens
(`generated/kotlin`). The first Android app shows what the first build shows
on the Mac. Agents run on the user's Mac or server until the spike on
on-device agents (#110) is decided.

The screens are in the design catalog: `make catalog`, then **Android** at the
top. The first one is a working model of the app.

## Different from the Mac on purpose

The full list of what looks different for the same part, each with its token
and its reason. A difference that isn't here is a mistake.

| Part | Mac | Phone | Why |
|---|---|---|---|
| Buttons, choices, command boxes and other wells | `radius.sm` (8) | `radius.smTouch` (14) | A button is 48 dp high there, not 28 pt. The same corner on a taller shape looks sharp. |
| The large buttons for pairing: Scan Code, Paste Link, Pair, Show Code…, Stop Waiting and the ones beside them | regular buttons | a capsule 56 dp high | Pairing shows one step at a time with little else on the page. |
| Unpair… and Delete Project…, alone on a page's backdrop | a menu's entry, a regular button | as wide as the groups, `radius.lgTouch` on glass | Red text is too weak on the bare backdrop, so the button looks like one more group. |
| Small buttons in a row | `radius.sm` | capsule (`radius.full`) | They are the only small shape in a row of large ones; round, they read as a button without a border. |
| Rows that can be pressed (chats, projects, menus) and segmented controls | `radius.sm` | `radius.lg` (16) | They are 48 to 56 dp high, not 30 pt. |
| The working pill | a capsule | `radius.lgTouch` (20) | Its last sentence may take several lines, which a capsule can't hold. |
| Cards, message bubbles, groups in Settings | `radius.lg` (16) | `radius.lgTouch` (20) | They stand 12 to 20 dp from a screen that has round corners itself. |
| The icon tile of a card | `radius.sm`, 36 pt | `radius.tileTouch` (12), 40 dp | It goes with the card's rounder corner. |
| Popovers and menus | `radius.lg` | a sheet: `radius.sheetTouch` (36); a dialog: `radius.dialogTouch` (28) | The sheet is 8 dp from the edges, so its corners follow the screen's. The dialog has Android's own corner. |
| Plain buttons | primary text, a fill on hover | `text.link` | There is no hover that could show that a word can be pressed. |
| Button labels | `fontWeight.medium` | `fontWeight.semibold` | At arm's length and in sunlight, and a plain button has nothing but its label. |
| State dots | `icon.badge` (9), chat glyphs `icon.badgeSm` (7) | `icon.badgeTouch` (11), chat glyphs too | A phone is glanced at. One size, because its rows have the room. |
| Marks in the step list | `icon.stepMark` (12) | `icon.stepMarkTouch` (16) | The rows' text is larger, and the check has to stay readable. |
| Text | `text.*`, `chat.size` | `textTouch.*`, `chat.sizeTouch`, in sp | Read from the hand, and it grows with the system's font size. |
| Rows and controls | `layout.rowHeight`, `control.height.*` | `layout.rowHeightTouch`, `control.touch` | A finger needs 48 dp. |
| A failed start | a small window with Quit and Try Again | a page with Try Again | An app is left with Home or Back on a phone; no app there has a Quit button. |
| The terminal of a suggested command | a column beside the chat | a page over it ("Terminal") | Beside the chat there is no room. |
| The error bar | glass at the bottom of the window | the same glass above the dock; over a sheet, and inside a dialog or at the top of the terminal while one is open | The bottom of the screen belongs to the dock and the keyboard, and a sheet, a dialog or the terminal would cover the bar. |

- **State dots of another size:** only the one on the large tile that heads a
  device's page, `icon.badgeLargeTouch` (16). The running mark in the step list
  is a step mark, and a count is a badge with a number, not a dot.
- **The same as on the Mac:** code blocks and the open activity panel keep
  `radius.lg`, what is inside the panel keeps `radius.sm`, and nested shapes are concentric: a file in the composer, the
  chosen segment, the choices in the Attach sheet.
- What only a phone has (dock, start page, sheets) is described below.

## Shape

- **The Mac's window, folded onto one screen.** The sidebar is the back layer:
  the backdrop gradient over the whole screen, under `surface.sidebarTint`.
  A chat is an opaque sheet (`surface.content`) that slides over it. Swiping it
  to the right, or Android's predictive back, shows the list again underneath
  ("Gestures").
- **The dock** floats at the bottom, as the Mac's folded sidebar does: a glass
  capsule, 60 dp high, 12 dp from the edges, with four places (**Chats**,
  **Memory**, **Activity**, **Settings**, a cogwheel) as icons without labels. A long press
  shows the name, TalkBack reads it, and each place says it in its title. The
  waiting count sits on Activity. There is no line or bar behind the dock;
  content fades out beneath.
- **The Aitvaras button** is the round Dusk button beside it, with the head
  cut of the dragon mark (the one cut to a circle, 34 dp). It is
  the button's own gradient, nearly white: `text.onAccent` from 100% at the mane
  to 60% at the snout, along the same diagonal. Send's arrow stays plain white.
  The button opens the start page (below) from every place.
- **One piece of glass.** When a chat opens, the capsule gets wider and becomes
  the composer, and the Aitvaras button becomes Send inside it (`phone.openChat`). For
  search it becomes the field (`phone.search`). It keeps its corners; Send is
  6 dp inside them, so both circles share a center.
- **The app opens** on Chats. The Aitvaras button is one tap away there.
- **Surfaces.** Memory, Activity, Settings, project and device pages lie on the
  same backdrop, their rows on glass groups. Link and red text is never on the
  bare backdrop, where it is too weak; it gets glass too. Only the dock, the composer and the
  round header buttons blur what is behind them. Where Android can't blur
  (battery saver), glass is `surface.card` in the same shape.
- **Backdrop:** each device has its own, chosen in Settings.
- **Edge to edge:** content runs under the system bars and fades there; nothing
  that can be pressed sits under them. The composer rides on the keyboard.
- **Touch targets** are at least `control.touch` (48 dp) high, also where the
  visible shape is smaller.
- **No hover.** What a tooltip says on the Mac is reachable by touch: as a
  second line in a sheet, or by a long press.
- **Text** uses `textTouch.*` and `chat.sizeTouch`, and follows the system's font size. Rows grow with it; nothing is cut
  off at 200%.
- **App icon:** the Mac's, on every phone: the same crop of the head, in ember on
  night. It has no monochrome layer, so Android doesn't recolor it in the
  phone's theme.
- **Animations** follow Android's own setting, which takes out all of them.
  **Always play animations** (This phone) plays them anyway, as the Mac's
  setting for Reduce Motion does.
- **System icons** are Material Symbols Outlined, the same family as the chat
  glyphs.

## Gestures

Every gesture the app has. A swipe that leads somewhere is only a faster way: a
visible button or menu entry does the same, for screen readers too. What a long
press opens, TalkBack offers as an action. A swipe never deletes, approves,
answers or sends anything.

| Gesture | Where | What it does | The same without it |
|---|---|---|---|
| Swipe right | anywhere in a chat | goes back to what the chat was opened from: all projects, or the project's page, the search | the round back button in the header |
| Android's back gesture | from the screen's edge, everywhere | the last step back; in a chat the page follows it (predictive back) | the back button, Close |
| Swipe up and down | lists, chats | scrolls | |
| Swipe sideways | code, tables and other wide content; the row of tool calls in the activity panel; the projects on the start page | scrolls it | |
| Swipe down | a sheet | closes it | a tap outside, Back |
| Long press | a chat, a project | opens its menu | a chat's: a tap on the name in its header; a project's: TalkBack's action |
| Long press, then drag | a project's name | puts the project in another place | the entries for it in the project's menu |
| Long press | text | selects it, as everywhere on Android | |
| Long press | a place in the dock | shows its name | the title of the place |

**Swiping right in a chat** drives `phone.openChat` with the finger, exactly as
Android's back gesture does: the sheet follows, and the composer turns back into
the bar on the way.

- It goes back when it is let go beyond a third of the screen's width, or with
  a flick to the right: fast enough to cross the screen within a second. Let go
  earlier, or with a flick back to the left, the chat slides back into place and
  nothing has happened.
- What was typed stays, as with the back button.
- With animations off it still follows the finger, and jumps to its end when let
  go.

**When two gestures overlap,** the place where the finger comes down decides,
and it stays decided until the finger is lifted:

1. In the zone at the screen's edge that Android keeps for its back gesture, only
   that one counts. With the three-button navigation there is no such zone.
2. On something that scrolls sideways, the swipe scrolls it, also when it is
   already at its start. Code or a table that fits the screen has nothing to
   scroll, so there the swipe goes back.
3. In a text field and anywhere on the dock, there is no swipe back: a finger
   there places the cursor, selects or presses.
4. A finger that rests as long as a long press selects text or opens a menu; a
   drag after it belongs to that.
5. Up or down wins over sideways: the swipe back starts only once the finger has
   gone twice as far to the right as scrolling needs, without having gone far
   enough up or down to scroll.
6. A swipe that starts on a button or a link goes back and doesn't press it.

Not on the Mac: its sidebar stands beside the chat, so there is nothing to go
back to.

## Start page (the Aitvaras button)

The one entry for everything the user wants done.

- **One field with a destination.** Above the composer is a row of chips: first
  **Aitvaras** (the general chat, picked by default), then the projects, last
  used first. What the user sends goes where the picked chip says.
- **On Aitvaras:** the ember dragon, "What's on your mind?", two questions to
  press ("What needs me?", "What's running?"), **Continue** with the last
  question, and tiles for **New project**, later **Meeting** and **Talk**. A
  tile appears when its feature exists, never before.
- **On a project:** "What should happen in ‹project›?" and a new chat's options
  as on the Mac: Device, Model, Permissions, and Own worktree in a git project.
  They start with the last choices there. A project's "+" opens this directly.
- **It also finds things.** While the user types on Aitvaras, projects, chats,
  devices, places and actions whose words start with the text show above the
  chips, at most four, then "Search messages for …". A press goes there; Send
  always sends the text. A sentence matches nothing, so the page stays calm.
  The search runs on the phone; nothing is sent to an agent before Send.
- **The counts** at the top right (waiting, new) open their lists as sheets.
- **Until the Aitvaras chat exists** (M1.1), the page has no Aitvaras chip, no
  questions and no counts, and starts on the project used last. The field finds
  things there too.
- **From anywhere (later, #200):** the same field as one glass line over any
  app, from Android's assistant gesture or a quick settings tile.

## Aitvaras, the general chat

- The chat of `aitvaras-chat.md`, the same one as on the Mac. It is the first
  row in Chats, on glass, with the ember mark, its last question and the
  waiting count.
- **Header:** back, the ember mark, "Aitvaras", "All projects", and the two
  counts. Their lists are sheets instead of popovers.
- It has no permissions chip: Aitvaras reads and proposes, and a delegated chat
  gets its permissions on its card.
- A message for a device that is away stays on the phone as an outlined bubble
  with "Queued, delivers when ‹device› is online".

## Chats

- **Top:** "Chats", large, then search. The Aitvaras row comes first. Search covers chats and
  messages, like the Mac's quick-input capsule.
- **Projects as boxes,** as in the sidebar (`shell-and-sidebar.md`): each on
  its own `surface.sidebarBox`, `space.sm` apart, so names and gray lines stay
  easy to read over the backdrop. The heading has the project's icon, its name,
  how many chats run or wait (amber when one waits), "+", and the chevron at the
  end. Several can be open; a closed one has the circle of a folded box at its
  icon, and TalkBack reads its text ("1 chat needs you"). The chats' glyphs start where the project's name does; then "Show more".
  Copies don't count: what they say may have passed since. **New project** and
  the notice line are on the same ground.
  **Archived (n)** is the last row of a box, as in the sidebar, and opens in place.
- **Order of the projects** as on the Mac (`shell-and-sidebar.md`, "The user's
  order"): hold a heading and drag it onto another box. The heading follows the
  finger, a line shows where it lands, and the list scrolls at its edges. Held
  and let go without moving, it opens the menu, which has Move Up and Move Down
  too.
- **Rows** are `layout.rowHeightTouch` (56 dp): glyph with its state dot,
  title, below it one line, and the age. The line says what the chat is doing
  or wants ("Running the sync test 20 times", "Wants to run a command"); a
  quiet chat shows its device. The needs-you background and all states are the
  sidebar's. The line for a running chat needs an addition to the core's chat
  list; until then the row shows the state in words. A restricted chat has the
  lock before the age, as in the sidebar, and so are the marks for Full access,
  a chat that moves and one that keeps its device awake. The mark "runs on another
  device" is missing, because every chat does.
- A project's "+" opens the start page on that project.
- **Subchats** are indented below their parent as in the sidebar. The chevron is a
  48 dp target at the end of the row; folded, the number stands beside it, and the
  row's line says whose status it shows ("Subchat needs you: Check the migration"),
  because a phone has no tooltip.
- **Long press** opens the row's menu as a sheet, with the same entries as on
  the Mac: Rename, Choose glyph, Move to…, Allow cloud models… (restricted
  chats), Archive, Delete…. What the chat can't do now is greyed, with the reason
  below it, because a phone has no tooltip: "Once this turn has ended", "Once its
  card is answered", "Once it has moved". While its device can't be reached, all of
  it but Delete… is greyed and the line below the title says why; Delete…'s dialog
  says it too. A copy offers only Delete…, because Continue here is on its page.
  On a project it
  offers New chat, Rename, Choose icon (with **Automatic** once the user chose
  one) and Project settings.
- **New project…** is the last row of the list.
- **An unsent draft** shows the pencil before the time (`chat.md`, "Drafts").
- **A running command** of the user shows the terminal mark there. It is no button of
  its own as on the Mac, where a pointer can hit it: the chat has "Command running".
- **Copies** of chats whose device is away are in the same list, with the copy
  mark and "Copy from Mac" as their line. Only their glyph dims; the title keeps
  full contrast. A row is there once: the chat itself while its device can be
  reached, else the copy.
- **A device that syncs through a server** but can't be reached from the phone
  may be asleep, or on another network: the phone can't tell which. The notice
  line and the copy's bar say that it can't be reached, and lead to its page,
  which says what to check if it's awake.
- **Search:** the dock becomes the field, above the keyboard, and the hits
  replace the list, with the same options as on the Mac. A chat found by its
  messages shows how many match. A hit opens the chat at the match, with the find bar open; back
  returns to the hits.
- **Notice line** above the first project (a device away, an update, a device
  asking to pair). With an update it says which side needs it: "This phone needs an
  update to sync with Mac" or "Mac needs an update". A device that sends something
  this phone can't read has "Update this phone to see everything from Mac".

## Chat

- **Header:** a round glass back button, glyph, title, and below it the project
  and the device; then find in chat. **A tap on the title renames the chat:** a
  small pencil after it says so, and TalkBack reads "Rename chat". It opens the
  dialog of the menu's Rename instead of a field in the header, which has no room
  for one beside its buttons. The keyboard's Done saves, Back cancels, and Rename
  stays greyed without a name. **A tap on the glyph** opens the chat's menu, and
  so does a long press on the title, as on a row of the list. A copy has neither.
  **A cogwheel** before find opens the project's settings, because there is no hovering
  over a project here; the chat slides away for them, and Back leads to it again. No line or bar: the transcript fades out
  beneath it. The chats it continues or that continue it are links under it.
  **Outside the sandbox** is a chip under the title, as long as it applies, and
  so is **Local models only** (`shell-and-sidebar.md`, "Chat header"). A tap on
  it opens the same dialog. A phone has no tooltip, so during a turn the dialog
  opens too, says "You can change this once the turn has ended." and has only
  Close. The entry in the chat's menu is **Allow cloud models…**.
  **While a turn runs,** the line below the title begins with "Working", "Waiting
  for you" or "Not responding", as in the panel. The Mac has the sidebar beside
  the chat for that; on the phone the list is out of sight, and so is the panel
  once the user scrolls up.
- **Changes** is a page over the chat, opened by a chip with the branch
  (changes-and-worktrees.md, "On the phone").
- **Transcript** uses the full width with 20 dp at the sides. A long press
  selects text inside one message, not across rows as on the Mac, so the menu of
  the selection has **Copy message** too, for all of it. TalkBack has it as an
  action of the message.
- **A formula in the line** that is a little wider than the line is drawn up to
  a fifth smaller. A wider one shows its LaTeX, which wraps: a line of text
  can't scroll, and nothing may be cut off.
- **Wide content** (tables, code, formulas of their own) scrolls sideways inside its own block, never
  the page, and a swipe there never leaves the chat ("Gestures").
- **A command the user ran** shows the last 12 lines of a long output, as on the
  Mac, where selecting the row opens it. Here **Show all** below it does, and so
  does a match of Find.
- **Cards** (approval, plan, questions, proposal, start a subchat) are as wide as the
  transcript. Their buttons share the row, the main one at the right; an
  "Always allow" is a quiet row below them. They stack when a label doesn't fit.
  For one command on Pi it names the command, with the note, as on the Mac.
  The agent's reason and a long command look and are cut as on the Mac; **Show
  all** is a row 48 dp high below the terminal.
  **Start a subchat** opens the composer's sheet for agent, model and effort, with
  only what this subchat can run. Its agents are always tiles, one per account, each
  with its usage, because a new subchat is a choice between them.
  When several wait, each says "1 of 3", also those below the transcript.
  A decided card becomes one quiet line; a plan's has **Show** for its text.
- **Activity** opens with the phone's own log, which has no commands of agents:
  they run on other devices. So **Explain** shows only in another device's log,
  which the row above the days chooses (pages.md, "Activity").
- **Activity panel, details and summary** are those of `activity-panel.md`, with
  the same rows, words, border and shadow as on the Mac. Two things differ:
  - The panel starts as the working pill and opens in place, because open it
    fills most of the screen.
  - **Stop and continue** is on a line of its own below the title: beside it
    there is no room for a button 48 dp high.
- **Review** in the last answer's box (`activity-panel.md`, "The box") is greyed while none can
  start. A tap on it then shows why, on a line of its own below the box's head, because
  a phone has no tooltip.
- **The review card and the suggested messages** (`transcript-and-cards.md`) are the
  transcript's last item and scroll with it, as on the Mac. Long findings would take half
  the screen for as long as the card stays if they stood above the composer. The suggested
  messages are 48 dp high, and a tap on one doesn't open the keyboard.
- **Cards the chat waits for outside its transcript** (start a subchat,
  configuration proposal, Aitvaras's own tools, catch-up over budget, a subchat's
  cards in its parent) sit between transcript
  and composer and scroll within half the screen, so the composer stays
  reachable.
- **From any chat** (`transcript-and-cards.md`): the bar is `control.touch` high
  below the header. The card stands between header and composer, as wide as the
  transcript's cards, with Skip and × 48 dp high. It isn't a sheet, because a sheet closes the keyboard and
  can be swiped. Back closes it and answers nothing.
- **What the user didn't type** (`transcript-and-cards.md`, "Quiet rows") has **Open**
  beside Show for the parent, because its name inside the line would be too small to
  hit. "Edited by you" stands below the line.
- **Subchats** stand in the strip of `composer.md`, "Subchats above the composer",
  with two differences for the small screen: it starts folded to its one line, and
  its rows are `layout.rowHeightTouch` high with the step below the title. **Stop
  All** is in the open strip and in the chat's menu.
- **A subchat's card in its parent** has the subchat's glyph and name on a line of
  its own, 48 dp high, above the card's title: a link inside a line of text would be
  too small to press.
- **New subchat** in the chat's menu opens the start page's composer with the
  parent's name above it; Send starts the subchat and opens it.
- **A suggested command** has Run in the header of its code block, left of Copy
  ("Run on Home server"). While one runs, the chip **Command running** stands under
  the title and opens its terminal: the code block may be far up.
- **Device away:** after four seconds the chat shows its copy, and goes back to
  the live chat by itself. In a copy, one line takes the composer's place: whose
  copy it is, and **Open on …** or **Allow…**. There is no Continue Here,
  because no agent runs on the phone.

- **While a chat loads:** its first rows come from its device, over a slow
  connection after seconds. After half a second the page says "Getting the chat from
  Mac…" over the bar of "Opening Aitvaras…", or why nothing comes, as on the Mac
  (`transcript-and-cards.md`, "While a chat loads").
- **While it moves** the line "Moving to another device…" takes the composer's
  place (`moving-and-folders.md`), without a button.
- **Mail cards** (designed, not built) are the Mac's, with the same words. The list opens inside the card, rows are at least 48 dp high with the
  checkbox at the start and the date at the end. Setting up Apple Mail is only on the Mac, on purpose: the mail and the
  permission are there. The phone's settings say where mail comes from and can turn it off.

## Terminal

What `terminal-panel.md` says, with the same words and states, on a page of its
own: beside the chat there is no room.

- **Place:** it slides up over the chat and the dock (`spring.snappy`), on
  `surface.content`. Close and Android's back hide it; what runs goes on, and
  "Command running" opens it again. No swipe closes it: a finger moves the output.
  Nothing under it keeps the keyboard or can take it, and a recording ends as when the user
  leaves the chat (`composer.md`, "One recording at a time").
- **Top to bottom:** head, command, where it runs, warnings, output, keys, foot. Of
  a long command about four lines show while it runs, and it scrolls.
- **While the keyboard is up,** only the head, the output and the keys show, so
  that the output keeps the room. Stop then stands in the head. On a phone held
  sideways the head goes too; it is back, with Stop, once the keyboard is closed.
- **Keyboard:** a command that just started opens it, and so does a tap on the output.
  It doesn't suggest, correct or learn anything here, since what is typed may be a
  password.
- **Keys** a phone's keyboard doesn't have, in one row above it, each
  `control.touch` high: Esc, Tab, Ctrl, the four arrows, Paste. Ctrl stays on for the
  next key. In large text the row scrolls sideways. A connected keyboard works
  as on the Mac: Tab reaches the page's buttons, except Run and Run Again. When the
  command ends or its device goes away, the page takes the focus from the output, so
  a stray Return presses nothing.
- **Copy:** a long press on the output selects text. The line ends that are there only
  because the phone is narrow aren't copied.
- **Turning the phone** gives the command the new width and keeps everything.
- **Several commands** in one chat: a tap on the head lists them in a sheet.

## Composer

- **One line until the user types:** attach, the text, the mini usage capsule,
  the mode as an icon, Send. In a running chat Send is Stop until there is text.
  A message sent then waits above the field (`composer.md`, "Sending during a
  turn").
- **While typing** it grows upward: the text on top, and the model joins the row
  below. The mode's icon moves into the model's button then ("Opus 5.6" and a
  shield), so there is one button for the sheet, not two. Send turns Dusk once there
  is something to send.
- **The model with the mode, or the mode's icon alone, opens one sheet** with everything the chat is set to:
  device, agent, model, effort and permissions, all at once. Nothing in it opens
  another list, except models and devices beyond the first three. In Full access
  the mode's part is red, with the minutes left, or with ∞ without a
  time limit, in the model's button too. Tapping Full access in the sheet shows its two lengths under it,
  "For an hour" and "Until I turn it off"; nothing changes before one is
  tapped. While it is on, the modes start with **End Full access**, and below them
  the sheet says when it ends and has **Add an Hour** and **No Time Limit**, or says
  "No time limit". Its icon keeps the room for the dot of `composer.md`, "Anatomy".
- **Agents and accounts:** the agents are segments. In a running chat, and
  where a device has several accounts of one agent or one that can't run
  ("Not installed", "Signed out"), they are tiles instead, one
  per account, because a segment has no room for the second line: what stops it,
  what switching to it does ("Has a session, 12 new"), or "Runs this chat". Its
  usage stands at the end as the small capsule. The second line of a model says
  "Default", how large its context is once a turn has reported that, and what the
  CLI says about it. The model beside
  the text names an additional account as in `composer.md`
  ("Opus 5.6 · Work, High");
  there the effort goes first, then the account's name, the model's last.
- **A retired model, a model that is gone or a removed account** has the warning
  glyph and the words of `composer.md`, "Pickers", and Send waits. A new chat
  leaves the model to its device, so **Device's choice** is the first tile. A
  change during a turn has the clock until the turn is over.
- **On a local model** the warnings are those of `composer.md`, "Pickers", with
  the same words. The permanent lines take the place of the tiles' second line.
  Tapping Full access opens its dialog instead of the two lengths under it.
  **Leave the sandbox…** and **Back into the sandbox** are a tile below the
  modes, neutral like the others until chosen; during a turn it is greyed, with "Once this turn has ended" as its
  second line, because a phone has no tooltip. The line for the first local
  model stands above the text field, also in a new chat.
- **In a restricted chat** the sheet offers only "Local", with one line below:
  "This chat contains something from a sensitive memory, so only local models may
  read it." and **New chat**, as in `composer.md`, "Pickers". The cloud agents
  are left out instead of greyed, because their segments have no room for the
  reason.
- **Local models** are the last choice next to the agents. Their tiles stand
  under the name of their server, with the context or "Not running" as the
  second line, or what is wrong and what to do (`composer.md`, "Pickers"); one
  that can't run a chat is greyed, and a server that doesn't answer has one line that says so. **Add server** opens the
  device's page (`composer.md`, "Pickers").
- Return makes a new line; Send is the button.
- **The mic** stands right before Send, in every composer (`composer.md`,
  "Dictation"). While it records, the composer is open as while writing, the ✕,
  the sound wave and the time take the field's place, and Send is Send also in a
  running chat. The screen stays on meanwhile. The keyboard closes and is back
  with the text if it was there before. A tap is all there is, no holding.
- **The microphone** is asked for at the first press, once the speech model is
  there. After a no, the line has **Open Settings**, which opens Aitvaras in
  Android's settings.
- **A phone whose processor can't run the speech engine** (older than ARMv8.2
  with dot product instructions) has no mic and no Dictation in its settings,
  like a copy of Aitvaras without the engine.
- **A call or another app that takes the microphone:** the recording is
  "interrupted" and stays. When a call covers Aitvaras with its own screen, that
  is leaving the app, and what was said becomes text. If the other one had the
  microphone first, the line says "Another app is using the microphone."
- **Leaving the app or turning the screen off** ends a recording like the mic.
  Android's own question and the notification shade don't. If Android ends or
  pauses Aitvaras before the text is there, the recording waits with **Try
  Again**.
- **"1 chat needs you" and its card** stand above the composer and never cover
  it, so the ✕, the mic and Send stay in reach. Back closes the card first, then
  leaves the chat, which ends the recording.
- **Attach** offers Photos, Camera and Files. Every file in the composer is a
  chip with its name, kind and size, pictures too. HEIC pictures become JPEG,
  because agents don't read HEIC. A file opens in the app the user has for it.
  A picture the agent got smaller says so after its size, "sent scaled to
  1568 × 1045", because a phone has no tooltip.
- **Device** in the settings sheet of a running chat moves the chat there
  (the Move sheet of `devices-and-sync.md`, "Moving a chat").
- **Usage** opens a sheet with every limit of the account, a tick for how much of its time has
  passed (TalkBack also reads the words about the pace), and the context with what Aitvaras added and **Compact Now**. On a local
  model it has the context and how fast the last answer was.
- **A usage limit** has its two switches as rows below the buttons. **Keep *Mac*
  awake until then** names the Mac the chat runs on, and is there only when it
  runs on one: a server doesn't sleep.

- **A picture in an answer** opens on a tap in the app the user has for pictures,
  as a copy. The phone runs no chats, so every picture comes from another device
  (`transcript-and-cards.md`, "Code and pictures").

### What a chat may do

*D49, designed and not built: `transcript-and-cards.md`, "What a chat may do".*

- **The card** has its three answers in one row, the main one at the right; they stack when a label doesn't
  fit. Where Once is the main one, For this chat is a quiet row below. "Show command" opens the command and its files in place. An area's whole row is the target of its checkbox.
- **"This chat may also …"** stands in the one sheet for the chat's settings, below the permissions. Three rows show; "2 more" opens the rest
  in place. In a copy whose device is away, the chip "May also use 2 things" under the title opens that part alone.
- End is a button of its own, never a swipe. End All stands at the bottom right.
- A notification opens the chat and allows nothing ("Notifications").

## Projects

- The project page is a screen with the Mac's groups, one row per setting. A
  tap opens a sheet or a dialog with the choice.
- **Folders** has a row per device; the phone itself has none. A tap browses the
  folders of that device.
- **How a folder stands** is a line under its path in the device's row, with the
  words of the Mac (`pages.md`, "Project"). Its button is at the end of the row
  in place of the arrow; a tap on the row still browses the folders.
- **Files on *device*** opens a sheet with the project's files there; a file
  opens in the app the phone has for it.
- A new project is a sheet: the name, a row per device with its folder, and
  Files, New chats run on and Copies of chats as on the page. A row opens its
  choice in the same sheet, with **Back**. The first device that can be reached
  gets its default folder unless the user changes it; **Leave Out** takes a
  device off again. What was typed and chosen stays when the sheet closes, until the
  project is created or the app ends. Each MCP server is a switch, on where it is on in
  all projects. Instructions and the agent are on the page
  afterwards: a phone starts a project with as little typing as possible.
- A device without a folder for the project says so in a new chat, with
  **Choose Folder…**. One without an agent offers **Add Agent…** first, which opens
  its page with the sheet; what was written stays. A chat whose device has lost its
  last agent shows the same line in place of the composer.
- **Worktree folder** is set on the device it belongs to, not on the phone.
- **Builds** has Setup command for a Git project, and for every project a row
  per other device that runs chats with its build caches and **Clear** (pages.md,
  "Builds"). The phone itself has none. With neither, the group is left out.

## Settings

- Glass groups of rows, then the page: **Devices** first (each other device with
  its state, this phone, Add device), then **All devices** (Chats, Permissions,
  MCP servers), then the backdrop, which only applies here. **This phone** has
  notifications, appearance, clearing old activity and the version.
- **Search** opens from the title and takes the place of the groups. A hit names
  where the setting is on the phone; it opens there, in view and on
  `surface.selection`, until its page closes. What the phone leaves out isn't found.
- **Backdrop:** the presets, then Custom. While that is chosen, From and To are
  rows below it, and each opens a sheet with three sliders (color, strength,
  brightness): Android has no color picker of its own.
- A device's page has its connection, agents with their sign-in, "May use this
  device" and its own settings. What only a Mac or a server does (its own
  updates, shortcuts, network addresses) is left out. While it can't be
  reached its rows are greyed, and the text below its state says why and what to do:
  it is offline, it can't be reached from here, or one side needs an update.
- **Permissions** shows allowed commands as on the Mac, each with Remove, and **Allow
  Command…** below them. The device is always another one: no chat runs here.
- **Signing in an agent:** the page opens in the phone's browser. The phone
  passes the browser's answer to the device; when it can't, the account's row
  offers the code instead. Everything about it is in that row, as on the Mac, with
  the buttons below each other and as wide as the row.
- **Access:** pairing alone only syncs and gives copies. "This phone" on a
  device's page is the switch to use it (D35); the chat, the new chat and the
  copy lead there with **Allow…**. Asking, the card and its words are
  `devices-and-sign-in.md`, "May use this device"; the card is on top of
  Settings, where a waiting device's card is, and a line above the chats leads
  there.
- **Files** (`devices-and-sign-in.md`, "Files between devices") is a group on This phone
  and on each device's page. A tap on a row opens the file, a long press the sheet with
  the rest.
- **This phone** starts with its name; empty, it is the phone's name in Android's
  settings. Then **Version**, as on the Mac's page (`devices-and-sign-in.md`).

### Updates

The words, the buttons and the card are the Mac's: "Aitvaras 0.4.0" with what the last
check found, **Update to 0.5.0…**, and a card "Update this phone?" that names both versions
and has **Update** and Cancel. Below are **Check for updates automatically** and **Keep this
version**. On purpose different:

- **No "Update on its own".** Android asks before every installation and closes the app
  for it. Going around that needs a permission to replace apps unseen, which Aitvaras
  doesn't ask for.
- **The card's last sentence** says what comes: "Android asks once more and closes the
  app. Open it again afterwards."
- **Allow updates first:** a row with **Open settings** while Android doesn't let Aitvaras
  install apps. It comes before the download, because Android may close the app when that
  is switched.
- While it downloads, the row has a spinner. Android's question comes only when Aitvaras
  is in front; until then the row waits. Cancelling or leaving it is no error: the button is back.
- Another device's page that says this phone needs an update has **Update This Phone…**,
  which opens this group.

## Sheets and dialogs

- Everything that is a popover or a menu on the Mac is a bottom sheet
  that floats 8 dp from the edges, with corners concentric to the screen's and
  a grip (`phone.sheet`). Back, a swipe down or a tap outside closes it. A sheet
  never opens another one.
- Whatever asks for a decision that can't be undone is a card or a dialog with
  named buttons. A swipe never answers it.

## Devices and pairing

- **First start:** the large dragon on the backdrop, one sentence, **Scan Code**
  (primary) and **Paste Link**. Aitvaras is usable only after pairing, because
  no agent runs on the phone.
- The camera is asked for when Scan Code is pressed, not earlier. Refused:
  Paste Link still works, and the screen says how to allow it.
- Before the phone pairs, or lets another device in, Android asks for the
  fingerprint, face or screen lock, each time.
- **Local network:** Android 17 blocks an app from devices on the same network
  until the user allows it. Aitvaras asks right after the user check, before it
  pairs. Without it, pairing says how to allow it, and Chats shows a notice
  line with **Allow**, because every device would only look offline.
- **Add device** (Settings) scans or pastes a link, or shows this phone's own
  code after the user's check. The code goes away when the page is left.
- **Waiting for the OK** shows the device that can give it inside the running
  ring, the short code large, and Stop Waiting.

## When something goes wrong

As in [launch-and-notices.md](launch-and-notices.md), except for this:

- **A failed start** is a page on the backdrop: the gray dragon, a title, what
  happened, the details in a code well that can be selected, and **Try Again**
  at the bottom. Data from a newer version has no button, because only an
  update helps, and neither has an installation with a part missing.
  Show Backups is missing too, because no other app can open the folder they
  are in. While it tries again, the dragon is in color over "Opening Aitvaras…"
  and the bar, for at least half a second.
- **An error the user didn't cause** (a part of the app that couldn't read what
  the core sent) says "Something went wrong inside Aitvaras, so this wasn't
  finished." in the error bar. The app stays open. Its log names the kind of error
  and the place in Aitvaras's own code, never the error's text.
- **After a crash** the app opens again by itself if it was on the screen, and a
  error bar says: "Aitvaras closed unexpectedly. Your chats and drafts are still
  here." It comes until the user presses Dismiss, and keeps a place next to it
  for sending a report. The text typed in the last second may be missing. When Android shows its own "keeps stopping" first, the app follows
  about three seconds later.
- **It stays closed** when it wasn't on the screen, when it crashes again within
  ten minutes of opening again, and when the error was in native code or in
  Android's own, where the app gets no chance to act. Then the bar comes the
  next time the user opens it. The connection in the background comes back by
  itself either way: Android restarts that service.
- **Not a crash:** the user closing it, an update, and Android ending the app
  because it needs the memory or because it didn't answer.

## Notifications

- Three channels: **Needs you** (approvals, questions, plans, waiting devices),
  **Chats** (finished, failed, stopped) and **Files** (one that arrived from another
  device). Pressing one about a file opens the file; an app package shows its dialog
  first.
- **The number on the icon** (`launch-and-notices.md`) shows where the launcher
  supports it; others show a dot. Launchers take it from a notification, so while
  anything waits a silent one, "2 answers needed", is in the list, in a channel of its
  own (**Number on the icon**). The other notifications don't count on the icon.
  With notifications switched off there is no number either.
- A notification opens the chat. It never carries an Approve button: the user
  answers on the card, where everything the approval covers is visible.
- When Android started the app by itself (a restart of the phone), a chat that
  still waits for the user says so again.
- It goes away once the chat no longer waits or the device was answered, and
  none comes for the chat that is open on the screen.
- While the user is active in Aitvaras on another device, a notification waits up
  to two minutes (D41). The phone stays awake for that time, because a sleeping
  phone's timers stand still.
- **Stay connected in the background** (This phone, Notifications; on by
  default) keeps the app running once a device is paired, also after a
  restart of the phone or an update of the app. Android shows a silent
  notification for it, "Staying connected", in a channel of its own
  (**Connection**). Switched off, notifications stop soon after the user
  leaves the app.
- Off the screen for 10 seconds, or with the screen dark, the phone rests
  (D9): only changes of a chat's state, how many answers are waited for, and requests
  to use a device reach it. The open screens keep what
  they show and catch up when the app is back. It looks for its devices
  after a change of network and about every 15 minutes.
- Android lets the network through to a sleeping phone for a service like
  this one, but some makers' phones stop such apps all the same. **Battery
  saving**, a row below the setting, offers Android's own question for that
  (**Allow**) and goes away once it's allowed. It never comes by itself.
- On the lock screen a notification hides its text unless Android shows
  sensitive content.
