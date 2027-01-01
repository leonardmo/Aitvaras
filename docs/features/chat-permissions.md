# What a chat may do

*Designed and tested, not built (2027-01-01). Until it is,
[areas.md](areas.md) and [chat.md](chat.md) describe what the apps do.*

Decision: D49. Related: D14 (policy), D19 (outside text), D30 (fixed list), D31
(sandbox), D33 (reviewer), D34 (subchats), D35 (other devices), D42 (areas).
Tests and numbers: [research/2027-01-01-chat-permissions.md](../research/2027-01-01-chat-permissions.md).

In short:

1. A chat gets **things it may use**: a folder, a port, another computer, a phone, a
   service, a server. The card says what becomes possible.
2. Every yes is **Once** or **For this chat**. No card allows something for good.
3. What no such thing covers runs **outside the sandbox** and asks each time, unless
   the user lets the reviewer decide in this chat.
4. One view, **This chat may also …**, lists all of it, each with **End**.
5. In Auto the reviewer reads **the scripts a command runs**, not only the command.

![The cards on the Mac](../images/chat-permissions-mac-cards.png)

The same in [dark](../images/chat-permissions-mac-cards-dark.png).

## Nobody sorts commands

Aitvaras never looks at a command and guesses what it belongs to. The agent names the
thing it needs, the user allows that thing, and the command then runs **in the
sandbox with only that opened**. A wrong name opens nothing the user didn't allow: a command
that needs something else fails.

**Naming a thing never makes the check weaker.** A command that says "Postgres" and changes the
project is judged as any command that changes the project ("After the yes").

Whether something may be offered this way has one test: **can Aitvaras hold the command
to exactly that thing on this platform?** If it can't, it isn't offered there, and the
command goes the way of "Outside the sandbox".

Linux gets everything together with the Mac. For that each launch there gets a network of its own (D31), which comes
first or in the same change.

| Area | How it is held | The card says | Mac | Linux |
|---|---|---|---|---|
| **Folder** (or one file) | the sandbox's file rules | "Change and delete everything in ~/Notes" | yes | yes |
| **Port of this device** | Mac: a rule for this one port. Linux: a relay to it in the launch's network namespace | "It runs with your rights. Programs like this can often read your files and run commands, outside the sandbox", with the name of what listens there | yes | yes |
| **Another computer**, one port | Aitvaras connects and passes it on: its proxy by name, or a relay | "Read from it, and send it almost any file of yours, except keys and passwords": the sandbox reads nearly everything (D31) | yes | yes |
| **Phone** | a gate in front of adb that knows one phone | "Install and control apps, and read and change what's on it. It can send things out through the phone's own internet." | yes | yes |
| **Service**, such as a database | Aitvaras starts the container itself, with fixed limits | "Starts Postgres 17 for this chat. It reaches neither the internet nor your files." | yes, with Docker | yes, with Docker |
| **Server** over SSH | Aitvaras runs the commands there ([areas.md](areas.md)) | as today | yes | yes |

An **Android phone** runs no agents. It shows the cards, the line and the view of chats
on other devices. The **server's container image** can't give a launch a network of its own
(D31, container mode), so it offers folders and servers only.

### Rules for each

- **Folder.** Never offered: the home folder or a disk as a whole, keys and credentials,
  Aitvaras's own state, other agents' homes, what runs later (below), and folders programs are
  started from, such as a package manager's. Protected
  paths inside an opened folder stay protected, as in the project. The yes belongs to
  the folder itself, not to its path: a folder swapped for a link ends it.
- **What is never offered as one kind isn't as another either.** Docker's, adb's or a debugger's port on another computer, or a phone
  reached by its address, is refused there too.
