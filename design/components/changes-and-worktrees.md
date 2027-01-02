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
device. The card shows in the bar, where it was asked for, as well as in Activity. Nothing here is
a sheet: Discard asks its question in the bar (Cancel, Discard), and Create
Pull Request opens its form in the bar (title, description, Into, Draft, From)
above the card.

Git runs where the folder is, so for a chat on another device everything
happens there: its changes, its hooks and its user's name on a commit, its
approval card, and its activity log, which also says which device asked. The
view looks the same and doesn't say so; the line below the chat's title has
the device.

- **While the device can't be reached,** or its version is from before this,
  that sentence stands in place of the files with **Try Again**.
- **Push, Discard and a pull request that started go on there** when the
  connection breaks. The bar waits and says what came of it once the device is
  back. After a minute it says that it may still be done there.
- **More files or a longer diff than one message takes** (several thousand
  files, 512 KB) are cut. Under the files: "And 1,200 more", and a cut diff
  ends with a line that says so. Commit takes them too; Discard only the files
  shown.
- A copy of a chat has no Changes.

### On the phone

The file list and the diff don't fit beside each other, so they are two steps
of one page, which slides over the chat like the terminal.

- **The chip** under the chat's title opens it, in every chat of a git
  project: with the branch of the chat's own worktree, or "Changes" without one.
  "Worktree is gone" in the risk colors when it is. It is the phone's branch chip
  and its Chat / Changes switch in one, since there is no room for both.
- **The page:** Back, "Changes" and below it "3 files in fix-login". A row per
  file with its letter, name and folder; a tap shows its diff, and Back the
  files again.
- **The diff** breaks long lines instead of scrolling sideways. Line numbers,
  signs and tints as on the Mac.
- **The bar** at the bottom has the same steps as the Mac's. The commit message
  has a line of its own above Discard… and Commit, and the pull request's fields
  stand below each other.

## Worktrees

- A bar above the chat when git and the chat disagree: the worktree is gone
  (Recreate from Branch), or its folder is on another branch (Use that one).
  The phone has both on its Changes page.
- Archiving a chat whose worktree has files that exist nowhere else keeps it and
  says so in the archived bar, with Remove Worktree beside Unarchive.
- New chats in git projects get an "Own worktree" toggle chip in the Mac's
  composer, on whichever device the chat will run. It is on by default when
  another chat already works in the project's folder there, also one that waits
  for the user. The phone's start page has the same as a switch.
- The project's menu has Worktrees: choose their folder, go back to the
  default, and the worktrees no chat uses (Show in Finder; never removed
  from there).
