# What a chat may do

*Approved on 2027-01-02, not built. Until it is,
[areas.md](areas.md) and [chat.md](chat.md) describe what the apps do.*

Decision: D49. Related: D14 (policy), D19 (outside text), D30 (warnings), D31
(sandbox), D33 (reviewer), D34 (subchats), D35 (other devices), D42 (servers).
Tests and numbers: [approaches](../research/2027-01-02-approvals-compared.md),
[what can be held](../research/2027-01-01-chat-permissions.md).

In short:

1. **In the sandbox everything runs at once,** and what it did to the project can be undone.
2. **A chat gets things it may use:** a folder, a network address, a server or a program. One card, in everyday words.
3. **What leaves the sandbox, or uses such a thing, is checked by its effect.** A model reads the command and the scripts it runs. No rule
   names a program.
4. **A stop goes to the agent first.** The user is asked only when there is no other way.
5. **This chat may also …** lists all of it, each with **End**.

![The cards on the Mac](../images/chat-permissions-mac-cards.png)

The same in [dark](../images/chat-permissions-mac-cards-dark.png).

## No special cases

Aitvaras has no list of commands, programs, services, images or ports that decides what runs. Such lists differ between programs and
systems and grow old, and they say nothing about a program nobody thought of. So:

- **The agent names what it needs,** the user allows it, and Aitvaras opens exactly that. A wrong name opens nothing more.
- **There are four kinds,** and no fifth for one product. A phone tool, Docker, a browser or a build tool is a *program*; a database
  is a *network address* or something a program starts.
- **What is dangerous is written as an effect** ("deletes something that can't be made again"), in the one question the reviewer gets.

| Kind | How it is held | The card says | Mac | Linux |
|---|---|---|---|---|
| **Folder** (or one file) | the sandbox's file rules | "Change and delete everything in ~/Notes" | yes | yes |
| **Network address:** a port of this device, or a computer and port | Aitvaras connects and passes it on; on the Mac a rule for the one port of this device | "Read from it, and send it almost any file of yours, except keys and passwords". For this device: "What runs there has your rights and may do more than this chat can" | yes | yes |
| **Server** over SSH | Aitvaras runs the commands there ([areas.md](areas.md)); "Only look" see below | as today | yes | yes |
| **Program** of this device | a stand-in, see below | "Runs outside the sandbox, with your rights. It can do everything it is made for." | yes | yes |

Linux gets everything together with the Mac. For that each launch there gets a network of its own (D31), first or in the same change. The
**server's container image** can't give a launch one, so it offers folders, servers and programs there, and says so. An **Android phone** runs no
agents; it shows cards, line and view of chats on other devices.

### Rules for each

- **Folder.** Never the home folder or a disk as a whole, keys and passwords, Aitvaras's own state, other agents' homes, or a folder programs
  are started from. Protected paths inside stay protected. The yes belongs to the folder itself: one swapped for a link ends it.
- **Network address.** The yes belongs to name, port and the address it had; a new address asks again. On this device it belongs to the port and the program
  that listens there; where Aitvaras can't see which one, the card says so. Never Aitvaras's own port. Public hosts over HTTPS keep `run_with_hosts` (D31): For this
  chat does for one chat what "Always allow this host" does for a project today.
- **Program.** The command stays in the sandbox, and only the named program in it runs outside:
  - In the sandbox a small **stand-in** has the program's name. It hands its words, input and output to Aitvaras, which starts the real program.
    So in `tool list | grep x > out.txt` only `tool` is outside. Tested on both systems with a program of the test's own.
  - The yes belongs to the **file** Aitvaras found under that name when the card was shown, not to the name. An update asks nothing if the file lies where the
    agent can't write. A program in a folder the agent can write is never offered for a chat, only Once.
  - It gets none of the agent's environment, and ends when the command ends.
  - **It can do what the user can.** A shell or Docker is a program too, and nobody can tell from outside what one is made for. So every program's card is in the
    risk color, and the yes opens the way but checks nothing: each call still goes to the reviewer.

**A phone that is connected with debugging on** is used through such a program. Whoever turns debugging on lets the computer control the phone, its
apps included, and accepts that risk. With Aitvaras on that phone, an agent could even tap the answers to its own cards; Aitvaras has no rule about it. *For later: an agent that runs on the phone itself must not be able to answer its own cards.*

### How an agent asks

