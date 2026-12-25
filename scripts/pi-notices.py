#!/usr/bin/env -S python3 -I
"""Writes the license notices for the pinned Pi release to stdout.

    scripts/pi-notices.py > core/crates/aitvaras-agents/pi/NOTICES.txt

Pi's release file is one program with its npm packages and the Bun runtime
compiled in, and has no license file of its own. This reads what is in it (Pi's
lock file and Bun's LICENSE.md, both at the release's tag) and every license
text: npm packages from the published package at the locked version, the rest
from its GitHub repository. A text that can't be found stops it. Run it when
core/crates/aitvaras-agents/pi/release.json gets another version, and read the
diff. Needs gh, signed in.

Texts that differ only in their copyright lines are written once, below all of
those lines. Email addresses in them are left out (this repository is public).
"""
import base64
import concurrent.futures
import json
import re
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

PIN = Path(__file__).resolve().parent.parent / "core/crates/aitvaras-agents/pi/release.json"
# The runtime Pi's release workflow builds with (bun-version in its
# .github/workflows/build-binaries.yml), as `strings pi | grep 'Bun v'` shows.
BUN = "1.4.4"
# Compiled into a package's published files without being its dependency.
INSIDE = {"jiti": ["babel/babel"]}
# Where the license files are, when GitHub doesn't find them all by itself.
ELSEWHERE = {
    "acornjs/acorn": ["acorn/LICENSE"],
    "h2o/picohttpparser": ["picohttpparser.c"],
    "litespeedtech/lsquic": ["LICENSE", "LICENSE.chrome"],
    "oven-sh/webkit": ["Source/JavaScriptCore/COPYING.LIB"],
    "unicode-org/icu": ["LICENSE"],
}
# Where a license file goes on about files that aren't compiled in.
UNTIL = {"google/highway": re.compile(r"^-+\nTest data in ", re.M)}
LICENSE_FILE = re.compile(r"(licen[sc]e|copying|notice)[^/]*$", re.I)


def gh(path, raw=False):
    command = ["gh", "api", path]
    if raw:
        command += ["-H", "Accept: application/vnd.github.raw"]
    done = subprocess.run(command, capture_output=True, text=True)
    return done.stdout if done.returncode == 0 else None


def web(url):
    request = urllib.request.Request(url, headers={"User-Agent": "license-notices"})
    try:
        with urllib.request.urlopen(request, timeout=30) as answer:
            return answer.read(2_000_000).decode("utf-8", "replace")
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return None
        raise


def in_readme(text):
    """The license a README ends with, if it holds more than a name."""
    parts = re.split(r"^#*[ \t]*licen[sc]e[ \t]*#*$", text or "", flags=re.I | re.M)
    last = re.sub(r"^[-=]+$|^\[.*\]:.*$", "", parts[-1], flags=re.M).replace("&lt;", "<").replace("&gt;", ">")
    return [last] if len(parts) > 1 and "AS IS" in last.upper() else []


def said(package):
    """What a package says about itself, for one without a license text."""
    author = package.get("author") or ""
    author = author.get("name", "") if isinstance(author, dict) else author.split(" <")[0]
    if not (author and package.get("license")):
        return []
    return [f"Published by {author} under the {package['license']} license, without a text of its own."]


def github(repo):
    """The texts of a repository's license files."""
    if repo.lower() in ELSEWHERE:
        texts = [gh(f"repos/{repo}/contents/{name}", raw=True) for name in ELSEWHERE[repo.lower()]]
        # From a source file, the comment it starts with.
        texts = [re.sub(r"^ \* ?", "", t.split("*/")[0].removeprefix("/*"), flags=re.M)
                 if t and t.startswith("/*") else t for t in texts]
        return texts if all(texts) else []
    answer = gh(f"repos/{repo}/license")
    if answer:
        text = base64.b64decode(json.loads(answer)["content"]).decode("utf-8", "replace")
        return [UNTIL[repo].split(text)[0] if repo in UNTIL else text]
    texts = in_readme(gh(f"repos/{repo}/readme", raw=True))
    package = json.loads(gh(f"repos/{repo}/contents/package.json", raw=True) or "{}")
    return texts or said({**package, "author": package.get("author") or repo.split("/")[0]})


