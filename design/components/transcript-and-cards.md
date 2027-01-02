# Transcript, messages and cards

Catalog: sections "Message and prose column", "Rows in a chat" and "Approval, plan,
question, proposal, memory and result cards".

## Prose column

- One centered column, `chatRatio.columnWidth` em of the chat text (800 pt at
  13 pt), so it grows with ⌘+ / ⌘−. Prose, lists, tables and code share it.
- Chat text size: `chat.size` (13 pt), ⌘+ / ⌘− / ⌘0 in View (Make Text
  Bigger, Make Text Smaller, Actual Size), from `chat.sizeMin` to
  `chat.sizeMax` in `chat.sizeStep`; the items grey out at the ends. Kept per
  device (`appearance.chatTextSize`, Settings > Appearance, a popup in pt).
  The transcript, the prose column, the composer and the cards' width follow
  it; the rows on screen are measured again and the top row stays in place.
  The rest of the interface follows system text scaling, not this setting.
- Rhythm in em of the chat text: line height `chatRatio.lineHeight`, paragraph
  spacing `chatRatio.paragraphSpacing`, heading spacing
  `chatRatio.headingSpacing`; code at `chatRatio.codeSize`. On the web these
  round to whole points.
- **User message:** a bubble (`surface.userBubble`, `radius.lg`) on the right,
  at most 80% of the column.
- **Agent reply:** plain prose, no bubble.
- **Working:** the activity panel when the run has one, otherwise the working
  pill (`activity-panel.md`).

## While a chat loads

A chat that is there at once shows nothing of this. After half a second without
its first rows, the pane says where they come from: "Getting the chat from
Mac…", or "Opening the chat…" for one that is on this device, over the flowing
bar of the launch window. If nothing comes, it says why and the bar goes: the
device can't be reached, doesn't allow this one, or one side needs an update.

**A newer version sends something this app can't read.** It asks three times, then
stops and says so: "Update this Mac to see this chat." in place of the loading line,
without the bar. When a part is there already, it stays, and "Update this Mac to see
all of this chat." stands above the message box in secondary text. Both go by
themselves once the chat can be read. A phone says "this phone".

## Cards

All cards are glass on the transcript: `surface.card`, `radius.lg`, a rim light
on top, a gloss fading down, a hairline inner edge, `shadow.card`. No border
line. 14 pt below each card.

Every card reads the same way, top to bottom:

1. **Head:** a 36 pt tile (`radius.sm`) with the card's glyph, then a headline
   (`text.title3`, semibold) that says what it wants, and one secondary line with
   the reason or the place. For a question, the headline *is* the question.
2. **Body:** the thing itself, drawn as what it is (below). Left out when the
   headline says it all.
3. **Foot**, behind a hairline: the answer on the right, primary last. "Always
   allow in this project" sits alone on the left.

**The tile says what kind of card it is:** needs-you gradient with ink (waits for
you), risk gradient with ink (waits for you and is risky), finished gradient (a result),
neutral (nothing to decide). A card that waits also has the quiet amber tint
(`state.needsYouCard` to `state.needsYouCardEnd`) with the row's slow drift and
breathing, no entry flashes; a risky one uses `state.riskCard` to
`state.riskCardEnd` instead, so red never sits on amber. Its text is in the contrast check at the
breathing's brightest moment. VoiceOver reads "Needs you".

**A command's explanation is its main text** (D30). A small model of the chat's
agent says in one sentence what the command does, for people who don't read shell.
From top to bottom, the head has:

1. in `text.footnote` medium, what Aitvaras knows: "Run a command" or "Run a
   command outside the sandbox" (in the risk color), and the place; for a command on
   one of the user's servers "Run this on “home”?" and where that is;
2. the explanation as the headline, without quotation marks, and below it in
   secondary text "Explained by a small model, which can be wrong";
3. the agent's own reason in `text.body`, in quotation marks, after "The agent
   says, not checked:".

The model sees only the command and its folder, never the chat, and its words
decide nothing (D14): the glyph, the tone, the line above and the warnings come from
fixed rules on the command, whatever the model says. A sentence with a word that
judges the command ("safe", "harmless") is thrown away, and the card reads as without
one. No list of words catches every judgment, which is why the line below it says who
wrote it.

