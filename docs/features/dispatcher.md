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
- Projects, chats and automations are always visible.

## What it may do

The risk isn't the dispatcher itself. It's one agent combining three things:
all private data, untrusted text written by others (mail, web pages, shared
input, meeting audio), and a way to act or send data out. A prompt injection
in an email needs all three. So the limits are enforced by the core, never
by the model:

- **Permission selection like a project.** The default is read plus
  proposals.
- **Its own workspace folder.** It can write drafts, notes and collected
  material there without asking (reversible). There's no shell by default;
  the user can switch one on.
- **Web search and page reading** are allowed.
- **Taint rule.** Once untrusted content (mail, web, shared input, a meeting
  transcript) is in the current context, every action beyond reading needs
  the user's click, whatever the permissions say. That includes a shell
  command, a web request or search, writing into a chat, and a delegation.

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
    without asking". It's off by default, and the taint rule still applies.
  - Approval by text or voice is a later step. When it comes, Aitvaras
    checks the user's reply itself; the model never decides it was approved.

## Waiting for you

Every approval waiting in any chat appears in a **Waiting for you** strip at
the top of the view (the same list as Home), not in the transcript. The user
answers there with the same buttons, which counts exactly as answering in the
chat. The dispatcher model can never answer an approval.

## Inputs from the app

- **Events from other parts of the app** arrive as compact markers:
  - a finished meeting (its summary and action items);
  - a failing automation;
  - an item shared from another app.
- **It processes them right away**, but only by reading and preparing answers,
  proposals and delegation cards. Anything with an effect still needs a click.
- **Example.** A meeting ends. The dispatcher reads the summary and proposes
  a delegation into the right project, where an agent with write access
  turns it into proper notes and follow-up material.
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
  - **Android:** it's the app's start screen, with projects one tap away.
  - **Share to Aitvaras** on every platform goes here by default, with the
    option to send the content straight into a project chat instead.
- **Its name in the UI is Aitvaras**, with no new term for it. "Dispatcher"
  is only a word used in the docs.

## Scope

- **M1:** everything above that rests on M1 features: the view, the read
  tools, delegation cards, proposals, the Waiting for you strip, the share
  sheet and the overlay.
- **Later:**
  - meeting handoff (M2);
  - automation events (with services);
  - approval by text and voice;
  - automatic model choice.