def npm(name, version):
    """The license files of a published package, else what its README or its
    repository says, else at least who published it under which license."""
    if version == "latest":
        version = json.loads(web(f"https://data.jsdelivr.com/v1/packages/npm/{name}/resolved"))["version"]
    at = f"{name}@{version}"
    listing = web(f"https://data.jsdelivr.com/v1/packages/npm/{at}?structure=flat")
    files = [f["name"] for f in json.loads(listing)["files"]] if listing else []
    top = [f for f in files if f.count("/") == 1 and LICENSE_FILE.search(f)]
    texts = [web("https://cdn.jsdelivr.net/npm/" + at + urllib.parse.quote(f)) for f in top]
    texts = [t for t in texts if t]
    if texts:
        return texts
    texts = in_readme(web(f"https://cdn.jsdelivr.net/npm/{at}/README.md"))
    if texts:
        return texts
    package = json.loads(web(f"https://cdn.jsdelivr.net/npm/{at}/package.json") or "{}")
    source = package.get("repository") or ""
    source = source.get("url", "") if isinstance(source, dict) else source
    found = re.search(r"(?:github\.com[/:]|^)([\w.-]+/[\w.-]+?)(?:\.git)?(?:[/#]|$)", source)
    return (github(found.group(1)) if found else []) or said(package)


def packages(lock, start):
    """(name, version, license) of everything `start` needs at run time."""
    entries = lock["packages"]

    def find(at, name):
        while True:
            candidate = (at + "/" if at else "") + "node_modules/" + name
            if candidate in entries:
                return candidate
            if not at:
                return None
            at = at.rsplit("/node_modules/", 1)[0] if "/node_modules/" in at else ""

    seen, todo, found = set(), [start], set()
    while todo:
        key = todo.pop()
        if entries[key].get("link"):
            key = entries[key]["resolved"]
        if key in seen:
            continue
        seen.add(key)
        entry = entries[key]
        if "node_modules/" in key:
            name = key.rsplit("node_modules/", 1)[1]
            if not name.startswith("@types/"):  # types only, nothing compiled in
                found.add((name, entry["version"], entry.get("license", "")))
        for name in [*entry.get("dependencies", {}), *entry.get("optionalDependencies", {})]:
            needed = find(key, name)
            if needed:
                todo.append(needed)
            elif name not in entry.get("optionalDependencies", {}):
                sys.exit(f"{key} needs {name}, which isn't in the lock file")
    return sorted(found)


def split(text):
    """A license text as (copyright lines, everything else)."""
    text = text.replace("\r\n", "\n").replace("\ufeff", "")
    text = re.sub(r"\s*[<(\[]?\b[\w.+-]+@[\w-]+(\.[\w-]+)+\b[>)\]]?", "", text)
    lines, own, rest = text.split("\n"), [], []
    for line in lines:
        # Only lines at the start, before the terms: a license's own text also
        # speaks of copyright.
        if len(rest) < 12 and re.match(r"\s*(\(c\)|©|copyright\b.*\d{4}|copyright \(c\)|copyright ©)", line, re.I):
            own.append(" ".join(line.split()))
        else:
            rest.append(line.rstrip())
    body = re.sub(r"\n{3,}", "\n\n", "\n".join(rest)).strip("\n")
    return own, body


APACHE = re.compile(r"[ \t]*Apache License\s+Version 2\.0.*?END OF TERMS AND CONDITIONS\n?", re.S)
APPENDIX = re.compile(r"\s*APPENDIX: How to apply.*?limitations under the License\.", re.S)


def parts(text):
    """[(copyright lines, body)]: an Apache license's terms by themselves, so
    they are written once, and what a project adds to them."""
    terms = APACHE.search(text)
    if not terms:
        return [split(text)]
    added = text[:terms.start()] + text[terms.end():]
    filled = APPENDIX.search(added)
    if filled:
        # A project may have put its name into the appendix's example.
        named = [line for line in re.findall(r"^\s*(Copyright .*)$", filled.group(), re.M)
                 if "yyyy" not in line and "{" not in line]
        added = "\n".join(named) + "\n" + added[:filled.start()] + added[filled.end():]
    own, body = split(added)
    found = [(own, split(terms.group())[1])]
    return found + ([([], body)] if re.search(r"\w", body) else [])


