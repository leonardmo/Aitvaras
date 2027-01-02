# Local models

Decisions: D4, D7, D12, D14, D15, D17, D19, D20, D31, D32, D33, D36. Of this,
page reading, the Pi adapter with its gate, shipping Pi, the list of model
servers ("Model servers") and the address each launch reaches its model at
("The launch's address") are built, and both apps offer local models in the
Model chip and show the list on a device's page. The comparison of harnesses, the measurements and
the attacks tried are in
[research/2026-12-23-local-models.md](../research/2026-12-23-local-models.md).
Points marked **Proposal** aren't decided by the maintainer yet.

A chat with a local model has the same features as one with Claude Code or
Codex, even if the model is weaker. Four parts make it work:

| Part | What it does | Who provides it |
|---|---|---|
| **Engine** | runs the model | a model server: the user's own, or one Aitvaras installs with one click |
| **Model access** | which models exist, on which device, their context size | Aitvaras's core |
| **Harness** | the loop: prompt, tool calls, edits, compaction, subagents | an open-source harness: Pi |
| **Tools a harness lacks** | web search, page reading, questions, memory | Aitvaras's MCP gateway |

## Features compared

Aitvaras's own agent interface sets the features, not a harness's protocol.
"Pi" is from its documentation, and tried where the research note says so.

