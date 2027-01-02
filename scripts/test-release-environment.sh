#!/usr/bin/env bash
# Tests scripts/release-environment.sh (#357) with throwaway keys and a
# stand-in for gh: only the right keys are sent, only into an environment
# limited to release tags, and no repository-wide copy goes before a release
# was signed without it. Runs in CI ("Privacy & commit hygiene").
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
FAILED=0
exec < /dev/null # where gh would ask for a password
ok() { echo "  ok    $1"; }
wrong() { echo "  WRONG $1" >&2; FAILED=1; }
is() { if [ "$2" = "$3" ]; then ok "$1"; else wrong "$1: '$2', not '$3'"; fi; }
expect() { # <pass|fail> <description> <text in the output> <command>...
    local want=$1 what=$2 text=$3 got=pass out
    shift 3
    out=$("$@" 2>&1) || got=fail
    if [ "$got" = "$want" ] && [[ "$out" == *"$text"* ]]; then ok "$what"; else wrong "$what ($got: $out)"; fi
}
openssl=$("$root/scripts/update-key.sh" openssl)
export P12=throwaway GH="$tmp/gh" REAL_OPENSSL="$openssl"
mkdir -p "$tmp/bin" "$GH/repo" "$GH/env"
for k in good other; do
    "$openssl" genpkey -algorithm ed25519 -out "$tmp/$k.pem"
    "$openssl" req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=$k" -keyout "$tmp/$k.key" -out "$tmp/$k.crt" 2>/dev/null
    "$openssl" pkcs12 -export -legacy -inkey "$tmp/$k.key" -in "$tmp/$k.crt" -out "$tmp/$k.p12" -passout env:P12
