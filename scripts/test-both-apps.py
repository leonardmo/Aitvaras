#!/usr/bin/env python3
"""Regression tests for scripts/check-both-apps.py. Runs in the "Both apps"
workflow before the check itself."""
import importlib.util
import os
import re
import subprocess
import sys
import tempfile

SCRIPT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "check-both-apps.py")
spec = importlib.util.spec_from_file_location("check", SCRIPT)
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)

MAC = "apps/macos/AitvarasMac/Sources/AitvarasMacUI/Chat/TurnPanel.swift"
ANDROID = "apps/android/app/src/main/kotlin/app/aitvaras/android/ui/chat/TurnPanel.kt"
SPEC = "design/components/activity-panel.md"
CATALOG = "design/catalog/cards.js"
PHONE = "design/components/android.md"
failed = False


def expect(wanted, files, body="", about=""):
    """`wanted`: what each problem must contain, in order; [] passes."""
    global failed
    got = check.problems(files, body)
    ok = len(got) == len(wanted) and all(w in g for w, g in zip(wanted, got))
    names = ", ".join(os.path.basename(f) for f in files)
    print(f"  {'ok   ' if ok else 'WRONG'} {about or names} {'→ ' + ' | '.join(wanted) if wanted else 'passes'}")
    if not ok:
        failed = True
        print(f"        got: {got}", file=sys.stderr)


NO_MAC, NO_ANDROID, NO_SPEC = 'not the Mac app', 'not the Android app', 'no spec in design/'

# Which changes ask for something.
expect([], [], about="no change")
expect([], ["core/Cargo.toml", "docs/ROADMAP.md", "scripts/check-rules.sh"], about="nothing of the design")
expect([NO_ANDROID, NO_SPEC], [MAC])
expect([NO_MAC, NO_SPEC], [ANDROID])
expect([NO_MAC, NO_SPEC], ["apps/android/app/src/main/res/values/strings.xml"])
expect([], ["design/glyphs.json", "design/generated/swift/AitvarasGlyph.swift", "apps/android/app/src/main/res/drawable/sym_new.xml"], about="a new glyph")
expect([NO_SPEC], [MAC, ANDROID])
expect([], [MAC, ANDROID, SPEC])
expect([NO_ANDROID], [MAC, SPEC])
expect([NO_MAC, NO_ANDROID], [SPEC])
expect([NO_MAC, NO_ANDROID], [CATALOG])
expect([NO_ANDROID], [PHONE])
expect([NO_ANDROID], ["design/catalog/phone.css"])
expect([NO_MAC], [PHONE, ANDROID])
expect([NO_MAC, NO_ANDROID], [PHONE, SPEC])
expect([NO_SPEC], [MAC, ANDROID, PHONE], about="the phone's spec says nothing about the Mac")
expect([], [MAC, ANDROID, PHONE, SPEC])
expect([], ["design/tokens/size.tokens.json", "design/generated/swift/AitvarasTokens.swift"], about="tokens reach the apps by themselves")
expect([NO_ANDROID], [MAC, "design/motion/choreography.json"])
expect([], ["design/catalog/references/cards-light.png"])
for quiet in ("Gallery/CardSections.swift", "Session/AppSession.swift"):
    expect([], [f"apps/macos/AitvarasMac/Sources/AitvarasMacUI/{quiet}"])
expect([], ["apps/android/app/src/main/kotlin/app/aitvaras/android/session/Session.kt",
            "apps/android/app/src/test/kotlin/app/aitvaras/android/ui/PartsTest.kt",
            "apps/macos/AitvarasMac/Tests/AitvarasMacUITests/CardTests.swift"], about="state and tests")

