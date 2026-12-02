# Devices, mesh and sync

Decisions: D1, D5, D7, D8, D9, D11.

## Pairing

- **First device.** It creates the user's device group.
- **Adding a device.**
  - Scan its QR code, or type the short code it shows, on any paired device.
  - The new device gets the group's replicated data, and its own key is
    pinned by everyone.
- **Server.** `aitvarasd` prints a one-time pairing code in its log on first
  start.
- **Removing a device** revokes its key everywhere. Its owned chats stay on
  it, and their mirrors stay readable.
- **Addresses** come from the QR code, a manual entry or the user's VPN, and
  paired devices tell each other new addresses over the mesh. Nothing
  announces Aitvaras on the network, there's no relay, and no public
  exposure (D9).
- **Listening.** Phones only connect outward. The server listens, and a Mac
  listens only while other devices need to reach it. A listener stays
  silent towards anything that doesn't prove a paired key.

## Capabilities and the mesh

- **Each device publishes its capability list**, with the OS-level permission
  state of each entry (granted / not granted / unsupported).
- **The Devices page** shows every device, its capabilities, online status,
  and the per-capability switch: always / ask / never for requests from other
  devices.
- **Remote capability calls**
  - **Policy:** the owning device's policy applies. Approval cards appear on
    whichever device the user is at.
  - **Provenance:** every call is logged on both sides, with the calling chat
    and device.
  - **Unreachable device:** a call to an offline device fails fast with a
    clear "device offline" result. It never hangs a turn.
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
- **Semantic contradictions** (two facts that disagree) go to the memory
  consolidator. It decides and notifies (D20). Users never see a sync conflict
  screen.

## Chats across devices

- **The owner runs the chat.** Every other device subscribes to its view
  models remotely, with the same UI as a local chat.
- **Mirrors.** Read-only transcripts are kept per the project's mirror
  setting. An offline owner's chats stay readable everywhere.
- **Move.** Both devices online. It transfers:
  - the transcript,
  - the files (per storage mode),
  - agent session state where the agent supports resuming elsewhere.
  Otherwise the target starts a new native session with a catch-up.
- **Continue from mirror.** Owner offline. It creates a linked new chat on
  this device, seeded from the mirror. The original stays untouched.
- **Long-running work** defaults to the server where a project says so.
