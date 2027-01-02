# Settings and proposals

Decisions: D14, D16, D24.

## Settings registry

One list in the core holds every setting. Features add entries to it and
never store settings their own way.

- **Each entry has** a stable id, type, default, name and search words, one
  place in the UI, a kind and a class.
- **Kind,** fixed per setting, so the user never chooses it:
  - **All devices:** replicated (D8). The latest change wins.
  - **This device:** stored only there, never synced.
  - **Project:** replicated with the project, on the project's own page. It
    may replace an all-devices default and shows "Default" until it's
    changed.
- **Class:** what an agent may do with it.
  - **Normal:** agents may propose changes.
  - **Sensitive:** agents may propose, and the card says what gets less
    secure ("Agents could then run commands without asking"). A project's
    setup command is (D31). The new-chat mode isn't: it offers only Ask and
    Auto, and Full access is chosen per chat on each device.
  - **User only:** agents can't propose it (below).
- **Changes apply at once,** and a running turn keeps what it started with.
  Every change is in the activity log.
- **A value from a newer version** that this one doesn't know is kept and
  ignored; the default applies.
- **Choices that belong to a single chat** stay in the chat.
- **Where it lives** (#232): the entries in `aitvaras-model` (`settings.rs`),
  the values in `aitvaras-store` (`settings.rs`). All-devices and project
  values are replicated registers; they travel as `toolMark` ops with their
  own fields, like device records, so devices on protocol 1.4 keep syncing.
  This-device values are rows in `device_settings` and never become an op.
  Every change goes through the `settings.set` tool, so it passes the
  policy and is in the activity log.
- **New chats** start with the agent, model, effort and mode the project
  fixes on its page, else what was last chosen in the project on this
  device, else Settings > Chats. A chat Aitvaras starts itself isn't a
  choice. The agent includes its account, also an added one. Where that account
  was removed or is another device's, the chat starts on another account of the
  same agent, and the Model chip shows which; a chat on the device that has it
  still starts with it.
- **Full access is never a synced default:** the mode in Settings > Chats
  and on a project's page offers Ask and Auto only. Full access is chosen
  per chat on each device (devices-and-sync.md), so a change on one device
  can never start chats on another without Aitvaras's sandbox.
- **Text settings never start with `-`**: model and effort reach an agent
  CLI as arguments, and a synced value must not read as a flag.

## The Settings page

Settings open in the main window (⌘,), not in a window of their own. Their
sidebar shows where a setting applies:

| Group | Page | Contains |
|---|---|---|
| All devices | Chats | defaults for new chats and user-only access switch for General history (off by default) and for web access (on by default, D36) |
| | MCP servers | servers, on or off |
| | Permissions | what the user always allowed, per project, with Remove, servers and their confirmed identity included ([areas.md](areas.md)); also adds a command for chats on Pi, for a project's folder on a device that can be reached ([local-models.md](local-models.md)) |
| Devices | one page per device | updates, notifications, agents and sign-ins, network, what other devices may use, activity |
| | Add device | pairing |

- **Another device's page** shows and changes only that device's own
  (this-device) settings; the others it changes on itself and they arrive
  by sync. It works while that device is online, for example
  for a server without a screen. The change passes that device's policy.
  Offline, its settings are greyed out with the reason.
- **Not in here:** project settings (the project page) and memory (the
  Memory page). Search finds their settings too and opens them there.
- **How pages are built:** the rules in
  [settings-and-empty-states.md](../../design/components/settings-and-empty-states.md).
  Read them before adding a setting.

## Activity retention

On the page of each device that keeps a log, **Clear entries older than** offers
7, 30, 90, or 365 days. After confirmation, it permanently removes entries older
than that age from that device's activity log and search. Entries exactly at
the cutoff stay. The activity log records how many entries were cleared.

For another device the question is that device's own card, which names it and can
be answered in either app or on any device that may use it (D14). Only a device
with a screen that may use it can ask. The log there records which device asked.
The question stays open there while the connection is lost. The app asks on for a
minute without making a second one; Clear… pressed again after that does.

## Proposals

- **One proposal object for every configuration change an agent wants:**
  settings, MCP servers, account connections, permissions and grants,
  services, triggers and schedules, project setup.
- **What the user sees.** A readable diff in plain words, for example "New MCP
  server Notion (HTTPS, OAuth), this project only, writes need approval". It
  appears as a card in the chat that asked, in Home's attention list, and as a
  notification when the user isn't looking. A subchat's proposal goes to its
  parent first, which can turn it down or pass it on ([chat.md](chat.md),
  "Subchats").
- **A host every command in the project can reach** (D31, `allow_host`) can
  be proposed for the agent's own project, as can its setup command.
- **An allowed command for chats on Pi** ([local-models.md](local-models.md)) can
  be proposed for the chat's own project only. The card shows the exact command
  and folder as they would be stored, never the agent's own wording.
- **One card per request,** however many changes it has, each as old → new.
  The whole card is approved or rejected.
- **An open proposal is a card that needs the user** like any other in the
  chat: below the activity panel, counted with the others ("1 of 3"), and the
  chat says "Needs you". It stays after the turn until it's answered. Once
  answered the card is gone, on every device and after a restart. The turn's
  details keep an approved one with the answer; a rejected one stays in the
  chat as a line with Allow Again ("Not repeated" below). An approved one stays while a server
  it added still has to be checked and turned on; until then the user can still
  decline that server ("Declining a server later").
- **A card is always needed.** Full access never skips it. The agent goes on
  meanwhile, an ignored card changes nothing, and a card whose old values
  changed in the meantime has to be reviewed again.
- **Another device's settings** can be proposed too; they apply only while
  it's online, and otherwise the card says so.
- **Only the user** can:
  - pair and remove devices
  - enter passwords, keys and other secrets
  - delete things permanently
  - use the local-only switch
- **Not repeated, never a dead end:** a rejected proposal isn't made again in
  that chat until the user allows it.
  - The rejected proposal stays in the chat as one line, "You declined: …", with
    **Allow Again**. If the agent of the parent chat declined it, the line says
    "The parent chat declined: …" instead, and the subchat's agent hears that
    it wasn't the user. Allow Again is the user's there too.
  - An agent that sends it again gets no card. Its call shows "You rejected this
    earlier in this chat: …", also with Allow Again, and the agent is told that
    the user can allow it there.
  - Only the user's click lifts it, on any of their devices; no agent's tool
    does. One click allows one new card. After it the line says that the agent can
    propose this again, until it does; then the line moves to the turn's details.
  - The same goes for everything a proposal can hold (settings, links between
    projects, servers) and for a proposal with a server the user declined later.
    A server the user picks from their project's own list gets its card also after
    a no: picking it is the user's word.
- **Approve applies, Reject records.** Both are logged with provenance.
  Approving a connection starts its sign-in, and the agent never sees
  credentials.
- **Agents do the legwork.** When a user says "turn on X" or "set up Y", the
  agent looks things up and fills in everything it can. The conversation
  should end with a ready card, not click instructions.
- **Approved configuration runs within its declared limits.** Actions at
  runtime still pass policy (D14).

### Settings, projects and MCP servers (#233)

**Every chat is told that this is the way.** Claude Code's and Codex's own
prompts name their own setup (`/mcp`, `claude mcp add`, `codex mcp`, config
files), which never reaches an Aitvaras chat. A short note in the agent's
instructions (`SETUP` in `aitvaras-chat`) and the proposal tool's description
say so, and that the user is never sent to a terminal or a slash command for
it. A chat that runs without Aitvaras's tools gets a version that names none.
A resumed Codex thread may keep the instructions it started
with, so it hears the note again in its first turn. What the tool can do now
is said only in its description.

The gateway offers `aitvaras_read_settings` and
`aitvaras_propose_configuration`. A proposal belongs to one turn on the
chat's owning device. It stays in the chat after the turn ends. Repeated
identical drafts reuse their pending card. An identical rejected draft is
refused in that chat until the user picks Allow Again ("Not repeated, never a
dead end" above).

The native Approve action compares the stored old values in the same writer
transaction that applies the batch. If a value changed, the card refreshes
and needs another click. A paired Mac sends the decision directly to the
chat's owner. An offline peer's decisions are never put in the chat outbox.

Server definitions show the exact command and arguments or HTTP address,
their project scope, and where they run. Public header and environment values
are visible in the diff. Credentials go into secure fields (an agent can't
give a value for a field whose name sounds like one, such as `APIKEY`, or an
address with a login in it, nor put one into a server's command line or
address; a line may name a field, as in `--api-key "$API_KEY"`) and stay in the
executing device's secret store, in the same entry as its device key (on
the Mac one Keychain item, so a self-signed update asks once, D32). They
are available once the app has read that entry with the user's OK; until
then a server's credential counts as missing and a new one can't be saved. A
server that uses plaintext HTTP cannot take credentials. An approved server
starts disabled. For a command, the connection check lists the discovered
tools and the user can confirm or tighten their marks before turning the
server on. A hosted server connects from its card (next section).
The app keeps the definition on this device until that review finishes.
Servers assigned to this device keep their definition and project scope here.
Forwarding a device's server to other devices
is tracked in #123.

## Home and attention

- **Home** shows at most five attention rows, decisions first: approvals,
  then problems, then notices. "N more" opens the full list.
- **Approvals and proposals** use the same full card as in Chat. Problems can
  be dismissed individually, and "Dismiss all" never dismisses approvals or
  results whose outcome is unknown.
- **One notification router** decides where and when the user is told: the
  device in use, held for later or immediately, bundled at a break. Urgent
  items always go through. It is quiet by design: every proactive
  notification can say why it came now.
- **The device in use comes first** (D41, #700). While the user is active in
  Aitvaras on one device, that one shows what came up, and the others wait up to
  two minutes for a reaction. They notify sooner when the user leaves it. Built
  on the phone for chats that need the user and for finished, failed and stopped
  ones; on the Mac so far for approvals and for its own chats that got no further.
- **From any chat:** a bar in the open chat says "1 chat needs you" and opens the
  full card on top of it (`design/components/transcript-and-cards.md`, "From any
  chat").
- **The number on the app's icon** says how many answers are waited for, the same on
  every device, also while the user is active elsewhere
  (`design/components/launch-and-notices.md`).
- **On this device** (its own page only, never another device's): notifications
  on or off, and their sound. Nothing is posted for the chat the user is
  looking at. Agents can't propose turning them off. When the system itself
  keeps them back, the page says so and opens the system's settings.
- **For held and urgent notifications** (from the Swift app, each a test when
  built):
  - A system alert about mail or another outside message holds no content, only
    that there is something to look at. Lock screens are visible to others.
  - If holding a notification fails, it is delivered at once instead of lost.
    A held one expires, and a briefing clears only what it showed.
  - Dismiss acts on what was on screen at the click, so a newer failure of the
    same job stays. Undo never brings back what expired or changed since.
  - An urgent one for another device is queued, tried again, and dropped once
    it is stale. It is never sent twice because saving the delivery failed.

### Connecting a hosted MCP server

"Connect <service>" in a chat, or Add Server in Settings > MCP servers.

1. **One card** shows the name, the whole address, the projects and the
   devices, and every header value the agent chose. The address is the one
   really reached: look-alike letters show as `xn--…`. Connect approves exactly
   that; Not Now rejects it. The agent can't put a key field on it.
2. **Aitvaras tries the server.** If it wants a sign-in, the card shows the
   host of the sign-in page in large type and which server gets the access,
   and Sign In opens the page in the browser. Two clicks on purpose: the host
   is known only after the server was asked, and nothing opens without a click.
   How the sign-in works:
   [agents.md](agents.md#mcp-gateway), "Signing in to an MCP server".
3. **A key field appears only** if the server has no browser sign-in, or if it
   failed and the agent named another header for its key. The key goes into
   this device's secret store. If the server refuses it, the card says so and
   asks again. After any other failure the key stays saved: Try Again uses it,
   and another one can be entered.
4. **Connected:** the server turns on by itself, and the card says how many tools
   it has, what they may do and what the first ones are called.
   Each tool's mark follows the server's annotations, or the agent's proposal
   where that is stricter; the agent can't loosen one. A command never turns on
   by itself. The card stays until the user's next message; after that the
   proposal is only in the details.
5. **The agent carries on** in the same chat: a note tells it that the server is
   connected, once its turn has ended. It waits at most ten minutes and doesn't
   start a chat the user stopped; there, the tools are ready for the next
   message.

- **Declining a server later.** Until a server from a proposal is connected, its
  card can still be declined: while it is tried, at the sign-in, at the key, after a
  failure, and for a command also before its tools are turned on.
  - It ends the check or the sign-in that runs. An answer that arrives afterwards
    changes nothing.
  - It removes what the proposal added and that never worked: the server, and its
    keys and sign-in in this device's secret store. If that store is still closed,
    they go as soon as it opens. Until it is connected, a server is only on the
    device the chat runs on, so nothing has to be removed elsewhere.
  - Never more: a server that is connected stays (Settings removes it), as do the
    proposal's other servers and changes. Each server has its own keys, so no other
    one loses any.
  - For the agent it is a no like the first one: if nothing of the proposal is left,
    it counts as rejected and isn't made again in that chat, unless the user picks
    Allow Again. With other changes in it, it isn't made again either; its line,
    "You declined a part: …", has Allow Again and says which server was declined.
  - Only the user can do it, on any of their devices. No tool of an agent does. The
    activity log keeps it.
- **Removing a server** in any way also removes its keys and sign-in from the secret
  store of each device.
- **A failed try says why:** the key was refused, the sign-in service had a
  problem, no answer in time, not reachable, an error (with its HTTP status), an
  answer that isn't MCP, more than 1,000 tools, a list of them that is too long
  to read, or the secret store is still closed. The proposal and the activity log keep the same reason. It is
  always Aitvaras's own sentence plus at most the status code, never text from
  the server (D19). A command's failed check says why, too.
- **When a sign-in ends or is missing on this Mac,** the tools return an error
  that says so, and chats whose project uses the server show a card to sign in.
- **In Settings,** each hosted server has a line for this Mac: Connect, Sign In,
  the key, Try Again or Sign Out. Every device signs in for itself. Connecting
  and saving a key are in the activity log. A server whose card still waits in
  a chat gets its key there.
- **A chat on another device** needs that device's sign-in; its card says so.

### A project's own list

Some repositories list MCP servers in `.mcp.json`. Chats don't load that
file. Instead, a chat in such a project offers once to look at them: Review or Not
Now. That holds for a chat on any device, from the Mac and the phone: the device
that runs the chat reads its own folder and remembers the answer for it. Only
a device with a screen may ask or answer. Either answer is in the activity log of
the device that runs the chat, with the device it came from (D14).

- **The file is untrusted input.** Reading it adds and starts nothing. Review
  puts an ordinary card in the chat for each server, only for this project and the
  device that runs the chat. Approving works as for any other: a command is shown in
  full and turns on only after a look at its tools.
- **Read narrowly:** only a regular file in the project's folder, at most 64 KB
  and 10 servers. A link, a pipe or broken JSON is no offer.
- **No values from the file.** A card and the database never hold what the file
  sets for a header or an environment variable. A command's card asks for each
  variable (empty ones aside), whatever its name. A web server is tried without
  its key first, as always; one with any other header is left out.
- **Only plain addresses and arguments,** because the card and the database hold
  them in full. A server is offered only if each argument is a known flag, a
  switch, or a plain value: a path, a word, a package or image with its version,
  a web address without login, query or fragment, or `-e NAME` for a variable the
  file sets. A flag Aitvaras doesn't know may not have a value
  (`VALUE_FLAGS` in `repo_servers.rs`). Words such as `key` or `password` and parts
  that look generated leave the server out, as do SSE and plain HTTP with
  headers. So some harmless servers aren't offered; an agent can still propose
  them. Limit: a short password that stands alone or under a harmless name
  can't be told from other text.
- **Names** have up to 24 lowercase letters, digits, `-` and `_`, as everywhere.
  Others, such as `GitHub`, and ones already in use are left out.
- **Review needs room for all of them** (ten open cards per chat); until then the
  offer stays.
- Chats on other devices don't offer it yet.
