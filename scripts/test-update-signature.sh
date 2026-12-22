#!/usr/bin/env bash
# Tests that a release whose signature the installed copies would refuse is
# never written (#386): scripts/update-key.sh verify, the server's manifest
# (scripts/sign-update-manifest.sh) and the Mac feed (scripts/mac-appcast.sh,
# with a stand-in for Sparkle's signing tool).
# Throwaway keys only. Runs in CI ("Privacy & commit hygiene").
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
FAILED=0
ok() { echo "  ok    $1"; }
wrong() { echo "  WRONG $1" >&2; FAILED=1; }
# expect <pass|fail> <description> <text in the output> <command>...
expect() {
    local want=$1 what=$2 text=$3 got=pass out
    shift 3
    out=$("$@" 2>&1) || got=fail
    if [ "$got" = "$want" ] && [[ "$out" == *"$text"* ]]; then ok "$what"; else wrong "$what ($got: $out)"; fi
}
key="$root/scripts/update-key.sh"
openssl=$("$key" openssl)
"$openssl" genpkey -algorithm ed25519 -out "$tmp/good.pem"
"$openssl" genpkey -algorithm ed25519 -out "$tmp/other.pem"
good=$("$key" public < "$tmp/good.pem") other=$("$key" public < "$tmp/other.pem")
short=$(printf 'x%.0s' {1..31} | base64) long=$(printf 'x%.0s' {1..33} | base64)

echo "server manifest"
manifest="$tmp/aitvarasd-update.json"
printf '{"product":"aitvarasd","version":"0.2.0","assets":[]}\n' > "$manifest"
sign() { # <private key file> <public key of one build> [<of the other>]
    printf '%s' "$2" > "$tmp/x86_64.txt"
    printf '%s' "${3-$2}" > "$tmp/aarch64.txt"
    UPDATE_SIGNING_KEY=$(cat "$1") "$root/scripts/sign-update-manifest.sh" "$manifest" "$tmp/x86_64.txt" "$tmp/aarch64.txt"
}
none() { if [ -e "$manifest.sig" ]; then wrong "$1: no signature is left"; else ok "$1: no signature is left"; fi; }
expect pass "keys that belong together" "" sign "$tmp/good.pem" "$good"
signature=$(cat "$manifest.sig")
{ printf 'aitvaras-update-manifest-v1\n'; cat "$manifest"; } > "$tmp/message"
expect pass "the signature is over the context line and the manifest" "" "$key" verify "$good" "$signature" "$tmp/message"
expect fail "the manifest without the context line" "doesn't verify" "$key" verify "$good" "$signature" "$manifest"
sed 's/0\.2\.0/0.2.1/' "$tmp/message" > "$tmp/changed"
expect fail "a changed manifest" "doesn't verify" "$key" verify "$good" "$signature" "$tmp/changed"
expect fail "another key's signature" "doesn't verify" "$key" verify "$other" "$signature" "$tmp/message"
expect fail "a signature that isn't base64" "isn't an Ed25519 signature" "$key" verify "$good" "not a signature" "$tmp/message"
expect fail "an empty signature" "isn't an Ed25519 signature" "$key" verify "$good" "" "$tmp/message"
expect fail "a wrong public key" "doesn't verify" sign "$tmp/good.pem" "$other"
none "a wrong public key" # the good run above had left one
expect fail "only one build with a wrong public key" "aarch64.txt" sign "$tmp/good.pem" "$good" "$other"
none "only one build with a wrong public key"
expect fail "a build without a public key" "isn't a base64 32-byte key" sign "$tmp/good.pem" ""
expect fail "no key file" "usage" env UPDATE_SIGNING_KEY=x "$root/scripts/sign-update-manifest.sh" "$manifest"
expect fail "a key file that isn't there" "No such file" env UPDATE_SIGNING_KEY="$(cat "$tmp/good.pem")" \
    "$root/scripts/sign-update-manifest.sh" "$manifest" "$tmp/none.txt"
none "a key file that isn't there"
for bad in "not a key" "$short" "$long" "${good%=}" "$good$good" "${good:0:42}!="; do
    expect fail "a malformed public key: '${bad:0:12}…' (${#bad})" "isn't a base64 32-byte key" sign "$tmp/good.pem" "$bad"
done
printf 'not a key\n' > "$tmp/bad.pem"
expect fail "a malformed private key" "" sign "$tmp/bad.pem" "$good"
none "a malformed private key"

echo "Mac feed"
mkdir "$tmp/scripts"
cp "$root/scripts/mac-appcast.sh" "$key" "$tmp/scripts/"
printf '#!/bin/sh\necho "%s"\n' "$root/scripts/fixtures/sparkle-stand-in" > "$tmp/scripts/sparkle-tools.sh"
chmod +x "$tmp/scripts/sparkle-tools.sh"
export OPENSSL=$openssl
echo archive > "$tmp/app.zip"
feed() { # <private key file> <public key>
    rm -f "$tmp/feed.xml"
    SPARKLE_ED_KEY=$("$key" seed < "$1") UPDATE_PUBLIC_KEY=$2 "$tmp/scripts/mac-appcast.sh" \
        0.2.0 "$tmp/app.zip" https://example.org/app.zip app.example "$tmp/feed.xml"
}
expect pass "keys that belong together" "" feed "$tmp/good.pem" "$good"
if grep -q 'edSignature=' "$tmp/feed.xml"; then ok "the feed is written"; else wrong "the feed is written"; fi
expect fail "a wrong public key" "doesn't verify" feed "$tmp/good.pem" "$other"
if [ -e "$tmp/feed.xml" ]; then wrong "no feed is written"; else ok "no feed is written"; fi
expect fail "no public key" "UPDATE_PUBLIC_KEY is not set" feed "$tmp/good.pem" ""
expect fail "a malformed public key" "isn't a base64 32-byte key" feed "$tmp/good.pem" "$short"

echo "workflows"
# step <file> <text>: the workflow step that holds the text.
step() {
    awk -v text="$2" '
        /^      (- |#)/ { if (index(s, text)) print s; s = "" } { s = s $0 "\n" }
        END { if (index(s, text)) print s }' "$root/.github/workflows/$1"
}
holds() { if [[ "$2" == *"$3"* ]]; then ok "$1"; else wrong "$1"; fi; }
variable='UPDATE_PUBLIC_KEY: ${{ vars.AITVARASD_UPDATE_PUBLIC_KEY }}'
holds "the Mac feed is checked against the app's key" "$(step mac-release.yml scripts/mac-appcast.sh)" " $variable"
build=$(step server-release.yml "cargo build --release")
holds "the server's build gets the variable" "$build" "AITVARASD_$variable"
holds "and the same step records it" "$build" \
    "printf '%s' \"\$AITVARASD_UPDATE_PUBLIC_KEY\" > \"../dist/built-update-key-\$ARCH.txt\""
sign=$(step server-release.yml scripts/sign-update-manifest.sh)
for arch in x86_64 aarch64; do
    holds "the manifest is checked against the $arch build's key" "$sign" "artifacts/built-update-key-$arch.txt"
done

[ "$FAILED" -eq 0 ] && echo "✓ update signature tests passed"
exit "$FAILED"
