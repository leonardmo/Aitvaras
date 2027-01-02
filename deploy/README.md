# Running aitvarasd

`aitvarasd` is the headless Aitvaras peer for Linux (amd64, arm64): the
core without a UI, run as a systemd user service (D5). Pick one install.
Run it as its own Linux user if you can; that limits what its agents can
reach. Several people on one host means one Linux user (or container) each.

## Release archive (updates itself)

As the user it should run as, not root:

```sh
mkdir aitvarasd && tar xzf aitvarasd-<version>-linux-<arch>.tar.gz -C aitvarasd
./aitvarasd/install.sh
aitvarasd pair
```

`install.sh` puts the binary and the sandbox helper agents run in
(`aitvaras-sandbox`) in `~/.local/lib/aitvarasd/bin/`, links the binary
from `~/.local/bin/`, puts Pi, which runs local models, in
`~/.local/lib/aitvarasd/lib/aitvarasd/`, installs the user unit and starts it. To keep it
running while you're logged out: `sudo loginctl enable-linger <user>`.

**`sudo` in commands you run from a chat (D43).** The unit file of 0.3.1 and earlier
stops it ("no new privileges"). The `.deb` brings its new unit file along; for an
archive, run `install.sh` from a newer one. After the `.deb`, load it:
`systemctl --user daemon-reload && systemctl --user restart aitvarasd`.
What agents and MCP servers start can't use `sudo` itself. That is no wall against an
agent with Full access, which can do what your user can.

`aitvarasd probe` checks the agent CLIs, Pi and that the sandbox works here.

Updates: the Devices page offers them. Updating is a `confirmable` call,
so it waits for you to approve its card. The binary then downloads the
release from GitHub, checks its Ed25519 signature and checksum, replaces
itself and the sandbox helper (both must report the signed version),
puts in the release's Pi and
restarts through systemd (D32). A failed check installs nothing.

## Ubuntu: the sandbox's AppArmor profile

Agents run in Aitvaras's sandbox, whose helper needs a user namespace to
keep git hooks and settings read-only (D31). Ubuntu 23.10 and later allow
that only to programs with an AppArmor profile
(`apparmor/aitvaras-sandbox`). Without it, every agent launch is refused,
and `aitvarasd probe` says so.

The sandbox also needs a `/proc` of its own, so that agents don't see what
your other programs were started with. Inside a system container (LXC) the
kernel refuses it unless the container allows nesting; then no agent starts,
and the message names `/proc`.

- **.deb:** installs the profile and loads it.
- **Archive:** installing needs root, so `install.sh` writes the profile
  for its own path and prints the two `sudo` commands to install it. The
  profile lets the helper in your home folder create user namespaces, and
  that folder is yours to write: anything running as this user could put
  another program there and use them too. Where that matters, use the
  .deb, whose helper only root can replace.

## .deb

```sh
sudo apt install ./aitvarasd_<version>_<arch>.deb
systemctl --user enable --now aitvarasd   # as the user it runs as
aitvarasd pair
```

The package manager owns this install, so aitvarasd only shows "update
available" with the command to run.

## Container image (optional)

```sh
docker run -d --name aitvarasd --restart unless-stopped --network host \
  -v aitvarasd:/var/lib/aitvarasd ghcr.io/leonardmo/aitvarasd:<version>
docker exec aitvarasd aitvarasd pair
```

The image pins the versions of the agent CLIs (`deploy/docker/Dockerfile`).
It updates by pulling a newer tag; aitvarasd shows the command.

Agents run in the sandbox's container mode (D31) with Docker's default
confinement, so no extra `docker run` options are needed. Files, network
and syscalls are restricted as in the other installs, but git hooks and
the CLIs' settings in projects aren't kept read-only: the container is the
outer wall for files. With `--network host` it is no wall for the network:
like a native install, the server shares the host's network, its
loopback services included, and the sandbox's network rules are what
limits an agent there (a Full access chat has none). Don't loosen Docker's confinement (`seccomp=unconfined`,
`apparmor=unconfined`) for it. `docker exec aitvarasd aitvarasd probe`
checks the CLIs and the sandbox.

Claude Code and Codex run with Aitvaras's own folders,
`~/.aitvaras/claude` and `~/.aitvaras/codex`, not `~/.claude` and
`~/.codex`, so sign them in with `aitvarasd login claude` and
`aitvarasd login codex` (`docker exec -it aitvarasd aitvarasd login claude`,
or from a paired app), not with `claude` or
`codex` directly. `aitvarasd accounts` lists the accounts. In the image each
agent has only its first account for now: another one
(`aitvarasd login codex --add Work`) can't be added, nor an agent that was
removed, because the service can't prepare its folder (#452).

What the CLIs load in the volume (in `.aitvaras/claude`:
`settings.json`, `settings.local.json`, `remote-settings.json`,
`CLAUDE.md`, `commands/`,
`loop.md`, `daemon.json`, `agents/`, `skills/`, `plugins/`, `rules/`, `workflows/`,
`output-styles/`, `hooks/`; in `.aitvaras/codex`: `config.toml`,
`hooks.json`, `hooks/`, `environments.toml`, `.env`, `AGENTS.md`,
`AGENTS.override.md`, `prompts/`, `rules/`, `skills/`, `agents/`,
`plugins/`, `.tmp/`) belongs to root, in root-owned folders with the sticky bit, so no agent
can change them; a new volume gets them from the image. Agents won't run
otherwise, and probe names the file. To change a setting, edit it as
root (`docker exec -u root aitvarasd ...`). **After updating from an image
that locked fewer of them** (an existing volume keeps its own contents),
agents won't run until you prepare the rest as root. First list what is
there, because an agent could have written it while it wasn't locked:

```sh
docker exec -u root aitvarasd sh -c 'cd /var/lib/aitvarasd/.aitvaras && find claude/skills claude/plugins claude/rules claude/workflows claude/output-styles claude/hooks claude/loop.md claude/remote-settings.json claude/daemon.json codex/skills codex/agents codex/plugins codex/hooks codex/hooks.json codex/environments.toml codex/.env codex/AGENTS.override.md ! -type d 2>/dev/null'
```

Delete what you don't know, then prepare them. This keeps the rest,
creates what is missing, empties `codex/.tmp` (Codex's downloads) and stops
at a path that is a link, which must be deleted first:

```sh
docker exec -u root aitvarasd sh -c 'set -e; cd /var/lib/aitvarasd/.aitvaras; dirs="claude/skills claude/plugins claude/rules claude/workflows claude/output-styles claude/hooks codex/skills codex/agents codex/plugins codex/hooks codex/.tmp"; files="claude/loop.md claude/remote-settings.json claude/daemon.json codex/hooks.json codex/environments.toml codex/.env codex/AGENTS.override.md"; for p in $dirs $files; do if [ -L "$p" ]; then echo "$p is a link; delete it first"; exit 1; fi; done; rm -rf codex/.tmp; for d in $dirs; do install -d -o root -g root -m 0755 "$d"; chown -R root:root "$d"; chmod -R go-w "$d"; done; for f in claude/remote-settings.json claude/daemon.json codex/hooks.json; do [ -e "$f" ] || echo "{}" > "$f"; done; for f in $files; do touch "$f"; chown root:root "$f"; chmod 0644 "$f"; done'
```

Everything inside them must be root's too (a CLI may have created
`skills/synced`, `skills/.system` or a plugin marketplace as the
server's user); probe checks it. The CLIs then don't sync or install
skills or plugins there; to add a plugin, install it as root. Probe
refuses a locked folder that holds a symlink or more than 10,000
entries, so a plugin that ships symlinks can't be used in the image. For a bind-mounted home or an
account profile's home, prepare the same as the Dockerfile does; probe
checks only the default homes. A project can't be the home folder itself
in the image, because an agent there could swap a CLI's whole folder.

## Configuration

Only four settings, as flags or environment variables. Everything else
comes from the paired apps.

| Flag | Environment | Default |
|---|---|---|
| `--state-dir` | `AITVARASD_STATE_DIR` | `$XDG_STATE_HOME/aitvarasd` or `~/.local/state/aitvarasd` |
| `--port` | `AITVARASD_PORT` | random on first start, then kept |
| `--listen` | `AITVARASD_LISTEN` | all networks; give one address (your VPN's) to be reachable only there. Outgoing connections use it too, so devices are reached only over that network (and its IP version) |
| `--log-level` | `AITVARASD_LOG_LEVEL` | `info` |

The port is one UDP port. Reach it over your LAN or a VPN; it isn't meant
to be public (D9). The server tells your other devices where it listens,
so they also reach it directly when they paired through another device.
Run the container with `--network host` (it listens on UDP 7443): on a
bridge network it only knows the container's own address, which its
pairing links carry, so no other machine can pair with it.

## Commands

| Command | What it does |
|---|---|
| `aitvarasd run` | The service (what the unit runs). |
| `aitvarasd pair` | Opens a ten-minute, single-use pairing window and prints its QR code and link. The service log shows them too. If you already have a device with a screen, approve the new one there. |
| `aitvarasd pair --new-key` | The same, but always gives this server a new key first. Use it when the server was removed on another device and doesn't know: a removed key can't be paired again. The server then needs your OK like a new device. |
| `aitvarasd status` | Device id, port, paired devices, devices waiting for your OK, setup and update state. |
| `aitvarasd unpair <device id>` | Removes a paired or waiting device and cuts its connection. |
| `aitvarasd files` | Lists the files your devices sent here, with their paths, and those that wait here for another device. `--delete <id>` deletes one. |
| `aitvarasd allow <device id>` | Lets a paired device use this server: run chats here and change its settings (**May use this device** in the app). `status` shows the id. |
| `aitvarasd stop-waiting` | While the server waits for your OK after pairing: stops waiting and forgets the devices it paired with, on the server only. Your other devices aren't told. Pair again to join. |
| `aitvarasd accounts` | Lists the agents set up here, their accounts and whether they're signed in. |
| `aitvarasd login <claude\|codex>` | Signs the agent in from this terminal, and sets it up if it isn't yet. `--account <name>` signs in one of several accounts, `--add <name>` adds another one. |
| `aitvarasd login gh` | Signs the GitHub CLI in. It has no accounts here. |
| `aitvarasd probe` | Checks for `claude`, `codex` and `gh`, with the official install command for each missing one. |
| `aitvarasd version` | Prints the version. |

All but `run`, `login gh`, `probe` and `version` talk to the running service
through `control.sock` in the state directory, which only its own user can
open.

## State and logs

The state directory (0700) holds the device key (0600 file), the database,
its backups (one before each migration, the last 3 kept, restored if a
migration fails), the paired devices and the port. Logs go to the journal
(`journalctl --user -u aitvarasd`, or `docker logs`). They name devices,
versions and outcomes, never chat content.
