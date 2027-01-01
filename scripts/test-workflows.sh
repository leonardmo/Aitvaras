#!/usr/bin/env bash
# Regression tests for scripts/check-workflows.sh: each risky workflow shape
# must fail the check, and the safe shapes this repository uses must pass.
# Runs in CI next to the privacy checker's tests.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
FAILED=0

# expect <pass|fail> <description> <file name>  (workflow text on stdin)
expect() {
    local want=$1 what=$2 name=$3 dir
    dir=$(mktemp -d "$tmp/case.XXXX")
    cat > "$dir/$name"
    if scripts/check-workflows.sh "$dir" > /dev/null 2>&1; then got=pass; else got=fail; fi
    if [[ "$got" == "$want" ]]; then
        echo "  ok    $what"
    else
        echo "  WRONG $what (expected $want, got $got)" >&2
        FAILED=1
    fi
}

SAFE_CHECKOUT='      - uses: actions/checkout@v7
        with:
          ref: ${{ github.event.repository.default_branch }}
          persist-credentials: false'

expect pass "safe pull_request_target workflow (allowlisted)" security-label.yml <<EOF
on:
  pull_request_target:
permissions:
  contents: read
jobs:
  a:
    runs-on: ubuntu-latest
    steps:
$SAFE_CHECKOUT
      - env:
          TITLE: \${{ github.event.pull_request.title }}
        run: echo "\$TITLE"
EOF

expect fail "pull_request_target in a workflow not on the allowlist" new.yml <<EOF
on: [pull_request_target]
permissions:
  contents: read
jobs:
  a:
    runs-on: ubuntu-latest
    steps:
$SAFE_CHECKOUT
EOF

expect fail "workflow_run in a workflow not on the allowlist" new.yml <<'EOF'
on:
  workflow_run:
    workflows: [CI]
permissions: {}
jobs: {}
EOF

expect fail "privileged checkout of the PR head" security-label.yml <<'EOF'
on: pull_request_target
permissions:
  contents: read
jobs:
  a:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
        with:
          ref: ${{ github.event.pull_request.head.sha }}
          persist-credentials: false
      - run: make test
EOF

expect fail "privileged checkout without a ref (defaults may change)" security-label.yml <<'EOF'
on: pull_request_target
permissions:
  contents: read
jobs:
  a:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
        with:
          persist-credentials: false
EOF

expect fail "privileged checkout that keeps credentials" security-label.yml <<'EOF'
on: pull_request_target
permissions:
  contents: read
jobs:
  a:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
        with:
          ref: ${{ github.event.repository.default_branch }}
EOF

expect fail "privileged fetch of refs/pull" security-label.yml <<EOF
on: pull_request_target
permissions:
  contents: read
jobs:
  a:
    runs-on: ubuntu-latest
    steps:
$SAFE_CHECKOUT
      - run: git fetch origin refs/pull/1/head && git checkout FETCH_HEAD
EOF

expect fail "privileged download of artifacts" security-label.yml <<EOF
on: pull_request_target
permissions:
  contents: read
jobs:
  a:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/download-artifact@v5
EOF

expect fail "privileged workflow without permissions" security-label.yml <<EOF
on: pull_request_target
jobs:
  a:
    runs-on: ubuntu-latest
    steps:
$SAFE_CHECKOUT
EOF

expect fail "PR title expanded into a command" ci.yml <<'EOF'
on: pull_request
jobs:
  a:
    runs-on: ubuntu-latest
    steps:
      - run: echo "${{ github.event.pull_request.title }}"
EOF

expect fail "branch name expanded into a command" ci.yml <<'EOF'
on: pull_request
jobs:
  a:
    runs-on: ubuntu-latest
    steps:
      - run: |
          git log ${{ github.head_ref }}
EOF

expect fail "comment body expanded into a script" ci.yml <<'EOF'
on: issue_comment
jobs:
  a:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/github-script@v8
        with:
          script: console.log("${{ github.event.comment.body }}")
EOF

expect pass "privileged trigger named only in a comment" ci.yml <<'EOF'
# Not pull_request_target: see AGENTS.md.
on: pull_request
jobs:
  a:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - run: echo "${{ github.event.pull_request.head.sha }}"
EOF

# Required checks: `required <pass|fail> <description> <check>` with the workflow
# on stdin.
required() {
    local dir
    dir=$(mktemp -d "$tmp/case.XXXX")
    mkdir "$dir/workflows"
    cat > "$dir/workflows/ci.yml"
    echo "        {\"context\": \"$3\"}," > "$dir/settings"
    if scripts/check-workflows.sh "$dir/workflows" "$dir/settings" > /dev/null 2>&1; then got=pass; else got=fail; fi
    if [[ "$got" == "$1" ]]; then
        echo "  ok    $2"
    else
        echo "  WRONG $2 (expected $1, got $got)" >&2
        FAILED=1
    fi
}

JOBS='jobs:
  tests:
    name: "Unit & more"   # shown on the PR
    runs-on: ubuntu-latest
    steps:
      - name: Some step
        run: true
  plain:
    runs-on: ubuntu-latest
    steps: []'
ALWAYS=$'on:\n  push:\n    branches: [main]\n  pull_request:\n    types: [opened, reopened, synchronize, edited]'

