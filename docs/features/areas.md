# Areas: one yes for a place, not for every command

Decisions: D42, and D48 for the agents' own keys. Related: D13 (keys), D14 (policy), D19 (outside text), D30 (fixed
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
- **It belongs to one device,** and to one chat unless the user says "Always in this
  project". The user can end it at any time.

Servers over SSH are the first area. Others can follow (a connected phone, a folder
outside the project), each with its own rules in this file.

## Servers

### The cards

When an agent needs servers, it asks with `aitvaras_ask_server` for all that the task
needs, up to eight, and the user sees one card:

> **Work on your server "home"?**
> alex@home.example.net
> - **Only look:** runs a short list of commands that only read, also with admin
>   rights. It can see almost everything there, private files included.
> - **Look and change:** can change everything there, also with admin rights.
>   Deleting data, restarting the machine, passwords and a few other things still ask.
> - Nothing on this computer can be changed from there. It ends with this chat, or
>   when you end it.
>
> ☐ Always in this project
>
> Don't allow · Only look · Look and change

For several servers ("Work on these servers?") each has a line of its own with who and
where, and its own answer: Not, Only look, Look and change. What the agent asked for is
selected, never more, and Allow sends the answers.

The core writes all of it from what it looked up. The agent's own reason shows under
it, marked as the agent's words, and then the server's fingerprint. An answer from a
place that shows no choice, such as a notification, is Only look.

A chat that may only look asks again when it needs to change something: the same
card, saying that it may look already. What the chat has already isn't asked for again.

**An agent that asks again and again.** What the user turned down, or more than that, is
refused without a card until they write in the chat again. After three such answers so
is every question for a server. In a chat an agent started nobody's message counts, so
there it stays refused until Aitvaras starts again.

### Always in this project

It covers the project's chats on this device, subchats included, for that server and with
that kind of yes. It is an ordinary grant (D14): Settings → Permissions lists it on
every device, with Remove. It is bound to the server's key, address and user, so a change of
any of them ends it, and a server whose key changed starts with none. A chat that uses
it shows the server like any other. End there takes it from that chat only.

There is none for a command or a script: the same text can do something else on a server
tomorrow, because the files it calls may have changed, and Aitvaras can't check them there.

### Whose server it is

Before the card above, Aitvaras asks the server for its host key. That needs no sign-in, and none
is tried. If the key is known, nothing shows. Otherwise the user gets a card
about that alone, in every mode, Full access included. No reviewer, no grant and no agent
can answer it, and it allows nothing else.

- **A server this device doesn't know:** "Is “home” your server?", with who and where, how
  to compare the fingerprint, and the fingerprint. If the device knows the same key under another
  name, it says so. Don't connect · Yes, it's mine.
- **Another key than before:** a warning, "The identity of “home” has changed", with the
  key before and the key now. It says that this is normal after a reinstall and that someone could
  be in between. **Don't connect** is the primary button. Every yes for that server ends as
  soon as Aitvaras sees the other key, in every chat and project, whatever the user answers.
- **A name that is neither in the SSH settings nor known** may be the agent's invention, and
  even looking it up can tell somebody something. So first: "Contact “new.example.net” for
  the first time?". Then the card above.

A server that this device knows under another name or address is no new server: if it shows
another key there, the card is the warning. Aitvaras can tell by its network address, not when it is
reached through a jump host, and not when `known_hosts` keeps its names unreadable.

**Where a confirmed key goes:** to Aitvaras's own list, as a grant that Settings →
Permissions shows with Remove, for this device only. It is listed under General and outlives the project
it was confirmed in, because it is about the device. Not to `known_hosts`: there it would count for every program
of the user, and Aitvaras would write to a file that it only reads. For an address in Aitvaras's list
that entry counts, for every other the user's `known_hosts` does.

### What runs without a card

| | Ask | Auto | Full access |
|---|---|---|---|
| Looking, in either kind of area | runs | runs | runs |
| Changing, after "Look and change" | a card | the reviewer decides (D33) | runs |
| On the fixed list below | a card | a card | runs, and is logged |

