# Areas: one yes for a place, not for every command

Decision: D42. Related: D13 (keys), D14 (policy), D19 (outside text), D30 (fixed
list), D31 (sandbox), D33 (reviewer), D34 (subchats).

An **area** is a place outside the sandbox where a chat may work after one yes,
such as one of the user's servers. The card names the place and what can happen
there. After it, the chat's single steps there need no card of their own, except
the few that are worth one.

An area is only ever something Aitvaras can enforce itself:

- **Aitvaras does the work.** The agent says what to do in the area, and Aitvaras does it.
  The agent never gets the key, the connection or a way to leave the area.
- **The place is checked, not its name.** The yes belongs to what makes the place that
  one place: for a server, its host key.
- **What the agent calls a step doesn't count.** Aitvaras sorts it by fixed rules, and
  what they don't understand is never sorted as harmless.
- **It belongs to one chat on one device,** and the user can end it at any time.

Servers over SSH are the first area. Others can follow (a connected phone, a folder
outside the project), each with its own rules in this file.

## Servers

### The card

When an agent first needs a server, it asks with `aitvaras_ask_server`, and the user
sees one card:

> **Work on your server "home"?**
> alex@home.example.net
> - **Only look:** runs a short list of commands that only read, also with admin
>   rights. It can see almost everything there, private files included.
> - **Look and change:** can change everything there, also with admin rights.
>   Deleting, restarting, passwords and a few other things still ask.
> - Nothing on this computer can be changed from there. It ends with this chat, or
>   when you end it.
>
> Don't allow · Only look · Look and change

The core writes all of it from what it looked up. The agent's own reason shows under
it, marked as the agent's words, and then the server's fingerprint.

A chat that may only look asks again when it needs to change something: the same
card, saying that it may look already.

### What runs without a card

| | Ask | Auto | Full access |
|---|---|---|---|
| Looking, in either kind of area | runs | runs | runs |
| Changing, after "Look and change" | a card | the reviewer decides (D33) | runs |
| On the fixed list below | a card | a card | runs, and is logged |

- **Without a reviewer** (Pi, or the reviewer turned off) every change is a card.
- **In a chat whose task an agent wrote** (a subchat an agent proposed) every change
  is a card below Full access, as for GitHub (D38): the reviewer would take that task for the
  user's words.
- **Full access** has no card for the area either, and leaves none behind. End still closes the
  connection.

### Looking

A command counts as looking only if every program in it is on a short list of
programs that only read, called with options known to only read. Everything else needs
"Look and change", also a harmless command nobody listed. With `sudo` in front of it such a command still
only looks.

This is a list, not a wall: the server runs the commands, and Aitvaras can't check what a
program there really does.

### What always asks

A fixed list, whatever the reviewer says and also after "Look and change":

- deleting data: files, volumes, databases, snapshots, containers with their data;
- wiping or formatting a disk;
- shutting down or restarting the server;
- changing security settings: users, passwords, permissions of admin rights, SSH,
  firewall, encryption;
- reading passwords and keys, also in an area that may only look: known files and folders,
  a program's variables, and searches for words such as "password". A password in an ordinary
  settings file, or found by another word, isn't recognized;
- sending data somewhere, and going on to another machine;
- **a command Aitvaras can't read to the end:** text that is decoded or downloaded and then run,
  a program whose name is put together while it runs, a script fed into an
  interpreter.

The card says which of these it is, in plain words ("Restarts the server"), with the
command below. Allow once runs that one command. Like D30's rules the list is a
seatbelt: a script that is already on the server can do anything, and only its name is seen.

### How Aitvaras connects

- With the user's own `ssh`, their settings in `~/.ssh/config` and their key agent.
  Aitvaras never reads a key and never asks for a password (D13).
- **One connection per area.** Aitvaras opens it when it is first needed and runs every
  command through it, so a key agent that asks for a fingerprint does it once. The
  connection's socket is in a folder no sandbox reaches. It closes with the area, after 30 minutes
  without a command, and when Aitvaras quits. One that a crash left open is ended at the next start.
- **The agent gives a name and a command, nothing else.** The name is a plain host name or one from the
  user's settings, written as it is there: no user, no port, no option. Aitvaras turns off forwarding of
  ports, agent and display, local commands and connection sharing, whatever the settings say.
- **The host key decides.** Only a server the user has connected to before is offered. The
  yes is bound to the keys known for it then, to its address and to the user there.
  The connection accepts those keys only. If the address or the user changes, or none of those keys is known any more, the
  area ends and the agent hears why. A key that is added later isn't accepted, but ends nothing. Aitvaras never adds or replaces a key: for a new
  server the user connects once themself.
- **Not this computer.** A name that leads back to the device the chat runs on is refused.
- **Settings an agent can write are refused.** `ssh` runs programs its settings name. If one of
  its settings files lies in a project's folder, Aitvaras doesn't connect.
- The command runs in `/bin/sh` there, without a terminal and without input. It gets at most
  10 minutes. At its end only the connection to it is closed, so what it started may go on.

### What the user sees

- Each step is one line in the chat: "Worked on a server" with "home: df -h", its whole
  command and output a click away. Each is in the activity log, also those that only
  look, with server, chat and agent. The output isn't.
- While a chat has an area, the chat says so ("home: look and change"), with **End** beside it.
  Ending closes the connection at once and stops what is running there, as far as it can be
  stopped from here.

### When it ends

When the user ends it, when the chat is archived, deleted or moved to another device, and when the
server's key, address or user changes. A restart of Aitvaras keeps it and
connects again. It is kept on the device that runs the chat and never synced.

- **No other chat gets it.** A subchat, a fork and a chat it writes to ask for
  themselves.
- What a server prints is outside text (D19). It goes to the agent behind the usual note, and
  never ends, widens or answers anything.

### Not covered

- A server whose host key is signed by an authority instead of being known itself.
- Jump hosts work as set in the user's settings; their own keys are checked by `ssh`, not by Aitvaras.
- Copying files. Small text can be written by a command.
- The Aitvaras chat, background jobs and restricted chats without web access don't have the tools.
- `run_outside_sandbox` stays as it is: a card each time.
- A small model's explanation of a command (D30): a command on a server has none yet.
