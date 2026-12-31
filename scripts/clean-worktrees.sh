#!/usr/bin/env bash
# Frees disk space that builds leave in this repository's worktrees.
#
# Each worktree builds its own copy of everything: core/target alone grows
# past 10 GB, because cargo keeps every old build hash, and SwiftPM, Xcode and
# the Mac app add a few more GB. Many worktrees, each left behind after its PR
# merged, fill a disk within days. All of it is rebuilt on the next build.
#
# Usage: scripts/clean-worktrees.sh [command] [options]
#   report          (default) every worktree with its build size and state
#   sweep           what is safe without asking: removes merged worktrees and
#                   deletes the build output of idle ones (see below)
#   done <path>     finish one worktree: delete its build output, then
#                   `git worktree remove` it. Refuses uncommitted changes.
#   builds [<path>] delete one worktree's build output (default: this one)
# Options: --dry-run (say what would happen), --quiet (print only removals),
#          --idle-hours <n> (default 24), --merged-hours <n> (default 2)
#
# sweep never touches the main checkout, the worktree it runs in, or one that
# holds a `.keep-builds` file, and it waits until a worktree has not been used
# (commit, checkout, staging or a build) for --merged-hours when its branch is
# merged and --idle-hours otherwise. Then it
#   - removes the worktree when its branch was merged or deleted on origin and
#     it has no uncommitted or untracked changes (the local branch stays);
#   - otherwise deletes its build output and keeps the worktree.
# Folders that look like worktrees of this repo but that git no longer knows
# (their removal failed halfway) are reported, and their build output is
# deleted; the rest of such a folder is left for a person to check.
set -uo pipefail

# Build output, relative to a worktree root. All of it is gitignored.
BUILD_DIRS=(core/target .build .build-xcode .build-e2e .swiftpm
    apps/macos/.build-xcode apps/macos/.build-release apps/macos/.build-rust apps/macos/AitvarasMac/.build
    apps/android/.build-rust apps/android/build apps/android/.gradle apps/android/.kotlin
    apps/android/app/build apps/android/core/build apps/android/core/src/main/jniLibs design/node_modules)

cmd=report; dry=; quiet=; idle_hours=24; merged_hours=2; target=
while [[ $# -gt 0 ]]; do
    case "$1" in
        report|sweep|done|builds) cmd="$1" ;;
        --dry-run) dry=1 ;;
        --quiet) quiet=1 ;;
        --idle-hours) idle_hours="${2:?}"; shift ;;
        --merged-hours) merged_hours="${2:?}"; shift ;;
        -h|--help) sed -n '2,/^set /p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
        -*) echo "unknown option: $1" >&2; exit 2 ;;
        *) target="$1" ;;
    esac
    shift
done

here="$(git rev-parse --show-toplevel)" || exit 1
main="$(git worktree list --porcelain | sed -n '1s/^worktree //p')"
now="$(date +%s)"

say() { [[ -n "$quiet" ]] || echo "$@"; }
kb_human() { awk -v k="$1" 'BEGIN { if (k >= 1048576) printf "%.1f GB", k/1048576; else printf "%d MB", k/1024 }'; }

build_kb() { # total size of a worktree's build output, in KB
    local total=0 d kb
    for d in "${BUILD_DIRS[@]}"; do
        [[ -d "$1/$d" ]] || continue
        kb="$(du -sk "$1/$d" 2>/dev/null | cut -f1)"
        total=$((total + ${kb:-0}))
    done
    echo "$total"
}

delete_builds() {
    local wt="$1" d kb
    kb="$(build_kb "$wt")"
    [[ "$kb" -gt 0 ]] || return 0
    if [[ -n "$dry" ]]; then echo "would delete builds in $wt ($(kb_human "$kb"))"; return 0; fi
    for d in "${BUILD_DIRS[@]}"; do
        [[ -d "$wt/$d" ]] || continue
        # SwiftPM checkouts are read-only; without this, rm stops halfway.
        chmod -R u+w "$wt/$d" 2>/dev/null
        rm -rf "${wt:?}/$d"
    done
    echo "deleted builds in $wt ($(kb_human "$kb"))"
}

last_used() { # newest of HEAD, index, reflog and build timestamps, in epoch seconds
    local wt="$1" gd newest=0 f t
    gd="$(git -C "$wt" rev-parse --absolute-git-dir 2>/dev/null)" || { echo 0; return; }
    for f in "$gd/HEAD" "$gd/index" "$gd/logs/HEAD" "$wt/core/target/debug/.cargo-lock" \
             "$wt/core/target" "$wt/.build" "$wt/apps/macos/.build-xcode" "$wt/apps/macos/.build-release"; do
        [[ -e "$f" ]] || continue
        t="$(stat -f %m "$f" 2>/dev/null || stat -c %Y "$f" 2>/dev/null || echo 0)"
        [[ "$t" -gt "$newest" ]] && newest="$t"
    done
    echo "$newest"
}

