# Changelog

Notable changes per release. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/) as described in D32
([docs/DECISIONS.md](docs/DECISIONS.md)).

## [Unreleased]

## [0.4.0] - 2027-01-02

### Added

- **Agents work with GitLab as with GitHub:** they read issues, merge requests, pipelines
  and job logs of the project's own repository, fetch from it, and comment, review and
  push the chat's own branch with your login (`glab`), by the same rules. The sign-in is
  in Settings beside GitHub's, and `aitvarasd login glab` on a server.
- **Files between your devices:** an agent or you can send any file to another of your
  devices: a PDF, a picture, an app build. It arrives with a notification that opens it,
  also later when the device was away. Nothing opens or installs by itself: an app
  package on the phone goes to Android's own installer after you confirmed it. Each
  device has a switch, **Receive files**, and a server lists its files with
  `aitvarasd files`.
- **Your servers, asked once:** an agent works on one of your servers after one yes for
  the chat or the project, not one for every command. The yes is bound to the server's
  identity, and a changed one asks you again. Deleting, restarting and passwords still
  ask or go to the reviewer, and the chat lists its servers with End.
- **The Android app is part of the releases** as a signed APK, and updates itself:
  Settings, This phone, Version. Android asks once more before it installs. Coming from a
  debug build, it is a new app that has to be paired again; `docs/INSTALL.md` has the
  steps.
- **Choose the account a subchat runs on:** the start card has a row for each of your
  accounts and names the one it will use. Agents see each account by your name for it,
  with its own limits, and can propose one.
- **Run suggested commands on another device:** the Run button now also works in a
  chat on another Mac or on a server, from the Mac and from the phone. The command
  runs on the device that has the chat, with your rights there and only after your
  click, and the phone has the terminal too. If the connection is lost, the command
  goes on and Stop still reaches it. Servers that are already installed need the new
  service file for `sudo` in such a command (`deploy/README.md`).
- **Pictures from other devices:** a chat that runs on another device now shows the
  pictures in its answers, on the Mac and on the phone. Those up to 2 MB load by
  themselves; larger ones, and all of them on a metered connection, after a tap.
- **Decided cards say how, and where:** "Allowed on Phone: npm test" instead of
  "Answered", on every device. Activity says it too, and for your servers what each
  one got.
- **The log of every device:** Activity on the Mac and on the phone can show the log
  of a server or another Mac, with search and Explain. Until now a server's log could
  only be read on the server.
- **Build caches of other devices:** a project's page shows what agents' builds
  downloaded on each device, with Clear, on the Mac and on the phone.
- **Allow Command for a server's folder:** a command for chats on Pi can be allowed for
  a project whose folder is only on another device, now also from the phone.
- **A new chat on another device from the Mac** can start with files and in its own
  worktree, as from the phone.
- **Changes of chats on other devices:** the Changes view with diff, Commit, Discard,
  Push and pull requests now works for chats on a server or another Mac, and on the
  phone, which also shows the branch of a chat's own worktree.
- **A project's own MCP servers on other devices:** the offer to review the servers in
  a project's `.mcp.json` now also comes in chats on a server or another Mac, on the
  Mac and on the phone.
- **Activity names the chat** an action happened in.
- **Notifications on the Mac** also come for chats on your other devices, and a click
  opens the chat.
- **Search on the Mac** finds chats by their title and shows the text around a match.
- A project can be renamed from its menu on the Mac.
- **A page for each MCP server** in Settings, on the Mac and the phone: change its
  address and keep its key, give any of your devices its key, a Linux server too, and set
  each tool to Reads, Changes or Critical. A server that moves to another host never gets
  the old key, sign-in or Always allow.
- **Local models whose size isn't known** can be picked: the next message loads the
  model and checks.
- **The phone catches up with the Mac:** a chat has Compact Now, Copy message, drawn
  formulas and the ways out of a usage limit.
- **A chat says when it continues by itself:** "Continues by itself at 14:30" or
  "Waiting for a subchat" above the message field, with Don't Continue. "Don't Start by
  Itself" in the chat's menu turns it off. New on the phone.
- **Commands on your servers are explained** in one sentence too, like any other command.
- **A project's settings in one click:** a cogwheel beside the project in the Mac's
  sidebar and at the top of an open chat, on the phone too.

### Changed

