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


SPECS = {PHONE: "# Android\n\n## Chat\n\nText about Drafts.\n"}
MERGED = {"704": [MAC], "705": ["apps/android/app/src/main/kotlin/app/aitvaras/android/session/NewChat.kt"], "693": ["core/crates/aitvaras-chat/src/lib.rs"]}
# What rule 2 asks for, so that the cases below are about rule 1 alone.
ALL = "\nMac: built and tested\nAndroid: built and tested\nServer: not affected, app only\n"


def expect(wanted, files, body="", about="", platforms=ALL):
    """`wanted`: what each problem must contain, in order; [] passes."""
    global failed
    got = check.problems(files, body.removesuffix("\n") + platforms, lambda path: SPECS.get(path, ""), lambda number: MERGED.get(number, []))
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
ON_PURPOSE = f'Not on Android: on purpose, {PHONE}, "Chat"'
expect([NO_SPEC], [MAC], ON_PURPOSE)
expect([], [MAC], f"{ON_PURPOSE}\nSpec unchanged: the spec says it already")
expect([], [MAC, SPEC], f'- **Not on Android:** on purpose, `{PHONE}`, "Chat"')
expect([NO_MAC], [SPEC], ON_PURPOSE)
expect([NO_ANDROID], [MAC, SPEC], "Not on Android: #534", "an issue is no answer")
expect([NO_ANDROID], [MAC, SPEC], "Not on Android: not built yet, see https://github.com/example/example/issues/12", "nor is its address")
expect([NO_ANDROID], [MAC, SPEC], "Not on Android: the phone has no window", "a reason that isn't in the spec")
expect([NO_ANDROID], [MAC, SPEC], f'Not on Android: on purpose, {PHONE}, "Drafts"', "a heading that doesn't exist")
expect([NO_ANDROID], [MAC, SPEC], 'Not on Android: on purpose, design/components/none.md, "Chat"', "a spec that doesn't exist")
expect([NO_ANDROID], [MAC, SPEC], f'Not on Android: later, {PHONE}, "Chat"', "a promise beside a real heading")
expect([NO_ANDROID], [MAC, SPEC], ON_PURPOSE.replace("Android", "Mac", 1), "the line of the wrong app")
expect([NO_ANDROID], [MAC, SPEC], "Not on Android:", "no reason")
expect([NO_ANDROID], [MAC, SPEC], "Not on Android: <on purpose, the spec section>", "a placeholder")
expect([NO_ANDROID], [MAC, SPEC], f"This is {ON_PURPOSE}", "inside a sentence")
expect([], [ANDROID, SPEC], "Already on Mac: #704", "the other half of a merged PR")
expect([NO_MAC], [ANDROID, SPEC], "Already on Mac: #693", "a merged PR without that app's UI")
expect([NO_MAC], [ANDROID, SPEC], "Already on Mac: #999", "a PR that isn't merged")
expect([], [MAC, SPEC], "Fix on Mac only: Android never cut the text off")
expect([NO_ANDROID], [MAC, SPEC], "Fix on Mac only: Android follows later", "a fix that waits")
expect([NO_ANDROID], [MAC, SPEC], "Fix on Android only: the Mac is right", "a fix in the wrong app")
expect([NO_MAC, NO_ANDROID], [SPEC], "Fix on Mac only: the Mac was wrong", "a spec change is no fix in one app")
expect([NO_ANDROID, NO_SPEC], [MAC], f"<!--\nNo visible change: a refactor\n{ON_PURPOSE}\n-->", "the template's hint")
expect([NO_ANDROID, NO_SPEC], [MAC], "Text\n<!-- hint -->\n<!-- No visible change: a refactor -->", "a hint after another")
expect([], [MAC], "<!-- hint -->\nNo visible change: a refactor\n<!-- hint -->", "between two hints")

