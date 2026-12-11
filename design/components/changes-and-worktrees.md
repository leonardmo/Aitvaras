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
Mac. Create a pull request is a sheet: title, description, target branch, Draft.

## Worktrees

- A bar above the chat when git and the chat disagree: the worktree is gone
  (Recreate from Branch), or its folder is on another branch (Use that one).
- Archiving a chat whose worktree has files that exist nowhere else keeps it and
  says so. The project page lists worktrees no chat uses.
