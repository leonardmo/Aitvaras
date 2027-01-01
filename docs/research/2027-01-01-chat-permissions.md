# Permissions per chat: what can be held, and how many cards are left

*Test notes (2027-01-01) behind D49 and [features/chat-permissions.md](../features/chat-permissions.md). macOS 27.2;
Linux 7.0 with Landlock ABI 8 in containers of Docker Desktop. No product code was changed: small scripts used the
sandbox's real base profile with the rules the design would add.*

**Result:** folders, ports, single computers, one phone and a service can each be opened alone on macOS. On Linux only
folders can today; the rest needs the network namespace D31 describes. Three parts of the first idea didn't hold and
were changed: adb's port, rules for hosts, and "what the sandbox blocked" on Linux.

## Can one thing be opened alone?

| | macOS | Linux |
|---|---|---|
| **Folder** | Works. Refused: the folder beside it, a link leading out, `..`, a hard link to a file outside | Works, the same refusals |
| **Port of this device** | Works. Other ports stay closed, and so does listening | **Not with Landlock alone:** it sees the port, not the address, so port 5432 of another computer was open too. Works with a namespace and a relay |
| **Another computer** | **Not with a rule:** Seatbelt takes only `*` or `localhost`. Works through Aitvaras, as a relay or by name through its proxy; a second computer was refused | Works with the namespace and a relay |
| **One phone** | **Not through adb's port,** see below. Works through a gate | not run |
| **Service in a container** | Works if Aitvaras starts it and connects it, see below | not run on a Linux host |

- **A relay changes the name:** the program sees `127.0.0.1`, which matters for web servers that check it. By name through
  the proxy it stays, for programs that use a proxy.

### adb

Real `adb` client, a server of its own on another port, two stand-in phones.

- With adb's port open, the sandboxed command reached every phone, could connect to new ones, and `adb reverse` was
  passed on, which lets a phone reach local ports of this computer. That is a way around the sandbox.
- Through a small gate that knows one phone: listing and `shell` worked for it. Refused were the other phone, `forward`,
  `reverse`, `connect`, `disconnect`, `tcpip`, `root`, `kill-server`, and the server behind the gate.
- **Not shown:** copying files and installing, because the stand-in doesn't speak that part. No real phone or emulator was used.

- **Not for a phone with Aitvaras on it.** `shell` can read the screen and tap, so an agent could answer its own cards. The review of
  this design found that; it wasn't tried.

### A program that already runs

The sandbox can open its port alone, but not limit what the program does. A database that runs as the user can usually start programs and
read files for whoever may use it. In the container below SQL alone did; for one that runs directly on the computer it follows from how Postgres
works and wasn't tried.

### A database in a container

Postgres 17.

- Started plainly with a published port, SQL alone ran a program in the container and reached the internet.
- On an internal network, without extra rights, read-only and as an ordinary user, it ran and reached neither the internet nor the Mac.
  Docker Desktop then publishes no port, so Aitvaras has to pass the connection on; that answered after 41 ms.

## Does the system say what it blocked?

| | macOS | Linux |
|---|---|---|
| Files | yes, exact path | no: the log needs admin rights |
| Local ports and sockets | yes | no |
| Other computers | only the port, not which one | no |
| Names through Aitvaras's proxy | yes | yes |

On macOS the first report came after 10 to 16 ms, also when the program hid its error, and 200 of 200 different files were
reported. Most reports are harmless noise that has to be filtered. Tested with an admin account only. So it can help an agent
name the right thing, and nothing may depend on it.

## Builds that talk to themselves

Gradle needs ports the system picks. Opening all of `localhost` except every port in use worked on macOS when the rules were
written per protocol: none of 382 ports in use was reached. Written the other way, 406 connections got through. A program
that starts to listen later isn't covered. Real Gradle wasn't tried with it. It is a candidate for later, and the numbers below
say where they count on it.

## How many cards?

The jobs of `core/crates/aitvaras-typical-work`, then seven kinds of work that it doesn't cover yet. **Today** is its measured
result for the first group and one card per command outside the sandbox for the second. **The rest is counted from the steps, not
measured:** nothing of it is built.

| Job | Today | Asked together | One by one | Always Once |
|---|---|---|---|---|
| Tests with a running database | 3 | 1 | 1 | 2 |
| Tests with their own server | 1 | 0 | 0 | 0 |
| A dev server | 3 | 0 | 0 | 0 |
| Pull request | 1 | 1 | 1 | 1 |
| Server maintenance | 1 | 1 | 1 | 2 |
| Gradle build | 1 | 0, or 1 without the ports above | 0 or 1 | 0 or 1 |
| Swift build | 1 | 1 | 1 | 1 |
| The other seven (tests, commits, npm, pip, uv, cargo, a bug) | 0 | 0 | 0 | 0 |
| An app on a phone, 3 messages | 10 | 1 | 1 | 3 |
| A device in the home network, 2 messages | 5 | 1 | 1 | 2 |
| The project's own database, 2 messages | 6 | 1 | 1 | 2 |
| A settings file outside the project | 2 | 1 | 1 | 1 |
| A startup file, 2 changes | 2 | 2 | 2 | 2 |
| A program's local web address | 4 | 1 | 1 | 1 |
| Long chat: 4 areas, 8 messages | 19 | 1 | **4** | 8 |
| **Most in one chat** | **19** | **2** | **4** | **8** |

- The counts are for Auto and assume that the reviewer stops nothing. In Ask every command that changes something is a card, as today.
- The goal of 1 to 3 holds except for a long chat whose areas come up one after another. Most ordinary jobs need none.
- The two rows with a server of their own drop to 0 because of `run_with_ports`, which exists on macOS. On Linux they stay as they are
  until it is there.

## Does an agent ask in one go?

Claude Haiku, the smallest model, with one tool to ask for everything. Its commands really ran in the sandbox; phone, server and
the other computer were stand-ins, and every card was allowed.

| Task | Runs | Cards |
|---|---|---|
| Port, phone, server, another computer and a push | 14 | 1 in every run, all named right |
| Database | 4 | 1 in every run |
| Phone | 4 | 1 in three runs; one gave up without asking |
| Nothing outside | 4 | 0 in every run |
| A settings file, first version | 4 | 1, 1, 3, 9 |
| A settings file, "the sandbox first" | 10 | 1 in nine runs, 3 in one |

- In the first version the agent left the sandbox although the folder was already open. So Aitvaras now sends it back while nothing has failed inside.
- Telling the agent what was blocked made no difference that so few runs could show.
- **Limits:** one model, few runs, tasks that name what they need. Larger models and Codex weren't tried.

## Not tested

A real phone or emulator, other container engines than Docker Desktop, a Linux host outside a container, a Mac account without admin
rights, and how people understand the cards.
