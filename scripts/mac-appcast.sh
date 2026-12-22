#!/usr/bin/env bash
# Writes the Mac app's signed update feed (D32, #148): a Sparkle appcast with
# one item, the archive's Ed25519 signature and length, the bundle id the
# app insists on, and the feed's own signature embedded by sign_update.
#
# Usage: SPARKLE_ED_KEY=<base64 seed> UPDATE_PUBLIC_KEY=<base64> scripts/mac-appcast.sh \
#            <version> <archive> <download url> <bundle id> <out.xml>
#
# The key comes in the environment and goes to sign_update on stdin, never
# to a file. `scripts/update-key.sh seed` turns the release key (PEM) into it.
# UPDATE_PUBLIC_KEY is the half built into the app (SUPublicEDKey): the
# archive's signature must hold against it, or no feed is written (#386).
# The feed is signed with the same seed.
set -euo pipefail

[ $# -eq 5 ] || { echo "usage: $0 <version> <archive> <url> <bundle id> <out.xml>" >&2; exit 64; }
version=$1 archive=$2 url=$3 bundle=$4 out=$5
: "${SPARKLE_ED_KEY:?SPARKLE_ED_KEY is not set}" "${UPDATE_PUBLIC_KEY:?UPDATE_PUBLIC_KEY is not set}"

# Everything that goes into the XML is checked, so nothing can add markup.
[[ "$version" =~ ^[0-9]{1,9}\.[0-9]{1,9}\.[0-9]{1,9}$ ]] || { echo "not a release version: $version" >&2; exit 1; }
[[ "$url" =~ ^https?://[A-Za-z0-9./_:%+-]+$ ]] || { echo "not a plain URL: $url" >&2; exit 1; }
[[ "$bundle" =~ ^[A-Za-z0-9.-]+$ ]] || { echo "not a bundle id: $bundle" >&2; exit 1; }
[ -f "$archive" ] || { echo "no archive: $archive" >&2; exit 1; }

tools=$("$(dirname "$0")/sparkle-tools.sh")
sign() { printf '%s' "$SPARKLE_ED_KEY" | "$tools/sign_update" --ed-key-file - "$@"; }

# `sparkle:edSignature="…" length="…"`
enclosure=$(sign "$archive")
[[ "$enclosure" =~ ^sparkle:edSignature=\"([A-Za-z0-9+/=]+)\"\ length=\"[0-9]+\"$ ]] \
    || { echo "unexpected sign_update output" >&2; exit 1; }
"$(dirname "$0")/update-key.sh" verify "$UPDATE_PUBLIC_KEY" "${BASH_REMATCH[1]}" "$archive"

cat > "$out" <<EOF
<?xml version="1.0" encoding="utf-8"?>
<rss version="2.0" xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle">
  <channel>
    <title>Aitvaras</title>
    <sparkle:bundleIdentifier>$bundle</sparkle:bundleIdentifier>
    <item>
      <title>$version</title>
      <sparkle:version>$version</sparkle:version>
      <sparkle:shortVersionString>$version</sparkle:shortVersionString>
      <pubDate>$(LC_ALL=C date -u '+%a, %d %b %Y %H:%M:%S +0000')</pubDate>
      <enclosure url="$url" type="application/octet-stream" $enclosure/>
    </item>
  </channel>
</rss>
EOF
sign "$out" --disable-signing-warning
