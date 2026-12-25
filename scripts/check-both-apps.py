#!/usr/bin/env python3
"""Fails a pull request that changes the design in one app only and doesn't
say so (AGENTS.md, "One design, every app"). Used by the "Both apps" workflow.

    PR_BODY=<description> PR_BASE=<ref> PR_HEAD=<sha> scripts/check-both-apps.py

    Before opening the PR: PR_BODY="$(cat body.md)" scripts/check-both-apps.py
    (compares HEAD with origin/main)

A change to one app's UI, a component spec or the catalog has to reach every
app, and a UI change its spec. Where it doesn't, one line in the description
says why, on a line of its own:

    No visible change: <what it is>          covers all of it
    Not on Android: #123 (not built yet), or the spec section that says why
                    it differs on purpose    also: Not on Mac
    Spec unchanged: <the reason>

It sees which files change, not whether the change is the same in each app,
and no words written outside the UI code: the Mac's Session/, Android's
session/ and device/ (its notifications, for example).
Tests: scripts/test-both-apps.py.
"""
import os
import re
import subprocess
import sys

# One entry per app. A new platform is a new entry: its name in the lines
# above, its UI code (without samples, state and symbol files), and the design files about this app alone.
APPS = {
    "Mac": {
        "ui": r"^apps/macos/AitvarasMac/Sources/AitvarasMacUI/(?!Gallery/|Session/)",
        "own": None,
    },
    "Android": {
        "ui": r"^apps/android/app/src/main/(kotlin/.*/ui/|res/(?!drawable/sym_))",
        "own": r"^design/(components/android\.md|catalog/phone\.\w+)$",
    },
}
# What every app has to follow.
SHARED = r"^design/(components/|catalog/(?!references/|LUCIDE-LICENSE))"
# What counts as updating the spec, besides an app's own files for that app.
# Tokens and motion reach the apps as generated code, so they ask nothing of
# an app here.
SPEC = SHARED[:-1] + r"|tokens/|motion/)"


def lines(body):
    """The description's lines outside HTML comments (the template's hints)."""
    return re.sub(r"<!--.*?(-->|\Z)", "", body.replace("\r", ""), flags=re.S).split("\n")


def says(body, label):
    """The reason on the line "<label>: <reason>", or None. "" is no reason:
    empty, the template's placeholder, or one word that isn't an issue."""
    found = None
    for line in lines(body):
        match = re.match(rf"[\s*_-]*{re.escape(label)}\s*:[*_]*\s*(.*)$", line, re.I)
        if not match:
            continue
        reason = match[1].strip()
        good = re.search(r"(#|/issues/)\d+", reason) or len(reason.split()) >= 2 and not reason.startswith("<")
        found = found or (reason if good else "")
    return found


def problems(files, body):
    def touches(pattern):
        return pattern and any(re.search(pattern, file) for file in files)

    changed = [name for name, app in APPS.items() if touches(app["ui"])]
    own = [name for name, app in APPS.items() if touches(app["own"])]
    alone = [app["own"] for app in APPS.values() if app["own"]]
    common = [file for file in files if not any(re.search(p, file) for p in alone)]
    shared = any(re.search(SHARED, file) for file in common)
    specified = any(re.search(SPEC, file) for file in common)
    if not (changed or own or shared) or says(body, "No visible change"):
        return []
    found = []
    source = "the shared design" if shared else " and ".join(changed) or "its spec"
    for name in APPS:
        if name in changed or not (shared or changed or name in own):
            continue
        if not says(body, f"Not on {name}"):
            found.append(f'This changes {source}, but not the {name} app. Change it too, or add a line "Not on {name}: #<issue>" (or the spec section that says why it differs on purpose).')
    if any(not specified and name not in own for name in changed) and not says(body, "Spec unchanged"):
        found.append('This changes UI code, but no spec in design/. Update design/components/, or add a line "Spec unchanged: <reason>".')
    return found


def main():
    base, head = os.environ.get("PR_BASE", "origin/main"), os.environ.get("PR_HEAD", "HEAD")
    diff = subprocess.run(
        ["git", "-c", "core.quotepath=false", "diff", "--no-renames", "--name-only", f"{base}...{head}"],
        capture_output=True, text=True)
    if diff.returncode:
        sys.exit(f"✗ the changed files can't be read: {diff.stderr.strip()}")
    found = problems(diff.stdout.splitlines(), os.environ.get("PR_BODY", ""))
    for problem in found:
        print(f"✗ {problem}", file=sys.stderr)
    if found:
        print('  A refactor the user can\'t see? One line in the PR description is enough:\n'
              '  "No visible change: <what it is>". Rule: AGENTS.md, "One design, every app".', file=sys.stderr)
        sys.exit(1)
    print("✓ the design change reaches every app, or the description says why not")


if __name__ == "__main__":
    main()