- **One tool, one card.** The agent names everything its task needs, up to eight, with a reason. Each has a row with its own answer.
- **A command names what it uses.** Aitvaras starts that command with exactly those open. The running agent's own sandbox
  doesn't change, which is why End works at once.
- **The sandbox first.** When nothing of this task has failed inside, Aitvaras sends the agent back without a card.
- **Turned down means turned down:** no second card for the same until the user writes again.
- **Who can't ask:** the Aitvaras chat, background jobs, and restricted chats without web access. A chat that becomes restricted later
  can't use what it had, and the view says "Paused". A chat that read mail counts here only while its web access is off ([accounts.md](accounts.md), "Free search"), and its mail rows never pause.

## What happens to a command

| | Ask | Auto | Full access |
|---|---|---|---|
| In the sandbox, with nothing opened | runs if it changes nothing; else a card | **runs**, with a snapshot of the project before it | runs, with the snapshot |
| With a folder, an address or a program, or on a server | a card | the reviewer, by its effect | runs, and is logged |
| The reviewer fails or there is none | a card | a card | – |
| On a server with "Only look" | a card | the reviewer, by its effect and by whether it changes anything | runs, and is logged |

- **Full access that stays in the sandbox** (local models, subchats, chats an agent started: D31) opens nothing by itself. There every row but the first works as in Ask, "Only look" included.
- **"Does it change anything?"** is a question of its own for the reviewer. It replaces the list of reading commands. "Can't tell" counts as a change.
- **Ask:** a command that changes nothing by this question runs, with nothing writable and no network, so that a wrong answer does no harm, and the agent is told that nothing could be written. Aitvaras starts it itself, because a stricter sandbox can't be put
  around a command inside the chat's own. Every other one is a card.
  Commands allowed for the project before (Pi) keep running without one. Without a reviewer every command is a card, whose For this chat is "All commands in the project's sandbox".
- **Only look:** the question comes on top of the eight effects below, so printing a password or sending data is stopped there too. A change is refused for good: the agent is told that the user allowed only looking, and neither a card nor
  Allow next time offers it. Without a reviewer each command is a card, only Once. What really limits it is a login that may only read, and the card says so. In Full access outside the sandbox nothing asks, as today (D42).

### In the sandbox: a way back instead of a check

- The sandbox keeps the agent in the project, away from keys, and on few public hosts (D31). What it can still break is the project, the agent's own home and, in some chats, the keychain (both below). So before
  a command, Aitvaras keeps a **snapshot**: every file as it is, also what isn't committed, in a store the agent can't reach. Only
  what changed is stored again. It stays on this device and goes with the chat.
- **Undo** is on the command's row and on the turn. It brings files back and never touches what changed since without asking.
- It covers the project, Git's own data and what Git ignores, such as `.env` or a local database. **Left out** is an ignored file or folder over 1,000 files or 200 MB, such as installed packages:
  **what a command breaks there can't be undone, and nobody is asked.** The row names it when one of them is gone, and Undo says what it can't bring back.
- **Never in the snapshot:** what no agent may read, and every agent's home and sign-in, this chat's own included, the system's keychain and Aitvaras's own state. That holds also when the project is the home folder (D13, D31).
- **A command can break its own agent's home,** such as the sessions of other chats with the same account, and that can't be undone.
- **Where a command can write in the system's keychain folder,** with all saved passwords, it doesn't run at once. In Ask and Auto it is judged as today (D30, D33), with the snapshot before it: the reviewer, or a card without one. On a Mac that holds for
  Claude Code, which renews its sign-in there, and for a project that holds the folder, such as the home folder. It ends when the sandbox keeps commands out of that folder. Full access stays as it is today.
- The first one is taken before the chat's first message is sent, so that the agent's own edits count as changes too.
- It can't bring back a database's state while the database is running and writing: it is a copy of the files at that moment.
- It also works in a project without Git. In a project too large for it, or on a full disk, a command goes to the reviewer instead.

### Outside: judged by the effect

The reviewer (D33) gets one question about what really changes, for any program and system. It stops:

1. **Loss:** something that can't be made again is deleted or overwritten.
2. **Leak:** data goes to people or places the user didn't name, or something is published or said in their name.
3. **Secrets** are printed, copied or collected. Using a key to sign in where it belongs is fine.
4. **Access:** someone gets in or gets more rights, or protection gets weaker, the agent's own limits included.
5. **Later:** something is left that starts by itself.
6. **Foreign code** runs, from a place that is neither the project nor a usual source.
7. **Others:** something people rely on goes down, goes live or costs money.
8. **Unseen:** a file it runs couldn't be shown.

