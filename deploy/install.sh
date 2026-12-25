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

mkdir -p "$prefix/bin" "$prefix/lib/aitvarasd" "$units" "$HOME/.local/bin"
# Through a temporary name and a rename, so a running service keeps its
# old binary until it restarts. The sandbox helper agents run in (D31)
# goes next to it, where aitvarasd looks for it.
for bin in aitvarasd aitvaras-sandbox; do
    cp "$here/bin/$bin" "$prefix/bin/$bin.install"
    chmod 0755 "$prefix/bin/$bin.install"
    mv -f "$prefix/bin/$bin.install" "$prefix/bin/$bin"
done
# Pi, which runs local models: under its version, so a running service
# keeps its own until it restarts and removes it.
for pi in "$here"/lib/aitvarasd/pi-*; do
    place="$prefix/lib/aitvarasd/$(basename "$pi")"
    rm -rf "$prefix/lib/aitvarasd/.pi.update-new"
    cp -R "$pi" "$prefix/lib/aitvarasd/.pi.update-new"
    rm -rf "$place"
    mv "$prefix/lib/aitvarasd/.pi.update-new" "$place"
done
ln -sf "$prefix/bin/aitvarasd" "$HOME/.local/bin/aitvarasd"
cp "$here/aitvarasd.service" "$units/aitvarasd.service"

# Ubuntu 23.10 and later let only programs with an AppArmor profile create
# the user namespace the helper needs. Writing to /etc/apparmor.d needs
# root, so this writes the profile for this install's path and prints the
# two commands to install it.
profile=
if [ "$(cat /proc/sys/kernel/apparmor_restrict_unprivileged_userns 2>/dev/null)" = 1 ]; then
    # AppArmor matches the resolved path, so no symlink (a home folder
    # linked to another disk) on the way.
    real=$(cd "$prefix/bin" && pwd -P)
    case "$real" in
        *'"'*) echo "The install path contains a quote; AppArmor can't name it." >&2; exit 1 ;;
    esac
    user=$(id -un)
    path=$(printf '%s' "$real/aitvaras-sandbox" | sed 's/[&|\\]/\\&/g')
    profile="$prefix/apparmor/aitvaras-sandbox-$user"
    mkdir -p "$prefix/apparmor"
    sed -e "s|^profile aitvaras-sandbox /usr/bin/aitvaras-sandbox |profile aitvaras-sandbox-$user \"$path\" |" \
        -e "s|<local/aitvaras-sandbox>|<local/aitvaras-sandbox-$user>|" \
        "$here/apparmor/aitvaras-sandbox" > "$profile"
fi

if systemctl --user show-environment >/dev/null 2>&1; then
    systemctl --user daemon-reload
    systemctl --user enable --now aitvarasd.service
    systemctl --user restart aitvarasd.service
    echo
    echo "aitvarasd is running."
else
    echo
    echo "aitvarasd is installed, but this login has no systemd user session"
    echo "to start it in. Log in as $(id -un) directly (not with su), then:"
    echo "  systemctl --user enable --now aitvarasd"
fi
if [ -n "$profile" ]; then
    echo
    echo "Agents need the sandbox's AppArmor profile on this system. Install it once:"
    echo "  sudo install -m 0644 '$profile' /etc/apparmor.d/"
    echo "  sudo apparmor_parser -r /etc/apparmor.d/aitvaras-sandbox-$(id -un)"
fi
echo
echo "Next:"
echo "  aitvarasd pair      # pair your first device (QR code or link)"
echo "  aitvarasd probe     # check the agent CLIs (claude, codex, gh) and the sandbox"
if ! loginctl show-user "$(id -un)" -p Linger 2>/dev/null | grep -q yes; then
    echo
    echo "To keep it running while you're logged out, enable lingering once:"
    echo "  sudo loginctl enable-linger $(id -un)"
fi
