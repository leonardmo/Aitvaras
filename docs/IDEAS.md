# Ideas

Kept ideas that aren't scheduled. Each one needs a short decision before it
becomes a milestone. Nothing here may be specific to one user's setup (D17).

## Situational awareness

- **Situation engine.** One component that answers "what is the user's
  situation right now?" (at a desk, on the move, in a meeting, asleep, focused).
  Its inputs are calendar state, device activity, phone location and presence.
  Every judgment (triage, notifications, briefings) consumes it, instead of
  each feature gathering its own signals.
- **Gimmick filter.** A signal earns its place only if it changes a decision
  Aitvaras already makes. Raw feeds never enter a prompt, only a short
  situation summary.
- **Restraint is the product.** An attention budget (interruptions per day,
  quiet hours, at most N proactive pings a day), and every proactive ping can
  say why now. Briefings are the default place for anything that can wait.
- **Briefings.** Morning (the day's shape, what moved closer, the few mails
  worth reading), evening (tomorrow, loose ends), and catch-up after time away.
  Briefings are built from typed data (D19).
- **Leave-now advisor.** For calendar events with a place: when to leave,
  from travel time and weather at departure. Providers are configured by the
  user; none are shipped.

## Notifications of other apps

On a Mac, reading what other apps post (chat apps, for example) needs Full Disk
Access. The Swift app gave it only to a tiny helper that could read that one
database, without network and without writing, and each app and sender had to be
approved. Not decided for this app: it needs an entry in
[DECISIONS.md](DECISIONS.md) first.

## Android assistant experiments

- **Meeting assistant.** Start a room-mic session, transcribe on the phone,
  and surface a summary or follow-up suggestions. Explore handing a selected
  transcript excerpt to Claude Code or Codex for further help.
- **On-demand screen assistant.** Open a small Aitvaras overlay to ask about
  the current screen, for example which options are available. Screen
  capture, recognition and inference run on the phone.
- **Proactive screen suggestions.** Explore an opt-in mode that periodically
  checks the foreground screen on-device. When a question or meeting offers
  a clear opportunity to help, a small Aitvaras bubble could offer to draft
  an answer, start meeting capture, or suggest a follow-up. The user chooses
  whether to act on the suggestion.

The feasibility work for #110 tested local processing of a short audio
fixture and a user-invoked screen query on an emulator. Live room speech on
a handset and periodic screen checks remain untested.

Run a `grill-me` session with the maintainer and confirm the design before
implementing any of these ideas. Open questions include capture scope and
consent, when periodic checks run and stop, how often the bubble should
appear, and what accuracy and battery use are acceptable on a handset.

## Learning

- **Learned shortcuts.** After three identical successful runs of the same
  short command with the same reversible tool path, it runs without a model,
  shown as "Shortcut · no AI". Time patterns only ever create suggestions, and
  confirmable steps are never automated.
  A phrase that fits two shortcuts goes to the model. A shortcut that fails is
  never handed on to it, or the action could run twice. A planned run that is
  more than a few minutes late is skipped.
- **Procedural memory.** "How to" notes grown from repeated corrections,
  loaded by name and description and read on demand.
- **Prompt learning.** The big model periodically distills corrections into
  reviewable rule updates for the small models (triage rubric, routing,
  voice style).

## Presence

- **Companion character.** An optional 3D companion, serious and not a mascot.
  It looks good in screenshots and docs; whether it earns a place in daily use
  is open.
  The Swift app had one: idle, hidden or asleep it drew no frames, speaking
  at most 30 a second. Its dragon models are in git history
  (`d89a81e`, `App/Resources`, `docs/character`).
- **Focus coach.** Daily goals, gentle drift checks from the foreground app
  (on desktop), break reminders. Off by default.
  Which apps were used stays in memory and never reaches the database or the
  log. The Swift app checked every 4 minutes, spoke up after 5 minutes of drift and at
  most every 15, and offered a break after 50.
- **Minigame while waiting.** An optional, original small game during long
  agent turns. It pauses the moment the chat needs the user and is never
  offered then.

## Content

- **News reader.** Quiet, source-first topics with fixed intervals and
  attributed publisher summaries, never model-invented summaries. A good
  candidate for a service (D26) rather than a built-in.

## Explicitly rejected

- Standalone weather/news/quote announcements, proactive small talk, analytics
  dashboards about the user, ambient audio sensing, auto-drafted mail replies.
