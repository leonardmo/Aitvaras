#!/usr/bin/env bash
# Tests scripts/pi-bundle.sh (#512) with stand-in release files in a cache of
# its own: nothing is downloaded, and the real pin is only read.
set -euo pipefail
cd "$(dirname "$0")/.."
work=$(mktemp -d "${TMPDIR:-/tmp}/aitvaras-test-pi.XXXXXX")
trap 'rm -rf "$work"' EXIT
export AITVARAS_PI_CACHE="$work/cache"
version=$(scripts/pi-bundle.sh --version)
out="$work/out/pi"
target=linux-x86_64
mkdir -p "$work/cache" "$work/bin"
sum() { shasum -a 256 "$1" 2>/dev/null | cut -d' ' -f1; }
command -v shasum >/dev/null || sum() { sha256sum "$1" | cut -d' ' -f1; }

# Stands in for curl: "downloads" $work/served, and says that it ran.
cat > "$work/bin/curl" <<'CURL'
#!/bin/sh
touch "$PI_TEST/asked"
while [ $# -gt 0 ]; do [ "$1" = -o ] && out=$2; shift; done
cp "$PI_TEST/served" "$out"
CURL
chmod +x "$work/bin/curl"

# A release file of `version` in $work/good, changed by the commands in $1.
release() {
    rm -rf "$work/make"
    mkdir -p "$work/make/pi/theme"
    printf '#!/bin/sh\necho %s\n' "$version" > "$work/make/pi/pi"
    chmod 755 "$work/make/pi/pi"
    printf '{"version":"%s"}' "$version" > "$work/make/pi/package.json"
    echo '{}' > "$work/make/pi/theme/dark.json"
    (cd "$work/make" && eval "${1:-:}")
    tar -czf "$work/good" -C "$work/make" $(ls -A "$work/make")
}
pin() { # <sha256>
    printf '{"version":"%s","repository":"example/pi","files":{"%s":{"name":"pi.tar.gz","sha256":"%s"}}}' \
        "$version" "$target" "$1" > "$work/pin.json"
}
bundle() { PI_TEST="$work" PATH="$work/bin:$PATH" scripts/pi-bundle.sh --release "$work/pin.json" "$@" > "$work/log" 2>&1; }
fresh() { rm -rf "$work/cache"/* "$work/out" "$work/asked"; }
ok() { echo "✓ $1"; }
bad() { echo "✗ $1" >&2; cat "$work/log" >&2; exit 1; }
nothing() { [ ! -e "$out" ] && [ -z "$(ls -A "$work/out" 2>/dev/null)" ]; }

release
pin "$(sum "$work/good")"

fresh; cp "$work/good" "$work/served"
bundle "$target" "$out" && [ -x "$out/pi" ] && [ -f "$out/theme/dark.json" ] && [ -f "$out/NOTICES.txt" ] \
    || bad "the pinned file"
ok "the pinned file is fetched and unpacked, with its notices"
rm "$work/asked"; mkdir "$out/stale"
bundle --cached "$target" "$out" && [ ! -e "$work/asked" ] && [ ! -e "$out/stale" ] || bad "from the cache"
ok "a second time comes from the cache and replaces the folder"

fresh; { cat "$work/good"; echo; } > "$work/served"
if bundle "$target" "$out"; then bad "a changed file was unpacked"; fi
nothing && grep -q "not the pinned" "$work/log" && [ -z "$(ls -A "$work/cache")" ] || bad "a changed file"
ok "a file with another hash stops the build and is kept nowhere"

fresh; cp "$work/good" "$work/served"
echo tampered > "$work/cache/$version-pi.tar.gz"
if bundle --cached "$target" "$out"; then bad "a changed cache was used"; fi
nothing && [ ! -e "$work/asked" ] || bad "a changed cache"
bundle "$target" "$out" && [ -e "$work/asked" ] || bad "a changed cache is fetched again"
ok "a changed file in the cache is never used"

rm -rf "$work/cache"/*; rm "$work/asked"
code=0; bundle --cached "$target" "$out" || code=$?
[ "$code" = 3 ] && nothing && [ ! -e "$work/asked" ] && grep -q "make pi" "$work/log" || bad "without the file"
ok "without the file --cached downloads nothing, says how to get it and exits 3"

refused() { # <what> <change>
    release "$2"; pin "$(sum "$work/good")"; fresh; cp "$work/good" "$work/served"
    if bundle "$target" "$out"; then bad "$1 was unpacked"; fi
    nothing || bad "$1 left something"
    ok "refused: $1"
}
refused "another version" 'printf "{\"version\":\"0.0.1\"}" > pi/package.json'
refused "a link" 'ln -s /bin/sh pi/sh'
refused "a second folder" 'mkdir other && touch other/x'
refused "no program" 'rm pi/pi'

release; pin "$(sum "$work/good")"; fresh
if bundle windows-x86_64 "$out"; then bad "an unknown platform"; fi
nothing || bad "an unknown platform"
ok "refused: a platform without a pin"

# The real pin: a complete entry for each platform Aitvaras ships on.
jq -e '[.files["macos-aarch64","linux-x86_64","linux-aarch64"] | (.sha256 | test("^[0-9a-f]{64}$")) and (.name | endswith(".tar.gz"))] | all' \
    core/crates/aitvaras-agents/pi/release.json > /dev/null || bad "the pin"
ok "the pin has a file and a hash for every platform"