- **The reviewer's question is narrower here.** The user said yes to the server, so it doesn't
  look for their words about each step. It stops what is dangerous or leaves the server: data,
  the machine itself, security, passwords, other places, and what it can't read. What the
  chat's messages forbid it stops, too. What they allow doesn't count, because an agent may have
  written them. Posting and pushing (D38) keep their own, stricter question.
- **Without a reviewer** (Pi, or the reviewer turned off) every change is a card.
- **A subchat** gets its own card for the server, and then works like any other chat.
- **Full access** has no card for the area either, and leaves none behind, so the chat has no
  area to end. Stop ends what runs there; the connection closes after 30 minutes without a command, or
  with Aitvaras. An area the chat had before stays, and its End closes the connection in Full access, too.

### Looking

A command counts as looking only if every program in it is on a short list of
programs that only read, called with options known to only read. Everything else needs
"Look and change", also a harmless command nobody listed, and looking up a name on the
network, which sends the name away. With `sudo` in front of it such a command still
only looks.

This is a list, not a wall: the server runs the commands, and Aitvaras can't check what a
program there really does.

### What always asks

A fixed list, whatever the reviewer says and also after "Look and change":

- deleting data: files, volumes, databases, snapshots. Not temporary files, and not containers,
  images and networks, which can be created again;
- wiping or formatting a disk;
- shutting down or restarting the machine. Not a service or a container;
- changing security settings: users, passwords, permissions of admin rights, SSH,
  firewall, encryption;
- reading passwords and keys, also in an area that may only look: known files and folders,
  a program's variables, and searches for words such as "password". A password in an ordinary
  settings file (a service's unit is one), or found by another word, isn't recognized;
- sending data somewhere, and going on to another machine.

**A command the fixed rules can't read to the end** (text that is decoded or downloaded and
then run, a program whose name is put together while it runs, a script fed into an
interpreter) goes to the reviewer with its whole text. It is a card only if the reviewer
can't read it either, or finds one of the above in it.

A file counts as well when the command names it in parts: after a `cd`, with the folder in an option (`tar -C`),
in a variable, as what `find`, `ls` or another program lists for it, or as a copy into a folder.
A command with too much of that is one the rules can't read. Names that only the server knows,
such as those in a file the command reads, no fixed rule can see: there the reviewer decides. A shell has more ways to hide
a name than a fixed list can know, which is why the reviewer reads every change in Auto as well.

The card says which of these it is, in plain words ("Restarts or shuts down the machine"), with the
command below. Allow once runs that one command. Like D30's rules the list is a
seatbelt: a script that is already on the server can do anything, and only its name is seen.

### How Aitvaras connects

- **With whatever the user's own `ssh` uses:** their settings in `~/.ssh/config`, ordinary key files
  in `~/.ssh`, or a key agent. Aitvaras never reads a key and never asks for a passphrase or
  password (D13). A key with a passphrase has to be unlocked by the user: when the server doesn't
  accept the sign-in, the message says how (`ssh-add` in a terminal; on a Linux server also `IdentityAgent` in the SSH settings, because a service doesn't see a terminal's key agent). Whose key signs in is part of the yes: the user's
  own, or the agents' ("The agents' own keys" below).
- **One connection per area.** Aitvaras opens it when it is first needed and runs every
  command through it, so a key agent that asks for a fingerprint does it once per connection. The
  connection's socket is in a folder no sandbox reaches. It closes with the area, after 30 minutes
  without a command, and when Aitvaras quits. One that a crash left open is ended at the next start.
- **The agent gives a name and a command, nothing else.** The name is a plain host name or one from the
  user's settings, written as it is there: no user, no port, no option. Aitvaras turns off forwarding of
  ports, agent and display, local commands and connection sharing, whatever the settings say.
- **After sleep or on another network** the old connection is dead. `ssh` notices after about
  45 seconds without an answer, and a command that ran meanwhile fails with "The connection to home
  ended". The next command signs in again, so a key agent may ask for a fingerprint once more. If nobody
  answers it within 90 seconds, the agent is told that the key may wait to be unlocked. The yes stays.
