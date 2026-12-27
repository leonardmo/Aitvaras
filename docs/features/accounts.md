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

## Lessons from the Swift app

What it did or taught. Each becomes a test when its part is built.

- **No links from mail,** from approved senders too: an account can be hacked.
  Previews in the app show "[link removed]" (system alerts hold no content at
  all), and a proposal made from mail that contains a web address is refused, so a
  phishing link never reaches the calendar or a task.
- **Who sent it:**
  - A display name that looks like an address never replaces the real one in
    the angle brackets.
  - A sender that can't be parsed or has Unicode in its address can't be approved.
  - A domain matches exactly: no subdomain, no longer name that ends like it.
  - A message without a known sender is held.
- **Taking in new mail is one step.** The activity entry, the mark against
  duplicates, the position in the mailbox and the held sender are saved
  together, so a crash repeats work instead of losing it. The first look at an
  account only sets the position: a new account never alerts about its backlog.
- **After sleep or time away** there is one recap instead of single alerts,
  urgent mail first in it. It
  says which source failed or was cut short, and mail that also came as a
  system notification counts once.
- **Her own items** carry a mark inside the item besides the provider's id. It
  helps to find an item again after a lost database or an id the provider changed,
  but it is no proof: anyone can put the same mark into an invitation. Such an item
  stays read-only until the user confirms that it is hers.
- **Dates:** models write `T24:00`, which is 00:00 on the next day. A due date without a time stays
  all-day. Models get local time with its offset, never bare UTC. Changing or
  deleting one occurrence of a series doesn't touch the others, and the card
  says which one is meant.
- **iCalendar, to get right:** folded lines, `VALUE=DATE`, UTC, `TZID` and floating times,
  escaped commas, a quoted parameter that contains `:`, and recurrence. An unknown
  time zone name must never silently become local time.
- **Apple Mail:** ask only when Mail runs, and say so when macOS denied the
  Automation permission. Dates go through a format that doesn't depend on
  the system's language. A fixed look-back window loses mail when the app was
  off for longer.

**Not carried over:** when the user asked in a chat to read mail, the Swift app
took away memory, history and most tools for the rest of that turn. Here the app
warns instead (D2, D19, [dispatcher.md](dispatcher.md)).