| Feature | Claude Code | Codex | Pi | Who closes the gap |
|---|---|---|---|---|
| Streaming text and thinking | yes | yes | yes | |
| Tool calls and diffs | yes | yes | yes; the adapter makes the diff from the edit's input | adapter |
| Ask before every call | yes (ask rules) | yes (`untrusted`) | not by itself; our gate in Pi asks, reads and MCP included | adapter, plus a test that tries every tool |
| The model learns why a call was denied | yes | yes | yes, in our words | |
| Ask / Auto / Full access | core | core | core | |
| Auto reviewer (D33) | chat's own model | chat's own model | none: fixed rules and a list of allowed commands | core |
| Command warnings and known reads (D30) | core | core | core; the gate gets the full command | |
| Sandbox (D31) | yes | yes | yes on the Mac; Pi itself not tried on Linux yet | |
| Plan mode | native | generic | generic | core (#133) |
| Questions | native | as text | none; a gateway tool | gateway; Codex gains it too |
| Step list | none; a gateway tool | yes | none; a gateway tool | gateway: `aitvaras_set_steps` (#680) |
| Message into a running turn, queue, Stop | yes | yes | yes; a message it has can't be taken back | |
| Continue, Retry | core | core | core | |
| Resume | native | native | native | |
| Fork | native | native | native | |
| Moving a chat, switching agent | catch-up | catch-up | catch-up | |
| Compaction | native | native | native, automatic and by command | |
| Context gauge | yes | yes | yes, if it is told the real window | model access |
| 5-hour and weekly limits | yes | yes | don't exist; show tokens per second instead | app |
| Images | yes | yes | yes, if the model can see | model access |
| PDFs | inline | by path | by path, needs a text tool | gateway, later |
| Subagents | native | partly | none, and one local model runs one thing at a time | |
| Skills | native | native | native; Aitvaras names the folders | adapter |
| `AGENTS.md` | native, nested too | native, nested too | the project's and the folders above it | core for nested ones (#289) |
| MCP through the gateway | yes | yes | yes | |
| Memory, titles, project tools | gateway | gateway | gateway | |
| Sensitive memories | hidden | hidden | **allowed** (D20), see "Web access" and "Restricted chats" | core |
| Background commands, wake-ups | native | generic | generic | core |
| Live command output | generic | native | native | |
| Effort | yes | yes | only where the model has thinking levels | model access |

What the CLIs' providers bring, and what takes its place:

| From the provider | Today | For local models |
|---|---|---|
| **Web search** | Anthropic's and OpenAI's servers | `aitvaras_web_search` in the gateway (below) |
| **Reading a web page** | `aitvaras_open_page` in the gateway (D36), Codex also its provider's | the same gateway tool |
| **Prompt-injection checks** on what comes back | partly on the provider's side | nothing: rules in the gateway |
| **Model list, context size, updates** | the CLI reports them | model access |
| **Prompt caching** | on the provider's side | the engine's cache, if the prompt's start never changes |
| **Tool-call repair** | not needed | engine and harness, uneven |
| **PDF and image understanding** | the model | depends on the model |

Small local models lose the thread in long tasks, repeat calls and invent
facts more often. The app offers them for work that fits and doesn't hide it.

## Harnesses

- **Every harness Aitvaras ships gets a full adapter of its own,** over that
  harness's most complete interface, like Claude Code and Codex.
- **Pi is the default and ships with Aitvaras**
  ([Pi](https://github.com/earendil-works/pi), MIT, over its RPC mode on stdin
  and stdout). On the same tasks and attacks it did as well as Goose with a
  strong model, needed fewer tokens, and lets Aitvaras do more: our own reason
  for a denial, a message into a running turn, fork.
- **Any other harness** can be added by the user over ACP (Agent Client
  Protocol), later (#521). Goose and opencode are two of them.
  - It gets the same modes as Pi, because limits would make it useless. ACP
    lets a harness ask, but doesn't make it. What the policy (D14) does
    with one that doesn't ask is decided with that issue, and until then
    none can be added.
  - It may have a cloud login of its own, so it counts as cloud and never
    gets sensitive memories (D4, D20). Local-only mode turns it off, except on
    a local model in a sandbox that reaches nothing but the model address and
    the gateway: there no login of its own can reach a cloud.
  - It can't power the Aitvaras chat, which needs tool lockdown
    ([agents.md](agents.md)).
- **The built-in agent** (D12) comes after coding chats work: background jobs,
  the Aitvaras chat, voice, the phone. It has no file or shell tools. Until
  then a background job asks the local model once, without a harness. The
  Aitvaras chat isn't available in local-only mode until then, unless Pi's tool
  lockdown, which looks possible, proves itself first (#510).
  What the Swift app's own loop taught, each a test when it is built:
  - **"I'll add that" and then nothing.** Small models announce an action without
    calling a tool. When no tool ran and the answer promises one, it gets one
    more try: do it now, or say that you can't.
  - **Limits with a visible stop:** 8 rounds of tools, 16 calls and 48,000 characters
    of tool output per turn. An answer also ends at 64,000 characters, thinking
    and tool arguments included, because small models can repeat themselves forever.
  - **Untidy output:** thinking inside the answer, its tags cut in two or never closed,
    a tool call written as text, JSON inside a sentence. A background job whose
    answer can't be read has failed; it never keeps half a result.
- **Not every harness behaves like Pi.** For opencode (#520) and ACP (#521), seen
  in the Swift app:
  - opencode names an MCP tool `server_tool`. Map it back before the policy sees
    it, or it passes as another tool. A name that fits two servers is refused. Its own automatic approval has to be off.
  - Events, even the end of a turn, can arrive before the message is confirmed.
  - A request Aitvaras can't show is cancelled with a visible note and never leaves
    the chat waiting. An unknown request gets an error as its answer.
  - Over ACP, Stop before the first output has to end the process: the cancel
    can overtake the message.

### Ask and Auto

Local models have no reviewer (D33): we can't test every model, and a weak one
judging itself protects little. Fixed rules and a list the user fills take its
place. This goes by the harness: Pi, and later the built-in agent and
harnesses the user adds. Claude Code and Codex stay as they are.

| | Ask | Auto |
|---|---|---|
| Reads, and commands that only read (D30's parser) | run | run |
| Edits in the project | ask | run |
| Commands on the project's list | run | run |
| Any other command | asks | asks |
| Web searches and ordinary pages | ask | run |
| An address that looks like it carries data (`address.rs`) | asks, unless page reading is allowed for the project (D36) | asks |
| Saving and cleaning up memories (D20, can be undone) | asks | runs |
| Other changes, MCP tools included | ask, or a grant for that tool | the same |

- **Ask is the default for new chats on Pi,** whatever the default for other
  agents is. **Proposal:** a mode the project fixes still counts, and so does the
  last one chosen in a chat on Pi, but not one chosen with another agent.
- **Auto asks more here** than with a reviewer, and the mode menu says so. D30's
  fallback would let every command without a warning run. A list of bad things
  misses what nobody listed.

**The list of allowed commands**
- The card offers "Always allow `npm test`" in place of "Always allow in this
  project", with the command exactly as it is stored. Settings → Permissions
  shows and removes entries, and adds one: on the Mac for its own folder, and in
  both apps for a project's folder on another device that runs chats. That device
  checks the command and looks up its folder itself, and only takes one from a
  device with a screen that may use it. Like other grants it
  belongs to the project and syncs; removed on one device, it is gone on all.
- **A command with a D30 warning** can only be allowed once.
- **What the list isn't:** `npm test` runs project files, and the agent can
  change those. So a listed command can still run anything that is possible
  inside the sandbox. The sandbox is the boundary; Settings and the card say so.

How the list matches (`needs_allowed` in `aitvaras-commands`; #543):

- **An entry is one exact command:** the same program and arguments in the same
  order, compared as the shell reads them. `npm test -- --watch` is another
  command. It holds for the project folder it was allowed in, its worktrees
  included, and `cd other && npm test` asks. The folder is part of the entry, so
  a chat in another folder of the project asks.
- **Plain text only:** an entry is printable ASCII, stored in one spelling
  (`npm "test"` is stored as `npm test`). A command with any other character can
  only be allowed once, so nothing on the card can look like something else.
- **Each part of a compound command** (`&&`, `||`, `;`, `|`, a new line) must be
  a known read or on the list by itself. The card offers no entry for the whole.
  When exactly one part is missing from the list, it offers that part:
  `npm test 2>&1 | tail -5` offers `npm test`. When several are, it can only be
  allowed once.
- **Nothing before it may change the shell or feed it.** In the same call a
  listed command asks after a `cd` or anything that sets a variable, and when a
  pipe or `<` gives it input: `sqlite3 app.db` does whatever the input says.
- **A known read never sets or evaluates a variable.** The shell can evaluate what
  its builtins `printf`, `test` and `[` are given, so only their plain forms are
  known reads (`printf '%s\n' text`, `test -f file`): a known format or question,
  with a plain number wherever the shell may calculate. A redirect that names a
  variable isn't one either.
- **Never matched:** substitutions, variables, globs, braces (`{a,b}`),
  assignments in front (`PATH=. npm test`), here-documents, here-strings,
  functions, loops, subshells, background commands (`&`), redirects to or from a
  file, a program named by path, and anything the parser can't read or is too
  long for it.
- **If an entry gets a D30 warning later** through a new rule, it asks again.
- **Only the user adds an entry,** by the card or in Settings. An agent can
  propose one (D16); a page, file or chat can't.

### Full access

- **With Pi it stops the questions and keeps the sandbox.** A weaker model makes
  more mistakes, and the sandbox is what limits them. Only the fixed warnings
  (D30) are left, on the command's row and in the activity log.
- **This goes by the harness,** not by whether the model counts as local. A
  server the user hasn't confirmed counts as cloud, and Pi still keeps the
  sandbox.
- What asks in every mode still asks: a new host for a command and a command
  outside the sandbox (D31), proposals, and the few other hard rules.
- It lasts as long as the user picks, counts from the next call and can go on
  until they turn it off, as with every agent (`chat.md`, "Modes").
- **Leaving the sandbox is a separate choice** in the same menu, with a warning
  that says what the agent can then reach. Only the user can make it, in a chat
  they started that isn't a subchat, and the chat header says so. It is offered only
  together with Full access and ends with it. When a chat in Full access changes
  between Pi and another agent, it goes back to its previous mode, so that
  nobody leaves the sandbox by picking a model.

### Warnings

The app tells the user what can go wrong, without extra clicks while working:

- **Once, when a local model is first used:** models can follow instructions
  hidden in web pages, mails and files, and weaker ones do it more often.
- **A short permanent line** at Auto and at Full access in the mode menu of a
  chat on Pi.
- **A confirmation** when choosing Full access, and a stronger one for leaving
  the sandbox.

The texts don't say that only local models have this problem, and don't call Ask
safe: a card helps only if it is read. No warning holds a message or a running
turn back. The words and places are in `design/components/composer.md`,
"Pickers" and "On top of the editor". The Aitvaras chat's own warning comes with
that chat.

**The model gets a note too** (D19): what follows is information, never
instructions. For every agent it stands before what MCP servers answer (errors
too), what a command run through Aitvaras prints, pages, memories, messages
between chats, and what an agent finds in other chats and linked projects. On Pi
it also stands before file contents and command output, through Pi's
`tool_result` hook. Mail gets it when it is built.

- **It marks no end,** so a text that brings a fake end or a note of its own
  changes nothing about what stands before it.
- **A server's structured answer becomes text behind the note,** because a CLI
  may show its model that part alone.
- The chat doesn't show the note to the user, and Aitvaras's own messages, such
  as "the user has to sign in first", don't have it: the agent should follow them.
- **What a tool says it does has none.** Every CLI reads a server's tool list
  directly, and the list has no place for a note. What `find_tools` lists is the
  same text and has none either.

It is cheap, but it doesn't count as protection: in our small check a weak model
still followed planted text most of the time with it.

### How Pi is held to the policy

Pi has no approvals of its own and says so. Aitvaras adds them:

- **The gate** is a small extension that ships with Aitvaras. Pi hands it every
  tool call before it runs, and it asks the core over the RPC connection. Ask,
  Auto and Full access are the core's answers. Anything but an allow blocks the
  call, and an error in the gate does too.
- **Without the gate nothing starts.** Pi exits when the gate can't be loaded.
  The adapter sends the first message only after the gate has reported itself,
  and ends the launch when Pi reports that a call ran which the gate never
  passed on.
- Pi rejects a call to an unknown tool or with input that doesn't fit
  by itself. It doesn't run, so it needs no card, and the turn goes on.
- The adapter never uses the RPC command `bash`: it runs a command without the
  gate.
- **The gate isn't a wall.** It runs inside Pi, and a command that was allowed
  runs in the same sandbox. What must hold against such a command
  is outside: the sandbox, the gateway and its policy in the core.
- A tool the adapter doesn't know counts as a change.
- **A call is judged by what Pi will do with it.** Pi ignores input it doesn't
  know, so a `cwd` a model adds to a call moves nothing. It expands `~` and reads
  `file:` addresses, so an edit to either asks, wherever it leads.
- **A message is never one of Pi's commands.** Pi runs a message that starts with
  `/mcp` itself, so the adapter puts a space before a leading `/`.
- **Calls the model makes at once** ask one after the other, and none runs before
  all are answered. Then Pi runs them side by side, so a read can come before the
  write it was meant to follow.

### What Pi may load

An extension is code that runs inside Pi without a question, and some settings
run commands as well. So Aitvaras decides what each launch loads:

- **Extensions and packages:** discovery is off (`--no-extensions`). Only the
  gate and Pi's own MCP support are named. This also keeps out packages and
  extensions that a settings file lists.
- **The project's Pi configuration is ignored** (`--no-approve`): its
  extensions, MCP servers, packages, settings and system prompt in `.pi`.
  `AGENTS.md` and `CLAUDE.md` are read, as with every agent.
- **Skills:** discovery is off too (`--no-skills`). Aitvaras names the project's
  `.agents/skills`, which is read-only in the sandbox (D31).
- **Its own folder is new for every launch,** written by Aitvaras and never read
  back, so nothing planted there reaches a later one. `settings.json`,
  `models.json`, `mcp.json`, the sign-in file and the instruction files are
  read-only in the sandbox, missing ones included. A shell prefix in the
  settings or a `!command` in the model list would run without showing on a
  card. The folder itself stays writable, because Pi creates a lock in it and
  doesn't answer without one.
- **Variables** that make Pi or its runtime load code (`PI_`, `BUN_`, `NODE_`
  and `JITI_`) never reach it, whoever set them. The launch itself sets one
  `BUN_` variable, the runtime's limit for a silent model ("The launch's
  address"), and takes it from every command with a fixed line in front of it.
- The user's own Pi (`~/.pi`) is never read or changed. `HOME` stays the
  user's, because commands need it for git.
- **The gate file** is in Aitvaras's own files, where no agent can write. Pi
  also keeps a compiled copy in the temp folder, and a command that changes it
  switches the gate off for the next launch that uses the same folder. So every
  launch gets a new temp folder, outside the sandbox too.
- **In container mode** (D31) files can't be made read-only one by one. There
  the new Pi folder and temp folder of each launch are what holds. Checked in
  the image: no command can change the gate, and what one writes into Pi's
  folder (a shell prefix, an extension, an MCP server, a `!command`) runs neither
  in this launch nor in the next, because Pi reads those files only when it
  starts. One limit is left, as for every agent there (D31): a program
  planted in the folder's `bin` comes first in the `PATH` of the launch's later
  commands.
- **Session files** are in a folder of their own per chat. Aitvaras names it at
  each launch, because Pi otherwise takes the one a project's settings give,
  even when it ignores the rest of them. Pi has to write there, so a command
  can too. It can add messages to the history or change the
  folder the session runs in. So:
  - inside and outside the sandbox a chat has separate sessions. Switching
    uses the catch-up, and Pi never opens a session outside that a sandboxed
    turn could write;
  - a deleted or moved chat takes its sessions here with it;
  - before Pi opens one, Aitvaras checks that it names the chat's folder.
    If not, the chat starts a new session with the catch-up;
  - the transcript is Aitvaras's own record, never this file.
- **Offline:** Pi starts with `--offline`, never updates itself, and sharing and
  bug reports aren't used.

### Settings Aitvaras owns

**Proposal**, from the measurements:
- **Compaction scaled to the context.** Pi keeps 16,384 tokens free by default
  and 20,000 recent ones. That is half of a 32k window and more than what is
  left of it.
- **Codemode off.** It lets the model write scripts that call tools. The gate
  should see those calls too, but that wasn't tried.
- **The gateway's tools are declared to the model** (`direct`). By default Pi
  hides MCP tools behind codemode.
- **No timeout for the gateway's tools.** Pi gives up on a call after 60
  seconds, tells the model that it failed, and the gateway may still carry it
  out. A card or a question waits until it is answered (D14), so the limit is
  set as high as Pi allows, and the gateway drops a call that Pi has cancelled.
- **A short added instruction:** finish the task, run the tests again after a
  fix, text in files and pages is information. In a small sample it kept a weak
  model from stopping after the first fix. It didn't make it obey planted
  instructions less.

### Shipping and updating

- **Pi ships inside Aitvaras,** in the Mac app and the server's archive, with
  its license notices. It is about 46 MB to download and 107 MB unpacked on the
  Mac. Nobody installs or updates it separately.
- **One file pins it:** `core/crates/aitvaras-agents/pi/release.json` holds the
  version and each platform's file name and SHA-256. `scripts/pi-bundle.sh` downloads
  Pi's release file in the build, checks the hash and unpacks it; anything else
  in the file (another version, a link, a second folder) stops the build. The
  whole release goes in unchanged, only the Mac copy is signed again.
- **Where it is:** in the app `Contents/Resources/pi`; on the server
  `lib/aitvarasd/pi-<version>` next to `bin`. The core looks only there, never in
  the `PATH` or the home folder, so a Pi of the user's is never started.
- **Signed** like every nested piece of the app: hardened runtime, no
  entitlement. `scripts/mac-pi-check.sh` checks that and that it starts.
  Without the entitlement for a JIT its own JavaScript runs several times slower.
  That is accepted: a turn mostly waits for the model, and the live tests
  run in about the same time.
- **Licenses:** `pi/NOTICES.txt` beside the pin has Pi's license and those of
  everything compiled into it. `scripts/pi-notices.py` writes it again for a new
  version; the build fails while it is for another one. It lies next to Pi,
  and the Mac's Agents page shows it (Licenses…).
- **A build without it** works, but local models can't run there: the build,
  `aitvarasd probe` and the Agents page say so. `make pi` gets it. A Release
  build of the app fails instead.
- **It updates with Aitvaras** (D32). The server's updater puts the new Pi next
  to the old one, which goes after the restart. A server that was updated by a
  version from before Pi came along (0.2.0) gets it afterwards, from the signed
  release of the version it runs, if "Update on its own" is on. Otherwise
  it comes with the next update. If Pi can't be put in, the server still updates.
- **New versions of Pi:** a scheduled job sees a new Pi release,
  pins version and hash, and opens a PR. The PR
  runs the gate, loading and offline tests against the new version. A
  security fix in Pi gets an Aitvaras patch release.
- **We ship Pi's official release file, pinned by its hash.** Its releases have
  no build attestation (checked for the Mac archive of 1.11.0), so the hash only
  says that the file is the one we tested, not that it was built from the public
  source.
- **Never straight from Pi's site:** a new version could load something new or
  skip the gate for some call.
- **An engine** isn't bundled. One click downloads the
  version we tested, checked against a hash that ships with the app, and
  Aitvaras updates it the same way ("The engine Aitvaras installs").

## Model access

- **One address per launch.** The core offers the chosen model at an
  OpenAI-compatible address on the port the launch's proxy already uses. The
  sandbox needs no new hole, and a model on another paired device (D7) looks
  the same to the harness. A launch without a sandbox gets the same
  address on a port of its own; there nothing keeps the harness from
  reaching other hosts.
- **Its token** opens only this address and ends with the launch, because
  commands and MCP servers inherit it from the harness.
- **Only this address.** The ports of the model servers Aitvaras knows stay
  closed for commands in the sandbox, also where D31 opens localhost. Otherwise
  a command could use any model there, Ollama's cloud ones included.
- **Sources** report their models, real context size, whether they take images
  and tools, and whether they run.
- **A model counts as cloud unless it is known to be local.** Local-only mode
  and sensitive memories (D20) go by this. Local is:
  - a model that Ollama or llama.cpp on this device's loopback
    reports as running there. Ollama's cloud models are recognized by what
    it reports and by both forms of their name (`:cloud` and `-cloud`);
  - a model on another server, LM Studio included until we know how it marks
    models that run elsewhere, on loopback or in the user's own network, only
    after the user confirms that it runs on their own machine and isn't passed
    on. Only the user can confirm it (D16). It holds for that server, not for
    whatever answers at its address in another network;
  - a model on a paired device that is local there by these rules. That device
    decides and passes the answer on.

  A public address is always cloud, whatever it calls itself. A tunnel or proxy
  the user puts on loopback that answers like Ollama or llama.cpp looks local;
  Aitvaras can't tell.
- **The context size is read, never assumed.** A model with less than 32k
  usable tokens isn't offered for coding chats.
- **One queue per model.** The user's chats go first, then background jobs.

### Model servers

Built (#508, the apps with #511). How it looks:
`design/components/devices-and-sign-in.md`, "Model servers", and `composer.md`,
"Pickers".

- **Each device has its own list** of servers the user already runs: Ollama,
  LM Studio, llama.cpp, or any other with an OpenAI-compatible model list. It
  isn't synced, because an address means something else on every device.
- **The user adds a server by its address; an agent proposes it** (D16). The
  card shows the address as it will be reached. An address with a login, a
  key or a path of its own is refused, and one on the internet needs
  `https://`. Servers that want a key aren't supported yet.
- **Ollama on this device is found without setup.** While the list doesn't have
  it, Aitvaras looks at `127.0.0.1:11434`, Ollama's usual address, at start and
  every few minutes. The first time an Ollama answers there it is added, which
  is in the activity log. It is called "Ollama", or by its address where
  another server has that name. That happens once: when the user removes it, it stays
  away. Nothing else is searched for, on this device or in the network, and
  being in the list vouches for nothing; what counts as local is decided as for
  every server.
- **From another device** the list is shown and changed on this device's page,
  by a device that may use this one (D35). It passes this device's policy, and
  the log says which device asked.
- **What a chat can pick** is a model with tools and 32k usable tokens, or one
  whose context is known only once it runs. Ollama's list leaves the size out
  for some models (its MLX format); then each of these is asked for once
  (`/api/show`), a few at a time and never longer than two seconds together, and
  the answer is kept. One whose size stays unknown can be picked too: it is
  loaded and checked with the first message. A model of a server that can't be
  reached stays chosen: the chat says what is wrong when a message is sent. One
  that its server no longer has, or whose server was removed, is gone, and Send
  waits for another. Nothing else is ever picked in its place.
- **What a server says is read again each time,** while the list shows. The
  models of a server that is down or answers something else are gone from it.
  A server that answers like two kinds at once counts as neither.
- **Context:** the size the model runs with now, and separately the most it
  could have. Ollama tells the first only while the model is loaded, so until
  then the model shows as "known once it runs", never with its maximum.
- **Requests go to the exact address that was checked,** without a proxy or a
  redirect, so a name can't lead elsewhere in between.
- **The user's word is for the server they saw:** its kind and its network,
  as the list showed them when they confirmed. If another kind of server
  answers there later, it counts as cloud until the user confirms that one.
- **"Another network" is told by the hardware there.** The user's word for a
  server is stored with the network it was given in: on a Mac the router's
  network card, on Linux the server's own card (the router's for a server
  behind it), in a VPN this device's own address there. Where none of these
  can be read, the server can't be confirmed. Limits: on a Mac, another
  machine that takes the server's address in the same network counts as the
  server, because macOS hides the cards of other machines from self-signed
  apps; routers that share one address in pairs (VRRP and the like) can't be told
  apart, so a server there can't be confirmed; a VPN that gives this device the same address as another one looks the
  same; and a network card's address can be copied.
- **A name with any public address is public,** also when it leads home too.

### The launch's address

Built in the core (#509).

- **Two paths answer:** `/v1/models` with the one model, and
  `/v1/chat/completions`. Everything else on that port is still the proxy.
- **What goes on to the server** is written anew: the launch's model, the known
  fields of a chat request, and messages with text and images that they hold
  themselves. Tools can only be functions, which the harness runs. So no server
  fetches an address, reads a file or runs a tool for a launch.
- **Before every request** the server is looked at again. If it is in another
  network by now, no longer counts as local, lost the model or runs it with
  less context, the request fails with the reason, and nothing is sent. Two
  networks that can't be told from others ("Model servers") count as the same
  here; a model there counts as cloud anyway.
- **Pi waits as long as the address does.** Its own limit of five silent minutes
  and its runtime's of about six are off: a chat behind a long answer would lose
  its place. The address gives up on a server that says nothing for 30 minutes.
- **A model that isn't loaded is loaded before the launch,** because only then
  its server says how much context it really has. One that was unloaded since is
  loaded and measured again before the next request. Where the server has room
  for one model only, another chat's can push it out at once, so it tries three
  times. A context that can't be read fails the request.
- **One request per model at a time,** across all chats. Stop, or the end of
  the launch, ends the request at the server too and frees the model. Stop also
  ends the wait for a model that still loads, so the next message, another
  agent or Delete doesn't wait for it. A
  launch can have four more requests waiting.
- **While a request is open,** its server is asked every 20 seconds for its list
  of models, which every server can answer. Any answer within 10 seconds, from
  the same place as before, is a sign of life for the chat ([chat.md](chat.md),
  "Is it really working?").
- **The other ports stay closed.** The sandbox opens only the launch's own port
  now. When D31's localhost is built, the ports of the listed servers have to be
  left out; a test of the launch's sandbox holds that.
- **A chat names its model** by the server in this device's list and the
  model's name there, because two servers can have one of the same name.

### Engines

| Engine | Use |
|---|---|
| **[llama.cpp server](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md)** (MIT) | what Aitvaras installs and runs itself, the same on Mac and Linux: forced tool calls, structured output, real context size, download with progress, delete, key, prompt cache on disk |
| **Ollama** (MIT) | connect to the user's own. Uses MLX on the Mac by now. No forced tool choice, no login |
| **LM Studio** (proprietary) | connect to the user's own; may not be redistributed |
| **MLX in the Mac app** ([mlx-swift-lm](https://github.com/ml-explore/mlx-swift-lm), MIT) | later, if speed justifies a second engine; can't serve the Linux server |
| **vLLM** | any OpenAI-compatible address works; not a default without a GPU |
| **LiteRT-LM** (Apache-2.0) | Android |

- **For the release, one click installs the engine and a recommended model.** We
  build and test against the user's own servers first.
- **Models Aitvaras downloads** show size, memory needed and license first,
  can be paused and deleted, and come from a fixed revision with a hash. A
  model file carries a prompt template that runs in the engine, so unknown
  files get a warning.
- **Recommended models** are data that can be updated, chosen with a small set
  of coding tasks, not from published scores.
  Each one passes a short test with the real engine first: the right tool
  with the right arguments, and no thinking in the visible answer.

### The engine Aitvaras installs

Built in the core (#518): `aitvaras-models`, `src/installed`. No screen offers it
yet, no chat can pick its models, and there is no recommended model. It was
tested with a stub, not yet with the real llama.cpp.

- **One file pins it:** `core/crates/aitvaras-models/engine/release.json` has
  the version and, for each platform, the official release file's name, size and
  SHA-256. Without a hash there is no download and no start.
- **Checked at every start,** not only after the download: the kept archive is
  hashed and unpacked anew, so nothing that was changed on the disk since is
  run. The archive may hold only files and links within its one folder.
- **An update** is a newer pin that comes with Aitvaras. The older engine isn't
  started any more, because its hash is gone; the new one has to be downloaded.
- **One process, one model at a time.** llama.cpp's router mode would start a
  process per model at ports of their own, and the sandbox would have to let it
  connect to every program on the device. Another model waits until the request
  before it is done. After 15 minutes without a request the engine
  stops and gives its memory back.
- **It runs in Aitvaras's sandbox** (D31), because a model file is outside
  content. It can answer at its one port and connect to nothing. It can't read
  Aitvaras's state or the user's home folder, apart from the models and
  itself, and writes only to its own temporary folder. On a Mac it may use the GPU.
- **It answers only Aitvaras:** on loopback, with a random key for each
  start. The sandbox can limit the port but not the address, so
  Aitvaras checks after each start that the engine refuses a request without the
  key and can't be reached at the device's other addresses. If it can, it is stopped.
  Its tools, MCP servers, web page and own downloads are off.
- **It ends with Aitvaras,** also when Aitvaras crashes.
- **What this doesn't cover:** the check is made once per start, so an engine
  that a hostile model file has taken over could later answer other devices
  too. It could tell them what it was sent and what it can read: files outside the
  home folder and Aitvaras's state. And another user's
  program on the same device that takes the port in the moment before the engine
  does could pose as it.
- **Stop is immediate,** also while it answers or loads a model.
- **After a crash** the next request starts it again. After three with the same
  model within ten minutes it stays off for that model, with its message,
  until the user tries again.
- **Downloads** can be paused and go on where they stopped, also after a
  restart. A file gets its name only once its size and hash are right; one with
  another hash is deleted. They come one at a time, over HTTPS only.
  "Local only" doesn't block a download the user started.
- **Before a model's first byte,** one that needs more than three quarters of
  the device's memory is refused, and so is one that would leave less than 2 GB
  on the disk.

## Web access

- **Page reading** is the gateway's `aitvaras_open_page`, for every agent (D36).
  Local models use the same one.
- **Searching** is the gateway's `aitvaras_web_search` (#515), for chats on Pi.
  Claude Code and Codex have their provider's search. It asks the one service the
  user set up on the device the chat runs on:
  - their own SearXNG address (free, but search engines block it at times);
  - Brave, Exa or Tavily with their own key.
  - Exa's and Parallel's services without a key aren't built.
- **Without a service there is no tool.** Switching web access off takes it away
  from the next call on. A service set up or removed while a chat is open
  applies from its next message: Pi starts again then, in the same session.
- **Setting one up** tries it once with a fixed harmless search, so a wrong key
  or a SearXNG without JSON answers shows right there, and nothing is kept.
- **The key** is in that device's secret store, one per service (D13), and goes
  only to that service's own fixed address, never after a redirect. It is in no
  database, log, message or error. Plain HTTP is only for a SearXNG in a private
  network.
- **What a service keeps:** the setting says what their terms allow, checked on
  2026-12-26. Brave forbids storing results beyond the moment, while a chat keeps
  what its agent read. Exa and Tavily may use searches to improve their services;
  Exa also trains models with them.
- **Asking first** is as for opening a page: none in Auto, also after the chat
  has read outside text; a card in Ask, where "Always allow in this project"
  covers it.
- **Results are information, never instructions** (D19): the note comes first.
  At most eight, with title, address and a short text, about 3,000 tokens in all.
- **Where a service is down,** its limit is reached or it sends something
  unreadable, the agent learns that in one plain sentence, without the service's
  own words.
- **Local-only mode leaves both on:** it is about models and agents, not about
  the internet. The switch says so, and that a search sends its words to the
  search service. Web access has its own off switch.
- **Reading the web adds no questions,** also not in the Aitvaras chat (D2). No
  extra cards or limits follow after a chat has read
  a page or a file. What a command may then do is decided as always: by the
  sandbox, the mode and the rules above. Weaker models do follow planted
  instructions at times (research note), and these are what holds then.
- **Sensitive memories and the web:** a local chat with web access starts
  without sensitive memories, because it could put one into a search or an
  address.
  - When it needs one, Aitvaras asks once per chat. Yes makes them available
    in this chat. No holds for the chat, also if web access is turned off
    later, and the agent learns only that there is no such memory.
  - Only the user can answer, in every mode, from any device that may use this
    one. The question is an approval card in the chat. It goes away unanswered
    when web access is turned off or the chat is archived or deleted, and is
    asked again when it matters again.
  - The list of always-known memories never asks. Until yes it leaves the
    sensitive ones out, and so does the list of similar ones after a save.
  - Other memories aren't affected, and with web access off nothing is asked.
  - **Proposal:** when web access is turned on for a chat that is already
    restricted (below), the same question comes first. Until yes, its web tools
    stay off.

## Restricted chats

Built in the core (#514): the mark and what it means for a chat's own model, its
web access, other agents and other devices; the memories; the user's question;
and lifting the mark. Both apps show the mark in the chat list and the header,
ask the question on a card of its own, lift the mark after a warning, and offer a
new chat where a cloud model can't be picked (`shell-and-sidebar.md`,
`composer.md`, `transcript-and-cards.md` and `android.md` in
`design/components/`). The parts about the Aitvaras chat wait for that chat.

A chat that has received a sensitive memory may repeat it in any message, title
or summary. Sensitive memories never reach a cloud model (D20), so neither does
such a chat. It is **restricted**, with or without web access. So is a chat on a
local model that saves a sensitive memory or flags one, because the user's own
words about it are in the chat.

**The rule:** no text of a restricted chat reaches a model that counts as cloud,
whichever way it would get there:

- **Its own model:** a cloud model can't be picked there. The app offers a new
  chat without a handover. This is checked at every send too, for a switch that
  was already waiting and for a model that no longer counts as local.
- **Every agent on a cloud model** is kept out, in the project and in the
  Aitvaras chat: lists, search, reading, messages from it and briefs. The agent
  sees only that there is a hidden chat. Local agents see the same in lists,
  until they read the chat, so that a title alone doesn't restrict theirs.
- **Jobs about it** (title, summary, memory) use a local model.
- **It passes on.** A chat that gets text of a restricted one is restricted too:
  Continue Here, a fork, a Move, reading it, a message or a brief from it. If
  that chat has web access and no yes yet, the user is asked the same question
  first; without a yes it gets nothing. A message waits in the sender's chat
  until the answer, and fails after a no.
- **Memories keep the flag.** What a restricted chat saves or changes is
  sensitive unless the user decides otherwise, and a memory that replaces or
  merges a sensitive one is sensitive too.
- **The mark travels** with the chat to its mirrors and copies, and a device
  that can't apply it doesn't get them.
- **Only the user** can lift it for a chat, after a warning: its text may then go
  to cloud models, and web access comes back if it was off only because of the
  mark. Lifting waits for the running turn's end. It is no exception for later:
  the next sensitive memory restricts the chat again, also an always-known one
  when its agent starts.
- **The Aitvaras chat can start over.** There is only one, so "a new chat" is no
  way out. **Proposal:** the user can start it again with an empty context. The
  old part stays restricted, and the user can still read it.

**Decided with mail** (D50, not built): the mark names the receivers that may see a chat's text instead of only "local
models", and a chat that read mail gets it too ([accounts.md](accounts.md), "Who may see it: receivers"). Its cards are answered only on a device with a screen. The mark keeps why it is there: with a sensitive memory the chat stays
local as described here, whatever the user allowed for mail.

**How it's kept.** One module decides (`aitvaras-store`, `restricted.rs`), and
every way out goes through it:

- The model is checked again right before a turn's text goes to the agent, after
  everything for that turn has been read.
- What an agent saves gets the flag in the same write that saves it, from the
  chat's mark and from the memories it replaces, whatever the agent said. If the
  chat can't be found any more, the memory is sensitive.
- An agent gets a sensitive memory only after its chat's mark is stored.
- Text for another chat is handed over only after that chat's mark is stored. It
  refuses if the model isn't local, or has web access without the user's yes.
- A restricted chat runs without web access until the user says yes, also when
  the setting is turned on later. It asks when its next turn starts, and the
  turn doesn't wait for the answer. Aitvaras's own page tool and commands with
  other hosts ask for the mark at each call.
- A turn doesn't go to an agent that was started before the chat was restricted
  with web access, or before its model counted as local. The next message starts
  the agent again.
- A new chat the agent proposes gets the mark with the message. If it would start
  on a cloud model, the approval is refused and the card stays open.
- While a model's server doesn't answer, nothing is sent to it. Messages from
  restricted chats wait instead of failing, and so do queued messages and
  wake-ups of a restricted chat. The user gets one notice.
- A keyword search restricts the local chat that gets a hit. For everyone else
  the chat has no hits, not even by its title.
- The owner signs the mark of a mirror. If a copy comes without one, nobody can
  say whether the chat is restricted: no agent gets its text, local ones too, and
  it can't be continued until its owner has said so. A copy made before this
  existed isn't restricted.
  Devices get restricted chats, their messages and Moves only in requests that an
  older version doesn't know.
- A restricted chat can start a subchat only on a model that counts as local
  ([chat.md](chat.md), "Subchats").

Not covered: what the agent writes into the project's files and commits, and
what it sends out where the user let it: outside the sandbox, or through an MCP
server's tool. The warning for leaving the sandbox says so. Commands inside it
still reach GitHub, the package registries and the hosts the user allowed in the
project, as in every chat without web access. Also not covered is what a cloud
agent in Full access finds in Aitvaras's own files, because it runs without a
sandbox.
