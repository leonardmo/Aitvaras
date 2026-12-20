#!/usr/bin/env bash
# The Ed25519 update key (D32, #148) in the forms the tools need. Reads the
# key as PEM (as `openssl genpkey -algorithm ed25519` writes it and the
# UPDATE_SIGNING_KEY secret holds it) on stdin:
#   seed     the base64 32-byte private seed, for Sparkle's sign_update.
#            A secret: pipe it on, don't store it.
#   public   the base64 32-byte public key: SUPublicEDKey and the
#            AITVARASD_UPDATE_PUBLIC_KEY variable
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

case "${1:-}" in
    openssl) find_openssl ;;
    seed) "$(find_openssl)" pkey -outform DER | tail -c 32 | base64 ;;
    public) "$(find_openssl)" pkey -pubout -outform DER | tail -c 32 | base64 ;;
    *) echo "usage: $0 seed|public < key.pem, or $0 openssl" >&2; exit 64 ;;
esac