branch_state() { # merged | gone | open | local | detached
    local wt="$1" branch="$2"
    [[ -n "$branch" ]] || { echo detached; return; }
    if command -v gh >/dev/null && [[ -n "$(gh pr list --head "$branch" --state merged --json number --jq '.[].number' 2>/dev/null)" ]]; then
        echo merged; return
    fi
    if git ls-remote --exit-code --heads origin "$branch" >/dev/null 2>&1; then echo open; return; fi
    # Pushed once (it tracks its own name on origin) but deleted there since:
    # merged or abandoned. A branch made with `-b x origin/main` tracks main.
    if [[ "$(git -C "$wt" rev-parse --abbrev-ref "$branch@{upstream}" 2>/dev/null)" == "origin/$branch" ]]; then
        echo gone
    else
        echo local
    fi
}

remove_worktree() {
    local wt="$1"
    if [[ -n "$(git -C "$wt" status --porcelain 2>/dev/null)" ]]; then
        echo "kept $wt: uncommitted or untracked changes" >&2; return 1
    fi
    delete_builds "$wt"
    if [[ -n "$dry" ]]; then echo "would remove worktree $wt"; return 0; fi
    git -C "$main" worktree remove "$wt" && echo "removed worktree $wt (branch kept)"
}

# Registered worktrees as "path<TAB>branch" lines (branch empty when detached).
worktrees() {
    git worktree list --porcelain | awk '
        /^worktree / { if (p != "") print p "\t" b; p = substr($0, 10); b = "" }
        /^branch / { b = substr($0, 8); sub("^refs/heads/", "", b) }
        END { if (p != "") print p "\t" b }'
}

# Sibling folders named like this repo's worktrees whose .git points nowhere.
orphans() {
    local d gitdir
    for d in "$(dirname "$main")/$(basename "$main")"-*/; do
        d="${d%/}"
        [[ -f "$d/.git" ]] || continue
        gitdir="$(sed -n 's/^gitdir: //p' "$d/.git")"
        [[ -n "$gitdir" && ! -d "$gitdir" ]] && echo "$d"
    done
}

case "$cmd" in
report)
    printf '%-10s %-9s %8s  %s\n' BUILDS STATE IDLE WORKTREE
    while IFS=$'\t' read -r wt branch; do
        [[ -d "$wt" ]] || continue
        idle=$(( (now - $(last_used "$wt")) / 3600 ))
        printf '%-10s %-9s %7sh  %s %s\n' "$(kb_human "$(build_kb "$wt")")" \
            "$(branch_state "$wt" "$branch")" "$idle" "$wt" "${branch:+($branch)}"
    done < <(worktrees)
    while read -r o; do
        [[ -n "$o" ]] && printf '%-10s %-9s %8s  %s\n' "$(kb_human "$(build_kb "$o")")" orphan - "$o"
    done < <(orphans)
    say "Free: $(df -h "$main" | awk 'NR==2 { print $4 }')"
    ;;
sweep)
    while IFS=$'\t' read -r wt branch; do
        [[ -d "$wt" && "$wt" != "$here" && "$wt" != "$main" ]] || continue
        if [[ -e "$wt/.keep-builds" ]]; then say "skip $wt: .keep-builds"; continue; fi
        state="$(branch_state "$wt" "$branch")"
        # Work on a merged branch is over, so it needs only a short grace period.
        case "$state" in merged|gone) wait_h="$merged_hours" ;; *) wait_h="$idle_hours" ;; esac
        if [[ $(( now - $(last_used "$wt") )) -lt $(( wait_h * 3600 )) ]]; then
            say "skip $wt: used in the last ${wait_h}h"; continue
        fi
        case "$state" in
            merged|gone) remove_worktree "$wt" || delete_builds "$wt" ;;
            *) delete_builds "$wt" ;;
        esac
    done < <(worktrees)
    while read -r o; do
        [[ -n "$o" ]] || continue
        delete_builds "$o"
        say "orphan $o: git no longer knows this worktree; check it and delete the folder by hand"
    done < <(orphans)
    [[ -n "$dry" ]] || git worktree prune
    ;;
done)
    [[ -n "$target" ]] || { echo "usage: $0 done <worktree path>" >&2; exit 2; }
    target="$(cd "$target" && pwd -P)" || exit 1
    [[ "$target" != "$main" ]] || { echo "refusing to remove the main checkout" >&2; exit 1; }
    remove_worktree "$target"
    ;;
builds)
    delete_builds "$(cd "${target:-$here}" && pwd -P)"
    ;;
esac
