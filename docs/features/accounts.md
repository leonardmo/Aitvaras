# Accounts: tasks, calendar, mail

Decisions: D14, D18, D19.

## Providers

| Provider | Tasks | Calendar | Mail | Where it runs |
|---|---|---|---|---|
| Microsoft 365 / Outlook.com | To Do | Outlook | read | every peer (official API, OAuth) |
| Google Workspace / Gmail | Tasks | Calendar | read | every peer (official API, OAuth) |
| CalDAV | VTODO | VEVENT | — | every peer |
| Apple | Reminders | Calendar | Mail.app read | Apple devices (on-device capability) |

- **OAuth sign-in** happens in the browser, and tokens go into the secret
  store (D13).
- **A combined view** shows all lists and calendars together. Providers are
  never synced into each other.
- **Her own items** go into one default list and calendar the user picks
  (suggested name: "Aitvaras"). She may create freely there.
- **She may only change or delete items she created**, tracked by provider id.
  Other items are read-only for her. A change to them would be a proposal the
  user carries out.
- **Other devices** reach Apple data through the mesh (D7).

## Mail

- **Reading.** New mail is read and triaged, and left unread in the provider.
- **Triage.** A small model classifies urgent / actionable / ordinary.
  - **Urgent:** a notification, routed to the device the user is at (phone
    when away).
  - **Actionable:** a suggestion card: create event, create task, reply
    needed.
  - **Ordinary:** activity log only.
- **No sending.** Sending mail is not implemented. No agent tool can send or
  draft-into-outbox.

## Message trust (carried over)

- **Unknown senders are held** before any model call, notification or agent
  work, in a sender-review queue.
- **Approving a sender** (exact address, or an exact non-consumer domain after
  a warning) only allows routing. It never authenticates and never makes
  content instructions.
- **Mail from approved senders** is processed without memory, knowledge,
  history or general tools. It can only propose a new event or task, which
  always needs confirmation.
- **Briefings after time away** are assembled from typed counts and metadata.
  External text is never summarized into spoken output.
