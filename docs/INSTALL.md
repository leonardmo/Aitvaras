# Installing Aitvaras (M1: Mac + server)

The first complete build is the new Mac app ("Aitvaras Next") and
`aitvarasd` on an always-on Linux server. It installs next to the frozen
Swift app ("Aitvaras") and shares nothing with it: its own bundle id
(`app.aitvaras.next`), its own data in
`~/Library/Application Support/Aitvaras Next`, its own device key.

Until the first release is published, both parts are built from source.
Once releases exist, download them instead and skip the builds; updates
then come through the Update button ("Updates" below).

## What you need

- **Mac:** Apple Silicon, macOS 27, Xcode 27, Homebrew with `xcodegen`,
  and Rust 1.92 or newer (`rustup`). The agent CLIs you want to use:
  Claude Code (`claude`), Codex (`codex`), and `gh` for pull requests.
- **Server:** Linux on amd64 or arm64, reachable from the Mac over your
  LAN or a VPN (one UDP port, never public), and either Docker or a user
  with a systemd session. Ubuntu 23.10 and later need the sandbox's
  AppArmor profile (below).

## 1. The Mac app

```sh
git clone https://github.com/leonardmo/Aitvaras.git
cd Aitvaras
make release-mac
ditto "apps/macos/.build-release/Build/Products/Release/Aitvaras Next.app" "/Applications/Aitvaras Next.app"
open "/Applications/Aitvaras Next.app"
```

`make release-mac` signs with your Developer ID Application certificate
if one is in the Keychain, else ad hoc. An ad-hoc build is a new app to
macOS after every rebuild, so it may ask again for its Keychain item and
for permissions such as notifications.

**First start.** The Mac is your first device and starts your group of
devices; there is nothing to set up. Close the old Swift app or keep it
running: the two don't touch each other.

## 2. The server

Pick one. The native install is the stronger sandbox (agents get a user
namespace that keeps git hooks and the CLIs' settings read-only) and will
update itself once releases exist; the container is simpler if the
server already runs Docker.

### Native (systemd user service)

On the server, as the user `aitvarasd` should run as (ideally a
dedicated one), not root. It needs `git`, a C compiler (`gcc`), Rust
1.92 or newer (`rustup`) and `dpkg-deb`, which Debian and Ubuntu have:

```sh
git clone https://github.com/leonardmo/Aitvaras.git
cd Aitvaras/core
cargo build --release --locked -p aitvarasd -p aitvaras-sandbox
cd ..
scripts/build-server-release.sh 0.1.0 core/target/release/aitvarasd
mkdir ~/aitvarasd-install
tar xzf dist/aitvarasd-0.1.0-linux-$(uname -m).tar.gz -C ~/aitvarasd-install
~/aitvarasd-install/install.sh
```

`install.sh` installs into `~/.local/lib/aitvarasd`, links
`~/.local/bin/aitvarasd`, and starts the `aitvarasd` user unit. It prints
what's left for this system:

- on Ubuntu 23.10+, two `sudo` commands that install the sandbox's
  AppArmor profile;
- `sudo loginctl enable-linger <user>`, so it keeps running while you're
  logged out.

Then install the agent CLIs for that user (`aitvarasd probe` prints the
official install command for each missing one) and check:

```sh
aitvarasd probe
```

Logs: `journalctl --user -u aitvarasd`.

### Docker

```sh
git clone https://github.com/leonardmo/Aitvaras.git
cd Aitvaras
docker run --rm -v "$PWD":/src -v aitvarasd-cargo:/usr/local/cargo/registry \
  -w /src/core rust:1-trixie \
  cargo build --release --locked -p aitvarasd -p aitvaras-sandbox
mkdir -p dist/image
cp core/target/release/aitvarasd core/target/release/aitvaras-sandbox dist/image/
docker build -t aitvarasd:local -f deploy/docker/Dockerfile dist/image
docker run -d --name aitvarasd --restart unless-stopped --network host \
  -v aitvarasd:/var/lib/aitvarasd aitvarasd:local
docker exec aitvarasd aitvarasd probe
```

The image brings its own pinned Claude Code, Codex and `gh`, and listens
on UDP port 7443. Use `--network host`: the pairing link carries the
addresses the server sees, and on Docker's bridge network that is only
the container's own, which no other machine reaches. Logs:
`docker logs aitvarasd`. More on the container's sandbox and settings in
[deploy/README.md](../deploy/README.md).

All server settings, commands, state and backups are in
[deploy/README.md](../deploy/README.md). For the Docker install, prefix
every `aitvarasd` command below with `docker exec aitvarasd`.

## 3. Pair the Mac and the server

1. On the server: `aitvarasd pair` (on first start the log shows one
   too). It prints a link and a QR code, valid for ten minutes and one
   use.
2. In the Mac app: Devices, "Pair a device or server", paste the link,
   Pair…. macOS asks for Touch ID or your password.

The Mac is the only device with a screen and ran the pairing itself, so
no further OK is needed. Devices you add later wait for your OK on a
device with a screen; `aitvarasd status` lists what waits.

`aitvarasd status` then lists the Mac as paired, and the Devices page
shows the server online. If the Mac can't reach it, check that the UDP
port (`aitvarasd status`) is open between them; `--listen <address>`
binds the server to one network, such as your VPN's.

## 4. Sign in the agent CLIs

Aitvaras uses your own subscriptions through the official CLIs and never
sees their tokens (D13). It gives each CLI its own folder
(`~/.aitvaras/claude`, `~/.aitvaras/codex`), not your personal `~/.claude`
or `~/.codex`, so each CLI signs in once more for Aitvaras, on every
device:

- **Mac:** Devices, this Mac, Sign In next to Claude Code and Codex. The
  CLI's own browser sign-in opens.
- **Server:** the same from the Mac (Devices, the server, Sign In): the
  server makes an approval card, you approve it, and its sign-in link
  opens on the Mac. Or, in a terminal on the server,
  `aitvarasd login claude` and `aitvarasd login codex`.

Don't sign the server in by running `claude` or `codex` directly: they
would use the wrong folder.

## 5. Check it works

- Devices lists the server online, with its agent CLIs and whether
  they're signed in.
- Make a project, give it a folder on the server (its default is
  `~/Aitvaras/Projects/<name>` there), and start a Claude Code chat and a
  Codex chat in it. They run on the server and keep running while the Mac
  sleeps; the Mac shows them as they go.
- A chat started on the Mac can move to the server from its device menu
  ("Move to …").

## Updates

- **Until releases are published:** rebuild. On the Mac, `git pull`,
  `make release-mac` and copy the app again (quit it first). On the
  server, `git pull`, build again and run `install.sh` again (native), or
  rebuild the image and recreate the container (Docker; the volume keeps
  your data and sign-ins). A local build has no update key, so its Update
  button says it can't update itself.
- **Once releases are published:** install the release's Mac app and
  server archive (or image) once. From then on the Devices page offers
  updates for every device: the Mac through its Update button, the native
  server by itself after you approve its card, the `.deb` and the image
  with the command it shows. Every update is checked against the
  project's signature before anything is replaced (D32).

Both apps back up their database before every migration (the last three
are kept) and restore it if a migration fails.
