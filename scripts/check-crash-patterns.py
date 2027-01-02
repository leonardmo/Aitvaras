#!/usr/bin/env python3
"""Two mistakes that crashed the apps and that no compiler reports.

  scripts/check-crash-patterns.py [<folder>]    (part of `make rules`)

1. A list drawn by position. The framework draws a row again while the list
   is already shorter, and the look-up by position ends the app. Rows take
   their item: ForEach(items), or the item next to its number:
   ForEach(Array(items.enumerated()), id: \\.offset), itemsIndexed(items).
2. A system notification taken on the wrong thread (Mac). It comes on the
   thread that sent it. A method or closure bound to the main actor then ends
   the app before its first line. So:
   - selector: the method is `nonisolated` and goes to the main thread itself;
   - a block: `queue: .main`, as in `MainSignals`, or the closure starts with
     `@Sendable`, which binds it to no thread;
   - a publisher: `.receive(on: DispatchQueue.main)` comes right after it;
   - `for await … in center.notifications(named:)` is always fine.
   `MainActor.assumeIsolated` is no switch: off the main thread it ends the app.

What it can't see: positions that reach a list through a variable or a
function, and callbacks that aren't notifications. The compiler refuses
main-actor state in those the SDK marks as Sendable; for the others only a test
that calls from another thread helps (`DayChangeTests`). Android's receivers
run on the main thread, and Kotlin binds no method to a thread, so the second
check is for the Mac only.

scripts/rules-regression.sh plants both mistakes and checks that it fails.
"""
import re
import sys
from pathlib import Path

ROOT = Path(sys.argv[1] if len(sys.argv) > 1 else Path(__file__).resolve().parent.parent)
MAC = ["apps/macos/AitvarasMac/Sources", "apps/macos/App"]
ANDROID = ["apps/android/app/src/main"]
POSITION = "a list drawn by position ends the app when it gets shorter: draw the items"
THREAD = "a system notification may come on another thread, and the app ends there"


def blanked(text, kotlin):
    """The code with comments and the text in strings as spaces, same length.
    Code inside a string stays: "${rows[0]}" in Kotlin, "\\(rows[0])" in Swift."""
    out = []
    at = 0
    # Inside a string: its closing quotes. Inside code in a string: open brackets.
    inside = []
    code = re.compile(r"""//[^\n]*|/\*.*?(?:\*/|\Z)|'(?:\\.|[^'\\\n])'|\"\"\"|"|[(){}]""", re.S)
    into = "${" if kotlin else "\\("
    word = re.compile(re.escape(into) + r"""|\\.|\"\"\"|"|\n""", re.S)
    # Kotlin's long strings have no escapes: a \ there is a letter.
    raw = re.compile(r"""\$\{|\"\"\""*""")

    def blank(part):
        out.append(re.sub(r"[^\n]", " ", part))

    while at < len(text):
        in_string = bool(inside) and isinstance(inside[-1], str)
        text_in = raw if kotlin and in_string and inside[-1] == '"""' else word
        found = (text_in if in_string else code).search(text, at)
        end = found.start() if found else len(text)
        (blank if in_string else out.append)(text[at:end])
        if not found:
            break
        token, at = found[0], found.end()
        if in_string:
            if token == into:
                out.append(" " + token[1])
                inside.append(1)
                continue
            if token.startswith(inside[-1]) or (token == "\n" and inside[-1] == '"'):
                inside.pop()
            blank(token)
        elif token in ('"', '"""'):
            inside.append(token)
            blank(token)
        elif token in "(){}":
            out.append(token)
            if inside:
                inside[-1] += 1 if token in "({" else -1
                if inside[-1] == 0:
                    inside.pop()
        else:
            blank(token)
    return "".join(out)


def closed(code, start):
    """Where the bracket that opens at `start` closes, one further."""
    depth = 0
    for at in range(start, len(code)):
        if code[at] in "([{":
            depth += 1
        elif code[at] in ")]}":
            depth -= 1
            if depth == 0:
                return at + 1
    return len(code)


def call(code, start):
    """The arguments of the call whose ( is at `start`, and its trailing closure."""
    end = closed(code, start)
    brace = re.compile(r"\s*\{").match(code, end)
    return code[start + 1 : end - 1], code[brace.end() - 1 : closed(code, brace.end() - 1)] if brace else ""


def first_argument(arguments):
    depth = 0
    for at, letter in enumerate(arguments):
        depth += (letter in "([{") - (letter in ")]}")
        if letter == "," and depth == 0:
            return arguments[:at]
    return arguments


def looks_up(closure, name):
    """Whether `closure` reads something at the position `name`. Not with a
    label, rows[safe: i], and not in a circle, colors[i % colors.count]."""
    place = r"[\w)\]?!]\[(?!\s*\w+\s*:)[^\[\]%]*(?<![\w.$])" + re.escape(name) + r"(?!\w)[^\[\]%]*\]"
    return re.search(place, closure)


