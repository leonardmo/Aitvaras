<div align="center">

<img src="docs/images/icon.svg" alt="Aitvaras icon: a dragon's head" width="112">

# Aitvaras

**Your coding agents, in one app, on all your devices.**

Chat with Claude Code and Codex from native Mac and Android apps.<br>
Agents run in a sandbox on your Mac or your own server, and your devices sync directly with each other.

[![CI](https://github.com/leonardmo/Aitvaras/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/leonardmo/Aitvaras/actions/workflows/ci.yml)
![Core: Rust](https://img.shields.io/badge/core-Rust-B7410E)
![Mac: SwiftUI](https://img.shields.io/badge/Mac-SwiftUI-0A84FF)
![Android: Jetpack Compose](https://img.shields.io/badge/Android-Jetpack_Compose-3DDC84)
![Server: Linux](https://img.shields.io/badge/server-Linux-FCC624)

[What it does](#what-it-does) · [How it works](#how-it-works) · [Security](#security) · [Status](#status) · [Install](docs/INSTALL.md) · [Docs](docs/README.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/mac-chat-dark.png">
  <img src="docs/images/mac-chat-light.png" alt="The Mac app: projects and chats in the sidebar, and a chat in which an agent fixes a flaky test and shows its steps" width="920">
</picture>

</div>

## Why

Coding agents live in a terminal on one machine. Close the laptop and the work
stops. Leave the desk and nobody answers the question the agent is waiting on.

Aitvaras gives them one home. A chat can move to an always-on server and keep
working there, and you can follow it, answer it and approve its actions from
the Mac or the phone. There is no Aitvaras cloud in between: your chats,
projects and memory are stored on your own devices, and only the agent you pick
sends what it works on to its provider.

## What it does

- **Your agents, your subscriptions.** Claude Code and Codex run through their
  official CLIs with your own sign-in, including several accounts per CLI. You
  can switch the agent in the middle of a chat, and the new one gets a
  catch-up.
- **Work that moves.** Start a chat on the Mac and move it to the server with
  its files. Every device can keep a copy of every chat to read when the owner
  is offline, and a Mac or server can carry on from its copy.
- **Approvals that mean something.** In Auto, a reviewer model checks risky
  actions against what you asked for. You get a card only when something needs
  your decision, and it warns when a command deletes files, sends data out or
  rewrites git history.
- **Git built in.** Worktrees, a Changes view, commits, pushes and pull
  requests, all from the chat.
- **Chats that work together.** Chats in a project see each other's running
  work, warn about overlapping edits, search earlier chats and start
  independent workers once you approve.
- **Shared memory.** What one agent saves, the others can use. You can read,
  edit and undo all of it.
- **MCP servers, connected once.** Sign in in the browser, and every agent can
  use the server's tools under the same approval rules.

<table>
  <tr>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/mac-approval-dark.png">
        <img src="docs/images/mac-approval-light.png" alt="An approval card in the Mac app for a git push">
      </picture>
      <p align="center"><b>Approvals:</b> the agent waits for your yes</p>
    </td>
    <td width="50%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/mac-working-dark.png">
        <img src="docs/images/mac-working-light.png" alt="An agent at work in the Mac app: its plan, its last actions and the running command">
      </picture>
      <p align="center"><b>Progress:</b> the plan, the last steps and the running command</p>
    </td>
  </tr>
</table>

### On the phone

The Android app shows the same chats, live. It stays connected in the
background and tells you when an agent needs you.

<table>
  <tr>
    <td width="42%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/android-chats-dark.png">
        <img src="docs/images/android-chats-light.png" alt="The chat list on Android, with two chats that need an answer">
      </picture>
    </td>
    <td width="58%" valign="top">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/android-approval-dark.png">
        <img src="docs/images/android-approval-light.png" alt="An approval card on Android for a command that deletes files">
      </picture>
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/android-question-dark.png">
        <img src="docs/images/android-question-light.png" alt="A question from an agent on Android, with answers to pick">
      </picture>
    </td>
  </tr>
</table>

<sub>The screenshots show the real apps with made-up content.</sub>

## How it works

One Rust core holds all the behavior: agents, policy, memory, sync and the
state of every screen. The apps are native and thin: they draw what the core
describes and send actions back. The server is the same core without a screen.

```mermaid
flowchart TB
    mac["<b>Mac</b><br/>SwiftUI app + Rust core<br/>sandboxed agents"]
    server["<b>Linux server</b><br/>aitvarasd: Rust core<br/>sandboxed agents"]
    phone["<b>Android</b><br/>Compose app + Rust core"]
    mac <-->|"QUIC + mTLS"| server
    server <-->|"QUIC + mTLS"| phone
    mac <-->|"QUIC + mTLS"| phone
```

A few decisions that shape it:

- **The core owns screen state.** An app subscribes to a screen and gets one
  snapshot, then small patches. A chat on another device uses the same
  protocol, so remote control isn't a separate feature.
- **Sync can't conflict.** Memory, projects and settings are an append-only
  log of operations ordered by hybrid logical clocks. The same operations give
  the same state in any order.
- **One owner per chat.** The device that runs a chat is the only one that
  writes to it. Others steer it remotely, and moving it is an explicit
  handover.
- **One design system.** Tokens generate the Swift, Kotlin and CSS code, and CI
  checks contrast, motion and hard-coded values in both apps.

More in [Architecture](docs/ARCHITECTURE.md), and the reasons behind each
choice in [Decisions](docs/DECISIONS.md).

## Security

Agents run commands and read untrusted content, so the limits don't depend on
the agent behaving well.

| Layer | What it does |
| --- | --- |
| **Sandbox** | In Ask and Auto, every agent process runs in an OS sandbox (Seatbelt on macOS, Landlock and seccomp on Linux). It can't read your keys, and it reaches the network only through a proxy with a list of allowed hosts. |
| **Policy** | Each tool call is checked on the device that carries it out, and lands in the activity log. |
| **Reviewer** | In Auto, a model judges risky actions. It sees your messages, the project's settings and the action itself, never the agent's explanations, tool results or project files. |
| **Transport** | TLS 1.3 only, pinned Ed25519 device keys and a post-quantum key exchange (X25519MLKEM768). Unknown devices are refused in the handshake. |
| **Pairing** | A new device needs a yes on a device you already trust, and a separate permission before it can run anything on another one. |

Full access turns the sandbox off, only for a chat you started and only when
you choose it.

## Status

Aitvaras is a personal project in active development. The Mac app and the
server reached their first versions in December 2026. The Android app requires
Android 13 or later on a 64-bit ARM device; dictation also needs a processor
with ARMv8.2's dot product instructions.

| | |
| --- | --- |
| ✅ **Mac app and server** | Chats and subchats, git, memory, moving between devices, local models of your own model server |
| 🧪 **Android app** | Chats, approvals, memory, projects and settings; a signed APK in every release |
| 🚧 **In progress** | Installing local models and updating Claude Code and Codex from the app |
| 🔜 **Next** | One chat across all projects, calendars and mail, voice |
| 🗺️ **Later** | Meeting transcription, Windows and Linux desktop, iOS |

The [roadmap](docs/ROADMAP.md) has the details, and the
[changelog](CHANGELOG.md) what each version brought.

> [!NOTE]
> This is a rewrite. The first version, a local-first Mac assistant in Swift, is
> in git history at `f7ab356b`.

## Try it

You need an Apple Silicon Mac with macOS 27, and Claude Code or Codex.
[Installing Aitvaras](docs/INSTALL.md) covers the Mac app, the server and
pairing. To build and run a debug version from source (Xcode 27, Rust 1.92 and
`xcodegen`), with its database and settings in a folder of
its own (new projects still go to `~/Aitvaras/Projects`):

```sh
git clone https://github.com/leonardmo/Aitvaras.git
cd Aitvaras
make app-mac
AITVARAS_STATE_DIR="$HOME/aitvaras-try" open "apps/macos/.build-xcode/Build/Products/Debug/Aitvaras.app"
```

| Path | What's in it |
| --- | --- |
| [`core/`](core) | The Rust workspace: sync, mesh, policy, sandbox, agents, view models, `aitvarasd` |
| [`apps/macos/`](apps/macos) | The Mac app (SwiftUI, AppKit) |
| [`apps/android/`](apps/android) | The Android app (Kotlin, Jetpack Compose) |
| [`design/`](design) | Design tokens, component specs, visual catalog |
| [`docs/`](docs/README.md) | Decisions, architecture, feature docs, testing |

## How it's built

Several coding agents work on this repository in parallel, under rules made for
that. Every change goes through a pull request with a recorded review, and CI
runs the tests, screenshot comparisons and privacy checks. Security changes
also get attack tests. The rules are in [AGENTS.md](AGENTS.md), and
[CONTRIBUTING.md](CONTRIBUTING.md) covers the setup.

## The name

In Lithuanian folklore, an *aitvaras* is a small household dragon that lives
behind the hearth and brings its keeper what the house needs. It's also a good
wake word: a few clear syllables that rarely come up in conversation.

## License

The source is public for portfolio and review purposes. No license is granted;
all rights are reserved.
