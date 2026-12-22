#!/usr/bin/env bash
# Builds the core for the Android app and generates its Kotlin bindings.
#
#   scripts/core-android.sh            build the shared library (debug, arm64)
#                                      and write the bindings
#   scripts/core-android.sh --release  the same with a release library
#   scripts/core-android.sh --check    fail if the checked-in bindings differ
#                                      from what the core generates
#
# The bindings are checked in (apps/android/core/src/main/kotlin), so reviews
# show API changes. The library goes to apps/android/core/src/main/jniLibs
# (ignored). CARGO_TARGET_DIR moves Cargo's build folder, for example to an
# external drive. The NDK is found through ANDROID_NDK_HOME, or as the newest
# one in the Android SDK (ANDROID_HOME).
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
core="$root/core"
module="$root/apps/android/core/src/main"
target="aarch64-linux-android"
# Keep in step with minSdk in apps/android/gradle/libs.versions.toml.
api=31
profile="debug"
mode="write"

for arg in "$@"; do
    case "$arg" in
        --release) profile="release" ;;
        --check) mode="check" ;;
        *) echo "unknown option: $arg" >&2; exit 2 ;;
    esac
done

sdk="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
ndk="${ANDROID_NDK_HOME:-}"
if [[ -z "$ndk" && -d "$sdk/ndk" ]]; then
    ndk="$sdk/ndk/$(ls "$sdk/ndk" | sort -V | tail -n 1)"
fi
tools=("$ndk"/toolchains/llvm/prebuilt/*/bin)
if [[ ! -x "${tools[0]}/$target$api-clang" ]]; then
    echo "No Android NDK found. Install one with Android Studio's SDK Manager, or set ANDROID_NDK_HOME." >&2
    exit 1
fi
bin="${tools[0]}"
export CC_aarch64_linux_android="$bin/$target$api-clang"
export CXX_aarch64_linux_android="$bin/$target$api-clang++"
export AR_aarch64_linux_android="$bin/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$bin/$target$api-clang"

cargo_profile=()
[[ "$profile" == "release" ]] && cargo_profile=(--release)

cd "$core"
cargo build --quiet --locked -p aitvaras-ffi --target "$target" ${cargo_profile[@]+"${cargo_profile[@]}"}
library="${CARGO_TARGET_DIR:-$core/target}/$target/$profile/libaitvaras_ffi.so"

out="$(mktemp -d)"
trap 'rm -rf "$out"' EXIT
cargo run --quiet --locked -p aitvaras-ffi --features bindgen --bin uniffi-bindgen -- \
    generate --library "$library" --language kotlin --no-format --out-dir "$out"

if [[ "$mode" == "check" ]]; then
    if ! diff -r "$out/uniffi" "$module/kotlin/uniffi" >/dev/null 2>&1; then
        diff -rq "$out/uniffi" "$module/kotlin/uniffi" || true
        echo "The Kotlin bindings are out of date: run scripts/core-android.sh and commit apps/android/core." >&2
        exit 1
    fi
    echo "Kotlin bindings are current."
    exit 0
fi

# Only what changed is replaced, so Gradle doesn't compile everything again.
if ! diff -r "$out/uniffi" "$module/kotlin/uniffi" >/dev/null 2>&1; then
    mkdir -p "$module/kotlin"
    rm -rf "$module/kotlin/uniffi"
    cp -R "$out/uniffi" "$module/kotlin/uniffi"
fi
mkdir -p "$module/jniLibs/arm64-v8a"
"$bin/llvm-strip" --strip-unneeded -o "$out/libaitvaras_ffi.so" "$library"
cmp -s "$out/libaitvaras_ffi.so" "$module/jniLibs/arm64-v8a/libaitvaras_ffi.so" ||
    cp "$out/libaitvaras_ffi.so" "$module/jniLibs/arm64-v8a/libaitvaras_ffi.so"
echo "Bindings written; library ($profile) in apps/android/core/src/main/jniLibs/."
