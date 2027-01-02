#!/usr/bin/env bash
# The Android app's release key (D32), for the maintainer, once. In this order:
#
#   scripts/android-key.sh create            makes the key
#   scripts/android-key.sh backup <folder>   copies it there and checks the copy
#   scripts/android-key.sh github            hands it to the release workflow
#
# Android takes an update only from the key that signed the installed app. If
# the key or its password is lost, nobody can update: everyone has to remove
# the app, install it again and pair again. Nobody can restore it, also not
# Google. So back it up twice, apart from each other, before the first release.
#
# The password goes straight to keytool and gh, which ask for it in the
# terminal. This script never reads it, and no agent runs this for you.
#
# Settings (environment):
#   AITVARAS_ANDROID_KEYSTORE  the key (default ~/.aitvaras-signing/android.p12);
#                              its certificate's SHA-256, which isn't secret,
#                              is in a file beside it, named .sha256
set -euo pipefail
keystore=${AITVARAS_ANDROID_KEYSTORE:-$HOME/.aitvaras-signing/android.p12}
environment=release
die() { echo "✗ $*" >&2; exit 1; }
# Hides what is typed from before the password is announced until this ends:
# keytool, apksigner, openssl and gh hide it only from their own prompt on, and
# somebody may paste it a moment earlier.
hide() { [ ! -t 0 ] || stty -echo; }
# A password pasted twice must not reach the shell: what nobody read is dropped.
show() { [ ! -t 0 ] || { perl -MPOSIX -e 'tcflush(0, TCIFLUSH)'; stty echo; }; }
trap show EXIT
say() { printf '\n== %s\n' "$*"; }
case $keystore in /*) ;; *) die "AITVARAS_ANDROID_KEYSTORE must be an absolute path: $keystore" ;; esac
[ ! -t 0 ] || [ -t 1 ] || die "Run this without a pipe or a file behind it: the password would be shown while you type."
keytool -help > /dev/null 2>&1 || die "No keytool: install a JDK (brew install openjdk@21)."

# Asks for the password; fails if it doesn't open the key. keytool hides what is
# typed only while it writes to the terminal, so nothing may capture its output:
# the certificate's SHA-256 is in `found`, not printed.
certificate() { # <keystore>
    local der
    der=$(mktemp "${TMPDIR:-/tmp}/aitvaras-certificate.XXXXXX")
    if keytool -exportcert -keystore "$1" -storetype PKCS12 -alias aitvaras -file "$der" && [ -s "$der" ]; then
        found=$(openssl dgst -sha256 "$der" | sed 's/^.*= *//')
        rm -f "$der"
        [[ "$found" =~ ^[0-9a-f]{64}$ ]]
    else
        rm -f "$der"
        return 1
    fi
}
pinned() {
    local value
    value=$(cat "$keystore.sha256" 2>/dev/null) || die "No $keystore.sha256 (scripts/android-key.sh create writes it)."
    [[ "$value" =~ ^[0-9a-f]{64}$ ]] || die "$keystore.sha256 isn't a SHA-256"
    printf '%s' "$value"
}
released() { # the certificate GitHub has; empty without one, fails if GitHub can't be asked
    local all
    all=$(gh variable list --json name,value --jq '.[] | select(.name == "ANDROID_SIGNING_CERT_SHA256").value') || return 1
    printf '%s' "$all"
}

create() {
    [ ! -e "$keystore" ] || die "$keystore exists already. A second key would leave every installed app unable to update."
    command -v gh > /dev/null || die "No gh: this asks GitHub first whether there is a key already."
    local there
    there=$(released) || die "Can't ask GitHub whether there is a key already (gh auth status)."
    [ -z "$there" ] || die "GitHub already has a release key ($there). Copy it here from your backup instead of making another."
    umask 077
    mkdir -p "$(dirname "$keystore")"
    # Short of a complete key, nothing stays.
    trap 'rm -f "$keystore" "$keystore.sha256"; show' EXIT
    hide
    trap 'exit 130' INT TERM HUP
    say "A new key: choose its password (let your password manager make a long one and keep it)"
    # Fifty years: an app can't be updated with another certificate once this one has run out.
    keytool -genkeypair -keystore "$keystore" -storetype PKCS12 -alias aitvaras \
        -keyalg RSA -keysize 4096 -sigalg SHA256withRSA -validity 18250 -dname "CN=Aitvaras Release"
    [ -s "$keystore" ] || die "keytool made no key"
    chmod 600 "$keystore"
    say "The password once more, from the password manager: it must open the key"
    local found
    certificate "$keystore" || die "The password doesn't open the key; nothing was kept."
    printf '%s\n' "$found" > "$keystore.sha256"
    trap show EXIT
    echo "✓ $keystore"
    echo "  certificate $found"
    echo "  Next: scripts/android-key.sh backup <folder on a drive that isn't always connected>, twice."
}

backup() {
    local folder=${1:?usage: $0 backup <folder>} copy
    [ -d "$folder" ] || die "no such folder: $folder"
    local expected found
    expected=$(pinned)
    copy="$folder/aitvaras-android.p12"
    if [ -e "$copy" ] && ! cmp -s "$keystore" "$copy"; then die "$copy is another key. It wasn't touched."; fi
    (umask 077 && cp "$keystore" "$copy" && cp "$keystore.sha256" "$copy.sha256")
    cmp "$keystore" "$copy" || die "the copy differs"
    hide
    say "The key's password, to check the copy"
    certificate "$copy" || die "the copy doesn't open with that password"
    [ "$found" = "$expected" ] || die "the copy holds another certificate"
    echo "✓ $copy opens and holds the release key. Keep its password somewhere else than on this drive."
}

github() {
    local expected there repository
    expected=$(pinned)
    repository=$(gh repo view --json nameWithOwner --jq .nameWithOwner)
    there=$(released) || die "Can't ask GitHub whether there is a key already (gh auth status)."
    [ -z "$there" ] || [ "$there" = "$expected" ] || die "GitHub has another release key ($there). Nothing was changed."
    say "This changes $repository on GitHub"
    echo "  environment $environment, only for tags named v*"
    echo "    secret ANDROID_SIGNING_P12           $keystore"
    echo "    secret ANDROID_SIGNING_P12_PASSWORD  asked for below"
    echo "  variable ANDROID_SIGNING_CERT_SHA256   $expected"
    printf 'Go on? [y/N] '
    read -r answer || answer=
    [ "$answer" = y ] || [ "$answer" = Y ] || die "Nothing was changed."
    # The limit first: no secret is there before it holds.
    "$(dirname "$0")/release-environment.sh" create || die "No secret was set."
    base64 < "$keystore" | tr -d '\n' | gh secret set ANDROID_SIGNING_P12 --env "$environment"
    hide
    say "The key's password, for the release workflow"
    gh secret set ANDROID_SIGNING_P12_PASSWORD --env "$environment"
    # Last: the workflow fails on a key that is only partly set up.
    gh variable set ANDROID_SIGNING_CERT_SHA256 --body "$expected"
    echo "✓ The Android release workflow has the key. Try the build without it: gh workflow run android-release.yml"
}

case ${1:-} in
    create | github) [ $# -eq 1 ] || die "usage: $0 $1"; "$1" ;;
    backup) backup "${2:-}" ;;
    *) echo "usage: $0 create | backup <folder> | github" >&2; exit 64 ;;
esac