done
"$root/scripts/update-key.sh" public < "$tmp/good.pem" > "$GH/AITVARASD_UPDATE_PUBLIC_KEY"
"$openssl" x509 -in "$tmp/good.crt" -noout -fingerprint -sha1 | sed 's/.*=//' > "$GH/MAC_SIGNING_CERT_SHA1"
# openssl gets the .p12's password from the environment instead of the terminal.
cat > "$tmp/bin/openssl" <<'SH'
#!/bin/sh
if [ "$1" = pkcs12 ]; then exec "$REAL_OPENSSL" "$@" -passin env:P12; fi
exec "$REAL_OPENSSL" "$@"
SH
# Secrets are files named after them, holding the value; "<name> <time>" lists.
cat > "$tmp/bin/gh" <<'SH'
#!/usr/bin/env bash
case "$1 $2" in
    "repo view") echo example/app ;;
    "variable get") cat "$GH/$3" ;;
    "secret list") if [ "$3" = --env ]; then folder=env; else folder=repo; fi
        if [[ "$*" == *updatedAt* ]]; then for s in $(ls "$GH/env"); do echo "$s $(cat "$GH/set")"; done; else ls "$GH/$folder"; fi ;;
    "secret set") [ "$4 $5" = "--env release" ] || exit 1; cat > "$GH/env/$3" ;;
    "secret delete") [ $# -eq 3 ] || exit 1; rm "$GH/repo/$3" ;;
    "release view") echo v0.4.0 ;;
    "run list") cat "$GH/run-$4" ;;
    "api repos/"*/runs/*) cat "$GH/started-$(basename "$(dirname "$2")")" ;;
    "api --silent") case $4 in PUT) touch "$GH/made" ;; POST) echo "tag v*" > "$GH/rules" ;; esac ;;
    "api repos/"*contents*) base64 < "$GH/workflow" ;;
    "api repos/"*) [ -e "$GH/made" ] || exit 1; cat "$GH/rules" 2>/dev/null || true ;;
    *) exit 1 ;;
esac
SH
chmod +x "$tmp/bin/"*
run() { OPENSSL="$tmp/bin/openssl" PATH="$tmp/bin:$PATH" "$root/scripts/release-environment.sh" "$@"; }
yes_run() { echo y | run "$@"; }
held() { ls "$GH/$1" | tr '\n' ' '; }
for name in UPDATE_SIGNING_KEY MAC_SIGNING_P12 MAC_SIGNING_P12_PASSWORD PRIVACY_DENYLIST; do echo old > "$GH/repo/$name"; done
printf 'jobs:\n  a:\n    environment: release\n' > "$GH/workflow"

expect fail "no key before the environment" "no environment" run update-key "$tmp/good.pem"
touch "$GH/made"
expect fail "nor into one without a rule, as GitHub makes them" "is open to ''" run update-key "$tmp/good.pem"
echo "branch main,tag v*" > "$GH/rules"
expect fail "nor into one a branch may use" "is open to" run create
is "nothing was sent" "$(held env)" ""
rm "$GH/rules"
expect pass "the environment is made" "only tags v*" run create
expect pass "and again, with no change" "only tags v*" run create
expect fail "another update key" "isn't the key" run update-key "$tmp/other.pem"
expect fail "another Mac certificate" "not the release certificate" run mac "$tmp/other.p12"
expect fail "a wrong password" "doesn't open" env P12=wrong OPENSSL="$tmp/bin/openssl" PATH="$tmp/bin:$PATH" "$root/scripts/release-environment.sh" mac "$tmp/good.p12"
is "none of them was sent" "$(held env)" ""
expect fail "no password with a pipe behind it, which could show it" "without a pipe" env TYPED=throwaway OPENSSL="$tmp/bin/openssl" PATH="$tmp/bin:$PATH" \
    "$root/scripts/test-hidden-input.py" 0 bash -c "'$root/scripts/release-environment.sh' mac '$tmp/good.p12' | cat; exit \${PIPESTATUS[0]}"
expect pass "the update key" "✓" run update-key "$tmp/good.pem"
cmp -s "$tmp/good.pem" "$GH/env/UPDATE_SIGNING_KEY" && ok "as it is in the file" || wrong "as it is in the file"
expect fail "no deleting while one is missing" "Not in the environment yet: MAC_SIGNING_P12" yes_run finish
expect pass "the Mac certificate" "✓" run mac "$tmp/good.p12"
base64 --decode < "$GH/env/MAC_SIGNING_P12" | cmp -s - "$tmp/good.p12" && ok "the whole certificate" || wrong "the whole certificate"
# Mac and server ran first, then the keys were set, and only Android ran again.
for p in mac server android; do echo "$p" > "$GH/run-$p-release.yml"; echo 2027-01-10T10:00:00Z > "$GH/started-$p"; done
echo 2027-01-10T12:00:00Z > "$GH/set"
expect fail "no deleting before a release used them" "set after a part of v0.4.0 was signed" yes_run finish
echo 2027-01-10T13:00:00Z > "$GH/started-android"
expect fail "nor when only one platform used them" "set after a part of v0.4.0 was signed" yes_run finish
for p in mac server; do echo 2027-01-10T12:30:00Z > "$GH/started-$p"; done
: > "$GH/run-server-release.yml"
expect fail "nor when a platform didn't finish" "the server release of v0.4.0 didn't finish" yes_run finish
echo server > "$GH/run-server-release.yml"
echo "jobs:" > "$GH/workflow"
expect fail "nor after a release of the old workflows" "before the workflows used the environment" yes_run finish
printf 'jobs:\n  a:\n    environment: release\n' > "$GH/workflow"
expect fail "nor without a yes" "Nothing was changed" run finish < /dev/null
is "every copy is still there" "$(held repo)" "MAC_SIGNING_P12 MAC_SIGNING_P12_PASSWORD PRIVACY_DENYLIST UPDATE_SIGNING_KEY "
expect pass "then the copies go" "Only release tags" yes_run finish
is "and only those" "$(held repo)" "PRIVACY_DENYLIST "
expect pass "twice is fine" "Nothing is left" yes_run finish

[ "$FAILED" -eq 0 ] && echo "✓ release environment tests passed"
exit "$FAILED"
