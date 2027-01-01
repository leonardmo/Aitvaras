# Android app rules

Kotlin and Jetpack Compose over the Rust core (D3). How it looks and moves is
in `design/components/android.md`; everything not said there follows the
component's own spec, which the Mac app follows too.

## Layout

- `core/`: the core as an Android library. `src/main/kotlin/uniffi/` is
  generated: never edit it; run `make bindings-android` and commit the result.
  The library itself (`src/main/jniLibs/`) is ignored. arm64 only.
- `app/`: one activity.
  - `session/`: what the app knows, fed by the core's listeners. No Compose
    layout here, so it can be tested on the JVM.
  - `device/`: what only Android has: Keystore, the user's check,
    permissions, notifications, files from other apps.
  - `ui/`: screens. Shared rows, sheets and dialogs are in `ui/Parts.kt`.
- Colors, sizes, text and motion come from `design/generated/kotlin` (`make tokens`;
  an animation the choreography names uses its track, `AitvarasMotion`),
  symbols from `design/scripts/android-symbols.mjs`.

A change to what the user sees starts in the spec and reaches the Mac app in
the same PR, unless a section of the spec says why it differs on purpose; an
issue for later is not enough (`AGENTS.md`, "One design, every app").
For something new on the screen, look first at how the Mac shows it.

## Commands

- `make bindings-android` builds the core and its bindings (needs the NDK).
- `make dictate-android` builds the speech engine; without it the app has no mic.
- `make test-android`, `make app-android`.
- `make release-android` builds the shrunk release, unsigned. The release key is the
  maintainer's: never run `scripts/android-key.sh` or `make install-android`; test with
  throwaway keys (`docs/TESTING.md`, "Android updates").
- `AITVARAS_ANDROID_BUILD_DIR` and `CARGO_TARGET_DIR` move the build output
  elsewhere.
- Try it on an emulator with a throwaway server: `aitvarasd` with its own
  `AITVARAS_STATE_DIR` on another port. The emulator reaches the computer's
  loopback at `10.0.2.2`. Never pair it with a real device.

## Rules

- State lives in the core. `Session` holds what the screens show and is used
  on the main thread only; the core calls listeners on its own threads.
- An error never ends the app. Background work runs in the app's scope, whose
  handler (`contained`) tells the user; a failed start shows `StartProblemPage`;
  after a crash `Crashes` opens the app again. An error's own text may quote a
  chat, so it is never shown or logged: `words()` and `place()`.
- No agent runs on the phone until #110 is decided. Chats, their files and
  their approvals belong to the device that runs them: ask that device
  (`PairedDevice.core`), not this phone's core.
- The device key is in the Keystore and never leaves it; no backup, no device
  transfer, no cleartext traffic.
- Whatever lets a device in or lets one use another asks for the user's check
  first (`confirmUser`), each time.
- A notification never approves anything and hides its text on the lock
  screen.
- A name, link or file from another app or device is outside input: file names
  go through `SharedFiles.safeName`, sign-in links open only over https.
- Text follows the system's font size. Every button is at least
  `control.touch` high, and nothing may be cut off at 200%.
- An approval is answered by its buttons only, never by a swipe or Back.
