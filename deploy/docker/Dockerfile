# Optional container image of aitvarasd (D5). Built only by the release
# workflow or a manual run, never on pull requests. The binary comes from
# the release build (the build context holds `aitvarasd`, its sandbox
# helper and `lib/aitvarasd` with Pi for this arch).
#
#   docker run -d --name aitvarasd --network host \
#     -v aitvarasd:/var/lib/aitvarasd ghcr.io/leonardmo/aitvarasd:<version>
#   docker exec aitvarasd aitvarasd pair
#
# The agent CLIs are pinned here; the image updates by pulling a new tag
# (aitvarasd shows the command, D32). Sign-ins stay in the volume's home.
# Debian 13: the release binaries are built on Ubuntu 24.04 and need its
# glibc (2.39) or newer.
FROM node:22-trixie-slim

ARG CLAUDE_CODE_VERSION=2.1.337
ARG CODEX_VERSION=0.174.0
ARG GH_VERSION=2.106.1
ARG TARGETARCH

RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl git \
 && rm -rf /var/lib/apt/lists/*

# gh from its official release archive, checked against its checksums.
RUN set -eu; \
    file="gh_${GH_VERSION}_linux_${TARGETARCH}.tar.gz"; \
    base="https://github.com/cli/cli/releases/download/v${GH_VERSION}"; \
    cd /tmp; \
    curl -fsSLO "$base/$file"; \
    curl -fsSL "$base/gh_${GH_VERSION}_checksums.txt" | grep " $file\$" | sha256sum -c -; \
    tar xzf "$file"; \
    install -m 0755 "gh_${GH_VERSION}_linux_${TARGETARCH}/bin/gh" /usr/local/bin/gh; \
    rm -rf /tmp/gh_*

RUN npm install -g "@anthropic-ai/claude-code@${CLAUDE_CODE_VERSION}" "@openai/codex@${CODEX_VERSION}" \
 && npm cache clean --force

COPY aitvarasd aitvaras-sandbox /usr/local/bin/
# Pi, for local models: the pinned release Aitvaras ships, unpacked by
# scripts/pi-bundle.sh. Root's, so no agent can change it.
COPY lib/aitvarasd /usr/local/lib/aitvarasd

RUN useradd --create-home --home-dir /var/lib/aitvarasd --shell /usr/sbin/nologin aitvaras
# The CLIs' own settings, which every launch loads, belong to root in
# folders with the sticky bit: the CLIs write their logins and sessions
# there, but no agent can change, replace or add settings, hooks,
# instructions, commands, prompts, rules, skills or plugins (container mode has no
# read-only mounts, D31). The CLIs use Aitvaras's own folders
# (.aitvaras/claude, .aitvaras/codex), never ~/.claude or ~/.codex
# (D13); a test in aitvaras-agents checks this list. The sandbox refuses launches
# unless they are like this. A new volume gets them from the image.
RUN set -eu; h=/var/lib/aitvarasd; \
    install -d -o root -g root -m 0755 "$h/.aitvaras"; \
    install -d -o root -g aitvaras -m 1770 "$h/.aitvaras/claude" "$h/.aitvaras/codex"; \
    install -d -o root -g root -m 0755 \
      "$h/.aitvaras/claude/commands" "$h/.aitvaras/claude/agents" \
      "$h/.aitvaras/claude/skills" "$h/.aitvaras/claude/plugins" \
      "$h/.aitvaras/claude/rules" "$h/.aitvaras/claude/workflows" \
      "$h/.aitvaras/claude/output-styles" "$h/.aitvaras/claude/hooks" \
      "$h/.aitvaras/codex/prompts" "$h/.aitvaras/codex/rules" "$h/.aitvaras/codex/skills" \
      "$h/.aitvaras/codex/agents" "$h/.aitvaras/codex/plugins" "$h/.aitvaras/codex/.tmp" \
      "$h/.aitvaras/codex/hooks"; \
    for f in settings.json settings.local.json remote-settings.json daemon.json; do \
      printf '{}' > "$h/.aitvaras/claude/$f"; \
    done; \
    : > "$h/.aitvaras/claude/CLAUDE.md"; : > "$h/.aitvaras/claude/loop.md"; \
    : > "$h/.aitvaras/codex/config.toml"; printf '{}' > "$h/.aitvaras/codex/hooks.json"; \
    : > "$h/.aitvaras/codex/environments.toml"; : > "$h/.aitvaras/codex/.env"; \
    : > "$h/.aitvaras/codex/AGENTS.md"; : > "$h/.aitvaras/codex/AGENTS.override.md"; \
    chmod 0644 "$h/.aitvaras/claude/settings.json" "$h/.aitvaras/claude/settings.local.json" \
      "$h/.aitvaras/claude/remote-settings.json" "$h/.aitvaras/claude/daemon.json" \
      "$h/.aitvaras/claude/CLAUDE.md" "$h/.aitvaras/claude/loop.md" \
      "$h/.aitvaras/codex/config.toml" "$h/.aitvaras/codex/hooks.json" \
      "$h/.aitvaras/codex/environments.toml" "$h/.aitvaras/codex/.env" \
      "$h/.aitvaras/codex/AGENTS.md" "$h/.aitvaras/codex/AGENTS.override.md"
USER aitvaras
# Agents run in Aitvaras's sandbox in container mode (D31): Landlock,
# seccomp and the proxy as everywhere, but no user namespace, which
# Docker's default confinement rightly refuses. The container is the outer
# wall, with Docker's confinement left on.
ENV HOME=/var/lib/aitvarasd \
    AITVARASD_STATE_DIR=/var/lib/aitvarasd/state \
    AITVARASD_PORT=7443 \
    AITVARAS_SANDBOX=container
VOLUME ["/var/lib/aitvarasd"]
EXPOSE 7443/udp
ENTRYPOINT ["/usr/local/bin/aitvarasd"]
CMD ["run"]