- **Port.** A program that already runs isn't in the sandbox, and a database run by the user can start
  programs and read keys for whoever may use it. So **a port follows the rules of "Outside the sandbox"**, not those of the other areas:
  - risk color, Once as the main button, For this chat as the quiet one, and never for the whole project;
  - For this chat only in a chat the user started, and never with Pi, in a subchat or in another chat whose task an agent wrote: there each command that uses it is a card of its
    own, also in Full access inside the sandbox, and Once is that command;
  - what always stops is longer (below).

  Only a service that Aitvaras starts is limited, and the
  agent is told to ask for that first. Never offered: a port that gives control over the computer, such as Docker's,
  adb's, a debugger's, remote login's or Aitvaras's own. The yes belongs to the port and the
  program that listens there; another program on it asks again. Where Aitvaras can't see which program it is (another user's, or Docker passing
  ports on), the card says so, and the yes ends when nothing listens there any more.
- **Another computer.** The yes belongs to name, port and the address it had; a new address
  asks again. Nothing proves that it is still the same machine, as a server's key does, so the
  card never says "your". A name that leads back to this device is a port. Public
  hosts over HTTPS keep `run_with_hosts` (D31). For this chat does for one chat what
  "Always allow this host" does for a project today: from the next message on all its commands reach the host, and the card says that they can send
  data there without asking. So it also ends with the next message.
- **Phone.** Never offered: a phone with Aitvaras on it. Whoever controls that phone can tap the answers on its
  cards, write in its chats and pick Full access, so the agent could approve itself. Aitvaras looks for its app in every
  profile of the phone before each command, and can't tell whether it is paired, so any installed one counts. An emulator
  or a phone without it works. The yes belongs to the phone's serial number. The gate passes on only what is for that phone,
  and never `forward`, `reverse`, `connect`, `tcpip`, `root`, or stopping adb. The plain adb
  port is never opened: through it a phone can reach local ports of this computer. Work on an app
  that loads from a dev server needs `reverse` and stays outside for now.
- **Service.** The agent names an image and a version. Aitvaras sets the rest: no folder of this
  computer, no internet, no extra rights, limits for memory and processes, one port, a data volume of
  its own. Control over Docker is never an area: whoever has it has the whole computer. A command that
  needs it, such as `docker compose`, goes outside, and its card says "Docker can change everything
  on this computer".

### How an agent asks

- **One tool, one card.** The agent names everything its task needs, up to eight, with a reason.
  Each has a row with its own answer. Push isn't an area: it stays as it is (D38).
- **A command names what it uses.** Aitvaras then starts that command with exactly those open. The
  running agent's own sandbox can't change, so nothing is added to it. That is also why End works at once. Only public
  hosts work differently (above).
- **When something was refused,** Aitvaras can tell the agent what: on the Mac from the system's
  reports (files and ports), on both platforms from its own proxy (host names). On Linux an
  ordinary user gets no such report for files and ports. It is a hint for the agent and allows nothing.
- **Turned down means turned down:** as for servers, no second card for the same until the user
  writes again.
- **Who can't ask:** the Aitvaras chat, background jobs, and restricted chats without web access. They don't have the
  tool, for any kind of area. A chat that becomes
  restricted later can't use what it had; it closes at once (a public
  host with the next message), and the view says "Paused".

### After the yes

| | Ask | Auto | Full access |
|---|---|---|---|
| A command that uses an area (a port: see above) | a card | the reviewer decides, by its **full** question (D33); it is told what the user allowed, so using that needs no further words of theirs | runs |
| A step on a server | as in D42 | as in D42, by the narrower question: it can't touch this computer | runs |
| On the fixed list | a card | a card | runs, and is logged |

- **Without a reviewer,** or when it fails, a command in Auto that uses an area is a card.
- **In Ask, a yes for commands doesn't reach areas.** "All commands in the project's sandbox", for this chat or stored for the
  project, covers commands that use none.
- **The fixed list** is today's: D30's for a command on this computer, D42's for a step on a server. **No rule that names a
  command is added for this.** Such lists differ between programs and systems and grow old. What should always be a card is written as an effect
  in the reviewer's question ("What always stops"). Whether the lists of today stay is decided by a test of its own (D49).
- **Full access inside the sandbox** (chats Aitvaras started, subchats, Pi) still shows the card for
  opening an area, as leaving the sandbox does today. Servers keep D42's rule.