# The lines that answer it.
expect([], [MAC], "No visible change: splits a file in two")
expect([], [SPEC], "What and why\r\n\r\nno visible change: fixes a typo\r\n", "Windows line endings, lower case")
expect([NO_SPEC], [MAC], "Not on Android: #534")
expect([], [MAC], "Not on Android: #534\nSpec unchanged: the spec says it already")
expect([], [MAC, SPEC], "- **Not on Android:** the phone has no window")
expect([], [MAC, SPEC], "Not on Android: https://github.com/example/example/issues/12")
expect([], [MAC, SPEC], "Not on Android: <https://github.com/example/example/issues/12>")
expect([NO_MAC], [SPEC], "Not on Android: #534")
expect([], [ANDROID, SPEC], "Not on Mac: #535")
expect([NO_ANDROID], [MAC, SPEC], "Not on Mac: #535", "the line of the wrong app")
expect([NO_ANDROID], [MAC, SPEC], "Not on Android:", "no reason")
expect([NO_ANDROID], [MAC, SPEC], "Not on Android: later", "one word is no reason")
expect([NO_ANDROID], [MAC, SPEC], "Not on Android: <#issue or the reason>", "a placeholder")
expect([NO_ANDROID], [MAC, SPEC], "This is Not on Android: #534", "inside a sentence")
expect([NO_ANDROID, NO_SPEC], [MAC], "<!--\nNo visible change: a refactor\nNot on Android: #1\n-->", "the template's hint")
expect([NO_ANDROID, NO_SPEC], [MAC], "<!-- No visible change: a refactor", "a comment that never ends")
expect([], [MAC], "<!-- hint -->\nNo visible change: a refactor\n<!-- hint -->", "between two hints")
template = os.path.join(os.path.dirname(SCRIPT), "..", ".github", "PULL_REQUEST_TEMPLATE.md")
with open(template, encoding="utf-8") as file:
    text = file.read()
    expect([NO_ANDROID, NO_SPEC], [MAC], text, "the untouched PR template")
    expect([NO_ANDROID, NO_SPEC], [MAC], re.sub("<!--|-->", "", text), "its hints, uncommented but not filled in")

# The script itself, in a throwaway repository.
with tempfile.TemporaryDirectory() as root:
    env = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_SYSTEM": os.devnull,
           "GIT_AUTHOR_NAME": "Test", "GIT_AUTHOR_EMAIL": "test@example.org",
           "GIT_COMMITTER_NAME": "Test", "GIT_COMMITTER_EMAIL": "test@example.org"}

    def git(*args):
        subprocess.run(["git", *args], cwd=root, env=env, check=True, capture_output=True)

    def write(path):
        os.makedirs(os.path.join(root, os.path.dirname(path)), exist_ok=True)
        with open(os.path.join(root, path), "w", encoding="utf-8") as out:
            out.write("x\n")

    def run(wanted, about, says="", **more):
        global failed
        got = subprocess.run([sys.executable, SCRIPT], cwd=root, capture_output=True, text=True,
                             env={**env, "PR_BASE": "main", "PR_HEAD": "pr", "PR_BODY": "", **more})
        ok = got.returncode == wanted and says in got.stdout + got.stderr
        print(f"  {'ok   ' if ok else 'WRONG'} {about}")
        if not ok:
            failed = True
            print(f"        exit {got.returncode}: {got.stdout}{got.stderr}", file=sys.stderr)

    git("init", "-q", "-b", "main", ".")
    write(MAC)
    git("add", "-A")
    git("commit", "-qm", "Start")
    git("switch", "-qc", "pr")
    write("docs/notes.md")
    git("add", "-A")
    git("commit", "-qm", "Notes")
    git("switch", "-q", "main")
    write(SPEC)
    git("add", "-A")
    git("commit", "-qm", "A spec on the base branch only")
    run(0, "a PR without a design change passes, also when the base has one")
    git("switch", "-q", "pr")
    os.makedirs(os.path.join(root, "old"))
    git("mv", MAC, "old/TurnPanel.swift")
    git("commit", "-qm", "Move the view away")
    run(1, "a view moved out of the app counts", NO_ANDROID)
    run(1, "the message names the short way out", "No visible change: <what it is>")
    run(0, "the line in the description settles it", PR_BODY="No visible change: moves a file")
    git("switch", "-qc", "accent", "main~1")
    write("apps/macos/AitvarasMac/Sources/AitvarasMacUI/Chat/Café.swift")
    git("add", "-A")
    git("commit", "-qm", "A file name with an accent")
    run(1, "a name with an accent counts", NO_ANDROID, PR_HEAD="accent")
    run(1, "an unknown base fails", "can't be read", PR_BASE="nowhere")

if failed:
    sys.exit(1)
print("✓ both-apps check tests passed")