expect([NO_ANDROID], [MAC, SPEC], "Fix on Mac only: Android waits for #712", "a fix that waits for an issue")
expect([NO_ANDROID], [MAC, SPEC], "Fix on Mac only: Android gets it in its own PR #712", "a fix that waits for a numbered PR")
expect([], [MAC, SPEC], "Fix on Mac only: Android has no dictation (#702)", "a fix of what one app has")
expect([], [SPEC], "Core first: both apps show the new state in one PR", "a spec alone")
expect([NO_ANDROID], [MAC, SPEC], "Core first: Android shows the new state", "core first with an app in it")
expect([], [MAC, SPEC], "Maintainer allows a gap on Android: said in chat that the phone can wait")
expect([NO_ANDROID], [MAC, SPEC], "Maintainer allows a gap on Mac: said in chat", "the maintainer's word on the other app")

SESSION = "apps/android/app/src/main/kotlin/app/aitvaras/android/session/NewChat.kt"
expect([], [MAC, SPEC, SESSION], about="Android's part outside its ui folder")
SYM = "apps/android/app/src/main/res/drawable/sym_bolt.xml"
expect([NO_ANDROID], [MAC, SPEC, "design/glyphs.json", SYM], about="a new symbol doesn't build it there")
expect([], [SPEC, "design/glyphs.json", SYM], "Core first: both apps show it in one PR", "core first with a new symbol")
expect([], [MAC, SPEC], "Already on Android: #705", "the other half was in its session code")
expect([NO_ANDROID], [MAC, SPEC, "apps/android/app/src/test/kotlin/app/aitvaras/android/ChatTest.kt"], about="a test alone doesn't build it there")
expect([], [SPEC], "Core first: both apps show it in the next PR", "core first in the words people use")
expect([], [MAC, SPEC], "Maintainer allows a gap on Android: said in chat that it can come later", "a gap for later, allowed")

# Every platform has its line when the product's code changes.
CORE = "core/crates/aitvaras-chat/src/service.rs"
WORDS = ["No word on Mac", "No word on Android", "No word on Server"]
expect([], [CORE])
expect(WORDS, [CORE], platforms="", about="the core without a word")
expect(WORDS, [CORE], "<!--" + ALL + "-->", "the lines in a comment", "")
expect(WORDS[2:], [CORE], "Mac: tested by hand\nAndroid: unit tests pass", "the server forgotten", "")
for no in ("later", "in a follow-up", "not built yet", "the next PR", "done", "<what was built>", "TODO test it"):
    expect(WORDS[1:2], [CORE], f"Mac: tested by hand\nAndroid: {no}\nServer: the same code", f'"{no}" is no answer', "")
expect([], [CORE], "Mac: tested by hand\nAndroid: tests pass, not tried on a real phone\nServer: the same code", "saying what wasn't tried is fine", "")
for no in ("tracked in #712", "see #712", "will come soon", "postponed to M2", "n/a n/a", "nothing built there yet", "not tested", "will be built in M2", "#712 covers this", "wasn't tested", "https://github.com/example/example/issues/12 has it"):
    expect(WORDS[1:2], [CORE], f"Mac: tested by hand\nAndroid: {no}\nServer: the same code", f'"{no}" is no answer', "")
for fine in ("tested, shows the notice when the CLI is missing", "tested; the Later button works", "not affected: this screen is not there on the phone",
             "built and tested; not included in the widget on purpose", "tested: a message waits for the end of the turn", "tests of #721 still pass", "verified on the emulator", "tested opening a pull request",
             "unit tests pass, not tested on a real phone", "not affected, nothing to build",
             "nothing changes there", "nothing to do, the code is shared", "the phone doesn't run agents"):
    expect([], [CORE], f"Mac: tested by hand\nAndroid: {fine}\nServer: the same code", f'"{fine}"', "")
expect(["No word on Server"], [CORE], "Core first: the apps show it in one PR", "core first still names the server", "")
expect(WORDS, [CORE, "apps/macos/AitvarasMac/Sources/AitvarasMacUI/Session/MacNotifier.swift"], "Core first: the apps come next", "core first with an app's code in it", "")
expect([], [CORE, SPEC], "Core first: the apps show it in one PR\nServer: tested with a chat there", "core and spec first", "")
for code in ("core/bins/aitvarasd/src/daemon.rs", "core/crates/aitvaras-store/migrations/0053_x.sql", "apps/macos/App/main.swift", "deploy/install.sh"):
    expect(WORDS, [code], platforms="")
