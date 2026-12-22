# Aitvaras chat (the dispatcher)

One chat above all projects, where the user talks to Aitvaras herself. Its name
in the UI is just **Aitvaras**. Behavior: `docs/features/dispatcher.md`,
especially "A clean chat, cards on request" and "Inputs from the app".
Catalog: section "Aitvaras chat". Motion: `../motion/choreography.json`,
`aitvaras.open`, `aitvaras.popover`.

## The rule: a clean chat

Nothing is pushed into the transcript. Starting a new topic there looks like
any calm conversation. Approvals, events and suggestions wait behind two small
counts and come into the chat only when the user asks.

## Entry points

- **Mac: the Aitvaras button at the top of the sidebar**, above New chat: the
  head-cut dragon in the ember gradient (16 pt), "Aitvaras" in semibold, and the
  waiting count as an amber capsule with ink digits. Selected like a chat row
  while the view is open. Pressing it opens the view; pressing a chat row goes
  back (on press, like every toggle).
- **Opening** (`aitvaras.open`, interface motion): the old view steps back
  (`duration.fast`), the Aitvaras view fades in (`duration.standard`) and rises
  8 pt (`spring.snappy`). The sidebar stays.
- **Overlay shortcut: a quick input**, a floating glass capsule (48 pt high, at
  most 560 pt wide) with the dragon mark and one line of text. Return sends to
  Aitvaras, Esc closes it.
- **Android: the round Aitvaras button** beside the bar opens the start page,
  which asks Aitvaras by default, and the chat is the first row in Chats
  (`android.md`).

## Header

The dragon mark, "Aitvaras", "All projects" in secondary text, and at the right
two count chips (22 pt capsules, neutral fill, tabular digits):

| Chip | Shows | Opens |
|---|---|---|
| **N waiting** | an amber needs-you dot and the number of waiting approvals (the same number as on the sidebar button) | the waiting list: every approval from any chat, the same list as Home. Each line: the chat's glyph with its needs-you dot, "Project › Chat", what is asked (one line), Deny and Approve. Answering here counts exactly as answering in the chat. |
| **N new** | an inbox glyph and the number of unread app events | the inbox: finished meetings, failed automations; kind in semibold, detail, time. Opening it marks them read. |

A chip disappears at zero. Each list opens as a glass popover under the header
(`aitvaras.popover`, interface motion); pressing the chip again or anywhere
else closes it.

## The transcript

- **Cards appear only inside an answer.** When the user asks "what needs me?",
  "what's new?" or "what came out of the meeting?", Aitvaras answers in text and
  shows the cards that apply right there: waiting approvals (the same card as
  in their own chat, with "Project › Chat" under the title), proposals and
  delegation cards. The model never answers an approval itself.
- **Delegation cards** appear when the user's input leads to them, one card per
  delegation (below).
- **Shared items are the user's own input.** "Share to Aitvaras" adds a user
  message containing the shared item (a small card with title and source, then
  any text the user added) and starts a turn.
- **The composer** is the normal composer with the placeholder "Ask Aitvaras".

## Delegation card

A needs-you card (quiet amber tint, drift and breathing, no entry flashes).

| Row | Control |
|---|---|
| Header | send glyph, "Delegate to ‹project›", "Needs you" |
| Project | chip with folder glyph, changeable |
| Chat | segmented: "New chat" / "Continue in ‹chat›" (preselects an existing chat when one fits) |
| Agent | chip with the agent mark and "Agent" and the model as its detail, changeable |
| Device | chip with the device glyph and name, changeable |
| Permissions | the target project's policy as a read-only chip (risk color for full access), with "the project's policy; changing it is a separate proposal" |
| Brief | editable text: the chat's first message, or the queued message in the continued chat |
| Actions | Dismiss (plain), **Start** (primary, Dusk) |

Once started, it becomes a quiet resolved line ("Started in Garden planner ›
New chat"). Delegated chats get no status cards here afterwards.

## Queued

When the owner device is offline, a sent message stays as an outlined bubble
(no fill) with a note under it: clock glyph, "Queued, delivers when ‹device› is
online". When it's delivered, the bubble fills in and the note fades
(`aitvaras.queuedDelivered`).
