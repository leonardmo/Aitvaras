# Installing Aitvaras (M1: Mac + server)

The first complete build is the new Mac app ("Aitvaras") and
`aitvarasd` on an always-on Linux server. It shares nothing with the
frozen Swift app: its own bundle id (`app.aitvaras.next`), its own data in
`~/Library/Application Support/Aitvaras Next`, its own device key. Both
are called `Aitvaras.app`, so only one of them can be in `/Applications`:
neither installer replaces the other app, it stops and asks you to move
it away first (rename it, or keep it in another folder).

The Mac app is always a signed Release build: either a published release,
or one you build yourself and sign with your own self-signed certificate,
the same one the releases use. The server is built from source until its
releases are published. Nothing is imported from the old app; the new one
starts empty.

## What you need

- **Mac:** Apple Silicon, macOS 27. To build it yourself also Xcode 27,
  Homebrew with `xcodegen` and `openssl@3`, and Rust 1.92 or newer
  (`rustup`). The agent CLIs you want to use: Claude Code (`claude`),
  Codex (`codex`), and `gh`, which also sets up the release keys.
- **Server:** Linux on amd64 or arm64, reachable from the Mac over your
  LAN or a VPN (one UDP port, never public), and either Docker or a user
  with a systemd session. Ubuntu 23.10 and later need the sandbox's
  AppArmor profile (below).

## 1. The Mac app

### From a release

Download `Aitvaras-<version>-macos-arm64.zip` from the project's
GitHub Releases, unzip it and move `Aitvaras.app` to
`/Applications`. The release is self-signed, not notarized, so macOS
refuses to open it the first time: open it once, then allow it in System
Settings, Privacy & Security, Open Anyway. Updates then come through its
Update button; after each one, macOS asks once for your Mac password so
the new version can open the keys the old one saved. Choose **Always
Allow**.

If you still have the app under its earlier name, `Aitvaras Next.app`
(0.1.0), quit it and move it to the Trash before you open the new one. Keep
only one copy: both are the same app to macOS and use the same data. Your
data isn't in the app, so the new one goes on with it.

### Built yourself

**The certificate, once.** Releases and your own builds are signed with
one stable self-signed certificate, "Aitvaras Release", so the app keeps
its permissions from one build to the next and when it later updates to a
release. Create it (and the update key) as described in
[CONTRIBUTING.md](../CONTRIBUTING.md), "Mac updates": it makes
`signing.p12`, which you keep on offline backup media. Then put it into a
keychain of its own, never the login keychain:

```sh
make install-mac-setup P12=/path/to/signing.p12
```

It asks for a new password for that keychain
(`~/Library/Keychains/aitvaras-signing.keychain-db`), the `.p12`'s
password, and the new password once more. The key can't be exported
again and only `/usr/bin/codesign` may use it; the keychain isn't on the
keychain search list, so no other tool finds it, and it locks itself
after 15 minutes and when the Mac sleeps. It checks that the `.p12`
holds the releases' certificate (`MAC_SIGNING_CERT_SHA1`, read with
`gh variable get`, or the installed app's); set `MAC_SIGNING_CERT_SHA1`
yourself to use another one.

Anyone without the releases' certificate makes one of their own the same
way, under the same name, and passes its SHA-1 as
`MAC_SIGNING_CERT_SHA1`. Such a copy can't take the releases (they are
signed with another certificate) and updates by being rebuilt.

**Build and install:**

```sh
git clone https://github.com/leonardmo/Aitvaras.git
cd Aitvaras
make install-mac
```

The first build downloads Pi, which runs local models (about 50 MB), and
checks it against the hash in this repository; later ones use the copy in
`~/Library/Caches/aitvaras/pi`.

`make install-mac` builds a Release, signs every piece of it with the
certificate as a release is signed, checks it the way a release is
checked, and only then quits the running app, replaces
`/Applications/Aitvaras.app` and opens it. It asks once, when the
build is done, for the signing keychain's password, and locks the
keychain again however the run ends. Your data in
`~/Library/Application Support/Aitvaras Next` is never touched; the app
backs it up itself before a new version updates it. A copy from before
the rename (`Aitvaras Next.app`) is replaced the same way: its version,
certificate and update key are checked like the installed copy's, and its
folder is removed after the new one is in place. With copies under both
names installed, it stops and asks you to remove the one you don't use. Run it again in the
same checkout, or any other, to update: it builds incrementally in
`~/Library/Caches/Aitvaras/install-mac`, so after a small change it takes
a few minutes. The first time, quit the app yourself when it asks (v0.1.0
can't be quit from a script); later builds quit like ⌘Q on their own.

The version is the last release tag's plus the commits since (0.1.0.7
seven commits after v0.1.0), so the Update button takes the next release
and never an older one. The update key is the installed app's
(`AITVARAS_UPDATE_PUBLIC_KEY` sets it, for a first install), and with it
the release tag must be on origin as it is in your checkout. A build
older than the installed copy is refused; `ALLOW_OLDER=1` installs it
anyway (the app then refuses data from the newer version, untouched).

