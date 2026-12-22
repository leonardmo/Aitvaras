#!/usr/bin/env bash
# Fails unless CHANGELOG.md has exactly one dated heading for a version, and
# nothing is left under Unreleased:
#
#   ## [1.2.3] - 2026-01-31
#
# The release workflows run it on a tag before they build anything, so a tag
# pushed before the Unreleased items were moved (CONTRIBUTING.md, "Releases")
# publishes nothing.
#
# Usage: scripts/check-changelog.sh <version>
set -euo pipefail
version=${1:?usage: check-changelog.sh <version>}
file="$(dirname "$0")/../CHANGELOG.md"
# Compared as text: in a pattern, the dots would match anything.
count=$(awk -v heading="## [$version] - " '
    { sub(/\r$/, "") }
    index($0, heading) == 1 \
        && substr($0, length(heading) + 1) ~ /^[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]$/ { n++ }
    END { print n + 0 }' "$file")
if [ "$count" -ne 1 ]; then
    echo "::error::CHANGELOG.md has $count headings \"## [$version] - YYYY-MM-DD\", not one. Move the Unreleased items under it and merge that, then tag that commit."
    exit 1
fi
waiting=$(awk '
    /^## / { on = ($0 ~ /^## \[Unreleased\]/) }
    on && /^[-*] / { n++ }
    END { print n + 0 }' "$file")
if [ "$waiting" -ne 0 ]; then
    echo "::error::CHANGELOG.md still has $waiting entries under Unreleased, which the tag for $version would release. Move them under its heading and merge that, then tag that commit."
    exit 1
fi