expect([], ["deploy/README.md"], platforms="")
expect(WORDS, [CORE], "No visible change: how programs are started", platforms="", about="an invisible change of the core still names every platform")
expect(["No word on Server"], [MAC], "No visible change: a fix\nMac: tested by hand\nAndroid: doesn't have the problem", platforms="", about="the same for an app, with one platform missing")
expect([], [CORE], "No visible change: splits a file in two", about="a refactor of the core that names them")
for quiet in ("core/crates/aitvaras-chat/tests/chat.rs", "core/Cargo.lock", "scripts/check-rules.sh",
              "apps/macos/AitvarasMac/Sources/AitvarasCore/Generated/aitvaras_ffi.swift",
              "apps/macos/AitvarasMac/Sources/AitvarasMacUI/Gallery/CardSections.swift"):
    expect([], [quiet], platforms="")

# New gaps in the baseline of the core's state.
for wanted, before, after, about in (
        (0, {"android": {"A.b": "#1"}}, {"android": {"A.b": "#1"}}, "a known gap"),
        (1, {"android": {"A.b": "#1"}}, {"android": {"A.b": "#1", "A.c": "#2"}}, "a new gap with an issue"),
        (1, {}, {"mac": {"A.b": "waits for #2"}}, "a new app's gap"),
        (1, {}, {"android": {"A.b": "Not built yet, comes in a later pull request"}}, "a new gap with a promise"),
        (1, {}, {"android": {"A.b": "Android shows it in its own PR #712"}}, "a new gap with a numbered promise"),
        (1, {}, {"android": {"A.b": "https://github.com/example/example/issues/12"}}, "a new gap with an issue's address"),
        (0, {}, {"android": {"A.b": "The phone has no window to show it, decided in #12"}}, "a reason that cites an issue"),
        (0, {}, {"android": {"A.b": "The phone has no window"}}, "a new gap with a reason")):
    ok = len(check.postponed(before, after)) == wanted
    failed = failed or not ok
    print(f"  {'ok   ' if ok else 'WRONG'} baseline: {about}")

template = os.path.join(os.path.dirname(SCRIPT), "..", ".github", "PULL_REQUEST_TEMPLATE.md")
with open(template, encoding="utf-8") as file:
    text = file.read()
    expect([NO_ANDROID, NO_SPEC, *WORDS], [MAC], text, "the untouched PR template", "")
    expect([NO_ANDROID, NO_SPEC, *WORDS], [MAC], re.sub("<!--|-->", "", text), "its hints, uncommented but not filled in", "")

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
    run(0, "the line in the description settles it", PR_BODY="No visible change: moves a file" + ALL)
    git("switch", "-qc", "accent", "main~1")
    write("apps/macos/AitvarasMac/Sources/AitvarasMacUI/Chat/Café.swift")
    git("add", "-A")
    git("commit", "-qm", "A file name with an accent")
    run(1, "an issue doesn't settle it", NO_ANDROID, PR_BODY="Not on Android: #1" + ALL, PR_HEAD="accent")
    git("switch", "-q", "main")
    git("mv", MAC, MAC.replace("TurnPanel", "Panel"))
    git("commit", "-qm", "Rename the panel (#7)")
    git("commit", "-q", "--allow-empty", "-m", "Revert (#7) in words only")
    git("switch", "-qc", "phone")
    write(ANDROID)
    write(PHONE)
    git("add", "-A")
    git("commit", "-qm", "The phone's half")
    run(0, "the merged half is found in the history", PR_BODY="Already on Mac: #7" + ALL, PR_HEAD="phone")
    run(1, "a number that never merged isn't", NO_MAC, PR_BODY="Already on Mac: #70" + ALL, PR_HEAD="phone")
    write("design/core-state-baseline.json")
    with open(os.path.join(root, "design/core-state-baseline.json"), "w", encoding="utf-8") as out:
        out.write('{"android": {"A.b": "#9"}}')
    git("add", "-A")
    git("commit", "-qm", "A gap")
    run(1, "a new gap with an issue fails, also as a refactor", "waits for #9", PR_BODY="No visible change: a refactor", PR_HEAD="phone")
    run(1, "a name with an accent counts", NO_ANDROID, PR_HEAD="accent")
    run(1, "an unknown base fails", "can't be read", PR_BASE="nowhere")

if failed:
    sys.exit(1)
print("✓ both-apps check tests passed")