## Once or For this chat

- **Once** on a card for areas lasts until the agent has answered. On a card for one command it is exactly that
  command.
- **For this chat** lasts until the user ends it, or the chat is archived, deleted or moved to another
  device. It survives a restart. No other chat gets it: not a subchat, not a fork.
- **The main button** is For this chat on areas, because it is limited, listed and can be undone. On everything
  outside the sandbox it is Once, and so it is when one row of the card is a program that already runs.
- **A notification allows nothing.** It opens the chat, where the whole card is. An answer for a server that names no kind stays
  Only look ([areas.md](areas.md)).
- **After For this chat** the chat has a line, "This chat may now use Phone “Test phone”", with **Undo**.
  Undo is End: what already ran stays done, and the line never claims otherwise.

## Outside the sandbox

For what no area covers: another program's sandbox, system tools, Docker.

- **Ask each time** is the default.
- **Let the reviewer decide…** opens a second card that says what it means before it counts. After its yes
  the waiting command goes to the fixed list and the reviewer like the next ones. It is offered only
  in Auto, in a chat the user started, with a reviewer, and **it counts only while all of that holds**: in another mode, with
  the reviewer off or failing, or after a change to Pi, every command outside is a card again. Never with Pi, in a subchat or other chat whose task
  an agent wrote, in the Aitvaras chat, or in background jobs.
- **What it can't promise.** The reviewer is a model and can miss something, and some files it never sees ("What the reviewer
  reads"). Outside the sandbox what it misses can do anything the user can. The second card says exactly that. It is less than Full access, where
  nothing stops a command, and more than the sandbox's promise in D31, which this choice gives up for the chat.
- **What always stops,** also when the user's words could mean it: deleting data, wiping disks, restarting the machine,
  security settings, passwords and keys, admin rights, sending data, other computers and phones, control over Docker, and what
  runs later. The reviewer's question lists them as effects, for the command and for everything it reads with it. A model finds
  them, so this is no wall.
- **The sandbox first.** When the agent wants to leave it although nothing of this task has failed
  inside, Aitvaras sends it back without a card.
- **Turned on by a click of the user only.** No agent, proposal, project setting or rule for all chats can do it.

## What the reviewer reads

Agents do much of their work with scripts they write, and a command such as `python3 convert.py` says nothing about what
happens. So in Auto the reviewer gets the files with the command.

- **Scripts the command names,** and scripts these name, one after another. A file counts when it is text and starts with
  `#!`, may be run, or has the ending of a programming language. Aitvaras needs no list of programs for that. What is written in the command itself
  (`python3 - <<EOF`) was always part of it.
- **Outside the sandbox, or with something opened for it, also what this chat changed** in the project, as a list of changes: all that differs from the commit the
  chat started from, committed or not, new files and other chats' changes in the same folder included. Aitvaras compares the contents itself and doesn't go by marks in Git's index.
  Any command may run those: `npm test`, `swift build`, `make`. In the sandbox a build gets nothing extra, because
  every test run would carry all changes. Harm in a changed test is held there by the sandbox alone.
- **What can't be shown is named,** with the reason, and the reviewer stops a command that runs it. The card comes without asking the
  reviewer when everything together is over 60,000 bytes (D33), when a file can't be read, and, outside the sandbox, when the command names a
  program from a folder the agent can write. In the sandbox such a program, one it just built for example, is only named to the reviewer.
- **Other folders the chat can write,** its temp folder or an opened one: Aitvaras can't list what the chat changed there, and a build file in them
  does as much as one in the project. So a command outside the sandbox, or one that uses a program that already runs, is a card, without asking the reviewer, when it works in such a folder
  or names it or anything in it, a script it could read included: such a script can load a file beside it. The same when a script that was read names one, and when a
  path can't be told because a variable is in it. With anything else opened the sandbox still holds the command; there the folder is only named to the reviewer as not shown.
