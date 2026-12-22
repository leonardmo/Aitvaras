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
  the Mac: Rename, Choose Glyph…, Move to, Archive, Delete….
- **Notice line** above the navigation bar (an update, a device asking to pair).

## Chat

- **Header:** back, glyph, title, and below it what differs from the usual
  (agent, device, "continued from …"). The branch chip and Chat / Changes are
  in a row under it, only for a chat of a git project.
- **Transcript** uses the full width with `space.lg` at the sides. A long press
  selects text; Copy message is in the row's menu.
- **Wide content** (tables, code) scrolls sideways inside its own block, never
  the page.
- **Cards** (approval, plan, questions, proposal, worker) are as wide as the
  transcript. Their buttons share the row; they stack when a label doesn't fit.
- **Activity panel** starts as the working pill and opens in place.

## Composer

- The editor on top, one row of controls below: attach, one **settings pill**
  (device, agent mark and mode as icons), the mini usage capsule, Send or Stop.
- **The settings pill opens one sheet** with Device, Model and Permissions as
  rows; each opens its own list in the same sheet. The Mac's three model
  columns become three steps: agent, model, effort.
- Return makes a new line; Send is the button.
- **Attach** offers Photos, Camera and Files.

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
- **Waiting for the OK** shows the devices that can give it, the short code,
  and Stop Waiting.

## Notifications

- Two channels: **Needs you** (approvals, questions, plans, waiting devices)
  and **Chats** (finished, failed, stopped).
- A notification opens the chat. It never carries an Approve button: the user
  answers on the card, where everything the approval covers is visible.
- On the lock screen a notification hides its text unless Android shows
  sensitive content.
