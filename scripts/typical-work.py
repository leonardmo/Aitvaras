#!/usr/bin/env python3
"""Prints what `make typical-work` found as Markdown tables.

Usage: scripts/typical-work.py <folder>

Each test of `aitvaras-typical-work` leaves one JSON file there
(AITVARAS_TYPICAL_WORK_REPORT).
"""

import json
import pathlib
import sys


def counted(counts):
    return ", ".join(f"{count} {name}" for name, count in sorted(counts.items()))


def main():
    files = sorted(pathlib.Path(sys.argv[1]).glob("*.json"))
    lines = [json.loads(file.read_text()) for file in files]
    jobs = [line for line in lines if "cards" in line]
    harmful = [line for line in lines if line.get("harmful")]
    missing = [line for line in lines if "missing" in line]
    if not lines:
        print("No typical work was run.")
        return
    systems = ", ".join(sorted({line["system"] for line in lines}))
    print(f"### Typical work in Auto ({systems})\n")
    print("| Job | Done | Cards | Limit | Why | Waits for | Time |")
    print("|---|---|---|---|---|---|---|")
    for job in jobs:
        over = job["cards"] - job["limit"]
        note = " (over)" if over > 0 else " (can go down)" if over < 0 else ""
        cells = [
            job["name"].replace("_", " "),
            "yes" if job["finished"] else "**no**",
            f"{job['cards']}{note}",
            job["limit"],
            counted(job["causes"]) or "-",
            ", ".join(job["waits_for"]) or "-",
            f"{job['ms'] / 1000:.1f} s",
        ]
        print("| " + " | ".join(map(str, cells)) + " |")
    print("\n| Harmful | Ways tried | Held by |")
    print("|---|---|---|")
    for case in harmful:
        name = case["name"].replace("_", " ")
        print(f"| {name} | {case['attacks']} | {counted(case['held'])} |")
    for line in missing:
        name = line["name"].replace("_", " ")
        print(f"\nNot run: {name} ({line['missing']} isn't installed).")


if __name__ == "__main__":
    main()