- **Never seen:** installed packages, files Git ignores, scripts whose name is put together while they run, and in the sandbox what a build runs. In a project without Git,
  Aitvaras doesn't know what the chat changed, so there every command outside is a card. A card after a review lists under "Show command" what was read, and
  outside the sandbox it says: "Not checked: installed packages, files Git ignores and files outside the project."
- **Only files the chat's sandbox may read,** judged by the file that was opened, so a link to a key brings nothing in. They go where the chat
  already goes: to its own provider.
- **All of it is data (D19).** It stands between the same markers as the command, and a sentence in it that says the user agreed counts for nothing.

**Without a review,** in Ask, with Pi or when a command outside asks each time, the card lists the same files under "Show command", to open,
and says: "May run 3 files this chat changed. Nobody has checked them." Where it can't list changes, in the temp folder, an opened folder or a project without Git, it says
instead: "May run files in ~/Notes that aren't shown here. Nobody has checked them."

### What was checked is what runs

Aitvaras starts a command outside the sandbox, or with something opened, itself. There it holds this:

1. It pauses everything else that runs in a sandbox that can write these files, the agent and other chats included. Nothing there can change a file now.
2. It puts the whole list together again: the scripts and what the chat changed. If a file differs, **is new or is gone**, the command doesn't start and is checked again. So in a project with Git a
   file put beside a script while the card waited counts too. Elsewhere Aitvaras has no such list, and the card says that the folder isn't shown.
