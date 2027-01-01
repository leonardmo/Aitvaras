#!/usr/bin/env python3
"""Keeps hard-coded lists of programs, services and special cases out of the code.

AGENTS.md, "General, never one program's case": Aitvaras handles any program,
service and system in a general way. This check finds the usual sign of the
opposite, a growing list of names, in the code of the core and the apps:

- a list is eight or more texts in a row ("a", "b", ... or "a" | "b" ...);
- in the crates that judge commands (JUDGES) every text counts, not only lists,
  so no rule about a single command slips in.

scripts/word-lists.txt holds what exists, per file: the number of texts and the
reason. More than that fails. So does less, so that the number only goes
down: `--lower` writes the smaller numbers, and never a bigger one. A new or
bigger entry is written by hand, with a reason the review checks; one marked
`old:` or `command:` can't be new or bigger than on the base (`--base <rev>`,
origin/main if not given).

What it can't see (a list in a data file, one built from pieces, a screen or a
tool for one service) is the reviewer's (.claude/skills/review-pr/dangers.md).
"""

import re
import subprocess
import sys
from pathlib import Path

LIST = Path("scripts/word-lists.txt")
LONG = 8
JUDGES = ("core/crates/aitvaras-commands/src/",)
PATHS = ["core/*.rs", "apps/*.swift", "apps/*.kt"]
SKIP = re.compile(r"(^|/)(tests?|Tests|androidTest|[Gg]enerated|Gallery|examples|benches)/|aitvaras-testkit/|aitvaras-typical-work/")

# One token of the source: a comment, a text, a character or anything else.
TOKEN = re.compile(
    r'(?P<comment>//[^\n]*|/\*.*?\*/)'
    r'|(?P<text>[bc]?r(?P<hashes>#+)".*?"(?P=hashes)|"""(?:.*?)"""|[bc]?r"[^"]*"|[bc]?"(?:[^"\\]|\\.)*")'
    r"|(?P<char>'(?:[^'\\\n]|\\[^\n]{1,8}?)')"
    r"|(?P<space>\s+)"
    r"|(?P<other>.)",
    re.S,
)
TEST_MODULE = re.compile(r"^#\[cfg\(test\)\]\s*\n(?:#\[[^\n]*\]\s*\n)*(?:pub(?:\([^)]*\))? )?mod \w+ \{.*?^\}", re.S | re.M)


def count(source: str, every: bool) -> int:
    """Texts in long lists, or every text."""
    source = TEST_MODULE.sub("", source)
    total = run = 0
    for token in TOKEN.finditer(source):
        kind = token.lastgroup if token.lastgroup != "hashes" else "text"
        if kind == "text":
            run += 1
            total += every
        elif kind == "other" and token.group() not in ",|&":
            total += run if run >= LONG and not every else 0
            run = 0
    return total + (run if run >= LONG and not every else 0)


def found() -> dict[str, int]:
    files = subprocess.run(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard", "--", *PATHS],
        check=True, capture_output=True, text=True,
    ).stdout.splitlines()
    counts = {}
    for name in sorted(set(files)):
        if SKIP.search(name) or not Path(name).is_file():
            continue
        n = count(Path(name).read_text(encoding="utf-8"), name.startswith(JUDGES))
        if n:
            counts[name] = n
    return counts


def known(text: str) -> tuple[list[str], dict[str, tuple[int, str]]]:
    head, entries = [], {}
    for line in text.splitlines():
        if not line.strip() or line.startswith("#"):
            head.append(line)
            continue
        parts = line.split(None, 2)
        if len(parts) < 3 or not parts[0].isdigit():
            sys.exit(f"✗ {LIST}: every line is `<number> <file> <reason>`: {line}")
        if parts[1] in entries:
            sys.exit(f"✗ {LIST}: {parts[1]} is listed twice")
        entries[parts[1]] = (int(parts[0]), parts[2])
    return head, entries


def raised(entries: dict[str, tuple[int, str]], base: str) -> list[str]:
    """Entries of the kinds that only shrink, and are new or bigger than on the base."""
    fork = subprocess.run(["git", "merge-base", base, "HEAD"], capture_output=True, text=True).stdout.strip()
    if not fork:
        print(f"• word lists: base {base} not available, old entries not compared (git fetch origin)")
        return []
    shown = subprocess.run(["git", "show", f"{fork}:{LIST}"], capture_output=True, text=True)
    if shown.returncode:
        return []  # the base is from before this check
    before = known(shown.stdout)[1]
    return [
        f"{f}: {n}, {before.get(f, (0,))[0]} on the base"
        for f, (n, why) in entries.items()
        if not why.startswith("fixed: ") and n > before.get(f, (0,))[0]
    ]


def main() -> int:
    args = sys.argv[1:]
    lower = "--lower" in args
    args = [a for a in args if a != "--lower"]
    if args and (args[0] != "--base" or len(args) != 2):
        print(f"usage: {sys.argv[0]} [--lower] [--base <rev>]", file=sys.stderr)
        return 2
    counts = found()
    head, entries = known(LIST.read_text(encoding="utf-8"))
    grown = raised(entries, args[1] if args else "origin/main")
    more = [f"{f}: {n} texts, {entries.get(f, (0,))[0]} allowed" for f, n in counts.items() if n > entries.get(f, (0,))[0]]
    less = {f: counts.get(f, 0) for f, (n, _) in entries.items() if counts.get(f, 0) < n}
    if lower and less:
        kept = {f: (less.get(f, n), why) for f, (n, why) in entries.items() if less.get(f, n)}
        LIST.write_text("\n".join(head + [f"{n} {f} {why}" for f, (n, why) in kept.items()]) + "\n", encoding="utf-8")
        print(f"• {LIST}: {len(less)} numbers lowered")
        less = {}
    if more:
        print("✗ a new or longer hard-coded list (AGENTS.md, \"General, never one program's case\"):", file=sys.stderr)
        print("\n".join(f"    {line}" for line in more), file=sys.stderr)
        print(f"  Solve it for any program or service instead. A list a format or a protocol fixes goes into {LIST}, with the reason.", file=sys.stderr)
    if less:
        print(f"✗ {LIST} is out of date, lists got shorter. Run scripts/check-word-lists.py --lower:", file=sys.stderr)
        print("\n".join(f"    {f}: {n}" for f, n in less.items()), file=sys.stderr)
    if grown:
        print(f"✗ {LIST}: only `fixed:` entries may be new or grow:", file=sys.stderr)
        print("\n".join(f"    {line}" for line in grown), file=sys.stderr)
    return 1 if more or less or grown else 0


if __name__ == "__main__":
    sys.exit(main())
