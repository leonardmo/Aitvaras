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
  header values the agent chose in a mono well, Not Now and Connect. Sign-in: the page's host in `text.title2`
  and Sign In. A key: one masked field per header. Connected: quiet,
  with the tools found.
- **Declining later.** Every step after the first yes that isn't connected yet
  keeps the quiet button of the first one beside the main one, with the same word:
  Not Now on the connect card, Reject for a server on a proposal's card, where each
  has its own. This includes a check that runs, a sign-in on another device and a
  command's tools before Turn On Server. The button stays usable while anything
  runs. It removes the unfinished server, and the card goes, or only that server
  if others are on it. There is no second question: nothing that worked is lost. In
  Settings a sign-in keeps its Cancel, which only ends that sign-in; Remove
  server… is there for the rest.
- **A server's tools on a card**, however many: first one line with how many there
  are and what they may do ("312 tools: 200 Read, 100 Change, 12 Critical"; a kind
  without tools is left out). A connected server adds the first eight
  names. A command's tools, each with
  its choice, are listed up to eight. More are folded: "Show all 312 tools" opens
  a list that scrolls inside the card, and "Show less" closes it.
- **A failed try** always says why, in one plain sentence with
  `exclamationmark.circle.fill` in `state.failed`, on the card, in "Finish
  setting up" and in Settings. Never a second message for the same failure, and
  never the server's text.
  - **The key was refused:** the key step again, with "The server didn't accept
    this key." above the empty field, so it differs from the first time. The
    sentence stays until the next Connect. A first key has none: the step
    itself says that a key is needed.
  - **Anything else** (no answer in time, an error, not reachable): Try Again,
    with the saved key. Where a key can be entered, **Use Another Key** (or
    **Enter a Key** if none is saved) before it opens the field in place, and
    Connect replaces Try Again.
  - Android shows the same cards, sentences, fields and buttons.
    It can't start a browser sign-in: that belongs to the device the chat
    runs on. If that sign-in couldn't start, every other device shows why, with
    Try Again.
- **On a phone** Settings adds, switches and removes servers, but doesn't connect to
  them: a phone runs no chats, so a sign-in or key there would serve nothing. The page
  says that each device that runs chats connects by itself, and where to sign in.
  - **A command** that couldn't be checked looks the same: the sentence with its
    symbol, and Try Again.
- **A project's own list** (`ListedServersCard`): the names, where they come from,
  Not Now and Review. Review puts one card per server in the chat.
- Agents add servers through a proposal card (`transcript-and-cards.md`).