- **The row under the message field is calmer.** Full access is one red button with ∞ or
  the minutes left, and its menu starts with End Full access. The Mac shows its own name
  only as an icon, mic, Send and Stop sit together, and the pause button is gone. On the
  phone one button opens the chat's settings, not two.
- The activity panel is as flat as the other cards.
- Usage no longer has a sentence about the pace: the tick on the bar says it, and on the
  Mac its tooltip has the words.
- On the Mac, the bar that says another chat waits for you also shows while you look at a
  chat's changes.
- The dialog that deletes a chat says when a command still runs in it.
- **Context and speed of a local model** are there from the start of a chat and change
  after every step, not only when the whole answer is done. They also last through a
  restart.
- **The whole answer first, then a short box:** an answer is no longer cut in two. What
  the agent did in short, the changed files and the checks stand in a box below it,
  which is amber when something is still open. Its links, lists and code are formatted,
  and each link names the site it goes to.
- **Activity on the Mac** starts with the newest, grouped by day, as on the phone. A
  denied action no longer looks like a failed one.
- An answered plan is one line; Show opens its text.
- **Deleting a chat** asks once in a dialog where you are, not with a card in Activity,
  and stops a running chat first.
- **A subchat's task and "Continue where you stopped."** are quiet lines now, not
  messages that look like yours.
- The card that starts a subchat has the same model picker as the message box.
- Devices in the Mac's Settings show their state and how many chats run.
- The dialog that deletes a memory for good says which one.
- A tool you marked Critical stays Critical when its server changes it.
- **Always allow for an MCP tool is for that one server.** Those you gave before this
  version ask once more. Removing an MCP server also removes its entries, and adding, removing and
  switching one is in Activity.

### Fixed

- The Mac app no longer quits when the box at the end of a turn gets fewer lines while it
  is on the screen.
