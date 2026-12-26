# Mac app (new) rules

The rewrite's Mac app (D3). It runs next to the frozen Swift app as
"Aitvaras" (`app.aitvaras.next`, state in
`~/Library/Application Support/Aitvaras Next`, the folder keeps the app's earlier name).

## Layout

- `AitvarasMac/` is a Swift package with all the code:
  - `Sources/AitvarasCore/Generated/`: Swift bindings generated from the
    core. Never edit; run `make bindings` and commit the result. CI fails
    when they don't match the core (`make bindings-check`).
  - `Sources/AitvarasCore/Screens/`: the Swift half of the screen protocol
    (D29), written once: `KeyedList`, `ActivityWindow`, `PatchFeed`.
  - `Sources/AitvarasMacUI/`: screens, the session and Apple capability
    implementations.
  - `Sources/AitvarasTokens/`: a symlink to `design/generated/swift`.
- `App/` is only the entry point; `project.yml` generates the Xcode project
  (gitignored).

A change to what the user sees starts in the spec and reaches the Android app
too, or the PR says `Not on Android:` with the issue, or the spec section that says why (`AGENTS.md`, "One design,
every app").

## Commands

- `make test-mac`: builds the core library and runs the package tests.
- `make app-mac`: generates the project and builds the app.
- Run it in an isolated profile, never the default one:
  `AITVARAS_STATE_DIR=$(mktemp -d) AITVARAS_DISABLE_EXTERNAL_INTEGRATIONS=1 open "apps/macos/.build-xcode/Build/Products/Debug/Aitvaras.app"`
  Adding a device asks for Touch ID there too; in a Debug build,
  `AITVARAS_FAKE_USER_CHECK=confirm` (or `cancel`) answers instead.

## Rules

- State lives in the core. The app keeps only pixels: scroll position,
  focus, selection. A new screen is a Rust view model plus a SwiftUI view
  and a one-line `KeyedListPatch` or `PatchFeed` conformance.
- No database or file access on the main thread. Core calls are async or
  return at once; listener batches arrive through `PatchFeed`.
- The window opens only with content (`AppSession.firstContent`), never with
  a spinner, or after 3 seconds at the latest, so a slow or failing screen
  never hides the app; that screen fills in when it arrives. The one
  exception is the small "Updating your data…" window, when a migration
  takes longer than a second (`UpdateNotice`).
- An error never ends the app. A failed start keeps the launch window open with
  Try Again (`LaunchWindow`); after a crash `CrashWatch`, a second process of
  the same program, opens the app again
  (`design/components/launch-and-notices.md`).
- Long lists are windowed `NSTableView`s that follow the scroll rule
  (`docs/features/chat.md`, "Following"). The activity list has fixed row
  heights, so resizing measures nothing. Transcript rows differ in height:
  each is measured once per width from the same `RowLayout` the row view
  draws, and a resize re-measures only the window's rows.
  `ScrollRuleTests` and `TranscriptScrollTests` check the rule pixel-exact
  and count measurements. Keep them green.
- Approval cards never time out, and the app never answers one by itself. Only
  the core does, for the ordinary ones, when the user picks Full access (D14).