# The GitHub repositories of what Bun's list links to elsewhere.
ON_GITHUB = {
    "https://boringssl.googlesource.com/boringssl/": "google/boringssl",
    "https://crates.io/crates/oxc-toml": "oxc-project/oxc-toml",
    "https://crates.io/crates/sort-package-json": "oxc-project/sort-package-json",
}


def main():
    pin = json.loads(PIN.read_text())
    version, repo = pin["version"], pin["repository"]
    tag = f"v{version}"
    own = gh(f"repos/{repo}/contents/LICENSE?ref={tag}", raw=True)
    lock = gh(f"repos/{repo}/contents/package-lock.json?ref={tag}", raw=True)
    bun = gh(f"repos/oven-sh/bun/contents/LICENSE.md?ref=bun-v{BUN}", raw=True)
    workflow = gh(f"repos/{repo}/contents/.github/workflows/build-binaries.yml?ref={tag}", raw=True)
    if not (own and lock and bun and workflow):
        sys.exit("can't read Pi's or Bun's license files")
    if f"bun-version: {BUN}" not in workflow:
        sys.exit(f"Pi {version} isn't built with Bun {BUN}: change BUN")

    wanted = {}  # title: how to get its texts
    for name, at, license_id in packages(json.loads(lock), "packages/coding-agent"):
        if name.startswith("@earendil-works/"):
            continue
        wanted[f"{name} {at} ({license_id})"] = (npm, name, at)
        for inside in INSIDE.get(name, []):
            wanted[f"{inside} (in {name})"] = (github, inside)
    # What Bun's own list links to. A table row names the license; the text
    # comes from the project.
    for project in re.findall(r"https://github\.com/([\w.-]+/[\w.-]+)", bun):
        wanted[f"{project.lower()} (in Bun)"] = (github, project)
    for name in re.findall(r"https://npmjs\.com/package/([\w@/.-]+)", bun):
        wanted[f"{name} (in Bun)"] = (npm, name, "latest")
    for link in re.findall(r"https://(?!github\.com/|npmjs\.com/)[^\s)>]+", bun):
        project = next((to for start, to in ON_GITHUB.items() if link.startswith(start)), None)
        if not project:
            sys.exit(f"Bun's list has a link this script doesn't know: {link}")
        wanted[f"{project} (in Bun)"] = (github, project)

    def fetch(item):
        title, (get, *arguments) = item
        return title, get(*arguments)

    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        texts = dict(pool.map(fetch, wanted.items()))
    missing = [title for title, found in texts.items() if not found]
    if missing:
        sys.exit("no license text for: " + ", ".join(missing))

    groups = {}  # normalized body: (body, [(title, copyright lines)])
    for title, found in sorted(texts.items(), key=lambda item: item[0].lower()):
        for text in found:
            for lines, body in parts(text.replace("\r\n", "\n")):
                key = re.sub(r"[\W_]+|https?", " ", body).strip().lower()
                key = " ".join(key.split())
                entry = (title, lines)
                group = groups.setdefault(key, (body, []))[1]
                if entry not in group:
                    group.append(entry)

    line = "=" * 78
    print("Licenses of Pi, which Aitvaras ships for local models\n")
    print(f"Pi {version}")
    print(f"https://github.com/{repo}\n")
    print(split(own)[0][0] + "\n\n" + split(own)[1])
    print(f"\n{line}\nCompiled into Pi: Bun {BUN}\nhttps://github.com/oven-sh/bun\n")
    print(bun.strip())
    print(f"\n{line}\nCompiled into Pi and Bun\n")
    print("Each license text stands below the projects it applies to. Email addresses")
    print("in copyright lines are left out.")
    for body, projects in sorted(groups.values(), key=lambda g: (-len(g[1]), g[1][0][0].lower())):
        print(f"\n{line}")
        for title, lines in projects:
            print(title)
            for each in lines:
                print(f"    {each}")
        print(f"\n{body}")


if __name__ == "__main__":
    main()
