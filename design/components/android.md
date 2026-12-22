# Android

How the app looks and moves on a phone. Everything not mentioned here follows
the component's own spec; colors, sizes and motion come from the same tokens
(`generated/kotlin`). The first Android app shows what the first build shows
on the Mac. Agents run on the user's Mac or server until the spike on
on-device agents (#110) is decided.

The screens are in the design catalog: `make catalog`, then **Android** at the
top. The first one is a working model of the app.

## Shape

- **The Mac's window, folded onto one screen.** The sidebar is the back layer:
  the backdrop gradient over the whole screen, under `surface.sidebarTint`.
  A chat is an opaque sheet (`surface.content`) that slides over it. Swiping it
  away, or Android's predictive back, shows the list again underneath.
- **The dock** floats at the bottom, as the Mac's folded sidebar does: a glass
  capsule, 60 dp high, 12 dp from the edges, with four places (**Chats**,
  **Memory**, **Activity**, **Settings**), and beside it the round Dusk
  **New chat** button. The waiting count sits on Activity. There is no line or
  bar behind it; content fades out beneath.
- **One piece of glass.** When a chat opens, the capsule gets wider and becomes
  the composer, and New chat becomes Send inside it (`phone.openChat`). For
  search it becomes the field (`phone.search`). It keeps its corners; Send is
  6 dp inside them, so both circles share a center.
- **Start screen:** Chats, until the Aitvaras chat exists (`aitvaras-chat.md`).
  Then the app opens in that chat, with the projects and chats as the layer
  beneath: a tap at the top left or a swipe to the right.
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
- **System icons** are Material Symbols Outlined, the same family as the chat
  glyphs.

## Chats

- **Top:** the dragon mark and "Aitvaras", large, then search. Search covers chats and
  messages, like the Mac's quick-input capsule.
- **Projects as folders,** as in the sidebar: several can be open, a closed one
  shows the loudest state inside, then the recent chats and "Show more".
- **Rows** are `layout.rowHeightTouch` (56 dp): glyph with its state dot,
  title, below it one line, and the age. The line says what the chat is doing
  or wants ("Running the sync test 20 times", "Wants to run a command"); a
  quiet chat shows its device. The needs-you background and all states are the
  sidebar's. The line for a running chat needs an addition to the core's chat
  list; until then the row shows the state in words.
- **New chat** is the dock's Dusk button. A project's "+" starts a chat in that
  project.
- **Long press** opens the row's menu as a sheet, with the same entries as on
  the Mac: Rename, Choose glyph, Move to…, Archive, Delete…. On a project it
  offers New chat and Project settings.
- **New project…** is the last row of the list.
- **Copies** of chats whose device is away are in the same list, dimmed, with
  "Copy from Mac" as their line. A row is there once: the chat itself while its
  device can be reached, else the copy.
- **Search:** the dock becomes the field, above the keyboard, and the hits
  replace the list, with the same options as on the Mac. A hit opens the chat at the match, with the find bar open; back
  returns to the hits.
- **Notice line** above the first project (a device away, an update, a device
  asking to pair).

## Chat

- **Header:** a round glass back button, glyph, title, and below it the project
  and the device; then find in chat. No line or bar: the transcript fades out
  beneath it. The chats it continues or that continue it are links under it.
  **Outside the sandbox** is a chip under the title, as long as it applies.
- **No Changes view and no branch chip yet:** the files are on the device that
  runs the chat, and the Mac shows changes only for its own chats too.
- **Transcript** uses the full width with 20 dp at the sides. A long press
  selects text inside one message, not across rows as on the Mac; Copy message
  is in the row's menu.
- **Wide content** (tables, code) scrolls sideways inside its own block, never
  the page.
- **Cards** (approval, plan, questions, proposal, worker) are as wide as the
  transcript. Their buttons share the row, the main one at the right; an
  "Always allow" is a quiet row below them. They stack when a label doesn't fit.
  A decided card becomes one quiet line.
- **Activity panel** starts as the working pill and opens in place.
- **Cards the chat waits for outside its transcript** (worker, configuration
  proposal, Aitvaras's own tools, catch-up over budget) sit between transcript
  and composer and scroll within half the screen, so the composer stays
  reachable.
- **Device away:** after four seconds the chat shows its copy, and goes back to
  the live chat by itself. In a copy, one line takes the composer's place: whose
  copy it is, and **Open on …** or **Allow…**. There is no Continue Here,
  because no agent runs on the phone.

## Composer

- **One line until the user types:** attach, the text, the mini usage capsule,
  the mode as an icon, Send. In a running chat Send is Stop until there is text.
- **While typing** it grows upward: the text on top, and the model joins the row
  below. Send turns Dusk once there is something to send.
- **The model or the mode opens one sheet** with everything the chat is set to:
  device, agent, model, effort and permissions, all at once. Nothing in it opens
  another list, except models and devices beyond the first three. In Full access
  the mode icon is the risk chip with the minutes left, and the sheet says when
  it ends and has **Add an Hour**.
- Return makes a new line; Send is the button.
- **Attach** offers Photos, Camera and Files. Every file in the composer is a
  chip with its name, kind and size, pictures too. HEIC pictures become JPEG,
  because agents don't read HEIC. A file opens in the app the user has for it.
- **Device** in the settings sheet of a running chat moves the chat there
  (the Move sheet of `devices-and-sync.md`, "Moving a chat").
- **Usage** opens a sheet with each limit, a tick for how much of its time has
  passed, and the context.

## Projects

- The project page is a screen with the Mac's groups, one row per setting. A
  tap opens a sheet or a dialog with the choice.
- **Folders** has a row per device; the phone itself has none. A tap browses the
  folders of that device.
- A new project needs a name and a folder on one device. The first one that can
  be reached gets its default folder unless the user changes it.
- A device without a folder for the project says so in a new chat, with
  **Choose Folder…**.
- **Worktree folder** is set on the device it belongs to, not on the phone.

## Settings

- Glass groups of rows, then the page: **Devices** first (each other device with
  its state, this phone, Add device), then **All devices** (Chats, Permissions,
  MCP servers), then the backdrop, which only applies here. **This phone** has
  notifications, appearance and the version.
- A device's page has its connection, agents with their sign-in, "May use this
  device" and its own settings. What only a Mac or a server does (updates of
  the phone app, shortcuts, network addresses) is left out.
- **Signing in an agent:** the page opens in the phone's browser. The phone
  passes the browser's answer to the device; when it can't, the card offers the
  code instead.
- **Access:** pairing alone only syncs and gives copies. "This phone" on a
  device's page is the switch to use it (D35); the chat, the new chat and the
  copy lead there with **Allow…**.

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

## Notifications

- Two channels: **Needs you** (approvals, questions, plans, waiting devices)
  and **Chats** (finished, failed, stopped).
- A notification opens the chat. It never carries an Approve button: the user
  answers on the card, where everything the approval covers is visible.
- It goes away once the chat no longer waits or the device was answered, and
  none comes for the chat that is open on the screen.
- They arrive while Android keeps the app running. Staying connected in the
  background is not decided yet.
- On the lock screen a notification hides its text unless Android shows
  sensitive content.
