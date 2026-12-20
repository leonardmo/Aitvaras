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
signs it and everything in it with the project's Developer ID (hardened
runtime, library validation on, secure timestamp), checks every nested
piece (`scripts/mac-sign-check.sh`), notarizes and staples it, and uploads
`Aitvaras-Next-<version>-macos-arm64.zip` and `aitvaras-mac-appcast.xml`,
the feed signed with the update key. It does nothing until all of these
exist:

| Name | Kind | What |
|---|---|---|
| `UPDATE_SIGNING_KEY` | secret | The Ed25519 update key (PEM), shared with the server's release. |
| `AITVARASD_UPDATE_PUBLIC_KEY` | variable | Its public key (base64), built into the apps. |
| `MAC_DEVELOPER_ID_P12` | secret | The Developer ID Application certificate, its key and Apple's intermediate, a `.p12` in base64. |
| `MAC_DEVELOPER_ID_P12_PASSWORD` | secret | The `.p12`'s password. |
| `MAC_TEAM_ID` | variable | The Apple team id (10 characters). Every piece of the app must be signed by this team. |
| `NOTARY_API_KEY` | secret | The App Store Connect API key (`AuthKey_<id>.p8`) that `notarytool` uses. |
| `NOTARY_API_KEY_ID` | secret | Its key id. |
| `NOTARY_API_ISSUER_ID` | secret | Its issuer id. |

Once, by the maintainer:

1. **Enroll** in the Apple Developer Program as an individual
   (developer.apple.com/programs/enroll, an Apple Account with two-factor
   authentication, yearly fee). The team id is under Membership details.
2. **Create the keys and the certificate** on a trusted Mac, in an empty
   folder that isn't synced anywhere (`brew install openssl@3` first:
   macOS's own LibreSSL has no Ed25519). The certificate's key is made
   here, not in Xcode, so it exists as a file for the `.p12` and the
   backup:

   ```sh
   OPENSSL=$(scripts/update-key.sh openssl)
   umask 077
   # The update key. Skip these three lines if UPDATE_SIGNING_KEY already exists.
   "$OPENSSL" genpkey -algorithm ed25519 -out update-key.pem
   gh secret set UPDATE_SIGNING_KEY < update-key.pem
   gh variable set AITVARASD_UPDATE_PUBLIC_KEY --body "$(scripts/update-key.sh public < update-key.pem)"
   # The certificate request for the Developer ID.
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
   base64 -i developer-id.p12 | gh secret set MAC_DEVELOPER_ID_P12
   printf '%s' "$P12_PASSWORD" | gh secret set MAC_DEVELOPER_ID_P12_PASSWORD
   gh variable set MAC_TEAM_ID --body "<team id>"
   ```

4. **Notarization key:** in App Store Connect, Users and Access →
   Integrations → App Store Connect API → Team Keys (the Account Holder
   requests access once), generate a key with the **Developer** role, the
   least that notarization accepts. Download `AuthKey_<key id>.p8` (Apple
   offers it only once) and note the issuer id shown above the keys:

   ```sh
   gh secret set NOTARY_API_KEY < AuthKey_<key id>.p8
   printf '%s' "<key id>" | gh secret set NOTARY_API_KEY_ID
   printf '%s' "<issuer id>" | gh secret set NOTARY_API_ISSUER_ID
   ```

5. **Offline backup:** keep `update-key.pem`, `developer-id.p12` and its
   password on offline backup media, then delete the folder. The `.p8`
   needs no backup: if it's lost, revoke it and make a new one. Losing the
   update key means no installed copy can update anymore. Losing the
   certificate means making a new one in the same team; installed copies
   keep their permissions, since they follow the team. Revoke a Developer
   ID certificate only if its key leaked: Apple may then refuse to open
   copies signed with it.

Local builds are ad-hoc. To sign them with the Developer ID (D32), open
`developer-id.p12` in Keychain Access to import it into the login keychain,
without giving any app access to the key: macOS then asks before every
signing. Answer **Allow**, never **Always Allow**, so nothing else running
as you (a build script, a dependency, an agent's command) can sign as the
team without you seeing it. `make app-mac` then signs with it on its own,
without `get-task-allow` even in Debug (`MAC_SIGN=-` forces ad-hoc).

## Repository settings

Branch rules, merge options, security features and labels are kept as code
in `scripts/configure-github.sh`. Re-run it after changing what it sets.

## License

The repository is source-available for portfolio and review purposes. No
license is granted (see README). Contributions are welcome as issues and
discussion; code PRs from outside contributors may not be accepted for that
reason.
