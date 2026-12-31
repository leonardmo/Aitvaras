#!/usr/bin/env python3
"""Fails a pull request that leaves out a platform (AGENTS.md, "One design,
every app"). Used by the "Both apps" workflow.

    PR_BODY=<description> PR_BASE=<ref> PR_HEAD=<sha> scripts/check-both-apps.py

    Before opening the PR: PR_BODY="$(cat body.md)" scripts/check-both-apps.py
    (compares HEAD with origin/main)

1. A change to one app's UI, a component spec or the catalog has to reach
   every app in the same PR, and a UI change its spec. An issue for the other
   app is no answer. What is, on a line of its own in the description:

    Not on Android: on purpose, design/components/android.md, "Chat"
                    a heading that exists there   also: Not on Mac
    Already on Mac: #704    a merged PR that changed that app's code
    Fix on Mac only: <why the other app doesn't have the problem>
    Spec unchanged: <the reason>
    Core first: <what the apps get next>   a spec or core change before both
                    apps; refused once the PR touches an app's code
    Maintainer allows a gap on Android: <what they said>   also: on Mac

2. A change to the product's code says for every platform what was built and
   tested there, or why it doesn't apply:

    Mac: <...>
    Android: <...>
    Server: <...>

3. No new entry in design/core-state-baseline.json may point to an issue.

    No visible change: <what it is>          covers 1, never 2: a fix the
                    user can't see can still be missing on a platform

It sees which files change and which lines are there, not whether the change
is the same in each app or a line is true: that is for the review
(.claude/skills/review-pr/dangers.md, "Every platform").
Tests: scripts/test-both-apps.py.
"""
import json
import os
import re
import subprocess
import sys

