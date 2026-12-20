#!/usr/bin/env bash
# Reads the Ed25519 update key (PEM, as `openssl genpkey -algorithm ed25519`
# writes it and the UPDATE_SIGNING_KEY secret holds it) on stdin and prints
# it in the base64 raw form other tools use (D32, #148):
#   seed    the 32-byte private seed, for Sparkle's sign_update
#   public  the 32-byte public key: SUPublicEDKey and the
#           AITVARASD_UPDATE_PUBLIC_KEY variable
# The output is a secret for `seed`; pipe it on, don't store it.
set -euo pipefail
case "${1:-}" in
    seed) openssl pkey -outform DER | tail -c 32 | base64 ;;
    public) openssl pkey -pubout -outform DER | tail -c 32 | base64 ;;
    *) echo "usage: $0 seed|public < key.pem" >&2; exit 64 ;;
esac
