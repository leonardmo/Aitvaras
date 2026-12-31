#!/usr/bin/env bash
# Tests scripts/dictate-build.sh (D40) with a stand-in repository and compiler
# in a cache of its own: nothing is downloaded or built.
set -euo pipefail
cd "$(dirname "$0")/.."
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX
work=$(mktemp -d "${TMPDIR:-/tmp}/aitvaras-test-dictate.XXXXXX")
trap 'rm -rf "$work"' EXIT
export AITVARAS_DICTATE_CACHE="$work/cache"
out="$work/out/aitvaras-dictate"

# GitHub's place is taken by a folder here.
repository="$work/github/example/engine"
mkdir -p "$repository" "$work/bin"
git_here() { git -C "$repository" -c user.name=test -c user.email=test@example.invalid "$@"; }
git_here init -q
echo good > "$repository/engine.txt"
git_here add engine.txt
git_here commit -qm good
good=$(git_here rev-parse HEAD)
git_here config uploadpack.allowAnySHA1InWant true
export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0="url.file://$work/github/.insteadOf" \
    GIT_CONFIG_VALUE_0="https://github.com/"

# "Builds" a program that is the source's text.
cat > "$work/bin/cmake" <<'CMAKE'
#!/usr/bin/env bash
set -eu
[ ! -e "$BROKEN" ] || { cat "$BROKEN"; exit 1; }
if [ "$1" = --build ]; then
    if [ -n "${SLOW:-}" ]; then
        touch "$SLOW.started"
        for _ in $(seq 200); do [ ! -e "$SLOW" ] || break; sleep 0.05; done
    fi
    cp "$2/source" "$2/aitvaras-dictate"
