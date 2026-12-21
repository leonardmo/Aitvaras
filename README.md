# Aitvaras

[![CI](https://github.com/leonardmo/Aitvaras/actions/workflows/ci.yml/badge.svg)](https://github.com/leonardmo/Aitvaras/actions/workflows/ci.yml)

A personal agent app for one person and all their devices: chat with your own
agents (a built-in one, Claude Code, Codex, Copilot, local models) inside
projects, with memory that learns, your calendars, tasks and mail, and voice
and meeting transcription. It runs on a Mac, an always-on Linux server,
Android, and later desktop and iOS. Work can move to the server and keep
running while the laptop sleeps. Everything can be watched and approved from
the phone.

**Your data stays on your devices.** Devices sync directly with each other,
and there is no Aitvaras cloud. Cloud models and agents are optional per task,
and everything keeps working with local models only.

## Status: rewrite in progress

Aitvaras is being rebuilt on a new architecture: a Rust core with native apps
per platform (SwiftUI on Mac, Kotlin on Android), and the same core as a
headless server peer (a native Linux service; Docker optional). The plan:

- [Decisions](docs/DECISIONS.md): what was decided and why.
- [Architecture](docs/ARCHITECTURE.md): core, apps, peers, repository layout.
- [Roadmap](docs/ROADMAP.md): milestones; the first complete build is Mac + server.
- [Installing](docs/INSTALL.md): the new Mac app and the server, next to the current app.
- [Feature docs](docs/README.md): how each feature behaves.
- [Testing and CI](docs/TESTING.md).

The current macOS app in this repository (Swift, in `App/` and `Sources/`) is
frozen: bugfixes only, until the new Mac app replaces it. Its build steps and
docs are as of commit `d89a81e`:

```sh
brew install xcodegen
make setup     # git hooks
make check     # privacy, rules, package tests
make app       # Debug app build (Xcode 27, Apple Silicon)
```

## The current app

| Chat | Memory |
| --- | --- |
| [![Chat](docs/images/aitvaras-chat.png)](docs/images/aitvaras-chat.png) | [![Memory](docs/images/aitvaras-memory.png)](docs/images/aitvaras-memory.png) |
| **Activity** | **Companion** |
| [![Activity](docs/images/aitvaras-activity.png)](docs/images/aitvaras-activity.png) | [![Companion](docs/images/aitvaras-companion.png)](docs/images/aitvaras-companion.png) |

## Why "Aitvaras"?

In Lithuanian folklore, the aitvaras is a small household dragon that nests
behind the hearth and brings its keeper what the household needs from the
world outside. The name also makes a robust wake word: 3–4 syllables, a strong
/t/ and a distinct /ai/. The naming research (in German) is in
[docs/AITVARAS.md](docs/AITVARAS.md).

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) and [AGENTS.md](AGENTS.md). The
repository is public, and its privacy checks run in hooks and CI.

## License

This repository is source-available for portfolio and review purposes. No
license is granted; all rights are reserved.
