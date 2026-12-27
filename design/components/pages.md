# Activity, Memory and Project pages

Catalog: sections "Activity page", "Memory page" and "Project page". They open
in the main window's content. The Activity and Memory icons in the sidebar's
bottom row are tinted while their page is open. Same column and groups as a
settings page, with the title and search in the header.

## Activity

- **Waiting for you** first: the approval cards in full, so they can be answered
  here.
- Then one line per action, by day: outcome tile (done, denied, failed), what,
  then which chat, project and **why it was allowed** ("without asking (Full
  access)", "after you allowed it once"), and the time. Similar commands are one
  line. Pressing a line opens the details.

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
| Only on *device* | Chats run only there. |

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
| Folder empty | Folder empty | Get the Code; without Git, Check Again |
| Waiting for another device | Waiting for another device | Try Again |
| Other files | Other files in the folder | Choose… |
| Inside another repository | Inside another repository | none, chats can start |
| Failed | Didn't work | Try Again |

Where a device says no state, the row shows the path alone. A device that can't
be reached or used shows that instead.
