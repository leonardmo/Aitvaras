# Projects

Decisions: D2, D11, D22.

- **A project** is a named workspace. It has:
  - one or more folders
  - instructions (sent to agents with every chat)
  - defaults: agent, model, effort, permission policy, worktree on/off
  - mirror setting (D11): all devices / selected / off
  - a device selector: where chats may run and whose capabilities they may
    use
  - "New chats run on": this device, the server, or ask
  - scopes: which Aitvaras data its agents may read through the gateway
  - MCP servers: global ones switched on or off, plus project-only ones
  - budget caps, optional
- **General** is the built-in default project. It can't be deleted.
- **Project definitions replicate to every device** (D8). Folders resolve per
  device (below).
- **One home for project settings:** a single project page with General,
  Folders, Agent setup, MCP servers and Scopes. The composer and the sidebar
  link there. There are no separate editors.
- **Folders can be added and removed at any time.** Running chats keep their
  working folder, and changes apply to the next turn or new chats. The page
  says so.

## Storage modes

| Mode | Use | On another device | Moving a chat |
|---|---|---|---|
| Git repository | code | the device's own clone | the chat's branch moves with it (bundle over the mesh; uncommitted work travels as a WIP commit and is uncommitted again on the target) |
| Linked folder | folders the user keeps in sync with their own tool; large files | a path per device, set once | the folder must exist on the target; differences ask before moving |
| Lives on one device | files that should stay put (e.g. on the server) | browsed through the mesh | the chat can only run on that device; other devices drive it remotely |

- **Moving a git chat.** Untracked files move; ignored files (build output,
  dependencies, `.env`) never do and are listed in the catch-up note. A
  target without a clone clones from the remote with its own login, at a
  path the user picks (default under `~/Aitvaras/Projects`); without a
  remote the whole repository goes as a bundle. The source keeps the
  branch and removes the chat's worktree after the Move.
- **Moving a linked-folder chat.** A fingerprint of paths, sizes and
  modification times is compared, with no built-in list of files to skip.
  Differences don't block: the card shows a summary ("14 files differ, 3
  missing on Server") with the list one click away, and Move anyway or
  Cancel. The catch-up note lists those files as not synced.
- **Picking a folder on another device.** The project's menu has a folder
  picker per online device. It browses that device's folders over the mesh,
  only what its service user can read, and offers the default
  `~/Aitvaras/Projects/<name>`, created there if missing; when another
  project there (or General) already uses that folder, the next free
  `<name> 2`, `<name> 3`, … is used. Setting a folder is a change on that
  device, so it passes that device's policy and is logged.
- **Remote file access** goes through the `files` capability, limited to
  project folders: list, info, chunked read, diff, change notifications.
  - Thumbnails come first for media.
  - Opened files land in a read-only cache.
  - Agents use the same path under the same policy.
- **Later:** remote editing (through policy, with versions), and showing
  remote project folders in Finder and the Files app.

## Agent setup per project

Project chats pick up what the folder defines: instructions files, skills,
commands, subagents, hooks and MCP servers. The setup page shows them with
their source file. Aitvaras never writes the agent's own config or the
repository for this. Repo-defined MCP servers need an approval on first use
per revision.
