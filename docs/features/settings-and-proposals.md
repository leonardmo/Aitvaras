# Settings and proposals

Decisions: D14, D16, D24.

## Settings registry

- **Each setting is registered** with a stable id, type, scope (device /
  replicated / project / chat), exactly one route in the UI, and a class:
  - **Normal:** agents may propose changes.
  - **Sensitive:** agents may propose, with an extra review step that shows
    the consequence.
  - **User only:** agents can't propose it (e.g. the global local-only switch,
    device pairing).
- **One Settings window** with a visible sidebar and no hidden pickers inside
  pages. Context controls elsewhere link to the setting's one home. Choices
  that belong to a single chat stay in the chat.
- **Settings are searchable.**

## Activity retention

In the Mac app's Settings, **Clear entries older than** offers 7, 30, 90, or
365 days. After confirmation, it permanently removes entries older than
that age from this device's activity log and search. Entries exactly at
the cutoff stay. The activity log records how many entries were cleared.

## Proposals

- **One proposal object for every configuration change an agent wants:**
  settings, MCP servers, account connections, permissions and grants,
  services, triggers and schedules, project setup.
- **What the user sees.** A readable diff in plain words, for example "New MCP
  server Notion (HTTPS, OAuth), this project only, writes need approval". It
  appears as a card in the chat that asked, in Home's attention list, and as a
  notification when the user isn't looking.
- **Approve applies, Reject records.** Both are logged with provenance.
  Approving a connection starts its sign-in, and the agent never sees
  credentials.
- **Agents do the legwork.** When a user says "turn on X" or "set up Y", the
  agent looks things up and fills in everything it can. The conversation
  should end with a ready card, not click instructions.
- **Approved configuration runs within its declared limits.** Actions at
  runtime still pass policy (D14).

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
