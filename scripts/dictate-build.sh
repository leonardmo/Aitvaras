#!/usr/bin/env bash
# Builds aitvaras-dictate, the speech engine's program (D40), from
# whisper.cpp's source at the commit pinned in
# core/crates/aitvaras-dictation/engine/source.json. Nothing prebuilt is
# downloaded. Git names a commit by its content, so another source can't come
# under the pinned one.
#
#   scripts/dictate-build.sh <target> <file>            fetch if needed, build
#   scripts/dictate-build.sh --cached <target> <file>   never fetch: without the
#                                                       source, say so and exit 3
#
# <target> is macos-aarch64, android-aarch64 (needs the NDK) or host. The source
# stays in the user's cache (AITVARAS_DICTATE_CACHE moves it), the build in
# <file>.build.
# --source <json> before the rest names another pin (for tests).
set -euo pipefail
# No command ends the script without a word. Without set -E: the Mac's bash 3.2
# would then also report failures in $( ) that are handled.
trap 'echo "✗ Speech engine: stopped at line $LINENO with exit code $?" >&2' ERR

root=$(cd "$(dirname "$0")/.." && pwd)
engine="$root/core/crates/aitvaras-dictation/engine"
pin="$engine/source.json"
cached=
die() { echo "✗ Speech engine: $*" >&2; exit 1; }

if [ "${1:-}" = --source ]; then
    pin=${2:?file}
    shift 2
fi
if [ "${1:-}" = --cached ]; then
    cached=1
    shift
fi
[ $# -eq 2 ] || { echo "usage: $0 [--cached] <target> <file>" >&2; exit 2; }
target=$1
out=$2

repository=$(jq -er .repository "$pin")
version=$(jq -er .version "$pin")
commit=$(jq -er .commit "$pin")
printf '%s' "$repository" | grep -Eq '^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$' || die "not a repository: $repository"
printf '%s' "$commit" | grep -Eq '^[0-9a-f]{40}$' || die "not a commit: $commit"

if [ "$(uname)" = Darwin ]; then
    cache=${AITVARAS_DICTATE_CACHE:-$HOME/Library/Caches/aitvaras/dictate}
else
    cache=${AITVARAS_DICTATE_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/aitvaras/dictate}
fi
source="$cache/$commit"

# Without the variables a git hook sets, which name another repository.
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX
# Read from the file, not asked of git: this decides whether a folder that
# another run may be building from is replaced.
fetched() { [ "$(cat "$source/.git/HEAD" 2>/dev/null)" = "$commit" ]; }
if ! fetched; then
    if [ -n "$cached" ]; then
        rm -f "$out"
        echo "The speech engine is missing: this build has no dictation. To add it (about 30 MB of source from GitHub): make $([ "$target" = android-aarch64 ] && echo dictate-android || echo dictate)" >&2
        exit 3
    fi
    # Two worktrees may do this at once: one fetches, the others wait.
    mkdir -p "$cache"
    part=
    waited=0
    while ! fetched; do
        # The shell makes the file only if there is none. Not mkdir: the one in
        # Ubuntu 26.04 (Rust coreutils) also succeeds when another run makes
        # the folder in the same moment.
        if (set -C; : > "$source.lock") 2>/dev/null; then
            trap 'rm -rf "$part" "$source.lock"' EXIT
            if ! fetched; then
                part=$(mktemp -d "$cache/part.XXXXXX")
                git -C "$part" init -q
                # Nothing of git's goes on in the folder afterwards.
                git -C "$part" config gc.auto 0
                git -C "$part" config maintenance.auto false
                git -C "$part" fetch -q --depth 1 "https://github.com/$repository" "$commit" \
                    || die "can't fetch $repository $version"
                git -C "$part" checkout -q --detach "$commit"
                rm -rf "$source"
                mv "$part" "$source"
                fetched || die "the fetched source isn't at $commit"
            fi
            # From here on the lock may be another run's.
            trap - EXIT
            rm -rf "$source.lock"
        else
            [ $waited -lt 1200 ] || die "another run holds $source.lock; delete it if none does"
            waited=$((waited + 1))
            sleep 0.1
        fi
    done
fi
# As it was committed, whatever happened to the folder since.
# When git can't tell, nothing is built: no answer isn't "unchanged".
state() { GIT_OPTIONAL_LOCKS=0 git -C "$source" status --porcelain --ignored --untracked-files=normal; }
changes=$(state) || { sleep 0.5; changes=$(state); } || { sleep 2; changes=$(state); } \
    || die "git can't check $source; delete it if no other run uses it"
if [ -n "$changes" ]; then
    git -C "$source" reset -q --hard "$commit"
    git -C "$source" clean -fdxq
fi

command -v cmake >/dev/null || die "CMake is missing (brew install cmake)"
options=(-DCMAKE_BUILD_TYPE=Release "-DWHISPER_SOURCE=$source")
case "$target" in
    macos-aarch64)
        # The oldest Mac with Apple silicon.
        options+=(-DCMAKE_OSX_ARCHITECTURES=arm64 -DCMAKE_OSX_DEPLOYMENT_TARGET=27.0
            -DGGML_CPU_ARM_ARCH=armv8.4-a+dotprod+fp16)
        ;;
    android-aarch64)
        sdk="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
        ndk="${ANDROID_NDK_HOME:-}"
        if [ -z "$ndk" ] && [ -d "$sdk/ndk" ]; then
            ndk="$sdk/ndk/$(ls "$sdk/ndk" | sort -V | tail -n 1)"
        fi
        [ -f "$ndk/build/cmake/android.toolchain.cmake" ] || die "no Android NDK found (ANDROID_NDK_HOME)"
        # Keep in step with minSdk in apps/android/gradle/libs.versions.toml.
        options+=("-DCMAKE_TOOLCHAIN_FILE=$ndk/build/cmake/android.toolchain.cmake" -DANDROID_ABI=arm64-v8a
            -DANDROID_PLATFORM=android-33 -DANDROID_STL=c++_static
            # Without the names of its functions it is a tenth of the size.
            -DCMAKE_EXE_LINKER_FLAGS=-s
            # What it needs of the processor is in SpeechEngine.kt too: other phones get no mic.
            -DGGML_CPU_ARM_ARCH=armv8.2-a+dotprod+fp16)
        ;;
    host) ;;
    *) die "unknown target $target" ;;
esac

# Next to what it makes, so each worktree has its own: CMake ties a build to
# the folder of engine/, and it goes with the worktree.
build="$out.build/$target-$commit"
mkdir -p "$build"
log="$build/build.log"
{ cmake -S "$engine" -B "$build" "${options[@]}" \
    && cmake --build "$build" --target aitvaras-dictate --parallel "${CARGO_BUILD_JOBS:-4}"; } > "$log" 2>&1 \
    || { grep -E 'error|Error' "$log" | head -20 >&2 || tail -20 "$log" >&2; die "the build failed: $log"; }

mkdir -p "$(dirname "$out")"
if ! cmp -s "$build/aitvaras-dictate" "$out"; then
    cp "$build/aitvaras-dictate" "$out.part"
    mv -f "$out.part" "$out"
fi
echo "Speech engine (whisper.cpp $version, $target): $out"
