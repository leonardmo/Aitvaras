# Changes and worktrees

Catalog: section "Changes and worktrees". Behavior: `docs/features/projects.md`
and `docs/features/chat.md`, "Git, worktrees, forge".

## Changes

The second half of the chat header's Chat / Changes switch, in git projects. It
takes the whole content area, so a diff has room.

- **Left:** the changed files, each with one letter (M, A, N, D, R, or ! for a
  conflict, in the destructive color), name and folder.
- **Right:** the picked file's diff in mono, with line numbers and a + or −
  sign. Added: `state.finishedTint`. Removed: `risk.fill`. The sign carries the
  meaning too, so color is never the only cue.
- **Bottom bar:** the commit message, Discard… (destructive) and **Commit**.
  There is one primary button: Commit until everything is committed, then
  Create Pull Request, with Push beside it.
- **Conflicts**, **can't push** and **no changes** replace the part they concern
  with one sentence and at most one button.

Push and pull request each show an approval card before anything leaves the
Mac. The card shows in the bar, where it was asked for, as well as in Activity. Nothing here is
a sheet: Discard asks its question in the bar (Cancel, Discard), and Create
Pull Request opens its form in the bar (title, description, Into, Draft, From)
above the card.

Only chats on this Mac have Changes: git runs where the folder is.

## Worktrees

- A bar above the chat when git and the chat disagree: the worktree is gone
  (Recreate from Branch), or its folder is on another branch (Use that one).
- Archiving a chat whose worktree has files that exist nowhere else keeps it and
  says so in the archived bar, with Remove Worktree beside Unarchive.
- New chats in git projects get an "Own worktree" toggle chip in the Mac's
  composer, on whichever device the chat will run. It is on by default when
  another chat already works in the project's folder there, also one that waits
  for the user. The phone's start page has the same as a switch.
- The project's menu has Worktrees: choose their folder, go back to the
  default, and the worktrees no chat uses (Show in Finder; never removed
  from there).