# One entry per app. A new platform is a new entry: its name in the lines
# above, its folder, its UI code (without samples, state and symbol files), and
# the design files about this app alone.
APPS = {
    "Mac": {
        "code": "apps/macos/",
        "ui": r"^apps/macos/AitvarasMac/Sources/AitvarasMacUI/(?!Gallery/|Session/)",
        "own": None,
    },
    "Android": {
        "code": "apps/android/",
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
# The product's code, without tests, samples, generated bindings and symbols.
PRODUCT = r"^(core/(crates|bins)/[^/]+/(src|migrations)/|deploy/(?!.*\.md$)|apps/macos/App/|apps/macos/AitvarasMac/Sources/(?!.*(/Generated/|FFI/|/Gallery/))|apps/android/app/src/main/(?!res/drawable/sym_))"
PLATFORMS = [*APPS, "Server"]
BASELINE = "design/core-state-baseline.json"
# A promise instead of the work, as phrases: "the Later button works" is none.
LATER = re.compile(
    r"\b(todo|tbd|follow-?ups?|postponed|tracked in|for later|coming soon"
    r"|(comes?|follows?|built|done|added) (it )?(later|soon|next)|later(?=[.,;)]|$)"
    r"|(another|separate|later|next|its own) (pr|pull request)\b|will be (built|done|added|tested)"
    r"|waits? for (the issue|an issue|#\d+|\S*/issues/)"
    r"|not (yet )?(built|done|supported|implemented)( yet)?(?=[.,;)]|$)|not (built|done|there|supported|implemented) yet|still missing)", re.I)
ISSUE = re.compile(r"#\d+|\S*/(issues|pull)/\d+\S*")
WORK = re.compile(r"\b(test|built\b|tried|ran\b|check|verified|pass)", re.I)
UNDONE = re.compile(r"\b(not|nothing|never|\w+n't) (yet |been |was |is )*(tested|built|tried|run|checked|verified)\b( (yet|there|here))*", re.I)


def lines(body):
    """The description's lines outside HTML comments (the template's hints)."""
    return re.sub(r"<!--.*?(-->|\Z)", "", body.replace("\r", ""), flags=re.S).split("\n")


def done(reason):
    """Not only a number, "n/a" or "not tested". Whether it is true, and
    enough, is for the review: a script can't tell."""
    if ISSUE.search(reason) and not WORK.search(reason):
        return False
    return re.search(r"\w{4}", UNDONE.sub("", ISSUE.sub("", reason)))


def says(body, label, good=lambda reason: True, promise=False):
    """The reason on the line "<label>: <reason>", or None. No reason are an
    empty line, the template's placeholder, one word, a promise for later
    (unless the line is about one), and what `good` refuses."""
    for line in lines(body):
        match = re.match(rf"[\s*_-]*{re.escape(label)}\s*:[*_]*\s*(.*)$", line, re.I)
        if not match:
            continue
        reason = match[1].strip()
        if len(reason.split()) >= 2 and not reason.startswith("<") and (promise or not LATER.search(reason)) and good(reason):
            return reason
    return None


def reaches(name, files):
    return any(re.search(PRODUCT, file) and file.startswith(APPS[name]["code"]) for file in files)


def problems(files, body, read=lambda path: "", merged=lambda number: []):
    """`read`: a file's text in the PR. `merged`: the files that a merged
    pull request changed, [] for anything else."""
    def touches(pattern):
        return pattern and any(re.search(pattern, file) for file in files)

    def in_spec(reason):
        """Names a spec and one of its headings."""
        place = re.search(r'((?:design/components|docs/features)/[\w-]+\.md)\W+"([^"]+)"', reason)
        return place and re.search(rf"^#+ {re.escape(place[2])}\s*$", read(place[1]), re.M)

    def already(name):
        for line in lines(body):
            match = re.match(rf"[\s*_-]*Already on {name}\s*:[*_]*\s*#(\d+)\b", line, re.I)
            if match and reaches(name, merged(match[1])):
                return True
        return False

    invisible = says(body, "No visible change")
    # What reaches an app is any of its code: a change may sit in its session.
    reached = [name for name in APPS if reaches(name, files)]
    core_first = not reached and says(body, "Core first", promise=True)
    changed = [name for name, app in APPS.items() if touches(app["ui"])]
    own = [name for name, app in APPS.items() if touches(app["own"])]
    alone = [app["own"] for app in APPS.values() if app["own"]]
    common = [file for file in files if not any(re.search(p, file) for p in alone)]
    shared = any(re.search(SHARED, file) for file in common)
    specified = any(re.search(SPEC, file) for file in common)
    found = []
    source = "the shared design" if shared else " and ".join(changed) or "its spec"
    for name in APPS:
        if invisible or name in reached or not (shared or changed or name in own):
            continue
        fix = len(changed) == 1 and says(body, f"Fix on {changed[0]} only")
        if not (says(body, f"Not on {name}", in_spec) or already(name) or fix or core_first or says(body, f"Maintainer allows a gap on {name}", promise=True)):
            found.append(f'This changes {source}, but not the {name} app. Build it there in this PR; an issue for later is not enough. Only if it differs on purpose: "Not on {name}: on purpose, design/components/<file>.md, "<heading>"" with a heading that exists. If {name} has it already: "Already on {name}: #<merged PR>".')
    if any(not specified and name not in own for name in changed) and not (invisible or says(body, "Spec unchanged")):
        found.append('This changes UI code, but no spec in design/. Update design/components/, or add a line "Spec unchanged: <reason>".')
    if touches(PRODUCT):
        for name in PLATFORMS:
            if not (core_first and name in APPS or says(body, name, done)):
                given = says(body, name) or next((line.strip() for line in lines(body) if re.match(rf"[\s*_-]*{name}\s*:", line, re.I)), "")
                found.append(f'No word on {name}{f" that says what was done (found: {given!r})" if given else ""}. Add a line "{name}: <what was built and tested there, or why it isn\'t affected>"; an issue or "later" is no answer.')
    return found


def postponed(before, after):
    """New gaps between the apps that point to an issue or a later PR instead
    of giving a reason."""
    return [f'{BASELINE}: "{key}" is a new gap on {app} that waits for {why}. Show it there in this PR.'
            for app, entries in after.items() for key, why in entries.items()
            if key not in before.get(app, {}) and (LATER.search(str(why)) or len(ISSUE.sub("", str(why)).split()) < 4)]


def main():
    base, head = os.environ.get("PR_BASE", "origin/main"), os.environ.get("PR_HEAD", "HEAD")
    diff = subprocess.run(
        ["git", "-c", "core.quotepath=false", "diff", "--no-renames", "--name-only", f"{base}...{head}"],
        capture_output=True, text=True)
    if diff.returncode:
        sys.exit(f"✗ the changed files can't be read: {diff.stderr.strip()}")

    def git(*args):
        return subprocess.run(["git", "-c", "core.quotepath=false", *args], capture_output=True, text=True).stdout

    def merged(number):
        """Squash merges end their subject with the PR's number."""
        for line in git("log", "--format=%H %s", "--fixed-strings", f"--grep=(#{number})", base).splitlines():
            commit, _, subject = line.partition(" ")
            if subject.endswith(f"(#{number})"):
                return git("show", "--format=", "--name-only", commit).splitlines()
        return []

    files = diff.stdout.splitlines()
    found = problems(files, os.environ.get("PR_BODY", ""), lambda path: git("show", f"{head}:{path}"), merged)
    if BASELINE in files:
        start = git("merge-base", base, head).strip()
        found += postponed(*(json.loads(git("show", f"{ref}:{BASELINE}") or "{}") for ref in (start, head)))
    for problem in found:
        print(f"✗ {problem}", file=sys.stderr)
    if found:
        print('  A change the user can\'t see on any platform? "No visible change: <what it is>" stands for the lines about\n'
              '  the apps and the spec, not for "Mac:", "Android:" and "Server:". Rule: AGENTS.md, "One design, every app".', file=sys.stderr)
        sys.exit(1)
    print("✓ the change reaches every platform, or the description says why not")


if __name__ == "__main__":
    main()
