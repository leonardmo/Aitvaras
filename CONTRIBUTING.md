# Contributing

Aitvaras is a personal project. It is developed in the open by its
maintainer and a few coding agents. The full working rules, for humans and
agents alike, are in [AGENTS.md](AGENTS.md). This page is the short version.

## Setup

Requirements: Apple Silicon Mac, macOS 26+ (27+ for the new Mac app), Xcode 27 (full Xcode, not just
the command line tools, with the Metal Toolchain component installed), [XcodeGen](https://github.com/yonaskolb/XcodeGen),
and Node 22+ for the sidecar helper tests.

```sh
git clone https://github.com/leonardmo/Aitvaras.git && cd Aitvaras
git config user.email "<id>+<user>@users.noreply.github.com"   # public repo
make setup     # install git hooks (all worktrees) and the private denylist template
make check     # privacy sweep, Node helper tests, swift test
make app       # Debug app build
```

Run the app against a throwaway profile, never your real one; see
[docs/TESTING.md](docs/TESTING.md), "Isolated profiles".

## Changes

- Branch from `main` (`feat/…`, `fix/…`, `docs/…`, `claude/…`, `codex/…`),
  ideally in its own `git worktree`.
- Keep commits focused. `make check` must pass, plus `make app` for UI work.
- Open a PR against `main`. CI (privacy and commit hygiene, package and Node
  tests, core, app build, a recorded `review-pr` run) must be green; PRs are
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
   version heading and merge that change.
2. `git tag vX.Y.Z && git push origin vX.Y.Z`.

The `Release` workflow builds the app and attaches a zip to a GitHub
Release. It signs and notarizes when the signing secrets are configured;
otherwise the build is ad-hoc signed.

### Mac updates

The new Mac app ("Aitvaras Next") updates itself from GitHub Releases
through Sparkle (D32). The `Mac release` workflow builds it on the same tag,
signs it with a stable self-signed certificate, and uploads
`Aitvaras-Next-<version>-macos-arm64.zip` and `aitvaras-mac-appcast.xml`,
the feed signed with the update key. It does nothing until these exist:

| Name | Kind | What |
|---|---|---|
| `UPDATE_SIGNING_KEY` | secret | The Ed25519 update key (PEM), shared with the server's release. |
| `AITVARASD_UPDATE_PUBLIC_KEY` | variable | Its public key (base64), built into the apps. |
| `MAC_SIGNING_P12` | secret | The code-signing certificate and its key, a `.p12` in base64. |
| `MAC_SIGNING_P12_PASSWORD` | secret | The `.p12`'s password. |

Once, on a trusted Mac, in an empty folder that isn't synced anywhere
(`brew install openssl@3` first: macOS's own LibreSSL has no Ed25519):

```sh
OPENSSL=$(scripts/update-key.sh openssl)
umask 077
# The update key. Skip both lines if UPDATE_SIGNING_KEY already exists.
"$OPENSSL" genpkey -algorithm ed25519 -out update-key.pem
gh secret set UPDATE_SIGNING_KEY < update-key.pem
gh variable set AITVARASD_UPDATE_PUBLIC_KEY --body "$(scripts/update-key.sh public < update-key.pem)"
# The code-signing certificate: ten years, code signing only.
"$OPENSSL" req -x509 -newkey rsa:3072 -sha256 -days 3650 -nodes \
  -keyout signing.key -out signing.crt -subj "/CN=Aitvaras Release" \
  -addext "basicConstraints=critical,CA:false" \
  -addext "keyUsage=critical,digitalSignature" \
  -addext "extendedKeyUsage=critical,codeSigning"
read -rs "P12_PASSWORD?.p12 password: "; echo   # zsh; in bash: read -rsp
"$OPENSSL" pkcs12 -export -legacy -inkey signing.key -in signing.crt \
  -name "Aitvaras Release" -out signing.p12 -passout env:P12_PASSWORD
base64 -i signing.p12 | gh secret set MAC_SIGNING_P12
printf '%s' "$P12_PASSWORD" | gh secret set MAC_SIGNING_P12_PASSWORD
```

Then keep `update-key.pem`, `signing.p12` and its password on offline
backup media, and delete the folder. Losing the update key means no
installed copy can update anymore; losing the certificate means every Mac
asks for its permissions and Keychain items again after the next update.
To sign local builds with the same certificate (D32), import it into the
login keychain (`security import signing.p12 -k login.keychain-db`) and
build with `make app-mac MAC_SIGN="Aitvaras Release"`.

Two limits of the self-signed phase, until Developer ID signing:
the first download needs right-click → Open (Gatekeeper doesn't know the
certificate), and the app runs with library validation off
(`apps/macos/App/SelfSigned.entitlements`), since a certificate without an
Apple team can't pass it for the app's own Sparkle framework.

## Repository settings

Branch rules, merge options, security features and labels are kept as code
in `scripts/configure-github.sh`. Re-run it after changing what it sets.

## License

The repository is source-available for portfolio and review purposes. No
license is granted (see README). Contributions are welcome as issues and
discussion; code PRs from outside contributors may not be accepted for that
reason.