`make release-mac MAC_SIGN="Aitvaras Release"` only builds, into
`apps/macos/.build-release`, signing with a certificate in the login
keychain (macOS asks before every signing, about a dozen times a build:
answer **Allow**, never **Always Allow**). With
`AITVARAS_UPDATE_PUBLIC_KEY="$(gh variable get AITVARASD_UPDATE_PUBLIC_KEY)"`
it builds the key in, with the same version rule.

`gh variable get` needs access to the repository's variables; the key is
also in every release's `Info.plist` (`SUPublicEDKey`).

The build runs with the hardened runtime, so nothing can inject code into
it through `DYLD_` variables or a debugger. Library validation is off,
through `apps/macos/App/SelfSigned.entitlements` alone, because a
certificate without an Apple team can't pass it for the app's own Sparkle
framework. So keep `/Applications/Aitvaras.app` writable only by
you, as it is by default. Without the update key the app says it can't
update itself; rebuild to update. Both targets sign every piece of
the bundle again and check it the way a release is checked, and stop
if anything is missing. When you copy a build yourself, remove the old
copy first: copying over it would keep files the new build no longer
has, and macOS would refuse the app's signature.

`make release-mac` refuses to build without `MAC_SIGN`: an ad-hoc build
fails library validation for its own framework and doesn't start.

**First start.** The Mac is your first device and starts your group of
devices; there is nothing to set up. Close the old Swift app or keep it
running: the two don't touch each other.

**After each new build or update.** At its first launch, Aitvaras
asks macOS for its own Keychain item, "Aitvaras keys", and macOS asks
once for your Mac password, because the item doesn't carry over to a new
build. For this prompt choose **Always Allow**. It is a different prompt
from the signing one above, where the answer stays **Allow**.

## 2. The server

Pick one. The native install is the stronger sandbox (agents get a user
namespace that keeps git hooks and the CLIs' settings read-only) and will
update itself once releases exist; the container is simpler if the
server already runs Docker.

### Native (systemd user service)

On the server, as the user `aitvarasd` should run as (ideally a
dedicated one), not root. It needs `git`, a C compiler (`gcc`), Rust
1.92 or newer (`rustup`), `curl`, `jq` and `dpkg-deb`, which Debian and
Ubuntu have. The packaging script downloads Pi, which runs local models,
from its official release and checks it against the hash in this repository:

```sh
git clone https://github.com/leonardmo/Aitvaras.git
cd Aitvaras
export AITVARASD_VERSION=$(scripts/server-version.sh)
(cd core && cargo build --release --locked -p aitvarasd -p aitvaras-sandbox)
scripts/build-server-release.sh "$AITVARASD_VERSION" core/target/release/aitvarasd
mkdir ~/aitvarasd-install
tar xzf "dist/aitvarasd-$AITVARASD_VERSION-linux-$(uname -m).tar.gz" -C ~/aitvarasd-install
~/aitvarasd-install/install.sh
```

The version is the last release's plus the commits since (0.1.0+7 seven
commits after v0.1.0), so it can't be mistaken for the release. Built
without the variable, the server reports 0.1.0+dev.

`install.sh` installs into `~/.local/lib/aitvarasd`, links
`~/.local/bin/aitvarasd`, and starts the `aitvarasd` user unit. It prints
what's left for this system:

- on Ubuntu 23.10+, two `sudo` commands that install the sandbox's
  AppArmor profile;
- `sudo loginctl enable-linger <user>`, so it keeps running while you're
  logged out.

systemd starts the server again after a crash or a failed start. If it stays
off or your devices can't reach it, `journalctl --user -u aitvarasd` says why.
An update replaces the server, not its unit file; to get a newer one, run
`install.sh` from a newer archive.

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
  -e AITVARASD_VERSION="$(scripts/server-version.sh)" -w /src/core rust:1-trixie \
  cargo build --release --locked -p aitvarasd -p aitvaras-sandbox
mkdir -p dist/image
cp core/target/release/aitvarasd core/target/release/aitvaras-sandbox dist/image/
pi="pi-$(scripts/pi-bundle.sh --version)"
scripts/pi-bundle.sh "linux-$(docker info -f '{{.Architecture}}')" "dist/image/lib/aitvarasd/$pi"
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
every `aitvarasd` command below with `docker exec -it aitvarasd` (the
sign-ins need a terminal).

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
  `aitvarasd login claude` and `aitvarasd login codex`: they show the link,
  which you can open on any device, and set the agent up if it isn't yet.
  `aitvarasd login codex --add Work` adds another account,
  `--account Work` signs that one in again, and `aitvarasd accounts` lists
  them.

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

- **Mac:** a copy installed from a release, or built with the update key,
  updates through its Update button once a newer release is published.
  The update is checked against the release's Ed25519 signature
  before anything is replaced (D32). Otherwise `git pull` and run the
  build-and-install lines again.
- **Server:** until server releases are published, `git pull`, build again
  and run `install.sh` again (native), or rebuild the image and recreate
  the container (Docker; the volume keeps your data and sign-ins). A
  server you built has no update key. Once releases exist, install the
  release archive (or image) once; from then on the Devices page offers
  its updates: the native server updates itself after you approve its
  card, the `.deb` and the image show the command to run.

Both apps back up their database before every migration (the last three
are kept) and restore it if a migration fails.