else
    # As the real one: a build folder belongs to one source folder.
    [ ! -e "$4/of" ] || [ "$(cat "$4/of")" = "$2" ] || { echo "error: made from another folder"; exit 1; }
    echo "$2" > "$4/of"
    for arg in "$@"; do case "$arg" in -DWHISPER_SOURCE=*) cat "${arg#*=}"/* > "$4/source" ;; esac; done
fi
CMAKE
chmod +x "$work/bin/cmake"
export BROKEN="$work/broken"

pin() { printf '{"repository":"example/engine","version":"1","commit":"%s"}' "$1" > "$work/pin.json"; }
build() { PATH="$work/bin:$PATH" scripts/dictate-build.sh --source "$work/pin.json" "$@" host "$out" > "$work/log" 2>&1; }
ok() { echo "✓ $1"; }
bad() { echo "✗ $1" >&2; cat "$work/log" >&2; exit 1; }

pin "$good"
mkdir -p "$work/out"
echo old > "$out"
code=0; build --cached || code=$?
[ $code -eq 3 ] && [ ! -e "$out" ] && [ ! -e "$work/cache/$good" ] || bad "--cached without the source"
ok "--cached without the source fetches nothing, takes an old program away and exits 3"

pin 0123456789012345678901234567890123456789
build && bad "another commit was accepted"
[ ! -e "$out" ] || bad "a program without its source"
ok "a commit the repository doesn't have stops the build"

pin main
build && bad "a branch was accepted"
ok "a branch in the commit's place stops the build"

pin "$good"
build && [ "$(cat "$out")" = good ] || bad "the pinned source"
ok "the pinned source is built"

echo changed > "$work/cache/$good/engine.txt"
echo planted > "$work/cache/$good/more.txt"
build --cached && [ "$(cat "$out")" = good ] || bad "a changed source was built"
ok "a source changed since is put back first"

# A folder that says it is something else is fetched again.
echo "ref: refs/heads/main" > "$work/cache/$good/.git/HEAD"
build && [ "$(cat "$out")" = good ] || bad "a source at another commit"
ok "a source at another commit is fetched again"

# One that is cleanly at another commit.
echo changed > "$work/cache/$good/engine.txt"
git -C "$work/cache/$good" -c user.name=test -c user.email=test@example.invalid commit -qam changed
build && [ "$(cat "$out")" = good ] || bad "a source with a commit of its own"
ok "a source with a commit of its own is fetched again"

printf '[status]\n\tshowUntrackedFiles = no\n' > "$work/gitconfig"
echo planted > "$work/cache/$good/more.txt"
GIT_CONFIG_GLOBAL="$work/gitconfig" build --cached && [ "$(cat "$out")" = good ] || bad "a file git was told not to list"
ok "the user's git settings don't hide an added file"

mkdir -p "$work/other/core/crates/aitvaras-dictation" "$work/other/scripts"
cp scripts/dictate-build.sh "$work/other/scripts/"
cp -R core/crates/aitvaras-dictation/engine "$work/other/core/crates/aitvaras-dictation/"
PATH="$work/bin:$PATH" "$work/other/scripts/dictate-build.sh" --source "$work/pin.json" --cached host \
    "$work/other/out" > "$work/log" 2>&1 && build --cached || bad "two worktrees with one cache"
ok "two worktrees build from one cache"

for round in 1 2 3 4 5 6 7 8 9 10; do
    rm -rf "$work/cache"
    runs=()
    for run in 1 2 3; do
        PATH="$work/bin:$PATH" scripts/dictate-build.sh --source "$work/pin.json" host "$work/at-once/$run" \
            > "$work/log.$run" 2>&1 & runs+=($!)
    done
    codes=() wrong=
    for run in 1 2 3; do
        code=0; wait "${runs[$((run - 1))]}" || code=$?
        codes+=($code)
        [ $code -eq 0 ] && [ "$(cat "$work/at-once/$run")" = good ] || wrong=1
    done
    if [ -n "$wrong" ]; then
        { for run in 1 2 3; do echo "run $run: exit code ${codes[$((run - 1))]}"; cat "$work/log.$run"; done
          ls -laR "$work/cache" | head -60; } > "$work/log" 2>&1
        bad "runs at once, round $round"
    fi
done
[ "$(ls "$work/cache")" = "$good" ] || bad "something was left in the cache"
ok "runs at once share one source"

# Ubuntu 26.04's mkdir can succeed on a folder another run has just made.
rm -rf "$work/cache"
mkdir -p "$work/cache/$good.lock"
real=$(command -v mkdir)
printf '#!/usr/bin/env bash\n"%s" "$@" 2>/dev/null || [ -d "${!#}" ]\n' "$real" > "$work/bin/mkdir"
chmod +x "$work/bin/mkdir"
build & second=$!
sleep 1
[ ! -e "$work/cache/$good" ] && [ -d "$work/cache/$good.lock" ] || bad "two runs held the lock"
rmdir "$work/cache/$good.lock"
wait $second && [ "$(cat "$out")" = good ] || bad "a run that waited for the lock"
rm "$work/bin/mkdir"
ok "only one run holds the lock"

# While the first run builds, another holds the lock.
rm -rf "$work/cache"
SLOW="$work/slow" build & first=$!
for _ in $(seq 200); do [ ! -e "$work/slow.started" ] || break; sleep 0.05; done
[ -e "$work/slow.started" ] || bad "the first run didn't get to its build"
mkdir "$work/cache/$good.lock"
touch "$work/slow"
wait $first && [ -d "$work/cache/$good.lock" ] || bad "a run took another one's lock away"
rmdir "$work/cache/$good.lock"
ok "a run leaves another one's lock alone"

# Git fails for a moment when asked what is there.
real=$(command -v git)
cat > "$work/bin/git" <<GIT
#!/usr/bin/env bash
case " \$* " in *" \${FAILS:-rev-parse} "*) exit 128 ;; esac
exec "$real" "\$@"
GIT
chmod +x "$work/bin/git"
touch "$work/cache/$good/.git/kept"
build && [ -e "$work/cache/$good/.git/kept" ] || bad "a good source was replaced or not found"
ok "a good source stays when git can't say what it is"

echo planted > "$work/cache/$good/engine.txt"
rm -f "$out"
FAILS=status build --cached && bad "a source git can't check was built"
[ ! -e "$out" ] || bad "a program from a source git can't check"
rm "$work/bin/git"
# Deleting the folder was interrupted.
rm -rf "$work/cache/$good/.git/objects"
build --cached && bad "what is left of a source was built"
[ ! -e "$out" ] || bad "a program from what is left of a source"
ok "a source git can't check is never built"

# Git ends without a message.
rm -rf "$work/cache"
printf '#!/usr/bin/env bash\nexit 7\n' > "$work/bin/git"
chmod +x "$work/bin/git"
build && bad "a git that fails"
grep -q "stopped at line [0-9]* with exit code 7" "$work/log" || bad "a silent end"
rm "$work/bin/git"
ok "no command ends it without a word"

# From a good source again, so it is the compiler that fails.
rm -rf "$work/cache"
build || bad "the source before a broken build"
touch "$BROKEN"
build && bad "a broken build passed"
grep -q "the build failed" "$work/log" || bad "a broken build without a word"
echo "error: broken" > "$BROKEN"
build && bad "a broken build passed"
grep -q "error: broken" "$work/log" || bad "the compiler's error isn't shown"
ok "a broken build stops and says why"