required pass "a required check that is a job's name" "Unit & more" <<< "$ALWAYS"$'\n'"$JOBS"
required pass "a job without a name goes by its key" "plain" <<< "on: [push, pull_request]"$'\n'"$JOBS"
required fail "a required check whose job was renamed" "Unit" <<< "$ALWAYS"$'\n'"$JOBS"
required fail "the key of a job that has a name" "tests" <<< "$ALWAYS"$'\n'"$JOBS"
required fail "a step's name" "Some step" <<< "$ALWAYS"$'\n'"$JOBS"
required fail "a job that never runs on a pull request" "plain" <<< "on: push"$'\n'"$JOBS"
required fail "a job that runs only for some paths" "plain" <<< $'on:\n  pull_request:\n    paths: [core/**]\n'"$JOBS"
required fail "a job that runs only for some branches" "plain" <<< $'on:\n  pull_request:\n    branches: [main]\n'"$JOBS"
required fail "a job that leaves some branches out" "plain" <<< $'on:\n  pull_request:\n    branches-ignore: [docs]\n'"$JOBS"
required fail "a job that doesn't run again after a push" "plain" <<< $'on:\n  pull_request:\n    types: [opened, reopened]\n'"$JOBS"
required fail "the same with types on lines of their own" "plain" <<< $'on:\n  pull_request:\n    types:\n      - opened\n      - reopened\n'"$JOBS"
required pass "all needed types on lines of their own" "plain" <<< $'on:\n  pull_request:\n    types:\n      - opened\n      - reopened\n      - synchronize\n'"$JOBS"
required fail "a filter in braces" "plain" <<< $'on:\n  pull_request: {paths: [core/**]}\n'"$JOBS"
required fail "all of it in braces" "plain" <<< $'on: {pull_request: {types: [opened]}}\n'"$JOBS"
required fail "no required check found" "" <<< "$ALWAYS"$'\n'"$JOBS"

# Signing secrets only in the release environment (#357).
secret() { # <environment line or empty> <line in a step>
    printf 'on:\n  push:\n    tags: ["v*"]\njobs:\n  a:\n    runs-on: ubuntu-latest\n%s    steps:\n      - run: x\n%s\n' "${1:+    $1$'\n'}" "$2"
}
KEY='          KEY: ${{ secrets.UPDATE_SIGNING_KEY }}'
expect pass "a signing secret in the release environment" new.yml <<< "$(secret 'environment: release' "$KEY")"
expect fail "a signing secret without an environment" new.yml <<< "$(secret '' "$KEY")"
expect fail "a signing secret in another environment" new.yml <<< "$(secret 'environment: release-test' "$KEY")"
expect fail "a secret nobody listed" new.yml <<< "$(secret '' '          KEY: ${{ secrets.SOMETHING_NEW }}')"
expect fail "whether a signing secret is set" new.yml <<< "$(secret '' "          HAS: \${{ secrets.MAC_SIGNING_P12 != '' }}")"
expect fail "a signing secret in small letters" new.yml <<< "$(secret '' '          KEY: ${{ Secrets.update_signing_key }}')"
expect fail "a signing secret after one that is allowed" new.yml <<< "$(secret '' '          K: ${{ secrets.PRIVACY_DENYLIST }}${{ secrets.UPDATE_SIGNING_KEY }}')"
expect pass "a secret that checks on every branch need" new.yml <<< "$(secret '' '          K: ${{ secrets.PRIVACY_DENYLIST }}')"
expect fail "all secrets as text, with a detour" new.yml <<< "$(secret 'environment: release' "          K: \${{ toJSON(secrets || '') }}")"
expect fail "a secret behind a #" new.yml <<< "$(secret '' '          K: "k #${{ secrets.UPDATE_SIGNING_KEY }}"')"
expect fail "a secret on the next line" new.yml <<< "$(secret '' $'          K: ${{ secrets\n            .UPDATE_SIGNING_KEY }}')"
expect fail "all secrets in a list" new.yml <<< "$(secret 'environment: release' "          K: \${{ format('{0}', secrets, 1) }}")"
expect fail "all secrets as text" new.yml <<< "$(secret 'environment: release' '          K: ${{ toJSON(secrets) }}')"
expect fail "a secret by a computed name" new.yml <<< "$(secret 'environment: release' "          K: \${{ secrets['UPDATE_SIGNING_KEY'] }}")"
expect fail "all secrets for another workflow" new.yml <<< "$(secret 'environment: release' '    secrets: inherit')"
expect fail "a signing secret for the whole workflow" new.yml <<'EOF'
on: push
env:
  KEY: ${{ secrets.UPDATE_SIGNING_KEY }}
jobs:
  a:
    environment: release
    runs-on: ubuntu-latest
EOF
expect fail "the job next to the one in the environment" new.yml <<'EOF'
on: push
jobs:
  a:
    environment: release
    runs-on: ubuntu-latest
  b:
    runs-on: ubuntu-latest
    env:
      KEY: ${{ secrets.UPDATE_SIGNING_KEY }}
EOF

if ! scripts/check-workflows.sh > /dev/null 2>&1; then
    echo "  WRONG this repository's workflows fail the check" >&2
    FAILED=1
fi

[[ "$FAILED" -eq 0 ]] && echo "✓ workflow check tests passed"
exit "$FAILED"