- **The host key decides.** The
  yes is bound to the keys known for it then, to its address and to the user there.
  The connection accepts those keys only. If the address or the user changes, or none of those keys is known any more, the
  area ends and the agent hears why. A key that is added later isn't accepted, but ends nothing.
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
connects again. It counts on the device that runs the chat.

- **No other chat gets it,** unless the user said "Always in this project". A subchat, a
  fork and a chat it writes to ask for themselves.
- What a server prints is outside text (D19). It goes to the agent behind the usual note, and
  never ends, widens or answers anything.

### Not covered

- A server whose host key is signed by an authority instead of being known itself.
- Jump hosts work as set in the user's settings; their own keys are checked by `ssh`, not by Aitvaras.
- Copying files. Small text can be written by a command.
- The Aitvaras chat, background jobs and restricted chats without web access don't have the tools.
- `run_outside_sandbox` stays as it is: a card each time.
- A small model's explanation of a command (D30): a command on a server has none yet.

## The agents' own keys

Decision: D48. A server can be worked on with the user's own keys (above) or with keys
that belong to the agents alone. Then the server itself checks each approval, and the
user's own keys aren't used there at all. The user chooses it per server, and everything
else in this file stays as it is.

**Two kinds of key:**

- **The login key** signs in. Each device that runs chats has one, and it never leaves that
  device: on the Mac it is in the Secure Enclave, on a Linux server it exists only in
  Aitvaras's memory and is a new one after each start. Alone it opens nothing.
- **The approval key** says yes. Each Mac and each phone has one in its secure hardware, where
  nobody can read it out. A server has none: it may ask, never approve.

A yes is an **OpenSSH certificate**: the approval key signs that this login key may sign in
on this one server until a certain time. The server checks it with what OpenSSH brings,
version 7.6 or later. Aitvaras adds no program there and has no cryptography of its own. The
device that runs the chat needs OpenSSH 8.9 or later, because Aitvaras hands over the login key only
when `ssh` says which server it talks to.

### The check

- **On the phone:** fingerprint or another strong biometric, never the PIN. A newly added
  fingerprint ends the phone's approval key.
- **On the Mac:** Touch ID, or the login password.
- **Each certificate needs a new one.** Nothing is remembered between two, in no mode: Full access, the
  reviewer, "Always in this project" and an agent can't replace it.

**The device that signs decides what it signs.** It gets only which server, which login key,
how long and, for a single command, its text. It looks up the server in its own list,
writes the card and the certificate from that, and signs nothing it
didn't show. The agent's reason is never part of it. If it doesn't have that server in its list, it
doesn't sign.

### How long

- **One approval is for one chat and one server.** 8 hours unless the user set another time for the server;
  the choices are 1 hour, 8 hours, 1 day, 7 days and "Until I turn it off", which asks
  again every 7 days. No certificate is longer than that.
- **Only this command:** on a card for a single command. The certificate holds the exact
  command, the server runs nothing else with it, and it ends after 5 minutes. Aitvaras uses it once and closes the
  connection after it. What the command calls on the server can still be anything.
- **The connection ends with the certificate.** The server wouldn't close it, so Aitvaras does.
- **It starts 5 minutes early,** for clocks that differ.
- **"Always in this project"** remembers what the chat may do there. Each new certificate still needs
  the check.

### The cards

When the chat needs the user's yes to the server and a certificate, it is one card: the
card for the server with one more well, "Agents' key: for 8 hours, in this chat". The
answer asks for the fingerprint. When only the certificate is missing, because it ended or the
project always allows the server, the card is about that alone:

> **Use the agents' key for "home"?**
> alex@home.example.net
> - For 8 hours, in this chat, on Work Mac.
>
> Don't allow · Only this command · Allow for 8 hours

Several servers on one card need one check each, one after the other. A notification can't answer such a card; it opens the app.
A device without an approval key shows the card and says on which devices it can be answered.

### While a key is in use

The chat shows a button of normal size with a key and the server's name ("home"). It opens
what the chat may do there, until when, who approved it on which device, and **End now**. End
now ends the area, deletes the certificate and closes the connection. Each certificate is in
the activity log: when, which chat and server, how long, approved on which device; so is its
end. A notification for each use of a key is off and can be turned on per server.

