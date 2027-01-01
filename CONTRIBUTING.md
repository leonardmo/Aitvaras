# Contributing

Aitvaras is a personal project. It is developed in the open by its
maintainer and a few coding agents. The full working rules, for humans and
agents alike, are in [AGENTS.md](AGENTS.md). This page is the short version.

## Setup

Requirements: Apple Silicon Mac, macOS 27+, Xcode 27 (full Xcode, not just
the command line tools), Rust 1.92+ (`rustup`), [XcodeGen](https://github.com/yonaskolb/XcodeGen),
and Node 24 for the design checks. The Android app also needs a JDK 21 and the
Android SDK and NDK.

```sh
git clone https://github.com/leonardmo/Aitvaras.git && cd Aitvaras
git config user.email "<id>+<user>@users.noreply.github.com"   # public repo
make setup     # install git hooks (all worktrees) and the private denylist template
make check     # privacy and rule checks, core, design
make app-mac   # Debug build of the Mac app
```

Run the app against a throwaway profile, never your real one; see
[docs/TESTING.md](docs/TESTING.md), "Isolated profiles".

## Changes

- Branch from `main` (`feat/…`, `fix/…`, `docs/…`, `claude/…`, `codex/…`),
  ideally in its own `git worktree`.
- Keep commits focused. `make check` must pass, plus the app's
  tests and build when you touch one (AGENTS.md, "Commands").
- Open a PR against `main`. CI (privacy and commit hygiene, core, design,
  both apps, a recorded `review-pr` run) must be green; PRs are
  squash-merged.
- Product and architecture changes start with
  [docs/DECISIONS.md](docs/DECISIONS.md).
- Never commit personal or installation-specific data, in tests and fixtures
  too (see "Public repository hygiene" in [AGENTS.md](AGENTS.md)). The hooks
  check every commit and push. Put your own private terms (name, addresses,
  institution, city, hostnames, project names) into
  `.git/info/privacy-denylist`, one case-insensitive regex per line; the
  maintainer mirrors theirs into the `PRIVACY_DENYLIST` repository secret so
  CI checks them without publishing them.
  Dependabot runs don't get it and use the generic checks only.

## Releases

The maintainer cuts releases:

1. Move the `Unreleased` items in [CHANGELOG.md](CHANGELOG.md) under a new
   version heading (`## [X.Y.Z] - YYYY-MM-DD`) and merge that change. All
   three release workflows check for it, and that nothing is left under
   `Unreleased`, before they build anything.
2. Run `Android release` by hand on `main` (`gh workflow run android-release.yml`).
   It builds and checks the app with a throwaway key and publishes nothing, so
   a build that broke shows before the tag.
3. `git tag vX.Y.Z && git push origin vX.Y.Z`.

**Version numbers** (D32): Semantic Versioning, one number for every
platform, taken from the tag. Below 1.0.0, raise the minor version
(`v0.2.0`) for a release with new features and the patch version
(`v0.1.1`) for one with fixes only. 1.0.0 comes when other people should
use the app. Tags are release versions only (`vX.Y.Z`): there are no alpha
or beta tags until there is a beta channel. Which devices work together
depends on the protocol version (D9), not on these numbers. Every release
must update cleanly from every release since v0.1.0, on the Mac since it became
`app.aitvaras.mac` (D3): a pinned device can skip several.

A tag runs the `Mac release`, `Android release` and `Server release` workflows below. The
first one to upload creates a **draft** release, and the last one publishes
it once the files of the Mac app, the Android app and the server are all there
(`scripts/publish-release.sh`), because every device reads its updates from
the latest release. If it stays a draft, the last lines of the upload step
name the missing files:

- a job failed: rerun the failed jobs, and the last one publishes it. After
  more than a day the signed Mac or Android build is gone: rerun all jobs of
  that workflow instead;
- a signing secret or variable was missing or wrong: correct it, **delete the draft**,
  then rerun all jobs of all three workflows. The draft may hold server files
  built with no key or the wrong one, and a published release can't be repaired.

A rerun first removes the files its own platform uploaded before, so a draft
never mixes two builds of one platform.

Don't publish it by hand. A draft for the tag that the workflows didn't make
is refused: delete it and rerun. The container image is pushed before the
server's files, so it can be out while the release is still a draft;
`:latest` moves only to the highest version tagged.

### Signing secrets

Every signing key and its password is a secret of the GitHub environment `release`,
which only tags named `v*` may use. A workflow on a branch or a pull request can't read
them (#357). `make rules` refuses a workflow that uses one outside a job with
`environment: release`. What stays possible: whoever may push a `v*` tag can start a
workflow that reads them.

**Moving them there** from the repository-wide secrets, once, by the maintainer, with
`update-key.pem` and `signing.p12` from the backup, because GitHub never shows a secret
again. No step breaks the Mac's or the server's release, so you can stop after any of
them. One thing has to happen before the next tag: the Android key of step 5. A release
tagged without it stays a draft until the key is there and all jobs of `Android release`
ran again:

1. Merge the change that gives the signing jobs `environment: release`. They still find
   the repository-wide secrets.
2. `scripts/release-environment.sh create` makes the environment and its rule.
3. `scripts/release-environment.sh update-key <path to update-key.pem>` checks that it is
   the key the installed apps trust, then stores it.
4. `scripts/release-environment.sh mac <path to signing.p12>` checks its certificate, then
   stores it and the password, which `gh` asks for.
5. `scripts/android-key.sh github` stores the Android key ("Android releases").
6. `scripts/release-environment.sh check` lists what is where. Nothing may be "not in the
   environment yet".
7. Cut the next release as usual. It uses the environment's secrets. If one of them is
   wrong, the release stays a draft: store it again, delete the draft and rerun all jobs of
   all three workflows.
8. When that release is public: `scripts/release-environment.sh finish` deletes the
   repository-wide copies. It refuses while any platform of the last release was signed before the new ones were set.
   **Only then can no branch read the keys.**

### Android releases

The `Android release` workflow builds the app on the same tag, shrunk and with the
speech engine, signs it, checks it (`scripts/android-check.sh`) and uploads
`Aitvaras-<version>-android-arm64.apk` and `aitvaras-android-update.json`, the
manifest the app's Update button reads, signed with the update key.

**If the release key or its password is lost, nobody can update any more.** Android
takes an update only from the key that signed the installed app, and nobody can
restore it. Everyone would have to remove the app, install it again and pair again.
So the key has two backups, apart from each other, before the first release.

Once, by the maintainer, in a terminal of their own (a JDK, `gh` signed in). Every
step asks for the password itself; don't let an agent run these:

```sh
scripts/android-key.sh create
scripts/android-key.sh backup /Volumes/<first drive>
scripts/android-key.sh backup /Volumes/<second drive>
scripts/android-key.sh github
```

1. `create` makes `~/.aitvaras-signing/android.p12` (RSA 4096, valid for fifty
   years). Let the password manager make the password and keep it. It refuses when
   there is a key here or on GitHub already.
2. `backup` copies the key, opens the copy with the password and compares its
   certificate. Keep the password somewhere else than on that drive.
3. `github` shows what it will change, asks, makes the environment if it is missing, and
   then sets:

| Name | Kind | What |
|---|---|---|
| `release` | environment | Only tags named `v*` may use it ("Signing secrets"). |
| `ANDROID_SIGNING_P12` | secret of the environment | The release key, a `.p12` in base64. |
| `ANDROID_SIGNING_P12_PASSWORD` | secret of the environment | Its password. |
| `ANDROID_SIGNING_CERT_SHA256` | variable | The certificate's SHA-256. The release fails if the `.p12` holds another one. |

The workflow also needs `UPDATE_SIGNING_KEY` and `AITVARASD_UPDATE_PUBLIC_KEY` from
"Mac updates". Until all are there it skips the build and says so, and the release
**stays a draft**, so set the key up before the next tag. A partly set up key fails.
The signing job runs this repository's scripts and the SDK's `apksigner`, no
Gradle or Cargo: no dependency ever runs beside the key.

**Versions** (`scripts/android-version.sh`): the version name is the tag's. Android
compares a whole number, the version code: `(major × 10000 + minor × 100 + patch) ×
10000 + commits since the tag`, so 0.4.0 is 4000000. It fails beyond 20.99.99 or 9999
commits instead of going backwards.

#### Your phone from a checkout

`make install-android` updates the app on the phone at the cable from the current
checkout, built, signed and checked as a release. It asks for the key's password at the
end, before signing. The app's data stays. With several devices, name one:
`SERIAL=<serial from adb devices> make install-android`. The app's own Update button
then takes the next release. It builds in `~/Library/Caches/Aitvaras/install-android`
(`AITVARAS_INSTALL_ANDROID_DIR`). `make test-android-release` tests all of this with
throwaway keys.

#### Google's developer verification

Since September 30, 2026 Google requires a registered developer for apps on certified
Android devices in Indonesia, Singapore and Thailand (one of its pages adds Brazil), and
announces it for the rest of the world "in 2027", without a date (as of January 2027).
At first it doesn't reach apps installed outside stores. Once it does, an app that isn't
registered can only be installed **or updated** over the cable, or after the user has turned
on an "advanced flow" on the phone, with a restart and a wait of one day.

- Nothing has to be registered for the first release.
- Before it reaches your country, register the package name `app.aitvaras.android` with
  an APK signed by the release key. Without that, Update stops working on phones that
  didn't turn the advanced flow on.
- A **limited distribution** account is free and needs no ID document, but allows only
  50 devices, each added by hand. A **full** account costs 25 US dollars once, checks
  your identity, and has no such limit, so a public release needs it. Limited can become
  full later, not the other way round.
- A key that is lost can't be registered.

Sources: [guide](https://developer.android.com/developer-verification/guides),
[questions](https://developer.android.com/developer-verification/guides/faq),
[limited distribution](https://developer.android.com/developer-verification/guides/limited-distribution),
[dates](https://support.google.com/android-developer-console/answer/16561738).

### Mac updates

The Mac app updates itself from GitHub Releases
through Sparkle (D32). The `Mac release` workflow builds it on the same tag,
signs it and everything in it, checks every nested piece
(`scripts/mac-sign-check.sh`), and uploads
`Aitvaras-<version>-macos-arm64.zip` and `aitvaras-mac-appcast.xml`,
the feed signed with the update key.

Until there is an Apple Developer ID, releases are **self-signed**: one
stable self-signed certificate signs every release, so an update keeps the
permissions macOS gave the app. Keychain items don't carry over: macOS ties
them to the exact build when the app has no Apple team, so after each update
it asks once for the login password ("Always Allow"; "Allow" covers one
launch only) before the new version may read the app's one Keychain item.
The Update card says so before the update, and the app again before macOS
asks.
No test can check that prompt without touching the login keychain, so
after the first self-signed update, and after each new major macOS
version, check by hand that the app explains the question first and that
your paired devices still list this Mac afterwards. If macOS ever answered
"not found" instead of refusing, the app would make a new device key and
the other devices would lose this Mac. The hardened runtime stays on; only
library validation is off, through `apps/macos/App/SelfSigned.entitlements`
alone, because a certificate without an Apple team can't pass it for the
app's own Sparkle framework. The first download isn't notarized: macOS
refuses to open it until it's allowed once in System Settings → Privacy &
Security → Open Anyway. When the Developer ID secrets exist, the workflow
signs with them instead (below).

Library validation off means macOS would load a library inside the app
that isn't signed with the release certificate. Replacing one breaks the
bundle's seal, so `codesign --verify` and the release check catch it, but
macOS doesn't check the whole bundle on every launch: anyone who can write
to the installed app could add code to it. That is the price of signing
without a Developer ID, and why it ends with one.

The workflow does nothing until the update key and one complete way to
sign exist, and fails if a way is only partly set up:

| Name | Kind | What |
|---|---|---|
| `UPDATE_SIGNING_KEY` | secret | The Ed25519 update key (PEM), shared with the server's release. |
| `AITVARASD_UPDATE_PUBLIC_KEY` | variable | Its public key (base64), built into the apps. |
| `MAC_SIGNING_P12` | secret | Self-signed: the code-signing certificate and its key, a `.p12` in base64. |
| `MAC_SIGNING_P12_PASSWORD` | secret | Self-signed: the `.p12`'s password. |
| `MAC_SIGNING_CERT_SHA1` | variable | Self-signed: the certificate's SHA-1. The release fails if the `.p12` holds another one, since a new certificate costs every installed copy its permissions. |

Once, by the maintainer, on a trusted Mac, in an empty folder that isn't
synced anywhere (`brew install openssl@3` first: macOS's own LibreSSL has
no Ed25519):

```sh
scripts/release-environment.sh create
OPENSSL=$(scripts/update-key.sh openssl)
umask 077
# Each part runs only once: a second update key would leave every installed
# copy unable to update, a second certificate would cost every Mac the
# permissions macOS gave the app. The checks skip a part that exists.
if ! gh variable get AITVARASD_UPDATE_PUBLIC_KEY >/dev/null 2>&1; then
  # The update key.
  "$OPENSSL" genpkey -algorithm ed25519 -out update-key.pem
  gh secret set UPDATE_SIGNING_KEY --env release < update-key.pem
  gh variable set AITVARASD_UPDATE_PUBLIC_KEY --body "$(scripts/update-key.sh public < update-key.pem)"
fi
if ! gh variable get MAC_SIGNING_CERT_SHA1 >/dev/null 2>&1; then
  # The code-signing certificate: ten years, code signing only.
  "$OPENSSL" req -x509 -newkey rsa:3072 -sha256 -days 3650 -nodes \
    -keyout signing.key -out signing.crt -subj "/CN=Aitvaras Release" \
    -addext "basicConstraints=critical,CA:false" \
    -addext "keyUsage=critical,digitalSignature" \
    -addext "extendedKeyUsage=critical,codeSigning"
  read -rs "P12_PASSWORD?.p12 password: "; echo; export P12_PASSWORD   # zsh; in bash: read -rsp
  "$OPENSSL" pkcs12 -export -legacy -inkey signing.key -in signing.crt \
    -name "Aitvaras Release" -out signing.p12 -passout env:P12_PASSWORD
  base64 -i signing.p12 | gh secret set MAC_SIGNING_P12 --env release
  printf '%s' "$P12_PASSWORD" | gh secret set MAC_SIGNING_P12_PASSWORD --env release
  gh variable set MAC_SIGNING_CERT_SHA1 --body \
    "$("$OPENSSL" x509 -in signing.crt -noout -fingerprint -sha1 | sed 's/.*=//; s/://g')"
fi
```

Then keep `update-key.pem`, `signing.p12` and its password on offline
backup media, and delete the folder. Losing the update key means no
installed copy can update anymore; losing the certificate means every Mac
asks for its permissions again after the next update.

#### Your installed copy from a checkout

A release run takes about half an hour. `make install-mac` updates the
installed Mac app from the current checkout in a few minutes, through the
same pipeline: a Release build, every nested piece signed with the release
certificate (hardened runtime, secure timestamp,
`App/SelfSigned.entitlements` only), `scripts/mac-sign-check.sh
--self-signed` against the installed app's certificate, then the running
app is quit, the old copy removed, the new one copied in with `ditto` and
opened. Anything that fails stops it before `/Applications` is touched.
It builds incrementally in `~/Library/Caches/Aitvaras/install-mac`
(`AITVARAS_INSTALL_BUILD_DIR`), outside every worktree, so `make clean`
and the worktree sweeps leave it alone and other worktrees reuse it.

The certificate stays out of the login keychain, in a keychain file of
its own that is never on the search list, with a key only
`/usr/bin/codesign` may use. Once, with `signing.p12` and its password
from your password manager:

```sh
make install-mac-setup P12=/path/to/signing.p12
```

It asks for a new password for `~/Library/Keychains/aitvaras-signing.keychain-db`
(twice; keep it with the `.p12`), then the `.p12`'s password, then the new
password once more, and checks that the `.p12` holds the certificate
`MAC_SIGNING_CERT_SHA1` names (`gh variable get`, or set it in the
environment). Delete the `.p12` copy afterwards. To start over:
`security delete-keychain ~/Library/Keychains/aitvaras-signing.keychain-db`.

Each `make install-mac` then asks once in the terminal for that keychain's
password, after the build and right before signing, and locks the
keychain again however the run ends (it also locks itself after 15
minutes and on sleep). macOS asks once more, at the first launch, for the
login password for the app's Keychain item (**Always Allow**), as after
every update. The version is the last release tag's plus the commits
since (`scripts/mac-version.sh`, D32): 0.1.0 on the tag, 0.1.0.7 seven
commits later, marketing version 0.1.0. The update key is the installed
app's, so the copy still takes the next release, and the tag must be on
origin as it is here. A build older than the installed copy is refused
unless `ALLOW_OLDER=1`. The app's data is never touched; the app backs its
database up before a new version migrates it. The installed copy is quit
with SIGTERM, which the app answers like ⌘Q (`QuitSignal`), since an
Apple event would need the Automation permission.
`make test-install-mac` tests all of it with throwaway certificates,
keychains and install folders.

Debug builds are ad-hoc unless `MAC_SIGN` names an identity in the login
keychain. `make app-mac MAC_SIGN="Aitvaras Release"` signs with the
self-signed entitlements and no `get-task-allow`, even in Debug, but needs
the certificate in the login keychain, where macOS asks before every
signing: answer **Allow**, never **Always Allow**, so nothing else running
as you (a build script, a dependency, an agent's command) can sign as the
release without you seeing it. It's opt-in, because such a build runs
with library validation off as the release, so anything that can write to
its build folder could add code to it.

#### Later: Developer ID

When all of these exist, the workflow signs with the Developer ID instead,
keeps library validation on, and notarizes and staples the app:

| Name | Kind | What |
|---|---|---|
| `MAC_DEVELOPER_ID_P12` | secret | The Developer ID Application certificate, its key and Apple's intermediate, a `.p12` in base64. |
| `MAC_DEVELOPER_ID_P12_PASSWORD` | secret | The `.p12`'s password. |
| `MAC_TEAM_ID` | variable | The Apple team id (10 characters). Every piece of the app must be signed by this team. |
| `NOTARY_API_KEY` | secret | The App Store Connect API key (`AuthKey_<id>.p8`) that `notarytool` uses. |
| `NOTARY_API_KEY_ID` | secret | Its key id. |
| `NOTARY_API_ISSUER_ID` | secret | Its issuer id. |

Switching changes the app's signing identity: the update to the first
Developer ID release asks for every permission and the Keychain item again,
once. After that they follow the team, also across a renewed certificate,
and updates no longer ask for the login password.

1. **Enroll** in the Apple Developer Program as an individual (an Apple
   Account with two-factor authentication, yearly fee). The team id is
   under Membership details.
2. **Certificate request**, in an empty, unsynced folder, so the key
   exists as a file for the `.p12` and the backup:

   ```sh
   OPENSSL=$(scripts/update-key.sh openssl)
   umask 077
   "$OPENSSL" req -new -newkey rsa:2048 -nodes -keyout developer-id.key \
     -out developer-id.csr -subj "/CN=Aitvaras Release"
   ```

3. **Developer ID Application certificate:** on developer.apple.com,
   Certificates, IDs & Profiles → Certificates → + → "Developer ID
   Application", profile type "G2 Sub-CA", upload `developer-id.csr`, and
   download `developerID_application.cer` into the folder. Only the
   Account Holder can create it. Then:

   ```sh
   curl -fsSLO https://www.apple.com/certificateauthority/DeveloperIDG2CA.cer
   "$OPENSSL" x509 -inform der -in developerID_application.cer -out developer-id.crt
   "$OPENSSL" x509 -inform der -in DeveloperIDG2CA.cer -out developer-id-ca.crt
   "$OPENSSL" x509 -noout -subject -in developer-id.crt   # OU = the team id
   read -rs "P12_PASSWORD?.p12 password: "; echo; export P12_PASSWORD   # zsh; in bash: read -rsp
   "$OPENSSL" pkcs12 -export -legacy -inkey developer-id.key -in developer-id.crt \
     -certfile developer-id-ca.crt -name "Aitvaras Developer ID" \
     -out developer-id.p12 -passout env:P12_PASSWORD
   base64 -i developer-id.p12 | gh secret set MAC_DEVELOPER_ID_P12 --env release
   printf '%s' "$P12_PASSWORD" | gh secret set MAC_DEVELOPER_ID_P12_PASSWORD --env release
   gh variable set MAC_TEAM_ID --body "<team id>"
   ```

4. **Notarization key:** in App Store Connect, Users and Access →
   Integrations → App Store Connect API → Team Keys (the Account Holder
   requests access once), generate a key with the **Developer** role, the
   least that notarization accepts. Download `AuthKey_<key id>.p8` (Apple
   offers it only once) and note the issuer id shown above the keys:

   ```sh
   gh secret set NOTARY_API_KEY --env release < AuthKey_<key id>.p8
   printf '%s' "<key id>" | gh secret set NOTARY_API_KEY_ID --env release
   printf '%s' "<issuer id>" | gh secret set NOTARY_API_ISSUER_ID --env release
   ```

5. **Offline backup:** `developer-id.p12` and its password; the `.p8` needs
   none (revoke it and make a new one). Revoke a Developer ID certificate
   only if its key leaked: Apple may then refuse to open copies signed with
   it. Once the Developer ID works, delete the self-signed setup, all three
   parts (`gh secret delete MAC_SIGNING_P12 --env release`, `gh secret delete
   MAC_SIGNING_P12_PASSWORD --env release`, `gh variable delete MAC_SIGNING_CERT_SHA1`):
   a part left behind fails every release as an incomplete setup.

Local builds then use the Developer ID on their own when it's in the
Keychain, with library validation on.

## Repository settings

Branch rules, merge options, security features and labels are kept as code
in `scripts/configure-github.sh`. Re-run it after changing what it sets.

## License

The repository is source-available for portfolio and review purposes. No
license is granted (see README). Contributions are welcome as issues and
discussion; code PRs from outside contributors may not be accepted for that
reason.
