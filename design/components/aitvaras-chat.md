# Aitvaras chat (the dispatcher)

One chat above all projects, where the user talks to Aitvaras herself. Its name
in the UI is just **Aitvaras**. Behavior: `docs/features/dispatcher.md`.
Catalog: section "Aitvaras chat". Motion: `../motion/choreography.json`,
`aitvaras.open`.

## Entry points

- **Mac: the Aitvaras button at the top of the sidebar**, above New chat. A
  full-width row: the head-cut dragon in the ember gradient (16 pt), "Aitvaras"
  in semibold, and a count of what waits for you (an amber capsule, ink
  digits). Selected like a chat row when the view is open. Pressing it opens
  the view; pressing a chat row goes back (on press, like every toggle).
- **Opening** (`aitvaras.open`, interface motion): the old content view steps
  back (`duration.fast` fade), the Aitvaras view fades in (`duration.standard`)
  and rises 8 pt (`spring.snappy`). The sidebar stays where it is.
- **Overlay shortcut: a quick input**, a floating glass capsule (48 pt high,
  at most 560 pt wide) with the dragon mark and one line of text. Return sends
  to Aitvaras, Esc closes it.
- **Android: the start screen.** The same view, with the projects one tap away
  (designed when the Android app starts).
- **Share to Aitvaras** lands here by default, as an event marker plus the
  shared item.

## The view, top to bottom

1. **Header:** the dragon mark, "Aitvaras", "All projects" in secondary text.
2. **Waiting for you** (when something waits): one strip at the top of the
   transcript with every approval from any chat, the same list as Home. Each
   line shows the chat's glyph with its needs-you dot, "Project › Chat" in
   secondary text, what is asked (one line, truncated), and the same buttons as
   in the chat (Deny secondary, Approve primary). Answering here counts exactly
   as answering in the chat. The strip uses the quiet needs-you card tint and
   disappears when the list is empty. The model never answers these.
3. **The transcript:** the user's messages, Aitvaras's answers, delegation
   cards, proposal cards (as in any chat) and event markers.
4. **The composer**, as in any chat, with the placeholder "Ask Aitvaras".

## Delegation card

A needs-you card (quiet amber tint, drift and breathing, no entry flashes), one
per delegation; several can come from one input, in order.

| Row | Control |
|---|---|
| Header | send glyph, "Delegate to ‹project›", "Needs you" |
| Project | chip with folder glyph, changeable |
| Chat | segmented: "New chat" / "Continue in ‹chat›" (Aitvaras preselects an existing chat when one fits) |
| Agent | chip with the agent mark and "Agent · model", changeable |
| Device | chip with the device glyph and name, changeable |
| Permissions | the target project's policy as a read-only chip (risk color for full access), with "the project's policy; changing it is a separate proposal" |
| Brief | editable text, the chat's first message (or the queued message in the continued chat) |
| Actions | Dismiss (plain), **Start** (primary, Dusk) |

Started, the card becomes a quiet resolved line ("Started in Garden planner ›
New chat") like any resolved card; there are no status cards for delegated
chats afterwards.

## Event markers

Events from the rest of the app arrive as one compact line, centered between
two hairlines: an icon in a 20 pt circle, the kind in semibold, the detail in
secondary text. Kinds: meeting finished, automation failed (red circle, white
glyph), shared from another app. Aitvaras reacts to them by reading and
preparing cards, never by acting.

## Queued

When the owner device is offline, a sent message stays as an outlined bubble
(no fill) with a note under it: clock glyph, "Queued, delivers when ‹device› is
online". When it's delivered, the bubble fills in (`duration.standard`) and the
note goes away.