- **The card never waits for it.** It shows at once, with its buttons. While the
  explanation is on its way, two quiet bars (`fill.secondary`, `radius.sm`) breathe in
  the headline's place. VoiceOver reads "Explaining this command". The sentence fades
  in and the card's height follows (`duration.standard`); under Reduce Motion the bars
  are still and the height changes at once.
- **It runs by itself** only for a card that waits, on the device that shows it.
- **When it fails,** the card reads as without one, and below the terminal stands
  "Couldn't explain this command" with **Explain** (plain, small) to try again.
- **Turned off** for the agent (Settings, Chats; for local models it starts off), the
  card reads as without one, and no Explain button shows anywhere for its commands.

**Without an explanation the agent's reason is the headline,** in quotation marks,
with "In the agent's words, not checked" below it in secondary text. So the claim is
easy to read and never looks like Aitvaras's own (D19). Line breaks in a reason become
spaces. Without a reason either, the headline is "Run a command", as on any other
card. VoiceOver names the card by Aitvaras's words, then reads the rest.

**Everywhere else a command has an Explain button** (plain, small), and nothing runs
before it is pressed: in a command's row in a turn's details, once it is opened (so a
turn with forty commands doesn't show forty buttons), and in an entry's details in
Activity. The answer takes the button's place, with "Explained by a small model,
which can be wrong" below it. While it runs: "Explaining…"; when it fails, why, and
Explain again. A copy of a chat has none: its commands are on the device that ran
them.

**A long command is cut** after three lines or 200 characters, whichever comes
first, and ends in "…"; a reason after 160 characters. **Show all** below the
terminal (plain, small; "Show all 14 lines" when there are more than three)
opens both, and Show less closes them. A shorter command always shows whole. The
warnings come from the whole command and always show, also for a part that is
cut. The cases are in `design/turns.json`, "requests".

**No tables and no label columns.** A value sits under or inside the thing it
belongs to, never across a gap.

| Body | Looks like |
|---|---|
| Command | the dark terminal (`surface.terminal`, the command in `text.terminalCommand`; the same as in the activity panel), with `$`. What makes it risky hangs on its bottom edge as one strip in the risk color ("Deletes files, Rewrites git history") |
| Changed values | one well per setting, side by side: its name, then old (struck through) → **new** |
| Something added | a well with its icon, its name and, in mono below, its address or command; alternative icons under it |
| Branch or commit | from → to, as two chips |
| Text sent in the user's name | one well per text, whole: never cut, never rendered, and what doesn't show in it spelled out ("⟨U+202E⟩"). Where it belongs in `text.footnote` above it ("src/sync.rs, line 40") |
| Options | one well per option, with a radio mark; picked: selection tint and a 1.5 pt focus ring |
| Own text ("Something else…", a key) | the well itself is the field: glyph, then the text, centered. Never a box inside a box |

A **well** is `surface.cardWell`, `radius.sm`.

| Card | Actions |
|---|---|
| Approval | Always allow in this project (plain; left out where it asks every time), Deny (secondary), Allow once (primary) |
| Comment, review or push: what happens as the headline ("Comment on pull request 12", "Push wait-for-merge"), where and "in your name" below it, then the texts or the new commits | Deny (secondary), Allow once (primary) |
| Server: "Work on your server “home”?", who and where below it, then one well for each kind of yes, one for what it can't do and when it ends, the agent's reason, and the server's key | Don't allow (secondary), Only look (secondary), Look and change (primary); when the agent asks only to look, Only look is the primary one and stands last; above them the checkbox "Always in this project" |
| Several servers: "Work on these servers?", the same wells, then one row per server: its name, who and where, and a menu with Not, Only look and Look and change, set to what the agent asked for | Don't allow (secondary), Allow (primary; greyed while every row says Not) |
| Whose server it is: "Is “home” your server?", who and where, how to check, the key | Don't connect (secondary), Yes, it's mine (primary) |
| A server's changed identity: the same with the risk color and the warning glyph, the key before and the key now | Connect anyway (secondary), Don't connect (primary) |
| Plan: the steps as a pending step list | Keep planning (secondary), Approve plan (primary) |
| Question: options, and "Something else…" | Answer (primary) |
| Proposal: what changes or is added; a secret only the user sees; what gets less secure as a risk strip | Reject (secondary), Approve (primary) |
| Memory: one quiet line in the turn's details (Saved, Changed, Moved to trash) with Undo; in Ask an approval card first; the full card shows the fact and where it came from | Forget (plain), Edit (secondary) |
| Result: what changed, then file chips | none |
| Start a subchat: the reason as the secondary line, then the brief as the well itself, editable, and chips for device, agent with model and effort (the composer's picker), permissions and Own worktree | Don't start (secondary), Start (primary) |
| Catch-up over budget, below the waiting message: "Codex hasn't seen 212 messages (about 80k tokens), more than the 50k it takes at once." | Cancel (plain; the message goes back into the editor, with its files when the chat runs on this device; else a line says: "The message's 2 files stayed on Home server. Add them again to send them."), Shorten (secondary), Send everything (secondary; only when it fits), Summarize with Claude Code (primary; greyed with its reason when that agent can't run) |

**An outdated agent.** A quiet card (neutral tile with the update glyph, no
count) below the other cards of a chat whose device has an outdated Claude Code
or Codex. The words are the core's:

- **It keeps a newer model from the user:** "Home server needs a Claude Code update
  for Opus 6", and below "It is version 2.1.0. Chats there go on working with it."
  **Not now** (secondary) and **Open Settings** (primary), which leads to "Agent
  versions" on that device's page. Either hides it on this device for good for that
  version of the CLI; the model picker goes on saying it.
- **Aitvaras doesn't work with it any more:** "Claude Code on Home server is too
  old", and below "It is version 2.0.0, and Aitvaras needs at least 2.1.0. Chats
  there may not work until it is updated." Only **Open Settings**. The card stays
  until the CLI is updated.

It shows in every chat on that agent and device, while the device is there and may
be used from here. It goes by itself once the CLI is updated.

**Subchats.** Each proposed subchat is a card of its own ("Start a subchat?");
several say "1 of 3". Started, it becomes the resolved line "Started: Check the
migration" with Open, which stays until the chat proposes another one.

Its agent, model and effort are chosen in the composer's picker (`composer.md`),
opened by a chip with the composer's words, "Opus 5.6, High"; there is no chip for
the effort alone. The picker shows what the composer's shows for that device, usage
included, but offers only what this subchat can run: only local models, with the
chip glyph, below a sensitive chat. An agent that names only "Opus" gets the
newest Opus there. A device chosen on the card keeps the agent, account name, model and
effort where it has them.

Each account has a row of its own in that picker, as in the composer's (D47). The
card starts on the parent chat's account. Beside the model the chip and the line of a
decided card name the account whenever the device has several of that agent, the
main one too, unlike the composer's chip: "Opus 5.6 · Work, High". One without a name
is "Main account" there. The chip cuts a long name, so a line below the chips has it
in full, in secondary text and in the core's words:

- "Runs on “Work”, like this chat.", or only "Runs on “Work”." for another agent than
  the chat's, or once the chat itself went on to another account
- "Runs on the main account on Home server, which may not be this chat's account.", when
  the chat's has no name to compare
- "This chat runs on “Work”, the subchat on “Private”."
- "This chat's account “Work” isn't available on Home server. The subchat runs on
  “Private”."
- "This start names no account. Home server uses the oldest one of Claude Code.", for
  a device on an older version.

If the device can't start it: "Couldn't start. Its device,
account or model may no longer be available", with Dismiss. While the other device is
away: "Waiting for Home server", with Cancel. The line below says on what it was to
run.

**A subchat's card in its parent** is the same card, with the same buttons and
tone. Its secondary line starts with the subchat's glyph and name as a link,
"Check the migration", then the reason. That holds for approvals, plans, and
questions and configuration proposals the parent passed on. They stand below the
parent's own cards. Answered anywhere, the card collapses in both. While the
parent plans, Approve plan is greyed on a subchat's plan with the reason: "Fix flaky
sync test is still planning. It has this plan now." VoiceOver reads
"Needs you, from the subchat Check the migration".

Once decided, a card collapses into a quiet **resolved line**: a check glyph and
"Allowed: npm test" in secondary text. The core words it, so every app says the same:

| Line begins with | When | Glyph |
|---|---|---|
| Allowed, Answered, Approved (a plan) | the user said yes or answered; "Allowed" also when the chat's mode, the reviewer or an Always allow let it run without asking | check |
| Denied, Not approved (a plan) | the user said no | cross |
| No longer waiting | the agent went on or stopped before an answer | clock |

Answered on another device than the one that runs the chat, it adds which:
"Allowed on Phone: npm test". A card from before the core kept this says
"Answered". A plan's line has **Show** for its text, then **Hide**. This is for what
an agent's own CLI asks. A card of one of Aitvaras's tools, such as one for the user's
servers, leaves no such line: the tool's own row already stands in the chat, and
Activity says how and where it was decided (pages.md, "Activity").

**One command in a chat on Pi** (local-models.md, "The list of allowed
commands"): the first button says "Always allow `npm test`" in place of "Always
allow in this project", with the command exactly as it is stored, which can be
shorter than the line above it (`npm test 2>&1 | tail -5`). Above 32 characters
it says "Always allow this command". Below the terminal, a note on the card's
well in secondary text with a checklist glyph: "Always allow stores exactly this,
for this project's folder:", the stored command in mono, never cut, and "It can
still do anything the sandbox allows: the agent can change the files it runs."
Any other command on Pi has no Always allow.

**Something goes out in the user's name** (agents.md, "GitHub and the remote"): the
card shows all of what is sent, and exactly that is sent. The core writes the words
from what it looked up, never from the agent's. The glyph is a speech bubble, or an
arrow up for a push. A warning strip says why it asks in every mode: "Not this
project's repository", "May give a bot an order", "Changes what GitHub Actions
runs", "Changes what GitLab CI runs", "Changes what runs on the server after a
push" (neither of the two), "Aitvaras can't tell whether this branch is protected"; or, below Full
access, "An agent wrote this chat's task, not you". The title of an issue or pull
request is not shown: somebody else wrote it. The cases are in `design/turns.json`, "publishes". On GitLab
it says "merge request".

**Mail** (`docs/features/accounts.md`, "Mail in a chat"; designed, not built). Glyph: an
envelope. The core writes every word except the agent's reason.

| Card | Actions |
|---|---|
| Cloud model: "Let Claude read 12 emails?", below it "Anthropic gets their content. From Apple Mail on MacBook", then the wells "Why, in the agent’s words, not checked" and "Searched for", and the line "Only these emails, with their 9 attachments. For more, it asks again. Other agents can read what it writes into the project." | Show emails (plain, alone on the left), Don't allow (secondary), Allow 12 (primary) |
| Free search: "Let Claude search your mail freely?", below it "Apple Mail on MacBook", the reason, one row per account with a checkbox, a row for the period with a menu, then the checkbox "Keep web access" with "GitHub and servers too. Off otherwise: a hidden instruction in an email could pass something on" (off; only where the chat has it, with the risk strip once it is on), and "About 900 emails with their attachments, and new ones. For this chat, until you end it or don’t use it for a day. Other agents can read what it writes into the project." In a chat without the sandbox the text below "Keep web access" ends "Commands can still use the web". With Codex the text below "Keep web access" ends "Codex’s own search stays on while it runs". When it asks again, the line below the headline starts "Not used for a day, so it asks again." | Only selected emails (plain, alone on the left), Don't allow (secondary), Continue… (primary); with a local model For this chat in place of Continue… |
| After Continue…, in its place, risk color: "Let Claude read all emails in Work?", "From 2026 on, without asking again. Anthropic gets their content and attachments, and that can’t be undone." | Allow (secondary, alone on the left), Back (secondary), Don't allow (primary) |
| A new receiver, risk color: "Let OpenAI see what this chat read from your mail?", "This chat read 84 emails. Its messages may repeat them. This can’t be undone." | the same: Allow on the left, Don't allow (primary) |
| An MCP server: "Let Issue tracker get text from this chat?", "This chat has read your mail, and what Claude writes into a call goes to that server." | Don't allow (secondary), For this chat (primary) |

- **Show emails** opens the list inside the card, and the button says Hide emails. One well per email: a
  checkbox, the sender (semibold), the subject, below it a paperclip with the names of attachments, and the date at the end. Five rows
  show, then the list scrolls. Opening an email's text isn't part of it.
- **Taking one out** changes the headline and the button at once ("11 emails", "Allow 11"). With none left the
  button is greyed.
- **Senders and subjects are somebody else's words:** plain text on one line each, hidden characters spelled out,
  never a link.
- **While the list loads** from another device the rows are quiet bars; if it can't be reached, "The Mac with your
  mail isn't reachable", and Allow is greyed, because nobody can check what is allowed.
- **The line in the chat** afterwards is a row like other tools': an envelope, "Read 12 emails", opened with the
  reason and the same list without checkboxes. Nothing found: "Looked for emails, found none".
- **In free search** each search is such a row: "Searched your mail for “rent”, read 14 emails". After the yes one quiet line says "Claude may now search Work
  freely, from 2026 on" with **Undo** (plain).
- **In the list of what the chat may do** selected emails are "Read 12 emails again" with End, and below it "What Anthropic got stays there"
  (not with a local model).
  Free search is "Search your mail freely: Work, from 2026 on. Read 84 emails" with its End, and after a day without use "Asks again, not used for a day".
- **It never gets** Always allow or an explanation by a small model.
- **No answer by accident:** every mail card takes none for 0.8 seconds after it appears or changes, wherever it shows. No button is the default one.
- A chat that has read mail says who may see it where a restricted chat shows its lock: "This chat has read your mail. Only Claude and
  local models may see it".

**One of the user's servers** (`docs/features/areas.md`): the core writes the card
from what it looked up. The glyph is a server. The agent's reason is a well under
"Why, in the agent's words, not checked", never the headline: what the yes means
comes first. When the chat may look already, the headline is "Change things on your
server “home”?". A single command that still asks is "Run this on “home”?" with the
command in its terminal, cut like any other, and what it does as the risk strip:
Deny, Allow once. A server's identity is always a card of its own. Its two labels come from the
core. None of these cards has an explanation by a small model yet.
The cases are in `design/turns.json`, "servers".

### What a chat may do

*D49, designed and not built. Behavior and pictures: `docs/features/chat-permissions.md`.*

| Card | Actions |
|---|---|
| Things to use: "Let this chat use these?", then one well each: glyph, name, what becomes possible, and a checkbox; a server has its menu instead. Then the agent's reason, and a line that says how long Once and For this chat last | Don't allow (secondary), Once (secondary), For this chat (primary); the last two greyed while nothing is picked |
| A program, or a port of this device, which have the user's rights; and whatever the reviewer stopped and the agent found no other way for. Risk color | For this chat (plain), Deny (secondary), Once (primary); as one row among several it has the risk strip, and Once is the card's primary. A program in a folder the agent can write has no For this chat |
| An approval that has Always allow today | For this chat (plain; the line above it says for what), Deny (secondary), Once (primary) |

- **A card says the goal and the effect, never the steps.** Title: what the user says yes to, a verb first, at most 9 words, "Turn off the server's firewall?". One sentence on what is different afterwards and what
  can't be undone. "Why you're asked:" and one sentence. "Written by a model." No path, option or name from the code. The command is folded under "Show command".
- What is listed under "Ask every time" below keeps Deny and its one yes, and never gets For this chat, except a program outside the sandbox and what the reviewer stopped, which the table has. Allow once is
  called Once then; a yes with words of its own, such as Allow in this chat for sensitive memories, keeps them.
- **Files a command may run** stand under "Show command", one row each: name and lines, to open. After a review the card says "Not checked: installed packages, files Git ignores and files
  outside the project."; without one "May run 3 files this chat changed. Nobody has checked them.", or "May run files in ~/Notes that aren't shown here. Nobody has checked them." If one changed while the
  card waited, the card comes again with "convert.py changed since you were asked".
- **A stop without a card** is a row: "Stopped: would delete your photos. The agent found another way." It opens to the reason and the command, with **Allow next time** (plain).
- **A command that changed the project** has **Undo** (plain) on its row, and so has the turn.
- **After For this chat:** one quiet line in the transcript, "This chat may now use …", with **Undo** (plain).
  Once undone or ended it says "Ended" and has no button.
- **The view "This chat may also …"** is the lower part of the Mode chip's menu, on the phone of the sheet with the chat's
  settings. Nothing else opens it, except in a copy whose device is away: there the chip "May also use 2 things" stands under the title, where
  "Outside the sandbox" does, and opens the list alone as a popover (phone: a sheet). On a chat of another device its title names that device. Two groups: what this chat got, and "All chats of Website may". The
  menu shows five rows and then scrolls. A row has glyph, what it may do, when it was last used, and **End** (plain). A program and a port
  of this device are in `risk.text`. What was stopped is the last group. Below: Settings… (plain) and **End All** (secondary). Ending asks nothing.
- **The dot** on the Mode chip's glyph, 6 pt in the chip's text color, says that there is something. Its room is always kept, and a screen reader hears "Auto,
  may also use 4 things". Dot and title are the same in every mode, Full access included.
- An ended row keeps its place and says "Ended" until the menu closes. A row that is ending says "Ending"; one on a device that doesn't answer says "Ends when Home server answers", and a public host
  "Ends with the next message". In a chat that became restricted the rows say "Paused" and keep End. Having read mail alone pauses none; while free search has web access off, a server's row says "Off with web access".
- The words come from the core, so every device says the same. `design/turns.json` gets a case for each card, the line and the
  ended line before an app draws them.

**Ask every time** (no Always allow): outside the sandbox, a comment or review, push, opening a pull
request, deleting a chat, anything the Auto reviewer stopped, sensitive memories
in a chat with web access, and every other call whose next one would ask again
anyway. The core decides it: a button that remembers nothing never shows.

**Sensitive memories in a chat with web access** (local-models.md, "Sensitive
memories and the web"): a lock, "Use sensitive memories in this chat", and "This
covers sensitive memories and chats that contain them. This chat can use the web,
so something from them could end up in a search or an address. Your answer holds
for this chat." Because it does, the buttons are Deny and **Allow in this chat**,
never "Allow once". It stands below the transcript like the cards of Aitvaras's
own tools.

- When the question no longer matters (web access was turned off, the chat was
  archived), the card goes away without a line in the transcript, because nobody
  decided anything. Activity lists it with "Stopped before it ran".
- When it matters again, the same card comes back as a new one, with its place
  among the cards that wait and its notification. An answer is never asked for
  twice.
- It can wait with no turn running. The chat's dot is then its usual one; the card
  and Activity's count show that it waits.

A card the **Auto reviewer stopped** starts its body with a risk strip: a
raised hand, "The reviewer stopped this:" and the reviewer's reason, above the
call. The card takes the risk tone.

A call **too long for the reviewer** starts with a note instead: an eye,
"Too long to check automatically. Please look at it yourself." in secondary
text on the card's well. It judged nothing, so the card keeps its usual tone. The
same note says "No reviewer could check this, so it's yours to decide." on a comment,
review or push in Auto where no reviewer runs, as on Pi.
A command longer than the fixed warnings read (64 KB) shows the same note in every
mode, since a warning could be missing.

**The review card** (chat.md, "Review with fresh eyes") stands at the chat's end
like a subchat to start. Never amber: nothing waits for the user.

| State | Tile | Headline | Body | Foot |
|---|---|---|---|---|
| Runs | neutral, with the review glyph | "Reviewing the changes" | | Open |
| Findings | neutral | "2 must fix, 1 question" | up to three groups, "Must fix", "Should fix", "Questions", each finding a line with its formatting (activity-panel.md, "Formatting") | Dismiss, Open, **Fix These** |
| In another form | neutral | "The review" | the reviewer's answer, formatted the same way | Dismiss, Open, **Fix These** |
| Nothing | finished gradient | "Nothing to fix" | | Dismiss, Open |
| Failed or stopped | neutral | "The review failed", "The review was stopped" | why, if known | Dismiss, Open, **Review Again** |

The secondary line says who reviews: "By Claude Code, Opus". Above the findings stands
in `text.footnote`, secondary: "In the reviewer's words, not checked". While it runs,
the strip above the composer shows the review as any subchat.

## Below the last answer

**Suggested messages** (chat.md, "Suggested next messages"): up to three glass
capsules (`surface.card`, `radius.lg`, hairline, at least `control.heightMd`), from the
left, wrapping onto more lines, 8 pt apart, 10 pt below the answer or its box. Each
has the "insert" glyph (an arrow down into a line), then the whole text in
`text.footnote`, never cut. They scroll with the transcript.

- A press puts the text into the empty message box, with the cursor at its end, and
  sends nothing. The phone doesn't open its keyboard for it.
- They fade out (`duration.fast`; under Reduce Motion at once) when there is text or an
  attachment in the message box. Their room stays, so the answer doesn't move. Emptying the
  box again brings them back, until a message is sent.
- A screen reader reads "Suggested message: Run the tests on the phone too", with the
  hint "Puts it into the message box".
- They take no keyboard focus by themselves and have no shortcut.

## From any chat

A chat that needs the user can be answered without leaving the open one (#700).

- **The bar:** "1 chat needs you", or "3 chats need you". A glass capsule
  (`control.heightMd`, `radius.full`), centered at the top of the open chat, below
  its header, with the needs-you dot and the needs-you tint (`state.needsYouCard` to
  `state.needsYouCardEnd`, no flashes). It floats over the transcript, so nothing
  moves when it comes or goes. It shows in a chat, its Changes view, a new chat and a
  copy; other pages have the sidebar's count.
- **It counts chats** on every device this one may use, with an approval, a plan, a
  question or a proposal. Not the open chat and its subchats: they show their
  own cards. A card that only its chat can show (a subchat to start, a handover over
  budget) doesn't count.
- **A press opens the card** at the same place: a panel (`surface.content`,
  `radius.lg`, floating shadow) as wide as the cards of the transcript, with the
  same card as in its chat, whole, and the same choices. The transcript behind it
  fades to 40%. The panel scrolls when it is taller than the room above the
  composer. The composer stays in view and usable.
- **The panel's first line:** the chat's glyph and name as a link that opens the
  chat, the device that runs it ("on Home server"; on "this Mac" or "this phone"
  too), "1 of 3" and **Skip** when others wait, and **Close** (an ×).
- **One after the other.** Once a card is answered, the next one takes its place.
  The card on top never changes for another one while it still waits; new ones go
  behind it. When the last one is gone, so is the overlay.
- **Answered elsewhere, ended, or its device can't be used any more:** the card
  goes the same way.
- **Nothing is answered by accident.** A card that appears, or whose content
  changes, takes no answer for 0.8 seconds: its buttons look and act disabled.
  For as long after the last card went, the chat behind takes no click, so the second
  half of a double one starts nothing there.
  Each card takes one answer. Only an accepted configuration change whose servers
  need more steps takes one per step. What the user entered in it stays, as in its chat, also
  when it is skipped or closed. Only keys typed into it are not kept then.
- **Nothing takes the keyboard.** The bar and the card never get the focus by
  themselves, and no button is the default one, so Return and Space in the composer
  stay there. Escape closes the card only while the focus is in it, or
  instead of discarding a dictation that records.
- **Closing answers nothing**: ×, Escape, a click beside the card, or going to
  another chat. The bar is there again.
- VoiceOver reads the bar as a button when it appears, without moving to it: "1
  chat needs you", and the card as "Needs you, from the chat Check the migration".

## Stopped row

A row between dashed hairlines: a glyph (pause when the user stopped it, an
exclamation mark for a failure), the reason in secondary text ("Stopped by you
after N steps", "Connection lost"), then Retry and Continue (plain small).
Signed out: Sign In… instead.

## Quiet rows

Everything that isn't an answer or a card stays on one line in secondary text:

- **Tools:** glyph, name, target in mono. Running: the running dot. Waiting:
  "Waiting for you". Failed: "Failed" in the destructive color with the output
  below. Denied: "Denied". A call the turn stopped before it ran: "Not run"
  in secondary text, never "Failed".
- **Risky call:** under its line (on the Mac at the end of it), a shield and the
  words ("Works outside the project folder", "Runs on another computer:
  build.example") in the risk color, without a
  ground. The filled strip belongs to a card's body, never to a row.
- **Reviewing:** a call the Auto reviewer judges, before it has a card: the
  running dot, name, target in mono, then "Reviewing, quick check" and "0:03" (or
  "taking a closer look"), the time counting up each second, in tabular
  digits. A call through Aitvaras's own tools has its row from the CLI, so
  its review is a caption line above the composer, next to the queue: an
  eye glyph, "Reviewing Save a memory, quick check" and "0:03".
- **Flagged:** a call that ran in Full access and that the reviewer would
  have stopped: under its row in the details (not behind Show) and as a line
  of the turn's summary, in the warnings' color, "⚠︎ The reviewer
  would have stopped this:" and the reason. The call already ran; the line
  only informs.
- **Notes:** Context compacted; Caught up on N messages (Show, which expands
  the exact handover sent, with the transcript file as a link; "Shortened" or
  "Summarized by Claude Code" after the count when so); Started on its
  own; another chat edits the same file; new git hooks appeared; a message from
  a newer version can't be shown.
- **What the user didn't type** has no bubble, because another chat's agent or
  Aitvaras wrote it. The cases are in `design/turns.json`, "handed".
  - **A subchat's task:** `Task from “Release 1.2”: Check the migration`, with the
    task's first line, cut at the end. The parent's name is a link to that chat;
    where the device doesn't know it, "Task from another chat". "Edited by you" stands after it, tertiary,
    when the user changed the task on the start card or while it waited. **Show**
    opens the whole task, and under "Instructions from Aitvaras", in secondary
    text, what Aitvaras told the agent. Subchats from before have the row too.
  - **Going on** after a stop, a limit or an outage: "Continued", with the note the
    agent got under Show.
  - Reports, questions and messages of other chats are the rows below. Each has
    Open for the chat it is from or went to.
  - The user's own messages keep their bubble, also in a subchat.
- **Subchats:** in the parent, "Check the migration finished" (or failed, isn't
  responding, reached a usage limit, was stopped, archived or deleted) with Show for the report and Open for the
  chat. In the subchat, a question its parent answered: "Answered by Fix flaky
  sync test: 30 seconds".
- **Progress text** of the agent is quieter than its answer.

## Your message

Sent into a running turn: "Delivered" in the bubble under the text, in the caption
size and tertiary, for good, so it is clear why the work goes on below it. Until the agent
has it, it waits above the composer (`composer.md`).

Sending: half-transparent. Waiting for a device: outline only, with "Queued,
delivers when Home server is online".

## Selecting text

A drag over text selects across messages and rows, not only inside one, and
Copy takes the selected text in reading order, also from rows that scrolled
out of view. Links, double and triple clicks and clicks with a modifier work
as in any text.

**A chat opens at its end,** and what waits for the user there is in full view: a
card in the transcript as well as one below it, above the composer. A card higher
than the room shows its end, where its buttons are. Panels, cards and a composer
that get their height only after the chat has opened don't change that.

## Code and pictures

A code block shows its language and a Copy button. A shell command the agent
suggests also has **Run on this Mac** left of Copy (`terminal-panel.md`).
A picture that can't be shown keeps a placeholder: its description, then the
name the agent gave and why, in the core's words, the same on every device:

| Why | Words after the name |
|---|---|
| No such file | isn't in this chat's folder |
| Its real place is outside, also through a link or `..` | is outside this chat's folder, so it isn't shown |
| Another kind of file, or a damaged one | isn't a picture that can be shown |
| Over the limits of `docs/features/chat.md` | is too large to show |
| The folder or worktree is gone | can't be shown, since this chat's folder isn't there |
| This is a copy, or a subchat's card in its parent | is on the device that runs this chat |

**A picture of a chat on another device** comes over the user's own connection.
Its row has the picture's size from the start, so nothing moves when it arrives.
Until then a quiet field of that size stands in its place, with these words:

| When | Words |
|---|---|
| It is on its way | Loading picture… |
| It is over 2 MB, or the connection is metered | **Show Picture** (3.2 MB) |
| It didn't come | why, then **Try Again** |

- Up to 2 MB it loads by itself once it is on the screen. Over 2 MB, and for
  every size on a metered connection (mobile data, a phone's hotspot, Low Data
  Mode), it loads after a click on the field, so nobody pays for a picture they
  didn't ask for. A picture that is already here shows without one.
- One that didn't come stays that way until the user clicks **Try Again**, also
  when its row is drawn anew. A file that has grown past 2 MB since the answer
  was drawn doesn't come by itself either: "The picture is larger now."
- A connection the app doesn't know yet, right after it starts, counts as metered.
- The whole field takes the click. One too small for the words has a symbol:
  a picture, or an arrow in a circle for Try Again. Screen readers and the Mac's
  tooltip have the words.
- While the answer still streams in, the field has no words: the picture can be
  asked for once the answer is stored.
- A copy doesn't load pictures. Its files need the permission to use the other
  device, and **Open on *device*** (`devices-and-sync.md`) has them.

A picture, a file link in an answer and the path of a
Read, Edit or Write call open in Quick Look on click or Space, on the phone in
the app it has for pictures; file links use
the link color. While new text arrives above the fold: the **Jump to
latest** glass capsule.
