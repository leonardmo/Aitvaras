# Changelog

Notable changes per release. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/) as described in D32
([docs/DECISIONS.md](docs/DECISIONS.md)).

## [Unreleased]

### Fixed

- A release becomes the latest one only when both the Mac app and the server
  are uploaded, so update checks can't fail on half a release.
- A server built from a checkout says so in its version (0.1.0+7) instead of
  reporting the release's.

## [0.1.0] - 2026-12-21

The first build of the rewrite (M1): a Rust core with a native Mac app
("Aitvaras Next") and the `aitvarasd` server. The frozen Swift app is no
longer released, and nothing is imported from it. Install it with
[docs/INSTALL.md](docs/INSTALL.md).

### Added

- **Chats with Claude Code and Codex** through the users' own CLI sign-ins:
  queue, Continue and Retry, usage limits and the context gauge in the
  composer, a model and effort per chat, switching the agent mid-chat with a
  catch-up handover, titles from the chat's own model, and archiving.
- **Readable answers:** Markdown blocks with native math, streamed in
  checkpoints, activity panels for a turn's work, Quick Look for files a chat
  names, and attachments (paste, drag, scaled screenshots).
- **Git in chats:** worktrees, Changes, commit, push and pull requests.
- **Project chats work together:** they see each other's running work, warn
  about overlapping edits, search earlier chats and start independent
  workers from an approval card. Find in a chat and search across chats.
- **Policy and safety:** one sandbox for every agent process, the Auto
  reviewer, warnings for risky commands, approval cards for agent
  configuration proposals, and the MCP gateway in every chat launch so
  Aitvaras's own tools reach every agent.
- **Memory:** a shared memory database with agent tools, memory lines with
  Undo in chats, and the Memory page.
- **Settings:** one registry and one Settings page.
- **Server and devices:** `aitvarasd` with Docker, `.deb` and systemd
  packaging; pairing that needs the user's OK on a second device; moving
  chats between devices; mirrors of every chat on every device, continued
  from any of them.
- **Updates:** one-button signed updates on the Mac through Sparkle, from
  self-signed releases on GitHub; a database backup before the Mac app
  migrates. After each update macOS asks once for the Mac password so the
  new version can open the keys the old one saved.
- CI on every PR, a recorded `review-pr` run per PR, shared agent rules
  (`AGENTS.md`), git hooks and `make` entry points.

## Initial public release - 2026-07-15

Initial public release of the Swift app.
