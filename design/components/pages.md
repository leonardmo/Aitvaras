# Activity, Memory and Project pages

Catalog: sections "Activity page", "Memory page" and "Project page". They open
in the main window's content. The Activity and Memory icons in the sidebar's
bottom row are tinted while their page is open. Same column and groups as a
settings page, with the title and search in the header.

## Activity

- **Waiting for you** first: the approval cards in full, so they can be answered
  here.
- **Not delivered** next, while there is any: messages the user wrote to another
  device's chat that can't reach it any more (docs/features/chat.md, "Queue").
  Each has up to three lines of its text, how many files it had, for which chat and
  device and why ("For “Plan the week” on Home server: the chat was deleted or
  moved"), then **Copy** and **Delete**. They stay until deleted. The notification
  about one leads here.
- Then one line per action, the newest first, in a group for each day ("Today",
  "Yesterday", "Monday, December 14"; they change at midnight and with
  the time zone, also while the page is open): outcome tile, what, below it which chat,
  project and **why it was allowed** ("without asking (Full access)", "after you
  allowed it once"), and the time at the end. For a card answered on another device it
  adds which: "after you allowed it once on Phone", "You denied it on Phone". A card for
  the user's servers says what each got: "after you chose on Phone: “home” look and
  change, “backup” not allowed". Whose server it is reads "after you confirmed it".
  The core words it. What has no room on the line is whole in its details.
  The title of a chat follows its renames; a chat that is deleted is left out.
  Commands a turn ran without asking share one line ("Ran 14 commands").
- **Outcome tile:** a check when it ran, a red exclamation mark when it failed, and
  a neutral cross when it was denied, stopped or never ran: that is no error.
- **Whose log:** each device keeps its own (D8). With another device that runs
  chats, a menu in the header (on the phone, a row above the days) chooses one:
  this device first, which it opens with, then the others by name. A paired
  phone isn't in it, and another Mac joins once it has answered: until then
  nothing tells it from a phone. The approval cards stay, from every device. Search,
  details and Explain work the same in each. Long details of another device are
  cut and end with "…".
  A device that can't show its log says why in place of the list: "Home server
  is offline", "Home server doesn't allow this Mac", or, for an older version,
  "Home server needs an update to show its log here". When it is newer and its
  log can't be read here: "Update this phone to see its log". What it sent before stays
  away, because nothing says it is still so. It loads by itself once it can.
  When the device is unpaired, the page is back on this device's log.
- New actions come in at the top. Who has scrolled down keeps their place and gets
  "Jump to latest" with an arrow up.
- Pressing a line opens the details; a command's have **Explain**
  (transcript-and-cards.md, "A command's explanation is its main text").

## Memory

- Three filters (project, in use or trash, kind) and search.
- **Recent changes** with Undo, **Always known**, then everything else. A row:
  the fact, where it came from, and tags (project, Local models only).
- A row's menu: Edit, Always Known, Local Models Only, Show History, Move to
  Trash. Editing is a sheet with the history. The trash shows when an entry is
  deleted for good.

## Project

Opens from the project's menu and the new chat's header. Groups: name and
instructions; folders, one row per device; files and devices (storage kind,
worktrees, where new chats run, copies); what new chats start with; MCP
servers; linked projects; what agents may always do; delete.

**New Project…** is the same page without what needs a project, with Cancel and
Create Project at the bottom. Create Project is greyed until there is a name
and a folder, and says which is missing. It has **Files and devices** too: how
the files reach other devices, where new chats run, and copies of chats.

**Files** has three kinds, with the same names and hints in every app:

| Kind | Hint |
|---|---|
| Git | Each device downloads the code by itself. Unpushed work and ignored files such as .env don't come along. |
| I sync it myself | A folder per device. Aitvaras copies nothing. |
| Only on *device* | The files and chats stay there. Other devices can view the files. |

A new project starts with Git when a chosen folder is a repository, else with
"I sync it myself". What the user picks stays, whichever folder comes after.
"Only on" lists the devices that get a folder.

**How a folder stands.** Under a device's path, the row says how its folder
stands, with the one button that helps. It is quiet text: the word, then the core's sentence about what is missing, whole
and never cut ("Folder empty. The project's code isn't on this device yet.").

| State | Word | Button |
|---|---|---|
| Ready | Ready (only in a git project) | none |
| Downloading | Downloading, with the small spinner | none |
| Needs sign-in | Needs sign-in | Try Again |
| Folder empty | Folder empty | Get the Code; "I sync it myself": Check Again; "Only on": Copy Files |
| Waiting for another device | Waiting for another device | Try Again |
| Other files | Other files in the folder | Choose… |
| Inside another repository | Inside another repository | none, chats can start |
| Failed | Didn't work | Try Again |

**Builds** has two rows, on the project's page only:

- **Setup command**, in a project whose files are Git: "Runs once in each new
  worktree, inside the sandbox, before the agent starts." One line, in the
  code font; empty is none. An agent can propose one, and the card shows it
  whole.
- **Build caches**, one row per device that runs chats: how much the packages
  take that agents' builds downloaded in this project there ("412 MB on this
  Mac", "1.2 GB on Home server"), with **Clear**. Clear is greyed at "Empty on Home server".
  While an agent works in the project, Clear says so and does nothing. The phone
  builds nothing, so it has only the rows of other devices. One that is offline
  or doesn't allow this device has no row; an older version's says "Home server
  needs an update to show this" and has no Clear.

**Copy Files** copies the files from the device that still has them; the
sentence names it. Try Again repeats what was asked for: the code, or the copy.

**A device that goes away** while a new project is written keeps its row, says
that it can't be reached, and can still be removed. The project is created on
a device that can be reached, else on the first one with a folder. One that is
no longer paired leaves the draft, its folder and its copies of chats. If no
other device was chosen for the copies, they are off, never on all devices.

**View Files.** With "Only on" another device that can be used now, the group
has a row **Files on *device*** below Files, with the hint "Look through them
and open a copy." and the button **View Files…** (on the phone the row itself
is the button). It opens that project's folder there in a sheet: a list
of folders first, then files with size and date, a way up that ends at the
project's folder, and **Show Hidden Files**. A file opens in the system's
viewer (Quick Look on the Mac) as a copy; nothing here changes a file. While a
file loads, its row has the small spinner. An empty folder says "No files here",
a long one "Only the first files are shown.", and an error stands in the list's
place in the core's words.

Where a device says no state, the row shows the path alone. A device that can't
be reached or used shows that instead.
