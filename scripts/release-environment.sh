#!/usr/bin/env bash
# Keeps the signing secrets where only a release can read them (#357): in the
# GitHub environment `release`, which only tags named v* may use. For the
# maintainer, in this order (CONTRIBUTING.md, "Signing secrets"):
#
#   scripts/release-environment.sh create            the environment and its rule
#   scripts/release-environment.sh update-key <pem>  the update key
#   scripts/release-environment.sh mac <p12>         the Mac certificate
#   scripts/release-environment.sh check             what is where (changes nothing)
#   scripts/release-environment.sh finish            deletes the repository-wide
#                                                    copies, after a release that
#                                                    was signed without them
#
# GitHub shows no secret again, so the keys come from the backup. Each is
# checked against the public half the installed apps trust before it is sent.
# Until `finish` the repository-wide copies stay, so a release works after
# every step. A secret in the environment wins over one of the same name there.
# Passwords are asked for by openssl and gh, never read here.
set -euo pipefail
environment=release
signing='^(UPDATE_SIGNING_KEY|MAC_SIGNING_P12|MAC_SIGNING_P12_PASSWORD|MAC_DEVELOPER_ID_P12|MAC_DEVELOPER_ID_P12_PASSWORD|NOTARY_API_KEY|NOTARY_API_KEY_ID|NOTARY_API_ISSUER_ID|ANDROID_SIGNING_P12|ANDROID_SIGNING_P12_PASSWORD)$'
scripts=$(cd "$(dirname "$0")" && pwd)
die() { echo "✗ $*" >&2; exit 1; }
repository=$(gh repo view --json nameWithOwner --jq .nameWithOwner) || die "Can't ask GitHub (gh auth status)."
api="repos/$repository/environments/$environment"
rules() { gh api "$api/deployment-branch-policies" --jq '[.branch_policies[] | .type + " " + .name] | join(",")'; }
limited() {
    local now
    now=$(rules) || die "There is no environment $environment: $0 create"
    [ "$now" = "tag v*" ] || die "The environment $environment is open to '$now', not only to tags v*."
}
in_repository() { gh secret list --json name --jq '.[].name'; }
in_environment() { gh secret list --env "$environment" --json name --jq '.[].name'; }
# Hides what is typed from before the password is announced until this ends:
# keytool, apksigner, openssl and gh hide it only from their own prompt on, and
# somebody may paste it a moment earlier.
hide() { [ ! -t 0 ] || stty -echo; }
# A password pasted twice must not reach the shell: what nobody read is dropped.
show() { [ ! -t 0 ] || { perl -MPOSIX -e 'tcflush(0, TCIFLUSH)'; stty echo; }; }
trap show EXIT
signing_only() { grep -E "$signing" || true; }
agreed() {
    printf '%s [y/N] ' "$1"
    local answer
    read -r answer || answer=
    [ "$answer" = y ] || [ "$answer" = Y ] || die "Nothing was changed."
}

create() {
    # GitHub makes an environment without any rule when a job first names it.
    gh api --silent -X PUT "$api" \
        -F 'deployment_branch_policy[protected_branches]=false' -F 'deployment_branch_policy[custom_branch_policies]=true'
    local now
    now=$(rules)
    if [ -z "$now" ]; then
        gh api --silent -X POST "$api/deployment-branch-policies" -f name='v*' -f type=tag
    fi
    limited
    echo "✓ $repository: only tags v* may use the environment $environment"
}

update_key() { # <pem>
    [ -s "$1" ] || die "no such file: $1"
    limited
    local public
    public=$("$scripts/update-key.sh" public < "$1") || die "$1 isn't an update key"
    [ "$public" = "$(gh variable get AITVARASD_UPDATE_PUBLIC_KEY)" ] \
        || die "$1 isn't the key the installed apps trust (AITVARASD_UPDATE_PUBLIC_KEY). Nothing was changed."
    gh secret set UPDATE_SIGNING_KEY --env "$environment" < "$1"
    echo "✓ UPDATE_SIGNING_KEY"
}

