# Starting up and notices

Catalog: sections "Starting up" and "Errors, notifications and updates".
Behavior: issue #223 and `Launch.swift`, whose plain window and alert this
replaces.

## Launch window

Normally nothing shows: the main window opens, already filled. Only when
updating the database takes **longer than one second** does this window show.

- 360 pt wide, centered, no window buttons: the sidebar's material over the app's
  backdrop gradient, the dragon mark at 64 pt, a title, then what there is to say.
- **Updating:** "Updating your data…", an indeterminate bar (`gradient.runningLoop`;
  no percentage, since nothing can tell how far it is) and "Aitvaras saves a
  copy first. This can take a minute." With Reduce Motion the bar stands still.
- It closes by itself into the main window.

**Problems** use the same window, with the dragon gray and at most two buttons.
A failed start never closes the app by itself: the window stays until the user
picks one.

| Problem | Says | Buttons |
|---|---|---|
| Update failed | the data was restored from the copy | Quit, Try Again |
| No space for the copy | free up space; nothing was changed | Quit, Try Again |
| Newer data | a newer Aitvaras wrote it; update this one | Quit |
| Already running | Aitvaras is open already | Quit, Try Again |
| Anything else | what failed, in one sentence | Quit, Try Again |

- **Details:** what failed, as the core said it, in a code well under the text.
  It can be selected and copied. It may name a file of Aitvaras's own, and
  nothing else of the user's.
- **Show Backups in Finder** is a plain button under the details of a failed
  update. The window stays open.
- **Try Again** starts over in the same window: the dragon in color, "Opening
  Aitvaras…" and the bar, for at least half a second, so a second failure
  doesn't look like a button that does nothing. Then the main window opens, or
  the window says what is wrong now.

## Notices

| Where | When |
|---|---|
| **Error bar:** glass, bottom center of the window, with Dismiss | an error that belongs to no chat; stays until dismissed |
| **Sidebar notice:** one line above the icon row with one button | an update is ready, or a device needs one; at most one, the most important |
| **System notification** | a chat needs the user, who isn't looking at it; disappears once answered. Not while they are active in Aitvaras on another device (below) |
| **Browser page** after a sign-in | the dragon, "Signed in", "You can close this tab." |

**Pressing a notification** opens its chat, also when that started the app, one
about a device opens the devices, and one about a file that arrived opens the file
(`devices-and-sign-in.md`, "Files between devices"). A chat that is gone by then opens nothing.
One whose device isn't reached yet opens on the phone at once (it says so there), on
the Mac when the device is, unless the user went elsewhere meanwhile. The Mac and the phone both tell about chats of every paired device they reach, not only
of their own; each chat has one notification at a time.

**While the user is active on another device** (D41), a notification about a chat
waits up to two minutes and comes sooner when they leave that device. It never comes
if the chat was answered or went on by then; a phone also drops one about a chat
that was looked at. That device shows it instead: in the
sidebar, and in the bar "1 chat needs you" (`transcript-and-cards.md`, "From any
chat"). Nothing on screen says that a notification waits. News about the devices
themselves never waits.

**The number on the icon** (Dock, launcher) is how many answers are waited for:
every approval, plan, question and proposal of any chat, and every device that
asks to join or to use another one, where the user can say yes. It is never about
finished chats. The core counts, and the bar "1 chat needs you" comes from the same
list, so every device shows the same number. It counts the open chat's cards too,
and shows while the user is active on another device, because it disturbs nobody.
It drops as soon as something is answered anywhere and goes away at zero. What
waits on a device that can't be reached doesn't count: it can't be answered, and
nobody knows whether it still waits. On the Mac it needs macOS's permission for
notifications; Settings says "macOS shows no banners and no number" when both are off.

A problem of one chat shows in that chat, never here.

**When the system keeps notifications back,** Settings says so in the first row
of the Notifications group on this device's own page, with a button to the
system's page for the app. The row goes away once they are allowed.

| | Row | Button |
|---|---|---|
| Mac, not allowed | "macOS doesn't allow notifications" | Open System Settings… |
| Mac, no banners or no number on the icon | "macOS shows no banners", "macOS hides the number on the icon" | Open System Settings… |
| Mac, the question never came | "macOS didn't ask about notifications", with macOS's reason | Open System Settings… |
| Phone, not allowed | "Android doesn't allow notifications" | Open settings |
| Phone, only the channel **Needs you** is off | "“Needs you” is off in Android" | Open settings |

## When something goes wrong inside Aitvaras

An error never closes the app. It stays in the part it belongs to, and the rest
keeps working:

| What broke | What the user sees | The way on |
|---|---|---|
| Something they just did | the error where that action always shows its errors: "Something went wrong inside Aitvaras, so this wasn't finished." | do it again |
| A chat's turn | the turn ends as "Stopped unexpectedly"; its open approvals are withdrawn, never answered with yes | Retry, Continue |
| One message | "This message can't be shown." in its place | none; the rest of the chat shows |
| A screen or work in the background | nothing at first: it starts again by itself, after a short pause that grows (a screen: at most 2 seconds, other work: a minute) | none needed |

**Details** name only the place in Aitvaras's own code, such as
`aitvaras-chat/src/service.rs:120`. They never hold text from a chat, a file, a
key or an address, on screen or in a log.

### When the app itself ends

Some errors can't be caught, and macOS ends the app. Then it opens again by
itself, and the error bar says: "Aitvaras closed unexpectedly. Your chats and
drafts are still here." Turns that were running show as stopped in their chats,
as after any quit, and the text typed in the last second may be missing.

- **Only after a crash.** Not after Quit, Force Quit, an update, logging out or
  a shutdown: the app stays closed when the user or macOS closed it.
- **Not in a loop.** If it crashes again within ten minutes of opening again,
  it stays closed. Whenever the user opens it next, the bar says the same.
- macOS may show its own "quit unexpectedly" dialog as well. Aitvaras can't turn
  that off.
- **The bar keeps a place** for a second button next to Dismiss, to send a
  report. There is none yet.

**A server** has no screen to say it on. It starts again by itself, also after a
failed start, and shows as offline on the other devices until then. Its log says
what happened (`docs/ARCHITECTURE.md`, "When it fails").

On the Mac this works for the app in its bundle. What Android allows is in
[android.md](android.md), "When something goes wrong".

## Before something can't be undone

A dialog with the question as its title, one sentence on what is lost, Cancel,
and a button naming the action (`accent.destructiveFill`). It asks where the user
is, and once: no approval card asks the same again (D46).

**Deleting a chat** asks the same way, on every device:

- **Title:** "Delete “Name”?"
- **What is lost, and where:** "Its messages and attached files are deleted on Home
  server, and every copy with them." It names the device that runs the chat, "this
  Mac" on that Mac. A chat with subchats adds "Its subchats stay."
- **A chat that works or waits for an answer:** "It is still working and is stopped
  first.", and the button says **Stop and Delete** instead of **Delete**.
- **A command the user started still runs in it** (`terminal-panel.md`): "The command
  that still runs in it is stopped too.", after the sentence above if both are so.
- **Its device can't be reached:** the dialog says so at once, "Home server is
  offline, so the chat can't be deleted now.", and Delete is greyed. The menu's entry
  stays available for that, also on a copy.
- **While it moves,** the menu's entry is greyed, and an open dialog says "It is
  moving to another device. You can delete it once it has moved."

Afterwards the user is where they were. Only when the deleted chat was the open one,
a new chat in the same project takes its place. When it fails, the error bar says why
and the chat stays.
