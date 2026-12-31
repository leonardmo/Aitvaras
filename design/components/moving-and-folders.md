# Moving a chat, copies and the folder picker

Catalog: sections "Moving a chat and copies" and "Folder picker". Behavior:
`docs/features/devices-and-sync.md`.

## Move

Opens from the device chip or the chat's menu, also during a turn; a waiting
card has to be answered first. A sheet says in one line what
travels (the branch and uncommitted files, or how a linked folder differs, with
Show for the list), and a switch lets the agent prepare a handover first. The
button says what happens: Move, Prepare and Move, Move Anyway, Move When This
Turn Ends. If it can't move, the sheet says why and has only OK.

While it moves, the composer is replaced by "Moving to another device…",
without a button. Afterwards the chat
carries a quiet note, "Continued on Home server", whose Details list what stayed
behind. Catching up on messages is the same kind of note.

## Copies

A copy looks like its chat with the copy mark in the sidebar, dimmed while its
device is offline; its composer says whose copy it is (`composer.md`).

The line in the composer's place says whose copy it is and why the live chat
isn't here: that device is offline, connecting, doesn't allow this one, or one
side needs an update. A subchat's note uses the same words, and the sidebar's
tooltip names the same reason.

## Folder picker

A sheet for a folder **on another device** (this Mac uses the system's Open
panel): up, home and a path field; the folders, with a git tag on repositories;
Show hidden folders. Use Default at the left, Cancel and Use "name" at the right.