mac() { # <p12>
    [ ! -t 0 ] || [ -t 1 ] || die "Run this without a pipe or a file behind it: the password could be shown while you type."
    [ -s "$1" ] || die "no such file: $1"
    limited
    local openssl certificate pinned found
    openssl=$("$scripts/update-key.sh" openssl)
    pinned=$(gh variable get MAC_SIGNING_CERT_SHA1 | tr -d ': ' | tr 'a-f' 'A-F')
    hide
    echo "The .p12's password, to check which certificate it holds:"
    certificate=$("$openssl" pkcs12 -legacy -in "$1" -clcerts -nokeys) || die "The password doesn't open $1. Nothing was changed."
    found=$("$openssl" x509 -noout -fingerprint -sha1 <<< "$certificate" | sed 's/.*=//; s/://g')
    [ "$found" = "$pinned" ] || die "$1 holds certificate $found, not the release certificate $pinned. Nothing was changed."
    echo "The same password, for the release workflow:"
    gh secret set MAC_SIGNING_P12_PASSWORD --env "$environment"
    base64 < "$1" | tr -d '\n' | gh secret set MAC_SIGNING_P12 --env "$environment"
    echo "✓ MAC_SIGNING_P12 and its password"
}

check() {
    limited
    local there here
    there=$(in_environment | signing_only)
    here=$(in_repository | signing_only)
    echo "Only for release tags: $(tr '\n' ' ' <<< "${there:-none}")"
    echo "Readable on every branch: $(tr '\n' ' ' <<< "${here:-none}")"
    missing=$(comm -23 <(sort <<< "$here") <(sort <<< "$there") | grep . || true)
    [ -z "$missing" ] || echo "Not in the environment yet: $(tr '\n' ' ' <<< "$missing")"
}

finish() {
    local here tag name run started newer earliest=
    check
    [ -z "$missing" ] || die "Nothing was deleted: the next release would miss them."
    here=$(in_repository | signing_only)
    [ -n "$here" ] || { echo "✓ Nothing is left to delete."; return; }
    # A public release whose workflows used the environment, all of them after
    # the secrets were set as they are now, has shown that they sign.
    tag=$(gh release view --json tagName --jq .tagName)
    for name in mac server android; do
        gh api "repos/$repository/contents/.github/workflows/$name-release.yml?ref=$tag" --jq .content | base64 --decode \
            | grep "^    environment: $environment\$" > /dev/null || die "Nothing was deleted: $tag was made before the workflows used the environment. Release once more first."
        run=$(gh run list --workflow "$name-release.yml" --branch "$tag" --event push --status success --limit 1 --json databaseId --jq '.[0].databaseId // ""')
        [ -n "$run" ] || die "Nothing was deleted: the $name release of $tag didn't finish."
        # A job that was not run again keeps its first time.
        started=$(gh api "repos/$repository/actions/runs/$run/jobs" --jq '[.jobs[].started_at] | min // ""')
        [ -n "$started" ] || die "Nothing was deleted: can't see when the $name release of $tag ran."
        [[ -n "$earliest" && "$earliest" < "$started" ]] || earliest=$started
    done
    newer=$(gh secret list --env "$environment" --json name,updatedAt --jq '.[] | .name + " " + .updatedAt' \
        | while read -r name started; do [[ "$started" < "$earliest" ]] || echo "$name"; done | signing_only)
    [ -z "$newer" ] || die "Nothing was deleted: set after a part of $tag was signed. Release once more first: $(tr '\n' ' ' <<< "$newer")"
    agreed "$tag was signed with the environment's secrets. Delete the repository-wide copies?"
    for name in $here; do gh secret delete "$name"; done
    echo "✓ Only release tags can read the signing secrets now."
}

case ${1:-} in
    create | check | finish) [ $# -eq 1 ] || die "usage: $0 $1"; "$1" ;;
    update-key) [ $# -eq 2 ] || die "usage: $0 update-key <pem>"; update_key "$2" ;;
    mac) [ $# -eq 2 ] || die "usage: $0 mac <p12>"; mac "$2" ;;
    *) echo "usage: $0 create | update-key <pem> | mac <p12> | check | finish" >&2; exit 64 ;;
esac
