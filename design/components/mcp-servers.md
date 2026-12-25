# MCP servers

Catalog: section "Settings", pages MCP servers and Add server. In
Settings under "All devices", since a server is set up once for all of them.

- **List:** icon tile, name, where it runs and for which projects in secondary
  text ("unencrypted, home network" where that is so), an on/off switch, and a
  chevron to its page. Add server… below.
- **One server** (the only step deeper in Settings): command or address with
  Edit…; secrets by name, never their value, with Replace…; a switch for
  servers that only use this device's data, so they stay on in local only; the
  projects; and each tool as Reads, Changes or Critical. Remove server… last.
- **Add:** a sheet with name, web address and project. Connect tries it; a
  sign-in, a key or a problem then shows in the server's own group, with the
  steps of the chat's card. A server that runs as a command comes through an
  agent's proposal for now.
- **The connect card** (`ConnectCard`; gallery section "Connecting a server"):
  one card whose title and buttons change with the step. Asking: address and the
  header values the agent chose in a mono well, Not Now and Connect. Sign-in: the page's host in `text.title2`,
  Cancel and Sign In. A key: one masked field per header. Connected: quiet,
  with the tools found.
- **A project's own list** (`ListedServersCard`): the names, where they come from,
  Not Now and Review. Review puts one card per server in the chat.
- Agents add servers through a proposal card (`transcript-and-cards.md`).
