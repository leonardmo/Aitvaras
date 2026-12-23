#!/usr/bin/env bash
# The live check of Aitvaras's tools in agents: real Claude Code and Codex
# chats, started by the real launcher, use the MCP gateway. How an agent names
# and finds the tools is its own and changes with its versions, so only this
# notices when one stops finding them. Run it after a CLI update and before a
# release. Spends a little usage, on the cheapest models.
#
# Usage: scripts/live-gateway.sh [claude|codex|all] [runs] [tools|setup]
#
# tools (default): the agents find and call the tools. setup: asked to connect
# a service, they propose it in Aitvaras and don't send the user to their own
# CLI's setup; each run's answers stay in its log to read.
#
# Both use the recording profile (docs/TESTING.md, "Re-recording agent
# fixtures").
set -uo pipefail
cd "$(dirname "$0")/../core" || exit 1
which="${1:-all}" runs="${2:-1}" part="${3:-tools}"
case "$which" in all) agents="claude codex" ;; claude|codex) agents="$which" ;;
    *) echo "unknown agent: $which (claude, codex or all)" >&2; exit 2 ;; esac
[[ "$runs" =~ ^[1-9][0-9]?$ ]] || { echo "runs must be 1 to 99" >&2; exit 2; }

case "$part" in tools) does=uses_aitvarass_tools ;; setup) does=sets_servers_up_in_aitvaras ;;
    *) echo "unknown part: $part (tools or setup)" >&2; exit 2 ;; esac

record=crates/aitvaras-testkit/src/record.rs
model() { sed -n "s/^pub const $1: &str = \"\(.*\)\";/\1/p" "$record"; }
claude_model="$(model CLAUDE_MODEL)" codex_model="$(model CODEX_MODEL)"
[[ -n "$claude_model" && -n "$codex_model" ]] || { echo "no models in $record" >&2; exit 1; }

# Wrappers in front of the CLIs pick the models.
tmp="$(mktemp -d)" || exit 1
for agent in $agents; do
    cli="$(command -v "$agent")" || { echo "$agent isn't installed" >&2; exit 1; }
    {
        echo '#!/bin/sh'
        if [[ $agent == claude ]]; then
            printf 'export CLAUDE_CONFIG_DIR=%q\n' "${AITVARAS_RECORD_HOME:-$HOME/.aitvaras-record}/claude"
            printf 'exec %q "$@" --model %q\n' "$cli" "$claude_model"
        else
            printf 'exec %q -c model=%q -c model_reasoning_effort=low "$@"\n' "$cli" "$codex_model"
        fi
    } > "$tmp/$agent"
    chmod +x "$tmp/$agent"
    echo "$agent: $("$cli" --version | head -1)"
done

cargo build -q --locked -p aitvaras-tools -p aitvarasd --bins || exit 1
cargo test -q --locked -p aitvaras-viewmodels --test live_gateway --no-run || exit 1
# Aitvaras gives Codex the folder `.aitvaras/codex` in the home folder and
# keeps the rest closed to it, so the profile has to be there: a home folder
# of its own, whose `.aitvaras` is the profile.
mkdir "$tmp/home" && ln -s "${AITVARAS_RECORD_HOME:-$HOME/.aitvaras-record}" "$tmp/home/.aitvaras" || exit 1
codex_env=("HOME=$tmp/home" "CARGO_HOME=${CARGO_HOME:-$HOME/.cargo}" "RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}")
bin="${CARGO_TARGET_DIR:-$PWD/target}/debug"
export PATH="$tmp:$PATH" AITVARAS_LIVE_FAKE="$bin/aitvaras-mcp-fake"
failed=0 blocked=0
for agent in $agents; do
    test=a_codex_chat_$does
    own=("${codex_env[@]}")
    [[ $agent == claude ]] && test=a_claude_code_chat_$does own=()
    for ((i = 1; i <= runs; i++)); do
        # Both helpers: the Mac app's, then the server's.
        helper="$bin/aitvaras-mcp"
        ((i % 2)) || helper="$bin/aitvarasd mcp"
        log="$tmp/$agent-$i.log"
        # The count matters: a filter that matches nothing also succeeds.
        if env ${own[@]+"${own[@]}"} AITVARAS_LIVE_HELPER="$helper" cargo test -q --locked -p aitvaras-viewmodels \
            --test live_gateway -- --ignored --nocapture --exact "$test" > "$log" 2>&1 &&
            grep -q '^test result: ok\. 1 passed' "$log"; then
            echo "$agent $i/$runs: passed"
        elif why="$(grep -oE '\\"(usage_limit|signed_out)\\"' "$log" | head -1 | tr -d '\\"' || true)" &&
            # A launch refused before the turn says so in its notice instead.
            { [[ -n "$why" ]] || { grep -q "the agent CLI is signed out" "$log" && why=signed_out; }; }; then
            # Says nothing about the tools, and more runs would end the same.
            echo "$agent: couldn't run ($why)"
            blocked=1
            break
        else
            failed=$((failed + 1))
            echo "$agent $i/$runs: FAILED ($log)"
            grep -A4 'panicked at' "$log" | cut -c1-400
        fi
    done
done
../scripts/sweep-test-leftovers.sh
((failed)) && exit 1
[[ $part == setup ]] && echo "answers: $tmp" || rm -rf "$tmp"
# 3: not a result either way.
((blocked)) && exit 3
exit 0
