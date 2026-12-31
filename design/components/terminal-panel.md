# Terminal panel

Catalog: section "Terminal panel". Behavior: `docs/features/chat.md`, "Running a
suggested command" (D39, D43). On the phone: `android.md`, "Terminal".

## The Run button

On a code block with a shell command the agent suggests: left of Copy, with the
same look, a play glyph and the device's name.

| Chat runs on | Label |
|---|---|
| this Mac | Run on this Mac |
| another device | Run on Home server, on the Mac and on the phone |

- While the command runs, the button says **Show** and opens its panel, also after
  it ended until the panel has shown that. Then it says Run Again.
- A key never presses it: only a click does.
- A press starts the command and opens the panel. A command with a warning, or a
  long one, only opens it: see "Before it runs".
- Other code blocks have only Copy.

## Place

A column at the right of the chat, below the header, as high as the chat.
`layout.terminalWidth` (420 pt) wide; its left edge can be dragged, and the width is kept
per device. The chat keeps at least `layout.contentMinWidth`: in a narrower
window the panel lies over the chat instead, from the right, with
`shadow.floating`. It opens and closes with `spring.snappy`; under Reduce Motion it
is just there. Opening it never changes the window's size.

The panel belongs to its chat. Another chat shows its own panel or none, and
coming back shows it again.

## Structure, top to bottom

1. **Head:** the state's glyph, what it is in words, and Close (icon button). With
   several commands in this chat, a popup in place of the words picks one.
2. **Command:** the whole command in `text.terminalCommand` on
   `surface.terminal`, never cut; above eight lines it scrolls by itself. Below it
   in the caption size where it runs: "On this Mac, in the folder website. As you,
   outside the sandbox." On another device: "On Home server, in the folder
   website. With your rights there, outside the sandbox."
3. **Warnings** as the strip of a card (`transcript-and-cards.md`, "Command").
4. **Output:** the terminal, `surface.terminal`, mono at the footnote size. It
   follows the end like the chat, and a scroll back stops that. Colors are the
   terminal's sixteen, mapped to tokens (`color.terminal`); others are drawn as they
   come. Text that could hardly be read on its ground (contrast below 3) is drawn
   light or dark instead, so output can't hide any.
5. **Foot:** Stop (secondary) while it runs. Afterwards **Send to Chat**
   (primary) and Run Again (secondary).

## States

| State | Head | Foot |
|---|---|---|
| Before it runs | "Run this command?", in the risk color with a warning | Cancel (secondary), Run (primary) |
| Runs | running dot, "Running", the time | Stop |
| Left something running | running dot, "Still running in the background" | Stop |
| Stop pressed | running dot, "Stopping" | Stop, greyed |
| Can't be stopped | exclamation dot, "Couldn't be stopped. It may run with admin rights." | Stop |
| Ended well | check, "Finished" | Send to Chat, Run Again |
| Ended with an error | exclamation dot, "Ended with code 1" | Send to Chat, Run Again |
| Ended by a signal | exclamation dot, "Ended by a signal" | Send to Chat, Run Again |
| Its output broke the terminal | exclamation dot, "Stopped: its output couldn't be shown" | Send to Chat, Run Again |
| Stopped | pause dot, "Stopped by you" | Send to Chat, Run Again |
| Couldn't start | exclamation dot, the reason. If only the answer got lost, its terminal shows as soon as the command is in the list | Run Again |
| Its device can't be reached | crossed-out Wi-Fi, "Home server can't be reached. What runs there goes on." | Stop |
| Stop pressed meanwhile | crossed-out Wi-Fi, "Stops as soon as Home server answers" | Stop, greyed |
| It ran, and is gone from its device's list | exclamation dot, "It's unknown how this ended: Aitvaras on Home server quit, or the terminal was closed on another device." | Run Again |
| Permission taken back | exclamation dot, "Home server doesn't let this Mac use it any more." | Run Again |

**Before it runs** the output's place is empty and the command has the room. Run
has no keyboard focus and isn't the default button, so a Return meant for the
composer starts nothing. Nor does Run Again have it. For half a second after the panel opened, Run does
nothing: the second click is never the end of a double click. The same goes for
Run Again and Send to Chat after a command ended, as Stop was in their place, and
for Stop after a command started, as Run was in its place. The Run button in the
chat waits as long after the panel changed: a quick command can be over before a
double click is.

**Send to Chat** is there once the command ended, and also while it runs, as a
plain button. Pressed, it says "Sent" until there is new output. Its tooltip:
"The agent only sees the output when you send it."

## Typing

A press on the output puts the keyboard there; a command that just started has it
at once. Then every key goes to the command, except the app's shortcuts with ⌘.
The caret is a block in `text.terminalCommand`, hollow without focus. ⌘C copies the
selection, ⌘V pastes; a paste with more than one line asks first ("Paste 3
lines?"), unless the program takes pastes as one piece. A line end after a single
line isn't pasted, so the user presses Return. Text with line ends that a keyboard or
another tool puts in at once is a paste too. A password doesn't show,
as in every terminal. While the device of the command can't be reached, the
terminal takes no keys and its caret is hollow.

## When the chat runs on another device

The panel is the same, and every device that may use the other one shows it. When
the connection is lost the chat becomes its copy after a few seconds, and the panel
stays beside it. The copy has no Run button.

## Closing

Close hides the panel; what runs goes on. The chat's row in the sidebar then has
the terminal mark ("Command running: npm start"). It opens the chat with its
panel. A command that ended is forgotten once its panel is closed, on every
device. Quitting ends all commands on this Mac, not those on other devices; while one runs, Aitvaras asks: "Quit and stop 1 command?" It doesn't ask when the system or an
update ends it with a signal.

## Accessibility

The output is one text area named "Output of npm test". New lines aren't read
aloud by themselves; the end is ("Finished", "Ended with code 1"). Escape goes to
the command; ⌃⌘T moves the keyboard between the composer and the panel.
