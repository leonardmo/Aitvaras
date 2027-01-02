# Projects

Decisions: D2, D11, D22.

- **A project** is a named workspace. It has:
  - one or more folders
  - instructions (sent to agents with every chat)
  - defaults: agent, model, effort, permission policy
  - for git projects, where chat worktrees go (default
    `~/Aitvaras/Worktrees/<project>/`; see [chat.md](chat.md), "Git,
    worktrees, forge")
  - mirror setting (D11): all devices / selected / off, replicated;
    "selected" keeps copies only on the named devices (name the server
    too for it to pass them on)
    ([devices-and-sync.md](devices-and-sync.md))
  - a device selector: where chats may run and whose capabilities they may
    use
  - "New chats run on": this device, the server, or ask. A named device comes
    first. Otherwise a chat starts on the device in the user's hand if that has
    agents and the project's folder, else on the device the project was created
    on (the one that got its first folder), else on one with its folder that can
    be reached. The phone runs no agents, so there a project starts on the
    device it was created on, never just on the first in the list. That stays
    so while the device is away or doesn't let the phone run chats: the page
    says so, with **Allow…**, instead of quietly starting somewhere else.
  - scopes: which Aitvaras data its agents may read through the gateway
  - MCP servers: global ones switched on or off, plus project-only ones
  - budget caps, optional
- **General** is the built-in default project. It can't be deleted.
- **Project definitions replicate to every device** (D8). Folders resolve per
  device (below).
- **One home for project settings:** a single project page: name and
  instructions, folders, files and devices, what new chats start with, MCP
  servers, linked projects and what is always allowed (agent setup and scopes
  come later). The composer and the sidebar link there. There are no separate
  editors.
- **Every project has an icon** from the glyph set (`design/glyphs.json`), the
  same on every device. Aitvaras picks one whose words fit the project's name,
  without a model; where none fits, the agent that names the project's next
  chat picks one in the same step. The user can choose another, or go back to
  Aitvaras' pick with **Automatic**. The user's choice always wins.
- **New Project…** opens the same page, empty. It needs a name and a folder on
  at least one device; this Mac's is preset to `~/Aitvaras/Projects/<name>` and
  created if missing. It has the files, where new chats run and copies of chats,
  too; Git is preselected when a chosen folder is a repository. Nothing exists until **Create Project**, and leaving the
  page keeps what was typed. If a setting fails after that, the project stays
  and the page shows what to set again.
- **No folder yet:** a project without a folder on any device, for example one
  whose folder was removed, shows "Choose the folder agents work in" where the
  message field is. A device without one asks for it when it's picked for a
  chat.
- **Folders can be added and removed at any time.** Running chats keep their
  working folder, and changes apply to the next turn or new chats. The page
  says so.
- **Delete Project** is in the sidebar's project menu. The one-time
  confirmation gives the number of memories moved to Trash. Project
  folders and their files stay on their devices. A project with known
  chats can't be deleted. If a chat arrives later from an offline device,
  it stays readable under **Chats without a project** and keeps its
  original project scope.

## Storage modes

| Mode | Use | On another device | Moving a chat |
|---|---|---|---|
| Git repository | code | the device's own clone, downloaded by itself | the chat's branch moves with it (bundle over the mesh; uncommitted work travels as a WIP commit and is uncommitted again on the target) |
| Linked folder | folders the user keeps in sync with their own tool; large files | a path per device, set once; Aitvaras copies nothing | the folder must exist on the target; differences ask before moving |
| Lives on one device | files that should stay put (e.g. on the server) | viewed over the mesh | no Move: the chat can only run on that device; other devices drive it remotely |

- **The storage mode** is set on the project page ("Files") and
  replicated; a new project whose folder is a repository starts with Git,
  any other with a linked folder ("I sync it myself" in the apps), and General
  always uses that.
  A project that becomes one device's runs its chats only there: chats
  that began on another device stop taking messages there (and can't
  move) until the setting changes back.
- **Copying the files to the one device** (#614). If that device's folder is
  empty and another device has the files, its row offers **Copy Files**.
  Only the user's word starts it, there or from a device that may use it:
  not a folder that was just chosen, not a chat, not a synced change. Once
  asked for, it goes on like a download, also after a restart and when the
  device with the files comes back.
  - **From:** the device the files were copied to last, else the one that had
    them first, and only that one. It lists the folder anew for each try.
  - **Who gets them:** only the device the project is set to live on, and
    only if the device with the files agrees: that device may use it (D35),
    or its own user said there that the project is to live on the other one
    (by choosing "Only on" there, or by asking for the copy from there). That
    the synced settings say so is not enough, since any device can write
    them, and a yes to a git project's code is no yes to every file. It ends
    with every change of where the project lives, from any device, and when
    the permission to use the device is taken away.
  - **What comes:** every file, hidden and ignored ones such as `.env`
    included, with its time, whether it can be run, and whether only its owner
    may read it. Of a git repository the branch that is checked out comes with
    its history and address, and work that isn't committed stays uncommitted.
    Links that are part of that commit come back from the history, and
    nothing else is checked out from it, so no filter of the repository (such
    as Git LFS) runs. Other
    branches, hooks, git settings, other links and empty folders don't come
    along, and a repository inside the folder comes as plain files without
    its own history. The files on the first device stay.
  - **Safe like a download:** the same hidden folder, the same wait for chats
    and Moves, the same end when a permission is taken away, never over
    existing files. Every file is checked by size and hash. One that changes
    or can't be read ends the copy, which says which one in the words of the
    device that has it; it can be tried again.
  - Both devices' policies decide, and both log it.
- **The code on each device.** A git project works on every device it has a
  folder on, without steps by hand (#614).
  - **What starts a download:** the user on that device, a device that may
    use it (D35) or a chat that starts there. Giving the project a folder on
    a device, or changing the project to Git, asks all of them. The project's
    synced settings never start one: they only say where the code would come
    from, and are trusted as much as the project's synced instructions.
  - **Where from:** the repository's address, with the device's own git
    login. Without access, or without an address, another device that is
    online gives its current branch as committed, as a bundle over the mesh.
    It does so for a device that may use it, or one its user put the project
    on, from any of their devices. That ends when they take the project off
    it from another device, or take away its permission to use this one. Taking
    away always counts: that they put it there before, on a device that was
    off, doesn't undo it when it arrives late, but doing it again does.
    A download that a device asked for stops at once when that device's
    permission ends. A request for permission gives nothing, and a no to it
    takes nothing away.
    Work that isn't committed or pushed, ignored files such as `.env`,
    and submodules don't come along.
  - **The address** is kept with the project, so setup works while the first
    device is off. The first device with the repository records it from
    `origin`; changing the project to Git there again renews it. It is data:
    only `https`, `http`, `ssh`, `git` and `user@host:path` addresses count,
    everything that could be an option or run a program is refused, and
    passwords, tokens and queries are removed before it is stored, synced,
    shown or logged. No hooks or settings come from the repository.
  - **Existing files are never touched.** The code arrives in a hidden folder
    beside the project's and replaces that one only while it is empty. A
    download that breaks off leaves nothing. It waits while a chat works in
    the folder or a Move is arriving there, and puts nothing down if the
    device that asked lost its permission meanwhile. If the server couldn't be
    reached, it is tried again after a minute, then less and less often, and
    whenever the user asks. The other devices are asked again when one comes
    online.
  - **Each download and each device given the code** passes the policy of the
    device that does it and is in its activity log.
- **How a folder stands,** per device: Ready; Downloading; Needs sign-in (the
  server doesn't let the device read the repository); Folder empty; Waiting
  for another device; Other files (the folder has files that aren't the
  repository); Inside another repository; Failed. All but the first two say
  what is missing and how to go on. Any repository in the folder counts as
  the project's: a fork, or the same one over SSH, has another address.
- **A chat never starts in an unexpectedly empty folder.** While the code is
  on its way, its first message waits in the queue, the chat says why, and it
  starts by itself (in its own worktree if it was to have one). A chat that
  was stopped or failed is asked to send again once the code is here. With other
  files in the folder of a git project, or an empty linked folder although
  another device has files, it doesn't start and says so. A new project's
  empty folder is fine.
- **A folder inside another repository** that doesn't track it: agents are
  told that the history git shows there isn't the project's.
- **Moving a git chat.** Uncommitted work, untracked files included, goes
  as a WIP commit in a bundle that carries only the chat's branch; the
  target checks the bundle (`git fsck` on fetch) and uncommits the WIP.
  Both devices hash the bundle in chunks, and the target writes chunks
  straight to disk.
  Git checks every object that arrives with its strict rules; the user's own
  exceptions (`fetch.fsck.…`) don't count here.
  Ignored files (build output, dependencies, `.env`) never move and are
  listed in the catch-up note. Git hooks never run during a Move.
  - A target without a clone clones from the remote with its own login,
    at the project's folder there or one the user picks; without a remote
    the whole branch goes as a bundle. It is the same clone, with the same
    rules for the address, as "The code on each device". A Move waits while
    the project's code is being downloaded there.
    While it makes the repository in an empty folder, new messages there
    wait until it's through, and it is refused while a chat works in it: a
    Move that fails takes the repository away again. It removes only what
    it wrote itself. If somebody changed files or made commits meanwhile,
    the repository stays.
  - An existing clean checkout advertises its tip and recent refs. The
    source excludes shared history from the bundle and skips the bundle
    when the checkout already has the incoming tip. If the advertised
    history disappears before the Move, it fails and can be retried.
    A clone with changes of its own refuses before anything freezes.
    Only one git Move arrives in a project at a time; a second waits.
    A branch of the same name that isn't an ancestor of the incoming one
    is never overwritten: the chat continues on `<branch>-moved-2` (or the
    next free number) and the note says so.
  - The source keeps its branch. A chat with a worktree moves its own
    branch; the target gives it a worktree only if another chat is already
    working in its checkout (the same rule as starting a chat), otherwise
    the chat continues in the target's checkout on its branch. The source
    removes the chat's worktree once the Move commits.
- **Moving a linked-folder chat.** A fingerprint of paths, sizes and
  modification times is compared, with no built-in list of files to skip.
  Differences don't block: the card shows a summary ("14 files differ, 3
  missing on Server") with the list one click away, and Move anyway or
  Cancel. The catch-up note lists those files as not synced.
- **Picking a folder on another device.** The project page has a folder
  picker per online device. It browses that device's folders over the mesh,
  only what its service user can read, and offers the default
  `~/Aitvaras/Projects/<name>`, created there if missing; when another
  project there (or General) already uses that folder, the next free
  `<name> 2`, `<name> 3`, … is used. Setting a folder is a change on that
  device, so it passes that device's policy and is logged.
- **Viewing files on another device.** A project that lives on one device has
  its files on the project page of the others: folders, names, sizes and
  times, and a file opens in the device's own viewer.
  - Only for a device that may use the one with the files (D35), only inside
    that project's folder, and only to read. Links aren't followed and `.git`
    isn't shown; hidden files are on request.
  - An opened file is a read-only copy in a cache that the next start empties.
    Giving a file and receiving it pass both devices' policies and are logged;
    looking through folders isn't.
  - Pictures in the answers of a chat there work the same way (`chat.md`,
    "Readable answers").
- **Later:** remote editing (through policy, with versions), thumbnails,
  agents reading files on another device, and showing remote project folders
  in Finder and the Files app.

## Linked projects

A chat can use another project's files without copying them, so there is
one version to maintain (#225).

- **Table of contents.** The other project's files and the headings of its
  notes, read from its folder on this device each time, so it is never out
  of date and nothing of it is stored or synced. Hidden files, links and
  what `.gitignore` excludes are left out, and can't be read either.
- **Finding a match.** An agent can ask whether another project fits its
  task. The search runs on the device and tells the agent only the matching
  projects' names.
- **Approval.** The user gets a card naming both projects. Until they allow
  it, the agent sees nothing else of the other project, table of contents
  included. Ignoring the card is fine: the chat goes on without it.
- **The link.** Once allowed, chats in the first project can read the second
  one's files and table of contents, but not change them, and not its
  memories or chats. It works in that direction only and stays until the user
  removes it on the project page. Links can be added there too. An agent can
  ask only for its own project, and not again in a chat after a no,
  until the user picks Allow Again there. The
  link is about Aitvaras's own tools: which folders an agent's shell can
  open is up to the sandbox ([agents.md](agents.md)).
- **Where:** the linked project's folder has to be on the device the chat
  runs on. Reading it from another device comes later.
- **A new chat there.** An agent can propose to continue work in the other
  project. The card shows the full first message before it's sent. The chat
  starts with that project's defaults for new chats and gets no link back.
- **Local-only projects** (planned) are a project setting that comes with local models:
  their chats run on local models only. Other projects' chats can't find
  them or ask for them, and aren't told they exist. Only another local-only
  project can.

## Agent setup per project

Project chats pick up what the folder defines: instructions files, skills,
commands, subagents, hooks and MCP servers. The setup page shows them with
their source file. Aitvaras never writes the agent's own config for this, and
in the repository only one thing: a skill the user approved on its card (below). Repo-defined MCP servers need an approval on first use
per revision.

**An agent adds or changes a skill by asking** (#195). The folders a CLI loads
skills from are read-only in the sandbox, because whatever is in them runs in
every later chat. So an agent proposes the skill like any other change (D16,
`write_skill`), and Aitvaras writes the file after the yes, in no other way:

- The card shows the whole text as it is, and for a skill that is there already
  which lines come and go. It says so when the skill's header sets more than its
  name and description, or when it has commands that run as soon as it is used.
- Only for the agent's own project, in the folder its chat works in, and for its
  own kind of agent: `.claude/skills` or `.agents/skills`. It is a change in the
  working copy like any other, to commit or to discard.
- A text whose header Aitvaras can't read for sure is refused, as is one with
  hidden characters or over 12 KB. Nothing is written through a link, and
  nothing once the file is no longer the one the card compared with.
- Not in Lockdown. Chats that run already keep the skills they started with.
- Skills for every project, and skills that come with more files, stay the
  user's own to install.