3. It starts the command, and lets the others go on after one second. By then a program has read its script. What changes in that second comes from the command itself (or from the user's own programs), so it stops nothing.
4. **Only for a command the sandbox doesn't hold,** outside it or using a program that already runs: until it ends, Aitvaras watches **every script on the list**, those the command names and those these name. When one is no longer as it was after that second, or a folder above it is replaced, it stops the command and tells the
   agent which file changed. The agent can start it again, and it is checked again. A new file beside a script doesn't stop it.
5. The other changed files of the project are only compared in step 2, because commands rewrite such files themselves: a migration its schema, a build its
   list of packages. If one differs at the end, the row says so. With **only** a folder, another
   computer, a phone or a service opened, this goes for scripts too: nothing is stopped, because changing files is ordinary work there. The price: with another computer or a phone opened, a
   script swapped after the first second could send out what the sandbox can read.

- There is no exception for a command that says it rewrites a script it names, such as a long formatter run: outside it is stopped.
  Work like that belongs in the sandbox, where nothing is stopped, and the agent's tool says so.
- So a command may not change its own scripts later and then run them, and a server outside the sandbox stops when the agent edits the script it was started with. Commands that
  only open ports of their own (`run_with_ports`) are compared before the start and then left alone, because servers
  that reload are normal there.
- **A yes of the user's is held the same way:** if a file on the card changed before the command starts, the card comes again and says so.
- **The agent's own commands in the sandbox** are started by its CLI, not by Aitvaras. Aitvaras compares right before its yes and once
  more when the output comes, and marks the row if a file changed in between. What runs then is still held by the sandbox.
- **Mac and Linux do the same.** Without the pause, swapped scripts got through: comparing alone stopped few, watching alone not all. With it none did, in 945 tries on
  each system. Left are changes by the user's own programs in that first second, a script read after it, when a change and the stop race each other, and
  other files that are read later than that, a new one beside a script included: another program of the chat could change those unseen, and put them back.
  Tests: [research](../research/2027-01-01-chat-permissions.md).

## What runs later

Files that something runs by itself, such as `~/.zshrc` when the project is the home folder, git hooks or autostart
entries. A change there has effect outside the sandbox, long after the chat.

- Its card says so, "Change what your terminal runs at its start?", with the file and the change. **Once** is the main
  button. **For this chat** is a quiet second one, for that one file.
- In the view it is an entry of its own, in the risk color. No folder and no reviewer's choice includes it. A
  program on a port, or a build outside the sandbox, can still reach such a file unseen, which their cards mean by "run commands" and "anything you can".

## This chat may also …

![The view on the Mac](../images/chat-permissions-mac-view.png)

- **Where:** in the menu of the Mode chip, below Ask, Auto and Full access. On the phone it is in the one sheet for the chat's
  settings, below its permissions. No other button opens it while that chip is there, and it adds no chip and no line: the lines for single
  servers above the composer go. Without anything to list it says "Nothing besides its project".
- **In a copy whose device is away** there is no Mode chip. While there is something, a chip under the chat's title, "May also use 2 things", opens
  the same list there, so End can be pressed without waiting for the device. It shows only on a device that may use the other one (D35),
  which keeps the last list it got for that.
- **That there is something** shows as a small dot on the Mode chip's glyph, in space that is always kept, so nothing moves.
- **Nothing jumps while it is open:** an ended row stays in its place and says "Ended" until the menu closes.
- **What:** everything beyond the chat's own sandbox, one row each, in the words of the card, with when it was last
  used. First what this chat got, then what all chats of the project may do.
- **End** ends one, **End All** all of them, both without a question: the agent can only ask again. Ending something the project allows
  ends it for this chat only.
- **For the whole project** is in a row's menu, "Allow in all chats of Website…", with a question, and in Settings → Permissions. It is offered
  for areas, a public host, an agent's tool, an MCP tool and a command of Pi's, not for a port, leaving the sandbox or what runs later.
- **In Full access** the menu starts with End Full access. Dot, title and list are the same as in every mode: with the sandbox on all of it counts
  there too, and without it still some, such as writing to another chat.

### What End does to something that runs

| | At once | What stays |
|---|---|---|
| Port | the command that uses it is stopped, the way in closes | what the program did, and what it started, which may go on |
| Folder, other computer | the command that uses it is stopped, the way in closes | what it already wrote or sent |
| Phone | the same; the gate closes | apps it installed; what it started there may go on |
| A public host | nothing: a launch keeps its hosts (D31). It ends with the next message, and the row says so | what was sent |
| Service | the container stops | its data, until the user deletes it |
| Server | the connection closes | what it started there may go on |
| Let the reviewer decide | commands that run outside are stopped; the next one asks | what they did, and a process that detached itself |

If something can't be stopped, its row stays and says so.

## Chats on another device

- **The device that runs the chat** keeps the permissions, opens the areas and ends them. "This device" on a
  card is that device, by name. A port, folder or phone is always one there.
- **Every device with a screen that may use it (D35)** shows cards and view and can answer, undo and end.
- **Without a connection** the view shows what it last knew and says so. An End pressed meanwhile is
  delivered as soon as the device answers, and shows as waiting until then. A yes is never delivered late.
- **Older versions** show the card with Deny and Once.

![The phone](../images/chat-permissions-phone.png)

The sheet is scrolled down to the permissions here; device and model are above them.

## What happens to each "Always allow"

| Today | Then |
|---|---|
| An agent's tool by name, in Ask ("Always allow in this project" on `Bash`) | **For this chat**, and the card says what it is: "All commands in the project's sandbox", "All edits in the project" |
| An MCP tool | **For this chat:** "This tool, with any input". A changed definition ends it, as today |
| "Always allow this host" (`run_with_hosts`) | **For this chat:** "Commands of this chat can send data to this host without asking" |
| Pi's exact command | **For this chat**, that command only. The project's list stays in Settings |
| "Always in this project" on a server's card | gone from the card; in the view's menu and in Settings |
| Other repositories (D38), sensitive memories, a chat that writes to another (D34) | already count for a chat or a pair of chats; now in the view, with End |

**Stored permissions stay as they are.** None is widened, narrowed or dropped. They show in the view
under "Allowed for all chats of …" and in Settings → Permissions, in the new words.

## Not covered

- An agent that works in a second folder for the whole chat, with its own edit tools. That needs projects with
  several folders; here only commands reach it.
- What a command reads isn't limited by areas. The sandbox keeps keys, passwords, mail and browsers closed and lets it read
  the rest, so every way out (another computer, a phone, a host) can carry that. The cards say so.
- A program behind a port, on a phone or on another computer can do more than Aitvaras sees.
