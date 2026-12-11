#!/usr/bin/env bash
# Makes the screenshots a CI run drew the Mac app's references
# (docs/TESTING.md, "Screenshots of the Mac app").
#
#   scripts/mac-snapshots-accept.sh <run id>
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

run=${1:?usage: scripts/mac-snapshots-accept.sh <run id>}
[[ $run =~ ^[0-9]+$ ]] || { echo "Not a run id: $run" >&2; exit 1; }
references=apps/macos/AitvarasMac/Tests/AitvarasMacUITests/Snapshots
drawn=$(mktemp -d)
trap 'rm -rf "$drawn"' EXIT

gh run download "$run" --name mac-screenshots --dir "$drawn"
shopt -s nullglob
pictures=("$drawn"/*.png)
[[ ${#pictures[@]} -gt 0 && -f $drawn/macos-version.txt ]] || {
  echo "Run $run has no screenshots." >&2
  exit 1
}
# All of them at once, so a removed section's picture goes too.
rm -f "$references"/*.png
cp "${pictures[@]}" "$drawn/macos-version.txt" "$references/"
echo "${#pictures[@]} screenshots. Look at each changed one before committing:"
git status --short -- "$references"