- **A memory saved after an answer** no longer makes the chat say that the turn ended
  without one (#683).
- **Aitvaras on the Mac no longer quits at midnight.** On the phone, "Today" in an open
  Activity page now becomes "Yesterday" at midnight, too.
- **Going on after the right usage limit:** when Codex doesn't say which limit it
  reached, the chat now waits for the one that is nearly or fully used, not for the
  weekly one. It corrects itself when newer numbers arrive, and the Mac and the phone
  say which limit it is and when it resets, with the day when that isn't today.
- **Steps keep up with the work:** in long tasks the agent is reminded to update its
  list of steps, without an extra request and without a line in the chat.
- A command you approved shows its live output in the activity panel again, and the
  time the agent thinks starts when the command ends.
- Renaming a chat on the Mac and keeping the old name no longer replaces the one its
  agent gave it meanwhile.
- **A new chat keeps what you wrote it for** on the phone: text for a local model never
  goes to a cloud agent when the model's server disappears, a device is chosen as soon as
  one is known, and "Own worktree" isn't taken along to another project.
- Ask comes back when Full access for a new chat ends because you changed the device.
- A double tap on Send to Chat sends a command's output once.
- A card that nobody answered before its agent crashed no longer turns into "Answered"
  when the agent asks again.
- On the phone, a pressed notification that waited for its device no longer takes you
  away from the page you went to meanwhile.
- **No false alarm for a slow local model:** a chat no longer says "No sign of life"
  while the model loads or reads, as long as its server answers.
- **A subchat runs on its parent's account.** Until now it took the oldest account of
  its agent, also when the chat ran on another one. Where the parent's account isn't
  available, the card says which one is used instead.
- **An MCP server that crashed starts again** with the next call, or half a minute
  after its last start if it crashed right away. Until now it stayed away from every
  chat until Aitvaras was restarted.
- **Stop always stops.** An agent that ignores Stop ends after 5 seconds, with its
  process, instead of showing as running for up to a minute or working on unseen. A
  Stop right after Send no longer leaves the chat running with nothing in it.
- **A waiting message edited into a command**, such as `/review`, waits for a turn of
  its own instead of going into the running one.
- **macOS no longer slows down running chats** when the Mac app is in the background.
  An idle app still rests, and the Mac sleeps as before.
- **The Mac finds your other devices at once** after it wakes up or changes networks.
- **Only agents that can run are offered on other devices.** One whose accounts you
  removed was still offered there, and its chat then failed to start. Add Agent… now
  shows the install command for another device, and on the phone a new chat's model
  list fills in as soon as the device has told it.
- **A chat from a newer version of Aitvaras says so.** An app that can't read what
  another device sends asked for it again without end and showed nothing. It now tells
  you to update this device.
- **Agents know the chat's mode:** every message says which one it is and whether
  commands run in the sandbox. After a change to Full access an agent looked for the
  tool to leave the sandbox, which was gone, and kept to limits that no longer held.
- **The first start after an update no longer waits for the search.** On a device with
  many chats it could take over a minute. The index is now made while the app runs.
- **Pairing and unpairing leave nothing half done.** A pairing that fails no longer
  shows the device as removed, a device you unpair while it lets this one in isn't
  removed for all your devices, and when Stop Waiting can't be stored, the device says
  so and goes on waiting.
- **A chat you move keeps its model** and effort where the other device has them, or
  takes the newest of the same kind there. Until now it went on with the default one.
- **A Move that fails deletes only what it brought.** What you or a program put into the
  new folder meanwhile stays.
- **Cancel on an agent switch** that waits for your choice also lets the messages behind
  it go on. For a chat on another device, a line says that the message's files stayed
  there.
- **Settings search finds** Agents, Agent versions, Model servers, Web search and
  Dictation.
- **Android:** opening the app counts as being there at once, so other devices hold back
  their notifications also right after a cold start.
- **"No sign of life" leaves the Notification Center** once the chat goes on or you
  stop it.
- **Quitting while an agent starts** ends that agent too.
- **A new chat starts on the account you used last** in its project, not always on the
  agent's first one.
- **With a local model picked for the next message,** a chat in Full access says that
  the next turn runs in the sandbox, and leaves Full access when the turn ends.
- **Local models that can't call tools** are no longer told to use Aitvaras's tools.

### Security

- **More of the agents' own folders are read-only in the sandbox,** except part of it
  in the Docker image: what Claude Code keeps for background sessions, uploads and
  mods, and Codex's folder for hook scripts and the programs it installs. After
  updating the Docker image, prepare two more entries in its volume as root, or its
  agents won't run (`deploy/README.md`, "After updating").
- **An agent in the sandbox can't read `adb`'s key.** Work on a connected phone goes
  through a command you approve outside the sandbox, as before.
- **An agent in the sandbox can't read the password files of Postgres and MySQL** in your
  home folder. A command that needs them goes through one you approve outside the
  sandbox.
- **Mac:** Codex and Pi can't change the folder with your saved passwords, also when a
  chat's project is your whole home folder.
- **Linux:** when a command ends, the programs it left in the background end too, and a
  command in the sandbox can't read the arguments of your other programs.
- **Removing a device also ends what it was introduced with,** so that it can't come back
  through another device.
- **An agent that proposes an MCP server leaves more fields for you to fill in:** every
  one whose name sounds like a credential, such as `APIKEY` or `PGPASSWORD`, and an
  address with a login in it.
- **Mac:** a release and `make install-mac` check every setting that keeps updates
  signed, not only some of them.

## [0.3.1] - 2026-12-31

### Added

- **Dictation:** speak instead of typing in every message box, on the Mac and the
  phone. The sound never leaves the device. The speech model is a download of
  669 MB, once per device and only after your yes.
- **Run a suggested command:** on the Mac, a command an agent suggests has a Run
  button. It runs in a terminal beside the chat with your own rights, and only your
  click starts it. The agent sees the output only when you press Send to Chat. For
  chats that run on that Mac.
- **Cards say what a command does** in one plain sentence, written by a small model
  of the chat's own agent. It can be wrong and decides nothing. You can choose the
  model or turn it off in Settings, Chats; for local models it is off until you turn
  it on. Explain does the same for commands that already ran.
- **GitHub without cards:** agents read issues, pull requests and checks of the
  project's own repository and fetch from it. They can comment, review and push the
  chat's own branch with your GitHub login: in Ask you decide, in Auto the reviewer
  does. In Full access an agent can do this without asking you.
- **What a project's builds need:** a setup command that runs in each new worktree,
  and agents can propose a host the project's builds always need. The Mac's project
  page shows the size of the build caches and clears them.
- **Local servers for agents (Mac):** a command can get the local ports it needs, such
  as a dev server and the tests against it. Stop above the message box ends it.
- **Agent versions:** a device's page shows which Claude Code and Codex its chats
  run and whether a newer one is there. Update gets Aitvaras's own copy from the
  maker, checks it and tests it before chats use it. A running turn finishes on the
  old one, and its chat switches with the next message. You can go back to the version before, install a missing one from Add
  Agent, and do all of it for a paired device after approving its card.
- **Steps from Claude Code and Pi:** on a longer task the activity panel now shows
  the agent's steps and how far it is, as it did only for Codex.
- **Outdated agents:** a chat says once per version when its device needs a Claude
  Code or Codex update for a newer model, and keeps saying it when the version there
  is too old for Aitvaras. The card leads to the page with the update.
- **Answer from any chat:** when another chat needs you, a small bar in the open one
  says so. It opens the whole card on top, with the chat and device it is from, one
  after the other. Nothing takes the keyboard, and a card that just appeared can't be
  answered by accident.
- **Notifications the system blocks:** Settings says when macOS or Android keeps them
  back, with a button to the right page.
- **Android app** (not part of the release's downloads yet): swipe right to leave a
  chat, search in Settings, signing in an agent in its account's row, adding a server
  and connecting it from one card, clearing old activity, a backdrop of your own
  colors, and the same marks in the chat list as on the Mac.

### Changed

- **Quieter notifications:** while you are active in Aitvaras on one device, your
  other devices wait up to two minutes before they notify you about a chat, and stay
  quiet if you react.
- **How many answers wait for you:** the number on the Mac's Dock icon now also counts
  questions, plans and proposals, and the phone says it in one silent notification.
- **A message sent while the agent works** waits above the composer and goes out
  when the turn is done. Two buttons on it send it in between, or interrupt the
  agent. Before, it went into the running turn at once.
- Chats and devices that can't be reached say why.
- A click on a chat's title renames it, and Settings has a cogwheel.
- The Android app needs Android 13 or newer.

### Fixed

- **Mac:** pictures in an agent's answer show again when a chat on that Mac works in a
  worktree or a subfolder.
- **Mac:** a chat with a waiting card opens at its end.

### Security

- **Mac:** a command in the sandbox can no longer read the arguments and environment
  of your other programs.
- **Mac:** when a command an agent runs with extra hosts or outside the sandbox, after
  a yes for that one command, ends, the programs it left in the background end too.
  An app or service it had macOS start stays.
- **Mac:** MCP servers, git and its hooks no longer act under the macOS permissions you
  gave Aitvaras, such as the microphone or your Documents folder. macOS may
  ask again in the program's own name.

## [0.3.0] - 2026-12-28

### Added

- **Subchats:** a chat can hand parts of its work to subchats, on any of your
  devices. The agent proposes one and you change its text, device, agent and model
  before it starts, or you start one yourself with New Subchat. They stand under
  their parent in the list. The parent shows how far each one is, its approvals and
  questions can be answered there too, and its result arrives by itself. Stop All
  stops the chat with all of its subchats.
- **Local models in chats:** pick a model of your own model server, such as
  Ollama, in a chat's Model chip. **Pi** runs it; it comes with Aitvaras on the
  Mac and the server, and the Agents page shows its version and its licenses.
- **Git projects on every device:** choose Git for a project's files and each of its
  devices gets the code by itself, from the remote or from another of your devices.
  The project's page shows how every device's folder stands and what is missing.
- **Files of a project on one device:** look at them from your other devices, or
  copy them to the device the project moves to.
- **Write to an agent while it works:** a message goes into the running turn and is
  read at the agent's next step. You can still send it after the turn, or stop
  and send.
- **The newest model by default:** choosing "Opus" means the newest Opus. An older
  chat keeps its model and offers the newer one, and a device whose Claude Code or
  Codex is too old for it says so.
- **Every usage limit** your account has, also those of a single model, with the
  account's name.
- **Ask to use a device:** a device without permission can ask, and you say yes on
  one that may decide. Every device can have a name of your choice.
- **Sensitive memories for local models:** a chat that uses one is marked "Local
  models only", and only you can lift that.
- **Projects** have an icon and an order you set by dragging, and chats without a
  name get one.
- A proposal you turned down stays in the chat with **Allow Again**.
- **Always allow one command** in a project's chats on Pi, such as `npm test`.
- **Use a Mac from your other devices:** a phone you allowed can run and steer chats
  on a Mac, not only on a server.
- **Android app** (not part of the release's downloads yet): chats, approvals,
  memory, projects and settings of your devices on the phone. Agents run on a Mac
  or a server, not on the phone.
  It stays connected in the background, so a chat that needs you can say so.
  Settings switches that off.
- Connect a hosted MCP server from one card in the chat, or with Add Server in
  Settings: sign in in the browser, see its tools, and the agent carries on. A
  key is asked for only if the server has no browser sign-in, and a sign-in
  that ended shows a card with Sign In Again.
- A server you approved can still be declined until it is connected: during the
  check, at the sign-in, at the key and after a failure. That removes the unfinished
  server and its saved key or sign-in.
- A chat in a project with an `.mcp.json` offers once to look at the servers it
  lists. Nothing from that file is added or started without your approval.
- Mac: a finished turn ends with a short summary: what was done, the changed
  files, the tests that ran and what is still open.
- **Chats go on after a network outage.** The device that runs a chat with
  Claude Code or Codex notices when its network goes, comes back or changes. If
  the agent then stays silent, the chat continues by itself and says so.
- **Local models search the web** with a service you set up on the device's page:
  your own SearXNG, or Brave, Exa or Tavily with your own key. The key stays in
  that device's secret store.
- **Agents read any public web page:** Aitvaras opens it for them, without a
  card in Auto. Pages on your own device or network stay closed.
- **Commands can reach other hosts:** an agent can ask to run one command with
  the hosts it needs, such as a download. In Auto the reviewer lets ordinary
  downloads through without a card. Sending your data, paste services and
  running a download come to you. The host is open for that one command only,
  unless you choose "Always allow this host".
- **Web access** in Settings, Chats turns web search and page reading off.
- The activity panel shows what the agent is thinking about, and its last steps
  with their results when it says nothing.
- Mac: a chat shows when its agent doesn't get on: no sign of life for two
  minutes, no network, or a provider that doesn't answer. **Stop and continue**
  restarts a silent agent where it was.
- Mac: every chat keeps its own unsent message with its files, and so does a new
  chat in each project, also when the app closes or updates. A pencil in the
  sidebar marks chats with a draft. Drafts stay on the Mac.
- **Full access without a time limit:** choose "Until I turn it off" instead of
  "For an hour". It holds for that one chat, also after a restart, and ends with
  one click. The Mac's sidebar marks chats in Full access.
- **Chats on local models say what can go wrong:** once at the start, in the mode
  menu, and before Full access. Full access keeps the sandbox there. Leaving it
  is a choice of its own, with a stronger warning, and ends with Full access.

### Changed

- **The Mac app is called Aitvaras everywhere** (`app.aitvaras.mac`), no longer
  "Aitvaras Next" anywhere. A copy of 0.1.0 or 0.2.0 can't update itself to this
  version. To keep its chats, memory and settings, before the new one starts for
  the first time: quit it, delete the app, and copy
  `~/Library/Application Support/Aitvaras Next` to `Aitvaras`. If there is an
  `Aitvaras` folder already (from the first Swift app), move that one away first.
  When the new app shows your chats, and before you start one, move the older
  folders into `Aitvaras/before-rename` or delete them: agents are kept out of
  the folder in use and everything in it, not of folders next to it. Saved keys
  and sign-ins of MCP servers are entered again. The Mac gets a new device key:
  remove its old entry on your other devices and pair it again.
- Mac: chats are easier to read. One panel at the end of the chat shows what
  the agent does, and commands and in-between messages are in its details.
- Mac: what needs you, configuration proposals included, is right below that
  panel, with "1 of 3" when several wait.
- In Aitvaras's chats, Claude Code no longer updates itself in the middle of your
  work. Update it yourself for now, as you installed it.
- A chat's mode counts from the agent's next step, not from its next turn.
  Choosing Full access also lets the ordinary requests that wait go through;
  critical ones stay. Ending it while the agent works outside the sandbox makes
  that turn ask about everything.
- **Auto asks less:** Claude Code's web searches and visits to ordinary web
  pages run without a card or a review. An address that looks like it carries
  a secret or a lot of data, or that isn't a public website, still goes to the
  reviewer.
- The Auto reviewer reads actions of up to 60,000 bytes (8,000 characters
  before). A longer one comes to you with a note instead of "The reviewer
  stopped this", and its card shows the whole call.
- A card for a command starts with the agent's reason, marked as the agent's own
  words that nobody checked. Long commands show their first three lines, with
  **Show all**; what makes a command risky always shows.
- The summary of a finished turn counts commands with a warning in one quiet
  line and no longer lists them. Red is only what the reviewer would have
  stopped, and a command with a warning that failed.
- A command that runs over `ssh` says "Runs on another computer", with its name
  when the command is a plain `ssh host …`, instead of "Works outside the project folder".

### Fixed

- An approval card no longer runs out while you are away. If the agent gives up
  waiting anyway, or its connection closes, the card goes away, a late Allow runs
  nothing, and the chat says so.
- In the sandbox on the Mac, commands with a here-document (`<<EOF`) failed.
- Mac: a second Codex account never started, so it had no models and no chats.
  Each account now has a model list of its own, and when one is missing the page
  says why.
- When the parent chat's agent declines a subchat's proposal, the subchat says so
  and no longer that you did.
- A finished turn has a Details button only when there is something to show.
- A Move that failed deletes only the files it wrote itself.
- An MCP server with more than 100 tools can be connected; the limit is 1,000 now.
  Its card says how many tools there are and what they may do, with a long list
  folded.
- Mac: an answer that arrived while the window was covered could stay invisible
  once the next one came.
- "Deletes files" no longer marks commands that only look like it, such as
  `rsync --dry-run --delete` or `find -name '-delete'`.
- Mac: the end of a chat stays put when you scroll to it, and every wheel step
  moves the chat by the same distance.
- Mac: text can be selected across paragraphs and messages, while an answer
  streams and after scrolling, and copies as it reads.
- Mac: the compact activity card fills the chat's width and says "Waiting for
  you" only when the agent needs you.
- A configuration proposal you accepted or declined goes away and stays gone.
- The agent's closing sentence shows once and in full.
- Web searches and other tool calls show in plain words instead of JSON.
- "Always allow" showed on cards that ask every time, where it did nothing. It
  no longer does, and what such clicks stored is removed from Settings,
  Permissions.
- Asked to connect a service or change a setting, Claude Code and Codex now
  propose it in the chat instead of sending you to a terminal or to `/mcp`,
  which never reached Aitvaras's chats.
- At the card that asks how to hand a long chat to another agent: picking
  the old agent again while it was working sent the waiting message into
  its open turn; "Continue with" the old agent on a stopped chat left the
  card and its message behind; deleting the waiting message in the wrong
  moment switched the agent with nothing sent; and on the Mac a double
  click on a button sent two answers.
- When two devices connected to each other at the same moment, the first request
  could fail if it took longer than two seconds.
- Quick Look on the Mac opens files whose names hold `#`, `?` or `%`, files
  with long paths or double spaces from a tool's row, and a file Codex
  renamed under its new name. In copies of chats from other devices and in
  chats that run elsewhere, files no longer look clickable in tool rows
  and in the turn panel.
- Chats of a device that took back "May use this device" kept looking live on
  the other device: a running chat seemed to run and its approvals stayed
  listed. They are now greyed out like an offline device's, and the approvals
  are gone until the permission is back.
- A queued message stayed on "Editing" and held the queue when the app was
  closed or killed during the edit, or when the chat was left on the Mac. The
  edit now ends on its own within a minute, and at once when the Mac's editor
  goes away.
- "The reviewer would have stopped this" was hidden inside the activity panel
  when the call had no other warning; the call now stays in the chat.
- An account whose folder can't be made isn't added any more, and the error
  says why. In the Docker image that is every account after an agent's first
  one, also when the first was removed.
- Removing an agent says so when it couldn't be signed out, not only in the
  activity log.
- Linux: no agent started when a file had the name of a folder the sandbox
  protects, such as `.docker` in the home folder or `.claude` in the project.
- "Move when this turn ends" didn't happen when a message was queued: the
  queue started the next turn first. The Move goes first now, and the queue
  moves along and goes on where the chat arrives.
- Sending a new chat's first message again after another device's answer was
  lost opened a second chat there. It now opens the one that already started.
- After a sign-in on another device was cancelled or finished with a code, the
  next one within ten minutes could say that its port was taken.
- A device that got a new key could lose copies of other devices' chats that it
  was set to keep. Nothing brought back those of a device that was gone.
- Deleting a chat left the messages that still waited in its queue in the
  database. They go with it now, and the update removes older ones.
- A message that waited for an offline device stayed "Queued" forever when the
  chat's project had been deleted meanwhile. It now says that it wasn't
  delivered, and you can delete it.
- A change of this device's key that broke off no longer keeps the old key's
  pairings, or announces the device's own new key as a new device.

### Security

- The Mac app always requires a valid signature on the update feed (D32).
- More of a project's Claude Code and Codex files (workflows, output styles,
  hook scripts, saved schedules, `loop.md`, Codex's agents and skills) are
  read-only for agents in the sandbox, except in the Docker image. A sandboxed
  Claude Code chat can't save a schedule to the project any more; one for the
  session alone still works. An overdue schedule already saved in a project
  comes up again in each sandboxed chat; to stop it, delete it from the
  project's `.claude/scheduled_tasks.json` yourself.
- One more folder in Claude Code's home (`rm-guard`) is read-only for agents in
  the sandbox, except in the Docker image.
- A device that lost its access while its files were on their way could still
  send them with a message to a chat here.
- Linux: protected settings files stay protected when several chats run in one
  project, and an agent can't change the permissions of files it may not read.
- An agent in the sandbox can't change the shell snapshots and hook variables
  that other sessions of its account load, except in the Docker image. Two
  things no longer work in sandboxed chats: your shell's aliases and functions,
  and Claude Code hooks that set variables for later commands
  (`CLAUDE_ENV_FILE`); a hook that fails because of that also loses what it
  printed for the chat. Your `PATH` and tool folders such as `JAVA_HOME` still
  apply, unless your shell files take longer than 5 seconds; other variables
  from them don't.
- One more folder in Codex's home is read-only for agents in the sandbox,
  except in the Docker image.
- Agents can no longer read passwords for package registries in pip's and
  Gradle's settings. If Aitvaras was started with a variable that moves the
  credentials of npm, pip, cargo, Gradle or gh, or the whole `~/.config`
  folder, they stay hidden there too.
- A command with a redirect or a here-document written so that the warnings
  could miss a part of it (`rm 2>/dev/null -rf x`) now says "Can't be fully
  checked" and always asks, in Auto too.

## [0.2.0] - 2026-12-22

### Added

- **Agents per device:** add, rename and remove agents and several accounts of
  one CLI. A fresh install starts with none.
- **Accounts from the server's terminal:** `aitvarasd accounts` lists them,
  `aitvarasd login` signs any of them in or adds one (`--add`), so a server
  can be set up without the app.
- **Project page:** New Project… and the project's settings are one page, with
  a folder per device.
- **Linked projects:** a chat can read another project's files after one
  approval.
- **May use this device:** a newly paired device syncs, but runs or changes
  nothing on another one until the user allows it there.
- **Reachable on and Port** for each device, **Update on its own**, and
  notification settings.

### Security

- An agent can no longer plant rules, workflows, hooks, subagents, plugins or
  an `AGENTS.override.md` in its CLI's home for later launches to load.
  Files planted before the update stay: look through `~/.aitvaras/claude` and
  `~/.aitvaras/codex`. An existing server volume must also be prepared once
  ([deploy/README.md](deploy/README.md)).
- Closed ways for an agent, on macOS and on Linux servers, to read or write
  what the sandbox denies. 0.1.0 is affected; update. The update can't undo a
  read: if agents worked on content you don't trust, replace keys and tokens
  that were stored as files anywhere in your home folder, such as the GitHub
  CLI's, Cargo's and Docker's, and SSH keys without a passphrase.
  That includes the agents' own sign-ins below `~/.aitvaras`. On a Mac, or a
  server without Docker, remove each agent under Devices, which signs it out,
  and add it again; its earlier chats then ask you to pick an agent. In the
  Docker image, don't remove one: adding it again fails there for now. Sign in
  again with `aitvarasd login` instead; the old sign-in may stay valid.
  If a chat on a server used the home folder as its project, also give the
  server a new device key: remove it from your devices, then pair it again
  with `aitvarasd pair --new-key`.
- With the home folder as the project, an agent can't change macOS's
  `LaunchAgents`, Linux's autostart and systemd user units, or fish's
  startup files. If a chat used the home folder as its project before, look
  through them for entries you don't know.
- "Always allow" pressed just after Stop no longer stores a permission for a
  call that never ran.
- A Codex MCP server of the user's own named `aitvaras` no longer stays on
  outside Aitvaras's rules.

### Changed

- **Full access ends by itself:** after the time in Settings, and the chat goes
  back to the mode it had. A chat left in Full access by 0.1.0 goes back to
  Auto after the update.
- The Mac app is now called **Aitvaras** instead of "Aitvaras Next" and keeps
  its data. After an update from inside the app, its file may still be called
  `Aitvaras Next.app`; keep only one copy. The earlier Swift app has the same
  name as the new one: see [docs/INSTALL.md](docs/INSTALL.md) before you
  replace it.

### Fixed

- Package installs work in the sandbox, with caches of the project's own.
- Server chats failed on kernels with an older Landlock, and no model could be
  picked there.
- A Mac could end up on a port another program already used for IPv4, and
  then no device reached it there. It now takes another port.
- A device that crashed or lost power and came right back could stay
  unreachable for up to a minute.
- An agent that ended without a word left the chat "working"; it now says
  "Connection lost" with Retry, and a silent one counts up "No output for".
- A message sent while a card waits no longer cancels the card.
- The composer no longer promises Full access for the next turn after a Stop
  that didn't reach the agent, or a restart, had already dropped it.
- Full access chosen while a message waited for its handover card was dropped
  without a word, and after a restart the composer still showed it as coming.
  It is now refused there with the reason.
- A server that updates on its own no longer restarts while an agent sign-in
  is open.
- While a handover card was open, the old agent could still start a turn of
  its own outside the sandbox after the user had left Full access or its time
  was over.
- Codex asked for a sign-in while its status was still being read.
- A project opened below `/System/Volumes/Data` can be written in the sandbox.
- A release becomes the latest one only when both the Mac app and the server
  are uploaded, so update checks can't fail on half a release.
- A server built from a checkout says so in its version (0.1.0+7) instead of
  reporting the release's.
- A chat could be moved while a message waited for its handover card after a
  failed summary; the message arrived without its card. The card is answered
  first now.
- With a handover card open, a failed turn the old agent had started itself
  offered Retry for the message before it, and answering the card could end
  that turn in the middle.

## [0.1.0] - 2026-12-21

The first build of the rewrite (M1): a Rust core with a native Mac app
("Aitvaras Next") and the `aitvarasd` server. The frozen Swift app is no
longer released, and nothing is imported from it. Install it with
[docs/INSTALL.md](docs/INSTALL.md).

### Added

- **Chats with Claude Code and Codex** through the users' own CLI sign-ins:
  queue, Continue and Retry, usage limits and the context gauge in the
  composer, a model and effort per chat, switching the agent mid-chat with a
  catch-up handover, titles from the chat's own model, and archiving.
- **Readable answers:** Markdown blocks with native math, streamed in
  checkpoints, activity panels for a turn's work, Quick Look for files a chat
  names, and attachments (paste, drag, scaled screenshots).
- **Git in chats:** worktrees, Changes, commit, push and pull requests.
- **Project chats work together:** they see each other's running work, warn
  about overlapping edits, search earlier chats and start independent
  workers from an approval card. Find in a chat and search across chats.
- **Policy and safety:** one sandbox for every agent process, the Auto
  reviewer, warnings for risky commands, approval cards for agent
  configuration proposals, and the MCP gateway in every chat launch so
  Aitvaras's own tools reach every agent.
- **Memory:** a shared memory database with agent tools, memory lines with
  Undo in chats, and the Memory page.
- **Settings:** one registry and one Settings page.
- **Server and devices:** `aitvarasd` with Docker, `.deb` and systemd
  packaging; pairing that needs the user's OK on a second device; moving
  chats between devices; mirrors of every chat on every device, continued
  from any of them.
- **Updates:** one-button signed updates on the Mac through Sparkle, from
  self-signed releases on GitHub; a database backup before the Mac app
  migrates. After each update macOS asks once for the Mac password so the
  new version can open the keys the old one saved.
- CI on every PR, a recorded `review-pr` run per PR, shared agent rules
  (`AGENTS.md`), git hooks and `make` entry points.

## Initial public release - 2026-07-15

Initial public release of the Swift app.
