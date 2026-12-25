#!/usr/bin/env bash
# Packages a release build of aitvarasd for one Linux target (#145):
#   dist/aitvarasd-<version>-linux-<rust arch>.tar.gz   (archive install)
#   dist/aitvarasd_<version>_<deb arch>.deb             (package manager)
# The archive holds bin/aitvarasd, bin/aitvaras-sandbox and Pi in
# lib/aitvarasd/pi-<its version> (the entries self-update reads), the sandbox's AppArmor profile, install.sh and the
# user unit. Run by the server release workflow after
# `cargo build --release -p aitvarasd -p aitvaras-sandbox`; the helper is
# taken from next to aitvarasd, Pi through scripts/pi-bundle.sh.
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
helper="$(dirname "$binary")/aitvaras-sandbox"
got=$("$binary" version)
[ "$got" = "$version" ] || { echo "binary reports $got, not $version" >&2; exit 1; }
got=$("$helper" --version)
[ "$got" = "$version" ] || { echo "sandbox helper reports $got, not $version" >&2; exit 1; }

mkdir -p dist
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
pi="pi-$(scripts/pi-bundle.sh --version)"
scripts/pi-bundle.sh "linux-$rust_arch" "$work/$pi"

name="aitvarasd-${version}-linux-${rust_arch}"
mkdir -p "$work/$name/bin" "$work/$name/apparmor" "$work/$name/lib/aitvarasd"
install -m 0755 "$binary" "$work/$name/bin/aitvarasd"
install -m 0755 "$helper" "$work/$name/bin/aitvaras-sandbox"
install -m 0644 deploy/apparmor/aitvaras-sandbox "$work/$name/apparmor/aitvaras-sandbox"
install -m 0755 deploy/install.sh "$work/$name/install.sh"
install -m 0644 deploy/systemd/aitvarasd.service "$work/$name/aitvarasd.service"
install -m 0644 deploy/README.md "$work/$name/README.md"
cp -R "$work/$pi" "$work/$name/lib/aitvarasd/$pi"
# Entries relative to the folder, so `bin/aitvarasd` is a fixed path.
tar -C "$work/$name" --owner=0 --group=0 --numeric-owner -czf "dist/$name.tar.gz" \
    bin/aitvarasd bin/aitvaras-sandbox lib/aitvarasd apparmor/aitvaras-sandbox install.sh aitvarasd.service README.md

deb="$work/deb"
mkdir -p "$deb/DEBIAN" "$deb/usr/bin" "$deb/usr/lib/aitvarasd" "$deb/usr/lib/systemd/user" "$deb/etc/apparmor.d"
install -m 0755 "$binary" "$deb/usr/bin/aitvarasd"
install -m 0755 "$helper" "$deb/usr/bin/aitvaras-sandbox"
cp -R "$work/$pi" "$deb/usr/lib/aitvarasd/$pi"
install -m 0644 deploy/apparmor/aitvaras-sandbox "$deb/etc/apparmor.d/aitvaras-sandbox"
echo /etc/apparmor.d/aitvaras-sandbox > "$deb/DEBIAN/conffiles"
install -m 0755 deploy/deb/postinst "$deb/DEBIAN/postinst"
install -m 0755 deploy/deb/prerm "$deb/DEBIAN/prerm"
install -m 0644 deploy/deb/aitvarasd.service "$deb/usr/lib/systemd/user/aitvarasd.service"
# A checkout's 0.1.0+7 (scripts/server-version.sh) is a valid Debian version
# as it is, between 0.1.0 and 0.1.1.
sed -e "s/@VERSION@/$version/" -e "s/@ARCH@/$deb_arch/" deploy/deb/control.in > "$deb/DEBIAN/control"
dpkg-deb --root-owner-group --build "$deb" "dist/aitvarasd_${version}_${deb_arch}.deb"

ls -l dist
echo "Pi in the archive: $(tar -C "$work" -cz "$pi" | wc -c) bytes, unpacked $(du -sk "$work/$pi" | cut -f1) KB"
