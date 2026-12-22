# Android

How the app looks and moves on a phone. Everything not mentioned here follows
the component's own spec; colors, sizes and motion come from the same tokens
(`generated/kotlin`). The first Android app shows what the first build shows
on the Mac. Agents run on the user's Mac or server until the spike on
on-device agents (#110) is decided.

## Shape

- **One screen at a time.** The Mac's sidebar and content become a list and
  the screen it opens. Back always leads to where the user came from, with
  Android's predictive back.
- **Navigation bar** with four places: **Chats**, **Memory**, **Activity**,
  **Settings**. The waiting count sits on Activity as a badge, as on the Mac.
  The bar is there on these four screens only, never inside a chat.
- **Start screen:** Chats, until the Aitvaras chat exists (`aitvaras-chat.md`);
  then that is the start screen, with the projects one tap away.
- **Surfaces.** Content is opaque (`surface.content`). Cards and the composer
  use the solid `surface.glass` tint without blur. The backdrop gradient
  shows behind the top of the Chats screen only.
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

- **Top:** the dragon mark and "Aitvaras", then search. Search covers chats and
  messages, like the Mac's quick-input capsule.
- **Projects as folders,** as in the sidebar: several can be open, a closed one
  shows the loudest state inside, then the recent chats and "Show more".
- **Rows** are `layout.rowHeightTouch` (56 dp): glyph with its state dot,
  title, and below it the device the chat runs on and its age. The needs-you
  background and all states are the sidebar's.
- **New chat** is a floating Dusk button at the lower right. A project's "+"
  starts a chat in that project.
- **Long press** opens the row's menu as a sheet, with the same entries as on
  the Mac: Rename, Choose glyph, Move to…, Archive, Delete…. On a project it
  offers New chat and Project settings.
- **New project…** is the last row of the list.
- **Copies** of chats whose device is away are in the same list, with
  "offline" or "copy" behind the device's name. A row is there once: the chat
  itself while its device can be reached, else the copy.
- **Search** is a screen of its own over the list, with the same options as on
  the Mac. A hit opens the chat at the match, with the find bar open; back
  returns to the hits.
- **Notice line** above the navigation bar (an update, a device asking to pair).

## Chat

- **Header:** back, glyph, title, and below it the agent and the device; then
  find in chat. The chats it continues or that continue it are links under it.
  **Outside the sandbox** is a chip under the device, as long as it applies.
- **No Changes view and no branch chip yet:** the files are on the device that
  runs the chat, and the Mac shows changes only for its own chats too.
- **Transcript** uses the full width with `space.lg` at the sides. A long press
  selects text inside one message, not across rows as on the Mac; Copy message
  is in the row's menu.
- **Wide content** (tables, code) scrolls sideways inside its own block, never
  the page.
- **Cards** (approval, plan, questions, proposal, worker) are as wide as the
  transcript. Their buttons share the row; they stack when a label doesn't fit.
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

- The editor on top, one row of controls below: attach, one **settings pill**
  (device, agent mark and mode as icons), the mini usage capsule, Send or Stop.
- **The settings pill opens one sheet** with Device, Model and Permissions as
  rows; each opens its own list in the same sheet. The Mac's three model
  columns become three steps: agent, model, effort. In Full access the pill
  shows the minutes left in place of the agent, and the sheet says when it ends and has **Add an
  Hour**.
- Return makes a new line; Send is the button.
- **Attach** offers Photos, Camera and Files. Every file in the composer is a
  chip with its name, kind and size, pictures too. HEIC pictures become JPEG,
  because agents don't read HEIC. A file opens in the app the user has for it.
- **Device** in the settings sheet of a running chat moves the chat there
  (the Move sheet of `devices-and-sync.md`, "Moving a chat").
- **Usage** opens a sheet with each limit and the context.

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

- A list of pages, then the page: **All devices** (Chats, Permissions, MCP
  servers), **Devices** (this phone, each other device, Add device), **This
  phone** (Appearance, version).
- A device's page has its connection, agents with their sign-in, "May use this
  device" and its own settings. What only a Mac or a server does (updates of
  the phone app, backdrop, shortcuts, network addresses) is left out.
- **Signing in an agent:** the page opens in the phone's browser. The phone
  passes the browser's answer to the device; when it can't, the card offers the
  code instead.
- **Access:** pairing alone only syncs and gives copies. "This phone" on a
  device's page is the switch to use it (D35); the chat, the new chat and the
  copy lead there with **Allow…**.

## Sheets and dialogs

- Everything that is a popover or a menu on the Mac is a bottom sheet
  (`radius.lg` at the top, a grip, back or a swipe closes it).
- Whatever asks for a decision that can't be undone is a card or a dialog with
  named buttons. A swipe never answers it.

## Devices and pairing

- **First start:** the dragon, "Pair with your Mac or server", **Scan Code**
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
- **Waiting for the OK** shows the devices that can give it, the short code,
  and Stop Waiting.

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
