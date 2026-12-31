#!/usr/bin/env bash
# Lets the test builds of the sandbox helper use user namespaces on a CI
# runner (D31). Ubuntu restricts those to programs with an AppArmor profile,
# so this installs the shipped profile for them, as a server would. Used by
# every workflow that runs the core's tests on Linux; a crate with a new test
# helper adds it here.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

sysctl kernel.apparmor_restrict_unprivileged_userns || true
if command -v apparmor_parser >/dev/null; then
    helpers="$PWD/core/target/*/{aitvaras-sandbox,aitvaras-agents-sandbox-helper,aitvaras-chat-sandbox-helper,aitvaras-typical-work-sandbox-helper,aitvaras-tools-sandbox-helper,aitvaras-models-sandbox-helper,aitvaras-chat-sandbox-helper,aitvaras-typical-work-sandbox-helper}"
    sed "s|^profile aitvaras-sandbox /usr/bin/aitvaras-sandbox |profile aitvaras-sandbox-ci $helpers |" \
        deploy/apparmor/aitvaras-sandbox | sudo tee /etc/apparmor.d/aitvaras-sandbox-ci
    sudo apparmor_parser -r /etc/apparmor.d/aitvaras-sandbox-ci
    # One test mounts file systems of its own around the helper.
    sed "s|^profile aitvaras-sandbox /usr/bin/aitvaras-sandbox |profile aitvaras-unshare-ci /usr/bin/unshare |" \
        deploy/apparmor/aitvaras-sandbox | sudo tee /etc/apparmor.d/aitvaras-unshare-ci
    sudo apparmor_parser -r /etc/apparmor.d/aitvaras-unshare-ci
fi
