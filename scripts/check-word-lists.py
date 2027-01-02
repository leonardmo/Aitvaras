#!/usr/bin/env python3
"""Keeps hard-coded lists of programs, services and special cases out of the code.

AGENTS.md, "General, never one program's case": Aitvaras handles any program,
service and system in a general way. This check finds the usual sign of the
opposite, a growing list of names, in the code of the core and the apps:

- a list is eight or more texts in a row ("a", "b", ... or "a" | "b" ...);
- in the crates that judge commands (JUDGES) every text counts, not only lists,
  so no rule about a single command slips in.

scripts/word-lists.txt holds what exists, per file: the number of texts, a kind
and the reason. More than that fails, and so does less for a list that only shrinks,
or the room could be filled again: `--lower` writes the smaller numbers. A new or
bigger one is written by hand, and the review checks the reason. `old:` and
`command:` entries only shrink: neither the `command:` ones nor both kinds together
may be more than on the base (`--base <rev>`, origin/main if not given), so code can
move between files, and another kind for an entry changes nothing. A file that is
renamed and gets another kind at once is the reviewer's.

It counts only texts that follow each other. It can't see names spread over
pairs, match arms with an answer each, comparisons or a data file, nor a screen or
a tool for one service: those are the reviewer's
(.claude/skills/review-pr/dangers.md).
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

LIST = Path("scripts/word-lists.txt")
LONG = 8
KINDS = ("fixed: ", "guard: ", "old: ", "command: ")
SHRINKS = ("old: ", "command: ")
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
        if len(parts) < 3 or not parts[0].isdigit() or not parts[2].startswith(KINDS):
            sys.exit(f"✗ {LIST}: every line is `<number> <file> <kind>: <reason>`: {line}")
        if parts[1] in entries:
            sys.exit(f"✗ {LIST}: {parts[1]} is listed twice")
        entries[parts[1]] = (int(parts[0]), parts[2])
    return head, entries


def raised(entries: dict[str, tuple[int, str]], base: str) -> str | None:
    """What to say when the entries that only shrink grew since the base."""
    fork = subprocess.run(["git", "merge-base", base, "HEAD"], capture_output=True, text=True).stdout.strip()
    if not fork:
        print(f"• word lists: base {base} not available, old entries not compared (git fetch origin)")
        return None
    shown = subprocess.run(["git", "show", f"{fork}:{LIST}"], capture_output=True, text=True)
    if shown.returncode:
        return None  # the base is from before this check
    before = known(shown.stdout)[1]
    # Command rules on their own too: a shorter old list makes no room for them.
    return more_than(before, entries, "command: ") or more_than(before, entries, SHRINKS)


def more_than(before: dict[str, tuple[int, str]], entries: dict[str, tuple[int, str]], kinds: str | tuple[str, ...]) -> str | None:
    shrinks = {f for both in (before, entries) for f, (_, why) in both.items() if why.startswith(kinds)}
    was = sum(before.get(f, (0,))[0] for f in shrinks)
    now = sum(entries.get(f, (0,))[0] for f in shrinks)
    grew = [f"{f}: {entries[f][0]}, {before.get(f, (0,))[0]} on the base" for f in sorted(shrinks & entries.keys()) if entries[f][0] > before.get(f, (0,))[0]]
    return None if now <= was else f"{now} texts, {was} on the base:\n    " + "\n    ".join(grew)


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
    stale = any(entries[f][1].startswith(SHRINKS) for f in less) and not lower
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
        print(f"{'✗' if stale else '•'} {LIST}: lists got shorter, run scripts/check-word-lists.py --lower: {', '.join(less)}")
    if grown:
        print(f"✗ {LIST}: lists from before the rule grew, {grown}", file=sys.stderr)
    return 1 if more or grown or stale else 0


if __name__ == "__main__":
    sys.exit(main())