### Setting it up on a server

By hand in this version, in Settings → Agent keys:

1. **Turn on the approval key** on a Mac or a phone. When another device has one already, that one
   has to confirm the new one, with its own check. So does a phone that made a new key
   after a new fingerprint. With only one approval device, a line says that losing it means setting up every server again.
2. **Add a server:** one this device knows. Aitvaras shows a text to copy, one line for each approval
   device, for `~/.ssh/authorized_keys` of that user there. Each line lets in
   only certificates for this server and allows no forwarding and no terminal.
3. **Test** signs in with it once. Only after that do the agents use their key there.

Then the server has a switch, **Agents use their own key**. Turning it on or off ends
every yes for that server, because whose key signs in is part of it. **When the server doesn't accept
the agents' key, Aitvaras says so and never falls back to the user's own.** The same holds
when the server shows another host key than the one it was set up with: it has to be set up again.

Only Macs and phones say who approves and which servers there are, each signed by the device. An entry
is changed only by the device that made it, and two servers never have the same name.

### When a device is lost

Removing a device ends at once, on every other device, what it approved: certificates are deleted
and connections closed. Its approval key no longer counts in Aitvaras. Two things remain until its lines are
gone from the servers, and Aitvaras says so with the lines to remove:

- A phone's approval key still counts there, but works only with the user's fingerprint.
- A removed Mac or Linux server can still use the certificates it has until they end.

### Attacks

Written before the code; each is a regression test.

| # | Attack | What stops it |
|---|---|---|
| 1 | An agent, a grant, the reviewer, Full access or a notification answers for the user | no certificate without the approval key, and that needs the check |
| 2 | The device that asks names one server and means another | the signer finds the server by its identity in its own list and shows that name and address |
| 3 | The agent's text gets onto the card or into the certificate | the signer takes no free text but the command, which it shows whole |
| 4 | A command hides something (control characters, long gaps) | refused before it is shown, as everywhere |
| 5 | Longer than 7 days, a start far ahead, further rights, an unknown option | the signer builds the certificate itself; the asking device refuses one that isn't what it asked for |
| 6 | A certificate of one server, chat, login key or command is used for another | the name in the certificate, the login key, and Aitvaras's own record per chat |
| 7 | An answer is sent twice, or to an old card | each request has a random number and counts once |
| 8 | A paired Linux server makes itself an approval device | only devices the user accepted as ones with a screen count, and another approval device confirms |
| 9 | A synced entry changes an approval key or the address behind a name | entries are signed by the device that made them; a server's identity is made from its user and host keys |
| 10 | A removed or never paired device sends a certificate | its key doesn't count, here at once |
| 11 | Another program uses the login key through the agent's socket | it answers only the `ssh` that Aitvaras started, for that server's host key, once |
| 12 | Another program reads the login key | Secure Enclave on the Mac; on Linux memory that other programs of the user can't open |
| 13 | The server refuses, so that Aitvaras falls back to the user's key | the user's keys, key agent and settings aren't there for this `ssh` |
| 14 | The certificate ended but the connection is open | Aitvaras closes it at that time, also after sleep |
| 15 | "Only this command" runs twice, or another text | the server runs only the signed text; Aitvaras uses it once |
| 16 | A new fingerprint on a stolen phone | the key ends |
| 17 | Private keys in logs, the database, sync or a traffic capture, or certificates in logs, sync or a capture | keys never leave their device; certificates only go over the encrypted connection between paired devices, and the device that uses one keeps it in its own database, where it is worth nothing without the login key |

**Not stopped:** somebody who controls the Mac's user account completely can change Aitvaras itself and
what it shows. A phone as the approval device is the stronger choice. Before other people rely on
this, somebody from outside checks it.

### Not yet

- Setting up a server automatically, a limited account there, servers without certificates, and
  removing a lost device's lines from the servers.
- A server behind a jump host: the user's own keys only.
- The same check for turning on Full access and for the list that always asks.
