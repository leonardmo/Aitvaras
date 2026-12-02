#!/usr/bin/env bash
# Prints the changed paths (one per line on stdin) that are security-relevant
# according to .github/security-paths. Exit 0 always; empty output = none.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
patterns=$(grep -v -E '^[[:space:]]*(#|$)' "$root/.github/security-paths")
grep -E -f <(printf '%s\n' "$patterns") || true
