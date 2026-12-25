# The Aitvaras chat (dispatcher)

Decisions: D2, D4, D11, D14, D16.

One chat outside all projects, where the user talks to Aitvaras herself.
You throw in whatever you're thinking about. She reads across everything,
decides what to do, and hands the real work to project chats. Projects stay
where agents work (D2).

## What it does

- **Decides on its own** what an input needs, and can do several things at
  once:
  - answer directly, for example "what's running?", "where am I needed?",
    "where did I discuss X?" or "what's left on idea Y?";
  - delegate work to one or more projects;
  - propose a new project, an MCP server or a settings change (D16);
  - do nothing.
- **It is the overview.** It sees every project's chats and their states,
  waiting approvals, and automations. Asking it replaces clicking through
  chats. Delegated chats get no status cards in this chat; it reads their
  state when asked.
- **It is where setup happens.** Creating a project, adding MCP servers and
  changing settings all go through proposal cards here.

## What it reads

Read-only, across everything:
- project definitions, instructions and files (through the `files`
  capability);
- every chat's transcript and state;
- memory and knowledge;
- mail and calendar;
- automations and services, once they exist.

**Cloud models and private data.**
- Mail, calendar and local-only data reach a cloud model only if the user
  switches on "may go to the cloud" for that scope. It's off by default.
- Otherwise the model sees a placeholder such as "3 mails hidden, switch to
  a local model to include them".
- Projects, chats and automations are always visible, except chats that
  received a sensitive memory. A cloud model sees only "1 chat hidden, switch
  to a local model to include it"
  ([local-models.md](local-models.md), "Restricted chats").

## What it may do

The risk isn't the dispatcher itself. It's one agent combining three things:
all private data, untrusted text written by others (mail, web pages, shared
input, meeting audio), and a way to act or send data out. A prompt injection
in an email needs all three. The user decides how to use it, with any model, and
the app warns them. The limits that remain are enforced by the core, never
by the model:

- **Permission selection like a project.** The default is read plus
  proposals.
- **Its own workspace folder.** It can write drafts, notes and collected
  material there without asking (reversible). There's no shell by default;
  the user can switch one on.
- **Web search and page reading** are allowed.
- **A warning instead of extra clicks.** Text from outside (mail, web, shared
  input, a meeting transcript) changes no permission. The app says once, when
  the chat is first used, that such text can hold hidden instructions the
  model may follow, and again where the user gives it more power: a shell, or
  starting chats without asking. Each such text reaches the model with a note
  that it is information (D19). The wording and places are a **Proposal**.
- **What still holds:** proposals are always cards, and so are delegations unless
  the user switched that off for a project (below). Sending mail isn't
  implemented (D18), and it changes only items it created.

## Delegation

- **A delegation is a card.** It names:
  - the target project;
  - "New chat" or "Continue in ‹chat›";
  - the agent and model;
  - the device;
  - the target project's permission policy;
  - an editable brief, written from the input and what the dispatcher found.
  The user clicks Start. The brief becomes the first message, or a queued
  message in the existing chat.
- **It prefers an existing chat** when one fits the topic, instead of
  starting a new one.
- **One input can produce several delegations**, one card each.
- **A delegated chat is a normal project chat** with the project's own
  permissions. The dispatcher can't raise them; asking for more is a
  separate settings proposal. It can't write into a project chat except
  through a delegation.
- **Work that needs execution but fits no project** goes to **General**.
  If nothing fits and a new project makes sense, it proposes one first.
- **Approvals.**
  - Every delegation and proposal needs a click at first.
  - Per project, the user can switch on "dispatcher may start chats here
    without asking". It's off by default, and the switch says
    that hidden instructions in a mail or page could then start work.
  - Approval by text or voice is a later step. When it comes, Aitvaras
    checks the user's reply itself; the model never decides it was approved.

## A clean chat, cards on request

The chat stays a calm conversation. Starting a new topic there must never
feel cluttered, so nothing is pushed into the transcript by default.

- **Cards appear only as part of an answer.** When the user asks "what needs
  me?" or "what should I do next?", Aitvaras answers and shows the cards that
  apply right there: waiting approvals, proposals, delegation cards.
  Answering such a card counts exactly as answering it in its own chat. The
  dispatcher model can never answer an approval.
- **A small "N waiting" count** in the view's header and on the sidebar
  button opens the list of waiting approvals on demand (the same list as
  Home). There is no permanent strip.
- **Delegation and proposal cards** appear when the user's input leads to
  them, as part of that answer.

## Inputs from the app

- **Events from other parts of the app** go into a quiet inbox, not into
  the transcript:
  - a finished meeting (its summary and action items);
  - a failing automation;
  - an item shared from another app with "Share to Aitvaras" (shared items
    count as the user's own input and do start a turn).
- **The inbox shows as a count** next to the waiting count. Aitvaras reads
  events when the user asks ("what's new?", "what came out of the meeting?")
  or opens the inbox, then answers and offers the cards that fit.
- **Example.** A meeting ends; the inbox count goes up. Later the user asks
  what came out of it. Aitvaras summarizes and offers a delegation into the
  right project, where an agent with write access turns it into proper notes
  and follow-up material.
- **The live meeting assistant** isn't here. It runs in the meeting's own
  project chat (General if the user picked none), because answering may need
  commands in a project folder. Only the handoff after the meeting comes here
  ([voice-and-meetings.md](voice-and-meetings.md)).

## Context and retention

- **One long-running chat with automatic compaction.** The model sees a
  compacted summary plus the recent turns.
- **What matters long-term** goes into memory through the normal auto-save
  and digest. Organizational chatter doesn't.
- **The raw transcript** stays searchable for 30 days, then it's deleted.
  Delegated briefs live on in their target chats.

## Model

- **The user picks the model**, like in any chat. Local models must work
  (D4).
- **Automatic choice** (battery, load, quality) is a later router rule for
  every chat, not something special here.
- **An external agent (Claude Code, Codex, …) may power it** only if its
  adapter can restrict it to Aitvaras's tools plus its own web search, with
  the dispatcher folder as its working folder. Without that, an external CLI
  has its own shell and file editing, and the limits above would mean
  nothing. Each agent's capability table records whether this lockdown works
  ([agents.md](agents.md)).
- **Otherwise it runs on the built-in agent.**

## Where it lives

- **One per user.** Its chat and workspace folder are owned by the
  always-on server if one is paired, otherwise by the Mac (D11). It can be
  moved like any chat. Other devices drive it remotely. Its read tools reach
  mail and calendar on whichever device holds them, through the capability
  mesh.
- **Owner offline.** Input from the share sheet, the overlay or the phone is
  queued on the sending device and delivered once the owner is reachable.
  The view says "Queued, delivers when ‹device› is online". Nothing is lost
  and nothing runs elsewhere.
- **Entry points:**
  - **Mac:** a button at the top of the sidebar opens it as its own view,
    with an animation (design system). The overlay shortcut opens a quick
    input to it.
  - **Android:** a round button with the dragon, in reach from every place,
    opens a start page. Its field goes to this chat by default, or to a new
    chat in a project. The chat itself is the first row of the chat list.
  - **Share to Aitvaras** on every platform goes here by default, with the
    option to send the content straight into a project chat instead.
- **Its name in the UI is Aitvaras**, with no new term for it. "Dispatcher"
  is only a word used in the docs.

## Scope

- **M1:** everything above that rests on M1 features: the view, the read
  tools, delegation cards, proposals, the waiting count, the share sheet
  and the overlay.
- **Later:**
  - the event inbox: meeting handoff (M2), automation events (with
    services);
  - approval by text and voice;
  - automatic model choice.