def swift_lists(code):
    for found in re.finditer(r"\b(?:ForEach|List|Table)\s*\(", code):
        arguments, closure = call(code, found.end() - 1)
        # A part of a list, rows[..<3], is a list of items.
        source = re.sub(r"(?<=[\w)])\[[^\[\]]*\]", "", first_argument(arguments))
        names = re.match(r"\{\s*(?:\[[^\]]*\]\s*)?\(?\s*(\w+)\s*(?:,\s*(\w+))?[^{}\n]*?\bin\b", closure)
        name = names[1] if names else "$0"
        zipped = re.search(r"\bzip\(", source)
        if zipped and ".enumerated()" not in source:
            # The half that holds the numbers, if one does.
            halves = call(source, zipped.end() - 1)[0]
            first = first_argument(halves)
            bad = False
            for half, place in [(first, 0), (halves[len(first) :], 1)]:
                if re.search(r"\.indices\b|\.\.[.<]", half):
                    one = names[place + 1] if names and names[2] else f"{name}.{place}"
                    bad = bad or looks_up(closure, one)
        elif ".enumerated()" in source:
            pair = looks_up(closure, name + ".offset") or looks_up(closure, name + ".0")
            bad = pair or (names and names[2] and looks_up(closure, name))
        elif re.search(r"\.\.[.<]", source):
            bad = re.search(r"\.count\b", source) or looks_up(closure, name)
        else:
            bad = re.search(r"\.indices\b", source)
        if bad:
            yield found.start()


def kotlin_lists(code):
    for found in re.finditer(r"(?<![\w.])(items|itemsIndexed)\s*\(", code):
        arguments, closure = call(code, found.end() - 1)
        whole = first_argument(arguments)
        # rows.take(rows.size - 1) is a list of items, and
        # shown.coerceAtMost(rows.size) a count: the look-up tells them apart.
        source = re.sub(r"\.\w+\([^()]+\)", "", whole)
        size = r"\.(?:size|indices|lastIndex|count\(\))(?!\w)"
        names = re.match(r"\{\s*\(?(\w+)[^{}\n]*?->", closure)
        name = names[1] if names else "it"
        if found[1] == "itemsIndexed":
            bad = names and looks_up(closure, name)
        elif re.search(size, source):
            bad = True
        else:
            counts = re.match(r"\s*(?:count\s*=|\d)", source) or re.search(size, whole)
            # A position is a number: states[row.id] is a look-up by the item.
            bad = counts and looks_up(re.sub(r"(?<![\w.$])" + re.escape(name) + r"\.[a-z]\w*", "", closure), name)
        if bad:
            yield found.start()


def swift_notifications(code):
    main = r"(?:DispatchQueue|RunLoop|OperationQueue)?\.main\b"
    for found in re.finditer(r"\baddObserver\s*\(", code):
        arguments, closure = call(code, found.end() - 1)
        selector = re.search(r"#selector\(\s*(?:\w+\.)*(\w+)", arguments)
        if selector:
            # Its own attributes and modifiers, also on the line above.
            method = re.search(r"((?:@?\b\w+(?:\([^()]*\))?\s+)*)\bfunc\s+" + selector[1] + r"\b[^{]*", code)
            if method and re.search(r"\bnonisolated\b(?!\()", method[1].split("func")[-1]):
                if "assumeIsolated" not in code[method.end() : closed(code, method.end())]:
                    continue
        elif re.search(r"\bforName\s*:", arguments):
            using = re.search(r"\busing\s*:\s*(\{.*)", arguments, re.S)
            closure = closure or (using[1] if using else "")
            if re.search(r"\bqueue\s*:\s*" + main, arguments):
                continue
            if re.match(r"\{\s*@Sendable\b", closure) and "assumeIsolated" not in closure:
                continue
        yield found.start()
    for found in re.finditer(r"\.publisher\s*\(\s*for\s*:", code):
        end = closed(code, code.index("(", found.start()))
        if not re.match(r"\s*\.receive\(\s*on\s*:\s*" + main, code[end:]):
            yield found.start()


def check():
    failed = False
    for folders, ending, rules in [
        (MAC, ".swift", [(swift_lists, POSITION), (swift_notifications, THREAD)]),
        (ANDROID, ".kt", [(kotlin_lists, POSITION)]),
    ]:
        files = [file for folder in folders for file in sorted((ROOT / folder).rglob("*" + ending)) if file.is_file()]
        if not files:
            print(f"✗ no {ending} files in {', '.join(folders)}: did the code move?", file=sys.stderr)
            failed = True
        for file in files:
            if "Generated" in file.parts:
                continue
            code = blanked(file.read_text(encoding="utf-8"), ending == ".kt")
            for rule, why in rules:
                for at in rule(code):
                    line = code.count("\n", 0, at) + 1
                    print(f"✗ {file.relative_to(ROOT)}:{line}: {why} (scripts/check-crash-patterns.py says how)", file=sys.stderr)
                    failed = True
    return failed


if __name__ == "__main__":
    sys.exit(check())
