#!/bin/sh
# Installs aitvarasd from the release archive into this user's own folder
# and starts it as a systemd user service. Run it as the Linux user the
# server should run as (ideally a dedicated one), not as root:
#
#   mkdir aitvarasd && tar xzf aitvarasd-<version>-linux-<arch>.tar.gz -C aitvarasd
#   ./aitvarasd/install.sh
#
# The archive install updates itself from the Devices page (D32).
set -eu

if [ "$(id -u)" = 0 ]; then
    echo "Run this as the user aitvarasd should run as, not as root." >&2
    exit 1
fi
here=$(cd "$(dirname "$0")" && pwd)
prefix="$HOME/.local/lib/aitvarasd"
units="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"

mkdir -p "$prefix/bin" "$units" "$HOME/.local/bin"
# Through a temporary name and a rename, so a running service keeps its
# old binary until it restarts.
cp "$here/bin/aitvarasd" "$prefix/bin/aitvarasd.install"
chmod 0755 "$prefix/bin/aitvarasd.install"
mv -f "$prefix/bin/aitvarasd.install" "$prefix/bin/aitvarasd"
ln -sf "$prefix/bin/aitvarasd" "$HOME/.local/bin/aitvarasd"
cp "$here/aitvarasd.service" "$units/aitvarasd.service"

systemctl --user daemon-reload
systemctl --user enable --now aitvarasd.service
systemctl --user restart aitvarasd.service

echo
echo "aitvarasd is running. Next:"
echo "  aitvarasd pair      # pair your first device (QR code or link)"
echo "  aitvarasd probe     # check for the agent CLIs (claude, codex, gh)"
if ! loginctl show-user "$(id -un)" -p Linger 2>/dev/null | grep -q yes; then
    echo
    echo "To keep it running while you're logged out, enable lingering once:"
    echo "  sudo loginctl enable-linger $(id -un)"
fi
