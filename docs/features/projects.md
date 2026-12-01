# Projects

Decisions: D2, D11, D22.

- **A project** is a named workspace. It has:
  - one or more folders
  - instructions (sent to agents with every chat)
  - defaults: agent, model, effort, permission policy, worktree on/off
  - mirror setting (D11): all devices / selected / off
  - a device selector: where chats may run and whose capabilities they may
    use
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
| Git repository | code | the device's own clone | the chat's branch moves with it (bundle over the mesh; uncommitted work becomes a WIP commit) |
| Linked folder | folders the user keeps in sync with their own tool; large files | a path per device, set once | allowed only if the folder exists on the target and matches a small fingerprint |
| Lives on one device | files that should stay put (e.g. on the server) | browsed through the mesh | the chat can only run on that device; other devices drive it remotely |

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
