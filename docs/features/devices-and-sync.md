# Devices, mesh and sync

Decisions: D1, D5, D7, D8, D9, D11.

## Pairing

- **First device.** It creates the user's device group.
- **Adding a device.**
  - On a paired device (or the server), open the pairing window. It shows a
    QR code and a link to copy, valid for ten minutes and one use.
  - On the new device, scan the code or paste the link. The two devices
    prove the one-time secret to each other and pin each other's keys.
  - The new device gets the group's replicated data, and its key is pinned
    by everyone.
- **Server.** `aitvarasd` prints the pairing link and its QR code in its log
  on first start, and on request.
- **Removing a device** revokes its key everywhere and drops its open
  connections. Its owned chats stay on it, and their mirrors stay readable.
- **Addresses** come from the pairing link, a manual entry or the user's
  VPN, and paired devices tell each other new addresses over the mesh.
  Nothing announces Aitvaras on the network, there's no discovery, no relay
  and no public exposure (D9).
- **Listening.** Phones only connect outward. The server listens, and a Mac
  listens only while other devices need to reach it.
  - By default a listener is reachable on all networks, with no setup. Only
    paired keys get past the handshake.
  - **Reachable on** (device settings): all networks, or only chosen
    addresses. The list shows each address with a label (local network,
    likely VPN, public), so the user can pick the VPN address without
    looking anything up.
  - **Port:** random on first start, kept, and changeable in settings.

## Capabilities and the mesh

- **Each device publishes its capability list**, with the OS-level permission
  state of each entry (granted / not granted / unsupported).
- **The Devices page** shows every device, its capabilities, online status,
  and the per-capability switch: always / ask / never for requests from other
  devices.
  - It also pairs: paste the link a device or `aitvarasd pair` shows.
  - Each online device's own page: version and update, its agent CLIs
    and whether they're signed in, sign-ins in progress
    ([agents.md](agents.md), "Signing in from another device"), and its
    waiting approval cards.
  - The Mac keeps its device key in the Keychain, one per state directory;
    isolated test profiles keep it in memory.
- **Remote capability calls**
  - **Policy:** the owning device's policy applies. Approval cards appear on
    whichever device the user is at.
  - **Provenance:** every call is logged on both sides, with the calling chat
    and device.
  - **Unreachable device:** a call to an offline device fails fast with a
    clear "device offline" result: connecting gives up after 3 seconds, and
    for 10 seconds after that, calls fail at once. It never hangs a turn.
- **Phones in the background.** Android keeps a lightweight connection while
  allowed. iOS (later) is woken by Apple push for a request and answers within
  its background window. Some capabilities, like file access, may need the app
  open, and the result says so.

## Sync

- **Replicated data** (memory, projects, settings, pairings, grants, service
  definitions) is an operation log.
  - Each operation has an id, a hybrid-logical-clock timestamp, the author
    device and a typed change.
  - Merge is deterministic, and a per-field last-writer-wins rule applies
    where two edits touch the same field.
  - Deletes are tombstones, compacted after every paired device has seen them.
- **Peers exchange missing operations** whenever they connect. The server, as
  an always-on peer, carries changes between devices that are never online
  together.
- **Clock is off.** When a received operation is more than one minute ahead
  of local time, the receiver saves it in a local quarantine and continues
  applying the rest of the batch. Quarantined operations affect neither
  registers nor the receiving clock, and the receiver does not relay them.
  The Devices status reports the authors with pending operations so the
  Devices page can mark them as "Clock is off".
  - The receiver retries on sync, on a Devices status refresh, and while its
    store is open, including offline. It clears an author's warning after
    applying the last pending operation.
  - Correcting a clock does not rewrite existing operation timestamps. If
    the sender already issued a future timestamp, its logical clock stays
    monotonic, and those operations become eligible as the receiving clock
    approaches their original timestamps.
- **Semantic contradictions** (two facts that disagree) go to the memory
  consolidator. It decides and notifies (D20). Users never see a sync conflict
  screen.

## Chats across devices

- **The owner runs the chat.** Every other device subscribes to its view
  models remotely, with the same UI as a local chat.
- **Mirrors.** Read-only transcripts are kept per the project's mirror
  setting (default: all devices). An offline owner's chats stay readable
  everywhere.
  - A mirror is the chat's own append-only stream, pulled from the owner or
    the server, not part of the replicated operation log.
  - Tool outputs over about 16 KB are shortened; attachments are references,
    fetched when opened.
  - When mirrors are on, the server always keeps a copy, so a sleeping Mac's
    chats stay readable on the phone.
  - Deleting a chat deletes its mirrors everywhere.
- **Move.** Both devices online, the chat idle. While a turn runs, the
  action reads "Move when this turn ends"; a waiting card must be answered
  first. It can be started from any device; the source's policy checks it
  (`reversibleWrite`) and both sides log it.
  - **Handover.** The source freezes the chat, sends the transcript and
    files, and the target confirms. Only then does the source write the
    ownership change. A failure or timeout unfreezes the source, which stays
    the owner, and the target drops what it received.
  - **Files** per storage mode ([projects.md](projects.md)).
  - **Chat state** that is Aitvaras's own moves with it: mode, grants for
    this chat, queue, wake-ups.
  - **Agent session:** the target starts a fresh native session. Provider
    session files are never copied.
  - **Catch-up note.** The first turn on the target gets a short note,
    built only from facts, and the transcript shows it as a system row:
    where the chat came from and where it runs now, and what didn't move
    (files that differed or were left out, processes the chat had running).
- **Continue from mirror.** Owner offline. It creates a linked new chat on
  this device, seeded from the mirror. The original stays untouched, both
  chats link to each other, and nothing merges automatically.
  - In a git project the new chat branches from the newest copy of the
    original chat's branch this device has (from an earlier Move or a
    push), otherwise from the default branch, and its first message says
    which.
- **Where chats run.** Each project's "New chats run on" setting (this
  device, the server, or ask) preselects the composer's Device picker, so
  long-running work starts on the server and never needs moving. Nothing
  moves automatically when a Mac sleeps.
- **Until #162** a new chat runs on the device that has the project's
  folder. When this Mac and another device both have one, the composer
  offers a plain "This Mac / <device>" choice, with this Mac first. The
  sidebar shows every device's chats under their project, marked with the
  device.
