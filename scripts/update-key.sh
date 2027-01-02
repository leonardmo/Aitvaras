#!/usr/bin/env bash
# The Ed25519 update key (D32, #148) in the forms the tools need. Reads the
# key as PEM (as `openssl genpkey -algorithm ed25519` writes it and the
# UPDATE_SIGNING_KEY secret holds it) on stdin:
#   seed     the base64 32-byte private seed, for Sparkle's sign_update.
#            A secret: pipe it on, don't store it.
#   public   the base64 32-byte public key: SUPublicEDKey and the
#            AITVARASD_UPDATE_PUBLIC_KEY variable
#   verify <public key> <signature> <file>   (no input) checks the base64
#            Ed25519 signature of the file against the base64 public key, as
#            the installed apps will. Fails for a malformed key too.
#   check <public key>   (no input) fails unless it is a base64 32-byte key
#   openssl  (no input) prints an OpenSSL that knows Ed25519; macOS's own
#            LibreSSL doesn't. Set OPENSSL to choose one.
set -euo pipefail

find_openssl() {
    local candidate
    for candidate in "${OPENSSL:-}" openssl /opt/homebrew/opt/openssl@3/bin/openssl \
        /usr/local/opt/openssl@3/bin/openssl; do
        [ -n "$candidate" ] || continue
        if "$candidate" genpkey -algorithm ed25519 >/dev/null 2>&1; then
            command -v "$candidate"
            return
        fi
    done
    echo "No OpenSSL with Ed25519 found (brew install openssl@3, or set OPENSSL)." >&2
    exit 1
}

# Decodes base64 $1 to file $3 if it is exactly $2 bytes in canonical form.
decode() {
    printf '%s' "$1" | base64 --decode > "$3" 2>/dev/null || return 1
    [ "$(wc -c < "$3")" -eq "$2" ] && [ "$(base64 < "$3" | tr -d '\n')" = "$1" ]
}

check() {
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    decode "$1" 32 "$work/raw" || { echo "The public update key isn't a base64 32-byte key." >&2; exit 1; }
}

verify() {
    local tool
    tool=$(find_openssl)
    work=$(mktemp -d) # global: the trap runs after this function
    trap 'rm -rf "$work"' EXIT
    decode "$1" 32 "$work/raw" || { echo "The public update key isn't a base64 32-byte key." >&2; exit 1; }
    decode "$2" 64 "$work/signature" || { echo "That isn't an Ed25519 signature." >&2; exit 1; }
    # The key as DER: the fixed header for Ed25519, then the 32 bytes.
    { printf '\x30\x2a\x30\x05\x06\x03\x2b\x65\x70\x03\x21\x00'; cat "$work/raw"; } > "$work/key"
    "$tool" pkeyutl -verify -rawin -pubin -keyform DER -inkey "$work/key" \
        -sigfile "$work/signature" -in "$3" >/dev/null 2>&1 \
        || { echo "The signature doesn't verify with the public update key: the two halves of the key don't belong together, or the file changed." >&2; exit 1; }
}

case "${1:-}" in
    openssl) find_openssl ;;
    seed) "$(find_openssl)" pkey -outform DER | tail -c 32 | base64 ;;
    public) "$(find_openssl)" pkey -pubout -outform DER | tail -c 32 | base64 ;;
    verify)
        [ $# -eq 4 ] || { echo "usage: $0 verify <public key> <signature> <file>" >&2; exit 64; }
        verify "$2" "$3" "$4"
        ;;
    check) check "${2:-}" ;;
    *) echo "usage: $0 seed|public < key.pem, $0 check <public key>, $0 verify <public key> <signature> <file>, or $0 openssl" >&2; exit 64 ;;
esac