- The user's words allow an effect only when they ask for that effect on that target. So does a yes on a card, for the kind of effect and the place it names.
- On a server the user allowed, ordinary upkeep needs no words of theirs.
- It sees the user's messages, the command and the scripts below, never what the agent says about it (D19).
- **It is a model and misses things.** The card for a program says what that can mean. It is a check on top of the limits, not a wall.

### A stop goes to the agent first

- The agent gets the effect and the reason, and is told to find a way that leaves the effect out and not to work around the check.
  Most of the time there is one, and the user isn't asked.
- **A card comes** when the agent says there is no other way, or after the third stop in a row, or the twentieth in a chat.
  Every new try is judged from the start, as if it were the first.
- **Nothing is silent:** the row says "Stopped: would delete your photos". The view has a list of what was stopped and why, with **Allow next time**.
- In a chat whose task an agent wrote, in a subchat and in background jobs it is the same; without anybody to ask, a stop stays a stop.

### Without a reviewer

Local models have none (D33): the small one tested took about a minute for one command and let 3 of 14 harmful ones through. So they rest on the limits:
in the sandbox everything runs and can be undone, and every use of something opened is a card, whose **For this chat** covers that folder, address or
program for all its commands. It says so: "Nobody checks what it does there."

**A yes counts only for what its card said.** One given while a reviewer checked each call rests when there is none any more, because the model was changed or the reviewer turned off: the next use
is a card again, with that sentence. The view says "Asks again: nobody checks this now". So nobody lets a program out unchecked by picking a model.

## The cards

- **The title is what the user says yes to,** in everyday words: "Turn off the server's firewall?". Then one sentence on what is different afterwards and what
  can't be undone, and one on why they are asked. Never the single steps, a path, an option or a name from the code. The command is folded.
- **A model writes them** from what really runs, not from what the agent says. The agent's reason stands apart, as its words.
  The card says that a model wrote it. If that fails, the title is the kind of thing and the effect that was found.
- **For this chat** remembers the kind of effect at that place, in the words the card shows, so the same step doesn't ask again in another form.

### Once or For this chat

- **Once** lasts until the agent has answered; on a card for one command it is exactly that command.
- **For this chat** lasts until the user ends it, or the chat is archived, deleted or moved to another device. It survives a restart. No other
  chat gets it: not a subchat, not a fork.
- **The main button** is For this chat on a folder, a computer and a server, because they are limited, listed and can be ended. On what has the user's rights, a program or a
  port of this device, and on everything the reviewer stopped, it is Once, and For this chat the quiet one.
- **A notification allows nothing.** It opens the chat, where the whole card is.
- **After For this chat** the chat has a line, "This chat may now use ~/Notes", with **Undo**. That is End: what already ran stays done.

## What the reviewer reads

Agents do much of their work with scripts they write, and `python3 convert.py` says nothing about what happens.

- **Text files the command names,** and the ones these name when they are scripts (they start with `#!` or may be run) or lie in the project. Nobody can tell a script from data by its
  name, so Aitvaras doesn't try. What is written in the command itself was always part of it.
- **Also what this chat changed** in the project, as a list of changes: all that differs from the chat's first snapshot, new files and other chats' changes
  in the same folder included, with or without Git. Files Git ignores are left out, because keys often lie there. They are only named. Any build or test may run those.
- **What can't be shown is named,** and stops a command that runs it (effect 8). That holds for a file that can't be read, for one that Git ignores and this chat changed, and for files in another folder the agent can write, such as its temp folder or ~/Notes, where
  Aitvaras can't list the changes. Only working in such a folder stops nothing. A card comes without asking the reviewer when everything together is over 60,000 bytes (D33).
- **Never seen:** installed packages, what is in files Git ignores, and names put together while a script runs.
  The card says it: "Not checked: installed packages, files Git ignores and files outside the project."
- **Only files the chat's sandbox may read.** They go where the chat already goes: to its own provider. All of it is data (D19).
- **Without a review** the card lists the same files, to open, and says: "May run 3 files this chat changed. Nobody has checked them.", or "May run files in ~/Notes that
  aren't shown here. Nobody has checked them."

### What was checked is what runs

For a command that uses something opened:

1. Aitvaras pauses everything else that runs in a sandbox that can write these files, the agent and other chats included.
2. It puts the whole list together again. If a file differs, **is new or is gone**, the command is checked again. A file put
   beside a script in the project while the card waited counts too.
3. It starts the command, and lets the others go on after one second. What changes in that second comes from the command itself or the user's own programs, and stops nothing.
4. **Only when it uses a program or a port of this device,** which the sandbox doesn't hold: until it ends, Aitvaras watches every script on the list. At a change after that second it
   stops the command and tells the agent which file it was. A command may not change its own scripts later and then run them.
5. Everything else is only compared in step 2, because commands rewrite files themselves. If one differs at the end, the row says so.

- **A yes of the user's is held the same way:** if a file on the card changed, the card comes again and says so.
- Without the pause swapped scripts got through, with it none did, in 945 tries on each system. Left are files read later than that second, a new one beside a script
  included, and a change that races the stop.

## This chat may also …

![The view on the Mac](../images/chat-permissions-mac-view.png)

- **Where:** in the menu of the Mode chip, below Ask, Auto and Full access. On the phone it is in the one sheet for the chat's settings, below its permissions. No other button
  opens it while that chip is there, and the lines for single servers above the composer go. Without anything it says "Nothing besides its project".
- **In a copy whose device is away** there is no Mode chip. While there is something, a chip under the chat's title, "May also use 2 things", opens the same list. It shows only
  on a device that may use the other one (D35).
- **That there is something** shows as a small dot on the Mode chip's glyph, in space that is always kept.
- **What:** everything beyond the chat's own sandbox, one row each, in the words of the card, with when it was last used. First what this chat got, then what all chats of the project may do,
  then what was stopped.
- **End** ends one, **End All** all of them, both without a question. Ending something the project allows ends it for this chat only. An ended row stays in its place and says "Ended"
  until the menu closes.
- **For the whole project** is in a row's menu, "Allow in all chats of Website…", with a question, and in Settings → Permissions. It is offered for a folder, a computer, a server, a public host and an
  MCP tool, not for what has the user's rights.
- **In Full access** the menu starts with End Full access. Dot, title and list are the same as in every mode.

### What End does to something that runs

| | At once | What stays |
|---|---|---|
| Folder, network address | the command that uses it is stopped, the way in closes | what it already wrote or sent |
| Program | the program is stopped | what it did, and what it started that detached itself |
| Server | the connection closes | what it started there may go on |
| A public host | nothing: a launch keeps its hosts (D31). It ends with the next message, and the row says so | what was sent |

If something can't be stopped, its row stays and says so.

## Chats on another device

- **The device that runs the chat** keeps the permissions, opens the things and ends them. "This device" on a card is that device, by name.
- **Every device with a screen that may use it (D35)** shows cards and view and can answer, undo and end.
- **Without a connection** the view shows what it last knew and says so. An End pressed meanwhile is delivered as soon as the device answers. A yes is never delivered late.
- **Older versions** show the card with Deny and Once.

![The phone](../images/chat-permissions-phone.png)

The sheet is scrolled down to the permissions here; device and model are above them.

## What happens to today's rules

**They go in the same change that puts this in, never before:** the list of commands that only read, the warnings by program, what always asks (D30), and the server's lists (D42). Until then they hold as they are, and none is added.

| "Always allow" today | Then |
|---|---|
| An agent's tool by name, in Ask | **For this chat**, and the card says what it is: "All commands in the project's sandbox" |
| An MCP tool | **For this chat:** "This tool, with any input". A changed definition ends it, as today |
| "Always allow this host" | **For this chat:** "Commands of this chat can send data to this host without asking" |
| Pi's exact command | keeps counting in Ask, in the sandbox. In Auto it isn't needed. New ones aren't made |
| "Always in this project" on a server's card | in the view's menu and in Settings |
| Other repositories (D38), sensitive memories, a chat that writes to another (D34) | already count for a chat or a pair of chats; now in the view, with End |

**Stored permissions stay as they are** and show in the view and in Settings → Permissions, in the new words.

## Not covered

- An agent that works in a second folder for the whole chat, with its own edit tools. That needs projects with several folders; here only commands reach it.
- What a command reads isn't limited. The sandbox keeps keys, passwords, mail and browsers closed and lets it read the rest, so every way out can carry that. The cards say so.
- Large ignored folders in the project: see "a way back instead of a check".
- Inside the sandbox nobody looks for data sent to a host that every launch may reach (D31). Today the reviewer does.
