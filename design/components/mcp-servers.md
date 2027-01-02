# MCP servers

Catalog: section "Settings", pages MCP servers and Add server. In
Settings under "All devices", since a server is set up once for all of them.

- **List:** one row per server with its name, its address or command, and where it
  is on in secondary text ("On in all projects", "On in Website", "On in 2
  projects", "Off everywhere"), and a chevron to its page. Add server… stands
  beside the title on the Mac and below the list on the phone. The row has no
  switch: a server is on or off in each project, and its page has those.
- **One server** (the only step deeper in Settings), from top to bottom:
  - **Its address** with Edit…, "not encrypted" where that is so. A command has
    no Edit…: a changed one comes through an agent's proposal, whose card shows
    exactly what will run. The name can't change, because agents call its tools by
    it and every mark and Always allow hangs on that.
  - **A new address on the same host** keeps the server, its key, projects and
    marks, on every device. A browser sign-in is for one address, so another path
    can ask for it again.
  - **Another host** (or port, or without encryption) is a new server under the
    old name: on in the same projects, and tools the user made stricter stay so. One
    from an agent's proposal still counts each tool nobody marked as Critical. No device
    sends it the old key or sign-in, and what was always allowed asks again, also if a device
    hears of the move only later; each device connects anew. The sheet says so
    while the address is typed. A server that only one device has can't change
    hosts: remove it and add the new one.
  - **Secrets by name**, never their value, each with Replace…. The sheet asks on
    which device: this one, or another that is online and lets this one use it, such as
    a server without a screen. The new value goes to that device's secret store and
    nowhere else; the other devices keep theirs.
  - **The first key.** A web server nobody gave a key has the row "Key", "None yet. Only
    for a server that asks for one", with Add key…. Its sheet is the one of Replace… and
    follows the same rules: one chosen device gets the key and keeps it, and a device that
    doesn't let this one use it refuses. That device first asks the server. One with a sign-in in the
    browser takes no key, because a server that names a key is signed in to on no device any
    more. Neither does one that doesn't answer clearly within 20 seconds. Clear is a working
    connection, a refusal for want of a key (401 or 403) or an MCP error, without a
    sign-in named anywhere; a page in the server's place isn't. Then the sheet stays open and says to try again. A sign-in this device keeps counts
    whatever the server says. Closing the sheet meanwhile doesn't stop the check or take the key
    back. From then on every device's page names it ("Authorization") and has
    Replace…. The row is missing for a server without encryption, for one that only
    another device has, and on a Mac that knows of a sign-in.
  - **This device's connection**, with the steps of the connect card.
  - **The projects**, each with its switch.
  - **Each tool** as Reads, Changes or Critical, up to eight, then "Show all 312
    tools". It shows what applies to a call now, or, while this device isn't connected to
    the server and for a command, the mark as it was set. Unlike on a card, where a tool nobody
    has used yet can only be made stricter, the user may also choose a looser one
    here. A mark is for the tool as it was then: if the server changes it, the row
    says "The server changed it since you set this", a Read asks like a Change until it is
    set again (like Critical on a server that came through an agent's proposal), and
    Critical stays Critical. One line below says what the modes do
    with the three.
  - **Remove server…** last, with a question.
  - What is changed here is in the activity log, without any value: also the
    projects and Remove, whose Always allow entries go with the server.
  - A switch for servers that only use this device's data, which stay on in local
    only, comes with the local-only switch itself (#516). Until then it would do
    nothing, so no app shows it.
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
  - **A command** that couldn't be checked looks the same: the sentence with its
    symbol, and Try Again.
- **On a phone** Settings adds, switches and removes servers, but doesn't connect to
  them: a phone runs no chats, so a sign-in or key there would serve nothing. The page
  says that each device that runs chats connects by itself, and where to sign in. A server's
  page there offers only the user's other devices for Replace… and Add key…, since the phone
  keeps no key, and neither button while none can be reached. It lists the
  tools somebody marked, on any device: only a device that connects knows the others.
- **The Linux server** has no pages. What is changed on another device's page applies
  there too, and it gets its key with Add key… or Replace… from one of them.
- **A project's own list** (`ListedServersCard`): the names, where they come from,
  Not Now and Review. Review puts one card per server in the chat. Both apps show
  it, also for a chat on another device: that device reads its own folder and
  remembers the answer. It goes while the device is away.
- Agents add servers through a proposal card (`transcript-and-cards.md`).
