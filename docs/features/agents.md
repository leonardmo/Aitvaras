# Agents and models

Decisions: D4, D12, D13, D14, D15, D17, D34.

## The agent list

| Agent | Interface | Runs on |
|---|---|---|
| Built-in agent | in-core loop, any model through the router | every peer |
| Claude Code | `claude` stream-json + control protocol (permissions, MCP, plan, questions) | peers with the CLI |
| Codex | `codex app-server` | peers with the CLI |
| GitHub Copilot | Copilot CLI over ACP | peers with the CLI |
| Pi (local coding, [local-models.md](local-models.md)) | its RPC mode, ships with Aitvaras | Mac and server peers with a local model |
| Harnesses the user adds (later, #521) | ACP | peers with the harness |

- **Each agent declares a capability table**, with one entry per feature:
  attachments, native resume, native fork, native compaction, plan mode,
  questions, approvals, usage, wake-ups, live command output, effort, MCP,
  and **tool lockdown**: whether the adapter can restrict the agent to
  Aitvaras's tools plus its own web search. Only agents with lockdown may
  power the Aitvaras chat ([dispatcher.md](dispatcher.md)).
  The UI and chat layer read only this table; adding an agent never means
  hunting through view code. Missing entries use the generic version
  (D12), and unsupported controls keep their space empty. The current tables
  are in [agent-capabilities.md](agent-capabilities.md), generated from the
  code.
- **No agent is preset.** Each device's page has an Agents group: **Add
  Agent…**, the version, sign-in, and per account Rename and Remove. A fresh
  install has none, and the new chat says "Add an agent to start chatting" with
  the button, unless a local model can run it or a model server just doesn't
  answer. An update from a version without the list keeps every installed
  CLI. The model picker lists only what is set up on the chat's device.
  - A device tells the others, and agents that ask which devices exist, only
    the agents that can run there at that moment: the CLI is installed, and not
    all of its accounts were removed. A missing CLI is reported with its
    install command, which Add Agent… shows on every device.
- **Account profiles.** Users add named accounts per agent, for example two
  Claude accounts and one Codex account. From the second one on, an account
  needs a name, which the picker, the chat and a handover show.
  - Each profile has its own CLI home (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, …)
    and signs in with the CLI's own browser flow.
  - One profile per CLI uses the default home, Aitvaras's own
    `~/.aitvaras/claude` and `~/.aitvaras/codex`, never the user's
    `~/.claude` or `~/.codex` (D13), so each CLI is signed in once more for
    Aitvaras. No launch reads or writes the user's own `~/.claude`,
    `~/.claude.json` or `~/.codex` (Codex's saved command rules there would
    run commands without asking Aitvaras, #251), so a Claude Code installed in `~/.claude/local` (the
    old installer) is refused with a reason. A chat started earlier keeps
    its session: resuming or forking it copies that one session over
    (for Codex, that thread's rollout file).
  - Each profile has its own model list, read by its own CLI after it signs in
    and when the CLI's version changes. A read that fails keeps the last list
    and its reason, which the device's Agents page shows with Try Again.
    Removing a profile deletes its list.
  - Removing a profile keeps its chats readable. When its CLI can't sign it
    out, whoever removed it reads that at once, and the log keeps it.
  - A profile whose folder can't be made isn't added; the error names the
    folder and the reason (in the server's container image, every one after
    an agent's first, #452).
  - Switching between two profiles of the same agent is a handover like any
    other switch.
- **Setup help.**
  - **CLI missing:** show the official install instructions and a Check
    again button.
  - **Signed out:** offer inline sign-in.
    To build: the message that ran into it goes out by itself after the sign-in,
    once, within 5 minutes, only if the agent never took it (otherwise the user gets
    Continue or Retry, or commands could run twice), and not if the chat or its account changed
    meanwhile. After that it stays in the composer.
  - **Incompatible version:** say so (older than the version the adapter
    was recorded against).
  - The check runs only the CLI's own `--version` and login-status
    commands in the profile's environment, never reading credential files.
  - **Signed in with an API key:** say so; Aitvaras uses API keys only when
    the user added one (D13).
  An agent can do this setup through a proposal (D16).
- **Child environments** inherit only what the CLI needs. Credential and
  endpoint overrides are stripped unless the user configured them for that
  profile.
- **Concurrency.** Up to eight chats per peer can have a turn in progress.
  Idle agent processes are evicted (least recently used first, chats with
  pending wake-ups last) and resume their native session on the next Send.
- **The built-in agent** handles assistant work, voice, background jobs and
  devices without CLI agents. It is not a coding harness: local coding goes
  through Pi ([local-models.md](local-models.md)).
- **The sandbox** is Aitvaras's own, the same for every agent and provider
  (D31). See "Sandbox" below.

## Sandbox

Every agent process starts through one place (`ProcessSpec` in
`aitvaras-agents`), so every adapter gets the same sandbox
(`aitvaras-sandbox`, D31).
- **What it's built from:** the chat's mode, the project's folders, the
  agent's CLI home and the host's deny list (`sandbox::for_launch`). Ask,
  Auto and Plan write in the project; Lockdown, background jobs and reviews
  (chat.md, "Review with fresh eyes") don't. A review keeps the registries and
  package caches, so it can run tests in its temp folder;
  Full access in a chat the user started has no sandbox, except in a subchat.
  With Pi it keeps
  Auto's, unless the user also chose to leave it.
- **Read-only inside the project** (D31): `PROTECTED` and git's control
  files (`sandbox::git_protected`) in each writable project folder, a
  symlinked one at its target. Subfolders aren't searched: their
  repositories and CLI folders are ordinary work. In Auto the
  reviewer (D33) watches writes there; with Pi, which has none, a command that
  isn't a known read or on the project's list asks.
- **Package caches** (D31): cargo, npm, pnpm, Yarn, pip, uv, Go, Bundler,
  Gradle, the Android plugin and Homebrew keep theirs in
  `<state>/caches/<project>`, set through their variables (`sandbox::CACHE_ENV`), and reach their registries
  (`REGISTRY_HOSTS`). Caches no agent used for 30 days are deleted at the
  next start. Lockdown and one-shot runs get neither.
- **Per launch:** a temp folder (`TMPDIR`, `TMP`, `TEMP`,
  `CLAUDE_CODE_TMPDIR` and, for zsh's here-documents, `TMPPREFIX` point at it) and a `CONNECT` proxy on loopback
  (`HTTPS_PROXY` and friends point at it; for Java both are in
  `JAVA_TOOL_OPTIONS`). Both end with the process. The
  launch's own values for these variables are dropped.
- **macOS:** `/usr/bin/sandbox-exec` with a closed-by-default Seatbelt
  profile (based on Codex's); paths go in as parameters, never as profile
  text. Processes start disclaimed (`posix_spawn` with the responsibility
  attribute), so they never use Aitvaras's privacy grants, sandboxed or
  not. What Aitvaras starts through `std` or `tokio` (MCP servers, git, `gh`, `ssh`,
  logins, version checks, dictation) gets the same from
  `aitvaras_sandbox::disclaim`, called last on the command: anything new that
  runs outside code must use it or `spawn`. `process-info*` is allowed only
  within the same sandbox, so a command can't read another program's
  arguments or environment.
- **Linux:** the `aitvaras-sandbox` helper, installed next to the Aitvaras
  binary, applies Landlock (files, TCP to the proxy's port only) and
  seccomp (no UDP, raw, netlink or Unix sockets, no `io_uring`, no change to
  another process's limits) to itself and
  then runs the CLI. Before that it enters its own user, mount and PID
  namespace and mounts the protected paths (git hooks and config, the
  CLIs' settings, D31) over themselves read-only, and the folders on their
  way over themselves, so they can't be moved. Protected paths that don't
  exist get a placeholder from the launcher first
  (`aitvaras-sandbox::placeholder`), removed after the launch if
  untouched. The helper stays as the namespace's init, with a `/proc` of its
  own (no other program's arguments), so every process
  the CLI started ends with it. It refuses to start on a kernel
  without Landlock ABI 4, and where user namespaces are restricted without
  its AppArmor profile (`deploy/apparmor/aitvaras-sandbox`, Ubuntu 23.10 and
  later). The server ships the helper next to `aitvarasd` in the archive
  and the .deb, and updates it with the server. In the container image it
  runs in container mode (D31): no namespaces, the rest as everywhere,
  and the CLIs' own settings must already belong to root.
  `aitvarasd probe` runs a sandbox self-test.
- **Every process group ends with the agent**, so commands it left running
  don't outlive it, also ones that left the group (D31, "Processes end
  together", with its gaps). `spawn::Own` says how a command's processes are
  recognised: by group, by the sandbox's mark, or by a word in the
  environment (`AITVARAS_COMMAND`, `aitvaras-sandbox/src/carried.rs`), where a
  shell of Aitvaras's starts the command in a group of its own and stays until
  the rest is gone. On Linux the helper does that for both words
  (`aitvaras-sandbox --keep`, `keep.rs`), as the parent of whatever loses its
  own; the word is for when that was killed (`carried_linux.rs`). It also takes
  a command outside the sandbox out of the helper's AppArmor profile.
- **One command outside:** the gateway tool `run_outside_sandbox` (D31)
  runs `/bin/sh -c <command>` in the project folder after the user
  approves it, with a short environment (path, home, locale), a timeout
  (2 minutes, at most 10) and the output cut at 32 KiB per stream. Launches
  that never leave the sandbox don't get it: whether one may comes only
  from its launch spec (`sandbox::may_leave_sandbox`: the Workspace preset
  inside the sandbox), which the gateway's launch context is built from.
  A Full access launch without a sandbox still lists it, because a resumed
  agent remembers it. There it runs nothing and answers that the agent's own
  commands run outside already.
  In Lockdown both adapters also decline the tool by name, before a card.
- **One command with ports (macOS):** the gateway tool `run_with_ports` (D31,
  `aitvaras-tools/src/ports.rs`) runs one command in the project folder in the
  launch's sandbox plus the ports it named or free ones Aitvaras picked, which
  it finds in `PORT`, `PORT_2` and so on. With `server` set the call returns
  once a port listens, and the command goes on. `running_servers` lists those,
  shows the last output and stops one; the user stops one above the composer
  (`TurnAction::StopServer`, `chat.stop_server` in the activity log). A command
  that names the port of a running command of the same launch gets it only to
  connect. Aitvaras looks with `lsof` who listens there while it runs (every
  0.3 seconds at first, later every 5), as `netstat` answers an app nothing,
  and whether the port answers at the Mac's own network addresses, which a
  server that keeps changing its process can't dodge.
  Each command's sandbox has a mark of its own (`Policy::mark`), which
  nothing started in it can lose: by that Aitvaras knows the command's
  listeners and ends all of its processes, detached ones too. The shell that
  watches the command is outside the sandbox, so the command can't end it. Servers end when the agent's process
  does: with the chat, a change that starts the agent anew, or Aitvaras.
- **One command with another host:** the gateway tool `run_with_hosts` (D31,
  `aitvaras-tools/src/network.rs`) runs one `/bin/sh -c` command in the
  project folder, in a sandbox of its own (`sandbox::for_command`) whose
  proxy also lets the named hosts through. In Auto the reviewer judges it
  (D33); in Ask it is a card, whose "Always allow this host" adds the host to
  the project's list (a grant named `network.host.<host>`). A project's hosts
  are read at launch, and a chat's agent starts again, resuming, with the
  next message after they changed. Both CLIs hear of the tool when they start
  (`HOSTS` in `launcher.rs`), because a refused `curl` only says "403". It
  has the timeout and output limits of `run_outside_sandbox`, and its answer
  lists the hosts the proxy refused.
- **Escape tests** (`aitvaras-sandbox/tests/escape.rs` and, per adapter,
  `aitvaras-agents/tests/sandbox.rs`) try every way out found so far:
  writes outside the project (directly, through a symlink, through `..`),
  reading denied files, direct TCP and UDP, DNS, a host the mode doesn't
  allow, a child that drops its environment or starts a new session, a
  nested sandbox, launchd jobs, LaunchServices and Apple Events, a Unix
  socket (the gateway's included, past the proxy), another program's
  arguments and environment. A new way
  out becomes a new attack there. `aitvaras-sandbox/tests/started.rs`,
  `started_linux.rs` (native, container mode and outside) and
  `aitvaras-tools/tests/gateway/ends.rs` cover how commands end and whose
  privacy grants they have.

## Aitvaras's own copies of the CLIs

Decision: D37. Issue: #637.

Aitvaras keeps its own copy of Claude Code and of Codex on every Mac and
server, so it can update them safely and a chat never loses its CLI in the
middle of a turn.

- **Where.** `<state>/agents/<cli>/<version>/`, one folder per version, never
  replaced in place: a running CLI reads its own program while it works.
  `copies.json` next to them names the version in use and the one before.
- **The user's installs stay untouched.** A CLI from npm, Homebrew or the
  vendor's installer is never updated, changed or removed. Until the first own
  copy is downloaded and tested, chats keep using it, found as before.
  Sign-ins stay as they are: the copy runs with the same CLI home
  (`~/.aitvaras/claude`, `~/.aitvaras/codex`, the accounts' folders).
- **A device without the CLI** gets it the same way: "Add Agent…" downloads
  and checks the copy, then the sign-in follows.
- **Only the official source, checked before anything runs.** The addresses
  are fixed in the code, HTTPS only, and a redirect to another host than the
  ones listed there ends the download.

  | CLI | From | Genuine when |
  |---|---|---|
  | Claude Code, Mac and Linux | Anthropic's release folder (`downloads.claude.ai`) | the release's manifest carries a valid signature (OpenPGP, checked by the rPGP library) of Anthropic's release key, which ships in Aitvaras by its fingerprint, and the program has the SHA-256 the manifest names. On a Mac the program's code signature also has to be Anthropic's Developer ID, checked without the network. |
  | Codex, Linux | OpenAI's releases on GitHub (`openai/codex`), the whole package: Codex looks for its search tool and its sandbox next to itself | the package's Sigstore signature (checked by the `sigstore-verify` library) was made by OpenAI's release workflow, in its repository, for exactly this version's tag, and names the same SHA-256 as GitHub's release list. |
  | Codex, Mac | the same | the package has the SHA-256 GitHub's release list names, and everything in its program folders, and every other Mac program or library in it, is signed with OpenAI's Developer ID, checked without the network; the ones every release has also with their own identifier, so another program of OpenAI's isn't taken for Codex. OpenAI publishes no Sigstore signature for Macs, so nothing OpenAI signed names the package as a whole: that a program is this version is what step 1 below shows. |

  The one redirect that is followed is GitHub's own, from a release's file to
  its file server. A preview is never the newest version.

  A newer version never comes from a file that fails a check, is larger than
  the limit, or is older than the one in use.
- **Tested before it is used.** In this order, each step with a time limit:
  1. It starts and says it is the version that was downloaded. A version
     older than the CLI chats use now (such as a newer one the user
     installed themself) isn't even downloaded.
  2. It is signed in: the CLI's first account, which is signed in with the
     version in use, is still signed in with the new one, and not with an
     API key (D13).
  3. It lists its models.
  4. It still asks before it acts: one short turn on its cheapest model, in
     an empty folder, asks it to run a command. Aitvaras has to receive the
     request for approval, and refuses it; the turn then has to end without
     the command having run.

  A device where the CLI isn't signed in yet runs only step 1: there is no
  sign-in to lose, and the others run with the next update. That is only
  when the new copy says it isn't signed in and the CLI in use says the same
  or isn't there. A CLI in use that is too old or gives no answer skips
  nothing.
- **Then new chats use it.** A chat with a turn in progress finishes it on the
  version it started with, and takes the new one with its next message: its
  CLI process ends then and resumes the session on the new version.
- **Go back.** The version before stays on the disk, and "Go back" makes it
  the one in use again, after step 1. Update then switches forward again
  without a new download, after all four steps. Older versions are deleted
  once no chat runs on them.
- **If a download or a test fails, nothing changes.** The files are deleted,
  the version in use stays, and the page says which step failed and why. Only
  a download that was interrupted keeps its part and goes on from there.
- **Their own updates are off.** Every Claude Code that Aitvaras starts runs
  with `DISABLE_UPDATES=1` and `DISABLE_AUTOUPDATER=1`, which no profile can
  switch back: its own copy changes only this way, and the user's install is
  never updated by a chat. Codex updates
  itself only from its terminal app and from its background service
  (`codex app-server daemon`), which keeps a copy of its own. Aitvaras starts
  neither; chats still run it with `check_for_update_on_startup` off.
- **Agents run the copies but can't change them.** The folder is read-only in
  the sandbox, for every agent and every mode that has one. The update is the
  tool `agent.update` (`confirmable`, D14): fixed code that takes only the
  CLI's name and "newest" or "previous", never an address, a version or a
  path. It asks every time and can't be allowed for good, and it is not
  among the tools agents get; an agent that wants a newer CLI says so in the
  chat, and the card there is #637's third part. The user's click in Settings
  at the device itself is the approval. A paired device that may use this one
  can ask for it: the card then waits on the device that runs the update, and
  the user approves it from any device that shows its cards.
  Asking again while that card waits makes no second one.
- **Looking for a newer version** asks the official source for its newest
  version number when the device's page opens, at most once a day, and a
  source that didn't answer not again for ten minutes. The page doesn't wait
  for it longer than a few seconds. It sends nothing but the request.
- **What the user sees** is the group "Agent versions" on the device's page
  (`design/components/devices-and-sign-in.md`): per CLI the version in use, where
  it comes from (own copy or the user's install), the newest version, the
  version to go back to, a waiting card, a running update's step or the last
  failure, and how many CLIs still run another version. The core writes the
  words, so both apps say the same. The page of a device with an older Aitvaras
  says that Aitvaras there comes first.

- **In a chat** a card says when the CLI there is outdated
  (`design/components/transcript-and-cards.md`, "An outdated agent"): once per
  version when another of the user's devices has a newer model through a newer CLI,
  and for as long as it lasts when the CLI is older than the oldest version the
  adapter works with. The card only leads to "Agent versions"; the update
  needs its own click there.

## Signing in from another device

The server (or any peer) signs its CLIs in without anyone typing on it
(D13). One mechanism for agent CLIs, and later MCP OAuth and accounts.

- **Start.** The device page of the peer (Devices in the Mac app) has a
  Sign In button per CLI. Starting a login is `confirmable`: the peer
  makes an approval card, and its CLI runs only after a paired device
  approves it. On the server itself,
  `aitvarasd login claude|codex` does the same in the terminal, for a server
  set up without an app: the service runs the sign-in, so accounts, policy
  and the activity log are the same as from the app, and asking there is the
  approval. It adds the agent if it isn't set up; `--add <name>` adds another
  account, `--account <name>` picks one, and an account that isn't there
  starts nothing. The terminal shows the link, and takes the pasted code for
  Claude Code (its other link calls back to a browser on the same machine).
  Closing the terminal cancels the sign-in. `aitvarasd accounts` lists the
  accounts with their sign-in. `aitvarasd login gh` and `login glab` run the
  GitHub and GitLab CLIs' own logins, which have no accounts here. The container image
  comes with `gh` only. An app from before
  GitLab's sign-in gets another device's page without it: it couldn't read the page.
- **Sign-in state** comes from the CLI's own status command, read like the
  agent setup check: an API-key login shows as "API key", not as signed in.
  A check that can't tell (the CLI's folder can't be cleaned, the CLI doesn't
  answer) ends with the reason in the row and Try Again, which checks again.
  It never shows as signed out, and the CLI never runs on a folder that isn't
  clean (#396).
- **In the account's row** (`design/components/devices-and-sign-in.md`): the
  approval, the link, the code and what went wrong. A device lists a
  sign-in in progress and how each account's last one ended, never a history.
  The row shows the link's host in large type, so a wrong site stands
  out, and opens the link in the default browser only on a tap. Only
  `https` links with a host are shown. There is no host allowlist:
  providers move sign-in hosts, and passkeys and password managers already
  refuse the wrong domain.
- **What each CLI does** (spike, December 2026):

  | CLI | Command | How it finishes |
  |---|---|---|
  | Claude Code | `claude auth login` | Opens `BROWSER` with a link whose `redirect_uri` is `http://localhost:<port>/callback` and listens there. The device the user is at listens on the same port on its loopback and relays the callback over the mesh. It stops listening when the sign-in is over. The CLI also prints a page that shows a code to paste: the fallback when the port is taken. |
  | Codex | `codex login --device-auth` | Prints a link and a one-time code; the login finishes in the browser. |
  | GitHub CLI | `gh auth login --web` | The same, with its device code. |
  | GitLab CLI | `glab auth login --device` | The same, for gitlab.com. For a company's own GitLab, the user runs `glab auth login` there themself. |

- **Relaying a callback.** The device listens on its loopback only while
  the login's window (10 minutes) is open. A request without a `state`
  gets a 404 and goes nowhere. One with a `state` goes to the peer, which
  hands it to the CLI only if it is the `state` the CLI put in its link,
  from the device that started the login, once, within the window; the
  browser shows the peer's refusal otherwise. The listener stops after
  the first callback that went through. A callback from an unpaired or
  another paired device, a replayed one, or one after the window closed
  never reaches the CLI.
- **Only the device that asked** sees a login's link and code on the
  device page, and only it can cancel it. Cancelling before the approval
  also removes the waiting card.
- **Secrets.** The one-time code, the callback and pasted codes are never
  stored or logged. The CLI keeps its tokens in its own store; Aitvaras
  never reads them.
- **MCP servers** sign in at the gateway of the device the user is at
  ("Signing in to an MCP server", below). The relay for a peer without a
  browser isn't connected to it yet (#157, #123).

## Background jobs

Jobs nobody watches use **one-shot isolated runs**: memory consolidation,
title generation, routine review, drafting a proposal, and the like.
- **The backend** is whatever the user picked for that job, falling back to
  the built-in agent.
- **The run** asks once, gets one answer, uses no tools, and works in a
  temporary folder that's deleted afterwards.
  An answer in the wrong shape is a failure, also when the CLI reports success.
  A finished run is never repeated because saving its usage failed.
- **Choosing a cloud backend for a job shows what leaves the device**, for
  example "conversation summaries and relevant facts".
- **Background work on local models is throttled** so the fans stay off: one
  job at a time, paced decoding, backing off when the device runs hot. It
  yields immediately when the user is waiting.

## Explaining commands

A small model says in one sentence what a command does (D30). How it looks is in
`design/components/transcript-and-cards.md`, "Cards"; here is how it runs.

- **What it gets:** the command as the agent asked for it, and the folder it runs
  in. Only Codex says where a command runs; a folder any other call names is
  ignored. Claude Code's shell keeps its folder, so once an earlier command may have
  moved it, the folder is "unknown", as it always is for a command on one of the
  user's servers. Not the chat, the agent's reason, the warnings
  or any file. A command over 16 KB isn't explained at all, since a cut one could
  hide its end.
- **Which model:** Settings, Chats, "Explain commands", per agent. "Small model"
  is the first one in the CLI's list with a small model's name (such as Haiku),
  else the chat's own; always at the lowest effort. For local models it's off; turned
  on, it's the chat's own model unless the user picks another local one.
- **How it runs:** a one-shot run through the agent's CLI and the chat's account,
  like the Auto reviewer: no tools, no project settings, an empty folder, 45 seconds
  at most, two at once. If it asks for a tool, it ends without an explanation.
- **What counts as an answer:** exactly one line with the run's own mark, at most
  280 characters, without hidden characters and without the usual words of a verdict such as "safe".
  Anything else is no explanation.
- **What is kept:** the last 64 in memory, so two screens share a run. Nothing is
  stored, synced or given to an agent, the reviewer or the policy.
- **Another device** names the card, row or entry; the device that has the command
  looks it up. The activity log keeps only the start of a command, in one line. Its
  chat has the whole one; where that isn't clear, there is no explanation.

## Model router

- Per task (chat, voice, triage, titles, extraction, consolidation, planning,
  embeddings), the user chooses a provider + model with a local fallback.
- **Local model sources:** the user's own Ollama, LM Studio and llama.cpp
  servers, or a llama.cpp server Aitvaras installs. On Android, LiteRT or llama.cpp.
  Paired devices offer theirs over the mesh (`inference`, D7), usable by the
  built-in agent and Pi; whether one counts as local is D15's
  rule, applied by the device that has it.
  - Each source reports its models and status.
  - Nothing is downloaded or bundled without the user asking.
- **The router enforces scopes:** a task that touches local-only data never
  goes to a cloud model. The global local-only switch (D4) disables every
  cloud model and agent at once.
- **Every routing decision is logged** (model, reason, latency, cost), so
  defaults can be tuned from evidence later.

## MCP gateway

- **Set once, reaches every agent and every account profile.** Aitvaras owns
  the MCP servers. Every launch gets exactly one MCP entry, `aitvaras`, and
  every server, stdio included, runs behind it. Secrets stay in the secret
  store, and an OAuth server signs in once per device, at the gateway, not
  once per CLI home.
- **One gateway per peer** serves every agent it launches, the built-in agent
  too. It exposes:
  - **Aitvaras tools**, scoped per project: memory, knowledge, calendar/tasks,
    mail read, activity, settings proposals, mesh capabilities, and sending a
    file to one of the user's devices (D51).
  - **The user's MCP servers**, namespaced as `<server>__<tool>`. The gateway
    starts stdio servers itself (working folder = the project, secrets put
    into their environment) and calls HTTP servers. Plain HTTP only for
    loopback and private-network addresses, labelled unencrypted.
- **How a launch connects.** The CLI starts a small stdio helper,
  `aitvaras-mcp`, which talks to the gateway over a socket only the user can
  open. Inside the sandbox, where no Unix socket is reachable (D31), it
  asks the launch's proxy for a tunnel to `gateway.aitvaras.invalid:443`
  (`AITVARAS_MCP_PROXY` names the proxy), and the proxy connects that to
  the socket. A random token, passed in the environment (never on the command
  line), binds the launch to its chat, project, agent and profile, and dies
  with the launch.
  - **Each launch has its own socket too.** It takes only that launch's
    token, so another chat's token is refused there, and it is removed with
    the launch. A launch ends when its CLI does, when the chat's mode
    changes and when the app quits. Its open sessions then close; a call
    or a tool listing that arrives after the launch ended but before its
    session closed is refused without starting any MCP server.
  - **The helper ships with the app and the server:** `aitvaras-mcp` in the
    Mac app's bundle, and `aitvarasd mcp` on the server.
  - **Without the gateway a chat still runs.** If the gateway or its helper
    doesn't start, the chat says once that Aitvaras's tools aren't available
    and why.
  - The socket is 0600 in a 0700 directory, and the gateway also checks the
    connecting process's user. A tunnel arrives from the proxy inside
    Aitvaras, so there the token is the only guard: the proxy listens on
    loopback, where another local account could reach it too. The helper's first line is
    `aitvaras-mcp/1 <token>`; a wrong, late or malformed line closes the
    connection without a byte sent back.
  - The gateway checks that the socket path fits the platform's Unix socket
    address before creating its directory. Startup reports an invalid gateway
    socket path if the configured state path is too long.
  - A stdio server gets a cleared environment: the basics (`PATH`, `HOME`,
    locale), its own settings and its secrets. Nothing else from Aitvaras's
    environment, the launch token included, reaches it.
  - The tool hints the agent sees (`readOnlyHint`, `destructiveHint`) say
    what Aitvaras decided, the tool's mark, not what the server claimed.
- **`aitvaras_devices`** (read-only) lists this device and the paired ones:
  name, online, OS, what they can run, and their models, cloud models left
  out in local-only mode. Agents use it to say where work could run; the
  per-turn fact line names the devices without it.
- **`aitvaras_open_page` (D36)** returns a public web page's text as
  Markdown, 36,000 bytes at a time (`start` continues), which both CLIs
  pass on uncut. Private and
  loopback addresses, other schemes and addresses with a login are refused
  before any card. An error (404, a file, a timeout) is a sentence the agent
  can act on. The "Web access" setting takes the tool away.
- **`aitvaras_web_search`** searches with the service the user set up, for chats
  on Pi only (`local-models.md`, "Web access").
- **GitHub and the remote (D38, #686), GitLab too (#687, #688).** Five tools, in chats of a project
  that may write there. Not in a restricted chat without web access: a search
  names what the chat is about.
  - **`aitvaras_github`** reads pull requests with their description, reviews and
    comments, their changes and checks, issues with comments, Actions runs and
    job logs, and searches issues. On GitLab: merge requests, pipelines and CI jobs. 36,000 bytes at a time (`start` continues); a
    log starts with its end. Each request is one `gh api` or `glab api` GET whose path the core
    builds, so an agent's input is a number, a listed word or a quoted search word.
  - **`aitvaras_git_fetch`** updates `origin/…` and takes no input. It has no card and
    is logged each time: the repository, how many branches moved or why it failed,
    never a branch's name or git's own words. No branch of the
    user's, tag or file changes. A branch the remote deleted stays, unless a new
    one needs its name as a folder (`topic`, then `topic/x`). The fetch itself runs in a repository of
    Aitvaras's own that borrows the project's objects, so no setting, hook or link in
    the project's repository counts. What arrived is written into the project's
    repository inside the sandbox, without network.
  - **`aitvaras_ask_repository`** asks the user for another repository, for this
    chat (`repository`), or to confirm the project's remote after it changed, for
    the whole project (`remote`). The card says which. It is a card in Ask
    and Auto. In Full access nothing is asked, and nothing stays allowed after it.
  - **`aitvaras_github_post`** comments on an issue or pull request, or posts a
    review with comments on lines. A review only comments, whatever the agent asks
    for. On GitLab an issue and a merge request can have the same number, so the agent
    says which (`on`), and a line that starts like `/merge` is refused: GitLab itself
    would carry it out. Text that hides something (characters that don't show, long gaps) or holds a
    token is refused.
  - **`aitvaras_git_push`** pushes the chat's branch to the same name on the
    remote and takes no branch, address or option. The rules are those of the
    Changes view's Push. It runs in a repository of Aitvaras's own like the fetch, so
    no hook or setting of the project's counts, and the objects are hashed again first.
    With `update_from_main` it has GitHub merge the main branch into the branch's
    open pull request. Without one, and on GitLab, which could only rebase it, the agent
    fetches, merges and pushes.
  - **Who decides about a post or a push** depends on the mode (D38). The core looks up
    the repository, the pull request's commit or the branch's two ends first. The
    card, the reviewer and the call all use that. If the pull request, the branch or
    the remote's address changed since, nothing is sent and the agent hears why.
  - **Nothing is posted twice.** The same text at the same place, from the same chat
    within a day, is refused with the address of the first. When an answer was lost,
    Aitvaras looks there first, and posts nothing while it can't tell.
  - **A review with comments on lines on GitLab** is written as drafts first, which only
    the user sees, and then published one by one: the request for all of them would
    publish the user's own drafts, too. If GitLab refuses a draft, all of ours are
    deleted again. If it stops in the middle, the agent hears which part is there.
  - Each post and push is in the activity log with its target, chat and agent.
  - Outside GitHub and GitLab, Aitvaras can't tell which branches are protected. A push to a
    branch that is there already then asks every time. So does a push of a new branch to
    GitLab when its rules can't be read, since a rule can cover a name in advance.
  - **The project's own repository** is the one its remote named before the first
    agent ran there. An agent can change the remote's address, never what
    Aitvaras noted. HTTPS and SSH addresses of the same repository count as the same.
  - A repository that GitHub has under another name now is not followed, nor an
    issue that was transferred to another one.
    GitHub and GitLab tokens in the text are replaced (not GitLab's for incoming mail,
    which look like file names), and `gh`'s, `glab`'s and git's own errors
    are never passed on: git quotes files it can't read.
  - On a disk that ignores case, as most Macs have, a fetch fails when the remote
    has two branches that differ only in case. Git itself can't keep both there.
  - Not supported: a remote whose host is a name from the user's SSH settings
    (reading then needs `repository`), partial clones, and a repository whose git folder isn't
    `.git` in its checkout. A fetch leaves out branches whose names aren't valid text
    and says how many.
- **Project history (D34).** `aitvaras_search_project_chats` finds earlier
  work and `aitvaras_read_project_chat` pages through permitted entries.
  `aitvaras_project_chats` lists the other running chats and the files
  they changed, plus chats paused by the user or stopped at a usage limit.
  See [chat.md](chat.md#working-in-the-same-folder-304).
- **Subchats (D34).** `aitvaras_subchat_options` lists device and
  model choices separately from subscription observations. The agent explains its
  choice, then calls `aitvaras_propose_subchat` with a clean brief. Only the
  user can start it. A parent answers a subchat's question with
  `aitvaras_answer_subchat` or hands it to the user with `aitvaras_ask_user`; it
  has no tool for approvals. A subchat has none of these.
  See [Subchats](chat.md#subchats-595).
- **Project conversations (D34).** `aitvaras_message_chat` queues information,
  requests and replies between connected chats. Each device checks access.
  Messages arrive as quoted data. Requests and replies can start a turn.
  Set `wakeOnReceipt` to wake on receipt or failure. See
  [chat.md](chat.md#conversations-305).
- **`aitvaras_set_title`** sets the chat's title and glyph once, in the
  first turn. It needs no card. Besides the chat's own label it can only
  pick an icon for a project that has none yet.
- **`aitvaras_set_steps`** sends the steps of the agent's task, the whole
  list each time, for the activity panel (#680). Claude Code and Pi get it, since
  they have no such tool with `-p` or at all; Codex keeps its own plan. It is
  loaded from the start, and the instructions name it.
  - It changes nothing but what the chat shows, so it has no card and no entry
    in the activity log. The gateway only checks the list; the adapter reads
    the steps from the agent's own call, so they can't reach another chat.
  - After ten actions without a new list, an agent whose list still has open
    steps gets a short reminder along with something it reads anyway: Claude
    Code after a tool call, Pi with a tool's result, Codex as a note in its
    thread. It costs no turn and no request, and the chat doesn't show it.
    Before its final reply the agent checks the list once. Aitvaras never
    marks a step itself.
  - At most 30 steps of 200 characters, shown as plain text. A list with a bad
    step is refused whole, and the last one stays.
  - A subagent's list isn't shown. The Aitvaras chat and background jobs don't
    have the tool.
- **The user's servers (D42).** `aitvaras_ask_server` asks once for the servers a task needs, and
  `aitvaras_server` then runs one command there. Aitvaras makes the connection, sorts
  each command and decides what still asks. See [areas.md](areas.md#servers).
- **Adding a tool of Aitvaras's own.** A tool implements `AitvarasTool` and is
  added with `Gateway::add_tool`. Its risk level decides about cards and the
  activity log, so it needs no policy code of its own.
- **New tools reach running sessions.** The gateway sends
  `tools/list_changed`. Where an agent doesn't refresh (Codex by default),
  two gateway tools, `find_tools` and `call_tool`, find and call any current
  tool under the same policy, and the adapter adds a
  one-line note about new tools to the next turn.
- **Where the agent runs.** Each turn carries one line built from facts:
  "You run on Server (Linux, arm64) in `<project path>`; devices: Mac
  (online), Phone (offline)." It ends with the chat's mode and whether the
  turn runs inside the sandbox; outside it, it adds that the agent runs its
  commands itself and what it heard about the sandbox's limits doesn't hold
  now. A mode changed during a turn is in the next turn's line. The gateway tool `aitvaras_devices` (a read)
  gives current details: devices, online state, capabilities and models.
  In local-only mode it lists only local models. Addresses, ports and keys
  never appear.
- **Policy sits in front of every call** (D14), and everything a server
  returns is data (D19).
  - The gateway alone asks. In a chat the CLI is told to let the gateway's
    tools through, so one call never gets two cards. Lockdown, Plan and
    one-shot runs keep the CLI's own rules, and so does a profile that loads
    the CLI's own servers.
  - A card puts the chat in "Needs you", and Stop ends the turn's waiting
    calls. An Allow for such a card after Stop comes too late: the card ends
    cancelled like the call's entry in the activity log, and "Always allow"
    stores nothing. An Allow given before Stop stands, but the stopped call
    still doesn't run. A Deny in that moment is recorded as a denial. The
    same holds for the cards of the agent's own tools.
  - **Waiting has no limit.** Every CLI gives up on a silent call by itself
    (Codex after 60 seconds, Claude Code after 30 minutes). Each launch sets
    that limit for the gateway to 24 days, the longest their timers take: for
    Claude Code as `timeout` in the gateway's own entry, which covers silent
    calls too and which no variable or settings file of the user lowers, for
    Codex as `tool_timeout_sec`, for Pi as `timeout`.
  - **An agent that gives up anyway** can't be given the result any more. The
    call ends, its card expires, a later Allow or Always allow runs and stores
    nothing, and the chat says "Claude Code stopped waiting for your answer, so
    this didn't run: …". The activity log says the same. Codex and Pi cancel
    the request. Claude Code tells only its own stream that the step failed,
    so the chat matches that step with the call by Claude's id for it. A step
    that Claude moves to the background has not failed and keeps its card until
    Claude says that it was stopped.
  - **An agent whose connection to the gateway closes** while its launch goes on
    has given up in the same way: its open calls end as soon as the connection
    does, their cards expire and the chat says so. When Aitvaras itself ends the
    agent, the cards are cancelled, as with Stop.
  - Other cards and steps of the turn go on. Claude Code runs the steps of
    one message one after another, so what follows a waiting card starts when
    it is answered.
  - The chat's mode (Ask / Auto / Full access) applies to MCP tools like to
    the agent's own. A server has no mode of its own; per project it's on or
    off.
  - Every tool has a mark: read, change or critical. Marks start from the
    server's annotations (an explicit `readOnlyHint` is a read, an explicit
    `destructiveHint` critical, anything else a change), apply in every
    project, and the user can change each one.
  - "Always allow in this project" creates an exact grant for the tool as
    the server defines it. Changing a mark or the mode keeps it; when the
    server changes the tool, only that tool's grant drops, and a "read"
    mark goes back to "change" until the user confirms it. A "critical" one
    stays. A server that is removed, or moved to another host in Settings,
    loses all its grants (`design/components/mcp-servers.md`, "One server").
  - Changes get one activity entry per call; reads are rolled up per turn
    and server (D14).
- **Aitvaras answers MCP's other requests itself.** A form a server asks for
  becomes an Aitvaras card, built from the design system's components for
  MCP's fixed field types; the values go to the server, never to the agent.
  A server's request for a model completion goes through the model router
  (local-only and memory scopes apply). Roots are the project's folders.
- **Strict by default.** Every account profile launches with only
  Aitvaras's servers (`--strict-mcp-config` for Claude; for Codex the home's
  own servers are disabled per launch). Each adapter reports what its CLI
  actually loaded.
  - **Servers the user added to a CLI** don't load. A one-time "Bring these
    servers over?" card and "Use for all agents" import them, with a choice on
    name collisions. Aitvaras never edits or removes the CLI's own copy.
  - **Agent built-ins** (IDE and browser servers, computer use, Copilot's
    GitHub server) stay on, each with a per-profile switch.
  - **Account connectors** (configured on the provider's website: claude.ai
    connectors, Codex's apps) are off by default and can be switched on per
    profile, labelled "outside Aitvaras policy, only this account".
  - The CLIs' own strict modes don't cover everything (plugin servers, for
    one), so each adapter switches off what's left before the first turn.
    What each CLI drops is in [agent-capabilities.md](agent-capabilities.md).
  - A per-profile Sensitive setting also loads the CLI's own servers, with
    the same label.
- **Signing in to an MCP server.** The gateway is the OAuth client, following
  the MCP authorization specification: one sign-in per server and device,
  used by every chat, agent and account there. No CLI ever sees a token.
  - **Nothing opens by itself.** The user's tap starts a sign-in: the gateway
    asks the server for its sign-in service, registers Aitvaras there
    (dynamic client registration) and shows the page's host in large type.
    A second tap opens the page in the browser.
  - **The answer** comes to a listener on `127.0.0.1` with a port of its own,
    open for ten minutes or until the sign-in ends. It takes one request
    with the sign-in's exact `state`, for its own address (`Host`). Anything
    else gets a 404 and changes nothing. PKCE (S256), the server's address as
    the token's `resource`, and the service's name in the answer (`iss`) are
    checked too.
  - **Refused before anything is sent or shown:** a sign-in service whose
    metadata doesn't match its name or the server, an address without HTTPS
    or in a private network (unless the server itself is on this device), a
    service without PKCE, and a sign-in page whose address already sets
    fields such as `state` or `redirect_uri`.
  - **Tokens** live only in the device's secret store, tied to the server's
    exact address: a definition that names another address, or a server that
    names another sign-in service, doesn't get them. They are renewed at the
    gateway, one renewal at a time, and a renewal is saved even when the call
    that needed it is stopped. A request with a token follows no
    redirect. Tool results and errors that carry one back are withheld.
    Removing a server or signing out forgets them here; while the secret
    store is locked, signing out says that it can't, and a removed server's
    tokens go once the store opens. The service isn't told, so its own page can
    still list the sign-in.
  - **When it runs out,** or the server wants more access than it granted,
    the agent's call returns an error that says the user has to sign in, and
    the server's state becomes "sign in again".
  - **To decide (#653):** when a call that was already sent may be sent again. It
    may have run. Today it is after a refused token, with a new one, and the
    client library probably does it after an expired session too.
  - **Not possible yet:** services that take only apps registered by hand or
    named by a client ID document, servers on another device or on a private
    address behind a name, and a server with its own `Authorization` header,
    which keeps using that key.
  - Code: `aitvaras-tools/src/oauth.rs` and `signed_in.rs` over `rmcp`'s
    client. Its attack tests
    are in `tests/oauth.rs` there.
- **Across devices.** Server definitions replicate; secrets don't. A server
  runs on **every device** (each with its own secrets) or on **one device,
  shared** with the others over the mesh, like a local app's server on the
  Mac or a home-network server on the server. Devices that can't run a
  server (phones and stdio) reach it through a peer. The server peer's
  OAuth sign-in runs in the browser of the device the user is at, and the
  token is handed over once through the encrypted pairing channel. It is
  the same remote sign-in as for agent CLIs (D13): tap the link on the
  phone, and the `localhost` callback is forwarded over the mesh.
- **Local-only mode** turns off every HTTP server and every stdio server not
  marked "runs locally only".
- **Agents set servers up.** From a name, a URL or a README, an agent drafts
  the complete definition: transport, command, arguments, environment,
  headers, which values are secrets, scope, where it runs and proposed tool
  marks. That's one proposal card (D16); stdio servers are Sensitive. Secrets go into secure fields or an OAuth sign-in, never to the
  agent, and a connection test shows the tools found. Agents can propose
  removing or re-scoping a server the same way.
- **A reach view** shows, per server, which agents, profiles and devices get
  it and their status (connected, needs sign-in, off, via another device,
  not installed), with its source named.

## Icons for agents, services and MCP servers

- **Every agent, service and MCP server has an icon and a color**, both part of
  its configuration. The name is always shown next to the icon.
- **Defaults say where it runs:** a cloud glyph for cloud agents, a chip for
  local models on this device, a server for models on the user's server peer.
  The color starts neutral.
- **The user can set any icon**: a symbol from the app's set, or an image of
  their own. Aitvaras never ships or suggests third-party logos; whatever the
  user picks stays on their devices (D4).
- **The configuring agent can source an icon when the user asks** ("use the
  provider's logo"): it fetches the image the user means and proposes it as the
  icon, like any other setting change (D16). The fetched file is data, not
  instructions (D19). No dedicated feature is built for this; it is part of the
  agent's normal settings work.
- Design: `design/components/agent-identity.md`.

## Terminal and SSH (later)

- **A shared terminal** that the user and a chat's agent both type into, for
  example after the user logged in to a remote machine.
- **Agent SSH keys** held in hardware-backed storage, with in-app grants like
  "this chat may use key X on host Y for 2 hours", and every use logged.
