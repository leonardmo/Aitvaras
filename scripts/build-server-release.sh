#!/usr/bin/env bash
# Packages a release build of aitvarasd for one Linux target (#145):
#   dist/aitvarasd-<version>-linux-<rust arch>.tar.gz   (archive install)
#   dist/aitvarasd_<version>_<deb arch>.deb             (package manager)
# The archive holds bin/aitvarasd (the entry self-update reads),
# install.sh and the user unit. Run by the server release workflow after
# `cargo build --release -p aitvarasd`.
#
#   scripts/build-server-release.sh <version> <path to aitvarasd>
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

version=${1:?version}
binary=${2:?binary}
rust_arch=$(uname -m)
case "$rust_arch" in
    x86_64) deb_arch=amd64 ;;
    aarch64) deb_arch=arm64 ;;
    *) echo "unsupported architecture $rust_arch" >&2; exit 1 ;;
esac
got=$("$binary" version)
[ "$got" = "$version" ] || { echo "binary reports $got, not $version" >&2; exit 1; }

mkdir -p dist
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

name="aitvarasd-${version}-linux-${rust_arch}"
mkdir -p "$work/$name/bin"
install -m 0755 "$binary" "$work/$name/bin/aitvarasd"
install -m 0755 deploy/install.sh "$work/$name/install.sh"
install -m 0644 deploy/systemd/aitvarasd.service "$work/$name/aitvarasd.service"
install -m 0644 deploy/README.md "$work/$name/README.md"
# Entries relative to the folder, so `bin/aitvarasd` is a fixed path.
tar -C "$work/$name" --owner=0 --group=0 --numeric-owner -czf "dist/$name.tar.gz" \
    bin/aitvarasd install.sh aitvarasd.service README.md

deb="$work/deb"
mkdir -p "$deb/DEBIAN" "$deb/usr/bin" "$deb/usr/lib/systemd/user"
install -m 0755 "$binary" "$deb/usr/bin/aitvarasd"
install -m 0644 deploy/deb/aitvarasd.service "$deb/usr/lib/systemd/user/aitvarasd.service"
sed -e "s/@VERSION@/$version/" -e "s/@ARCH@/$deb_arch/" deploy/deb/control.in > "$deb/DEBIAN/control"
dpkg-deb --root-owner-group --build "$deb" "dist/aitvarasd_${version}_${deb_arch}.deb"

ls -l dist
