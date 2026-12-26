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

**Problems** use the same window, with the dragon gray and at most two buttons:

| Problem | Says | Buttons |
|---|---|---|
| Update failed | the data was restored from the copy | Show Backups in Finder, Quit |
| No space for the copy | free up space and open it again; nothing was changed | Quit |
| Newer data | a newer Aitvaras wrote it; update this one | Quit |
| Already running | Aitvaras is open already | Quit |
| Anything else | what failed, in one sentence | Quit |

## Notices

| Where | When |
|---|---|
| **Error bar:** glass, bottom center of the window, with Dismiss | an error that belongs to no chat; stays until dismissed |
| **Sidebar notice:** one line above the icon row with one button | an update is ready, or a device needs one; at most one, the most important |
| **System notification** | a chat needs the user, who isn't looking at it; disappears once answered |
| **Browser page** after a sign-in | the dragon, "Signed in", "You can close this tab." |

A problem of one chat shows in that chat, never here.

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

## Before something can't be undone

A dialog with the question as its title, one sentence on what is lost, Cancel,
and a button naming the action (`accent.destructiveFill`). Deleting a chat is an
approval card instead, since it runs on the chat's own device.
