#!/usr/bin/env bash
# Builds the core for the Mac app and generates its Swift bindings.
#
#   scripts/core-bindings.sh            build the static library (release,
#                                       arm64) and write the bindings
#   scripts/core-bindings.sh --debug    the same with a debug library
#   scripts/core-bindings.sh --check    fail if the checked-in bindings
#                                       differ from what the core generates
#
# The bindings are checked in (apps/macos/AitvarasMac/Sources), so the app builds
# and reviews show API changes without running this. The library goes to
# apps/macos/.build-rust/ (ignored), where the Swift package links it.
# CARGO_TARGET_DIR moves Cargo's build folder (make install-mac keeps one
# outside the worktree).
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
core="$root/core"
package="$root/apps/macos/AitvarasMac"
target="aarch64-apple-darwin"
profile="release"
mode="write"

for arg in "$@"; do
    case "$arg" in
        --debug) profile="debug" ;;
        --check) mode="check" ;;
        *) echo "unknown option: $arg" >&2; exit 2 ;;
    esac
done

cargo_profile=()
[[ "$profile" == "release" ]] && cargo_profile=(--release)

cd "$core"
# The app's deployment target, so the linker sees matching objects.
export MACOSX_DEPLOYMENT_TARGET=27.0
cargo build --quiet -p aitvaras-ffi --target "$target" ${cargo_profile[@]+"${cargo_profile[@]}"}
built="${CARGO_TARGET_DIR:-$core/target}/$target/$profile"
library="$built/libaitvaras_ffi.dylib"

out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
cargo run --quiet -p aitvaras-ffi --features bindgen --bin uniffi-bindgen -- \
    generate --library "$library" --language swift --no-format --out-dir "$out"

# Lay the output out as the Swift package expects: one Swift target with
# both generated files, one module per C header.
staged="$out/staged"
mkdir -p "$staged/AitvarasCore/Generated"
cp "$out"/*.swift "$staged/AitvarasCore/Generated/"
for header in "$out"/*FFI.h; do
    name="$(basename "$header" .h)"
    mkdir -p "$staged/$name"
    cp "$header" "$staged/$name/"
    cp "$out/$name.modulemap" "$staged/$name/module.modulemap"
done

compare() {
    diff -r "$staged/AitvarasCore/Generated" "$package/Sources/AitvarasCore/Generated" &&
        for dir in "$staged"/*FFI; do
            diff -r "$dir" "$package/Sources/$(basename "$dir")"
        done
}

if [[ "$mode" == "check" ]]; then
    if ! compare >/dev/null 2>&1; then
        compare || true
        echo "The Swift bindings are out of date: run scripts/core-bindings.sh and commit apps/macos/AitvarasMac/Sources." >&2
        exit 1
    fi
    echo "Swift bindings are current."
    exit 0
fi

# Only what changed is replaced: a new modification time alone makes Xcode
# and SwiftPM compile and link everything after it again.
if ! compare >/dev/null 2>&1; then
    rm -rf "$package/Sources/AitvarasCore/Generated"
    mkdir -p "$package/Sources/AitvarasCore"
    cp -R "$staged/AitvarasCore/Generated" "$package/Sources/AitvarasCore/Generated"
    for dir in "$staged"/*FFI; do
        rm -rf "$package/Sources/$(basename "$dir")"
        cp -R "$dir" "$package/Sources/$(basename "$dir")"
    done
fi
place() { cmp -s "$1" "$2" || cp "$1" "$2"; }

mkdir -p "$root/apps/macos/.build-rust"
place "$built/libaitvaras_ffi.a" "$root/apps/macos/.build-rust/libaitvaras_ffi.a"
cargo build --quiet -p aitvaras-tools --bin aitvaras-mcp --target "$target" ${cargo_profile[@]+"${cargo_profile[@]}"}
place "$built/aitvaras-mcp" "$root/apps/macos/.build-rust/aitvaras-mcp"
# The speech engine for dictation, built from source (aitvaras-dictate).
if [[ -d $root/core/bins/aitvaras-dictate ]]; then
    cargo build --quiet -p aitvaras-dictate --release --target "$target"
    place "${built%/*}/release/aitvaras-dictate" "$root/apps/macos/.build-rust/aitvaras-dictate"
fi
echo "Bindings written; library ($profile) in apps/macos/.build-rust/."
