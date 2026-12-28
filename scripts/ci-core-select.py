#!/usr/bin/env python3
"""Choose which Rust crates the PR gate tests (docs/TESTING.md, "PR gate").

Reads the changed paths (relative to the repository root, one per line) on
stdin and the workspace from `cargo metadata`, and prints three lines for
$GITHUB_OUTPUT:

    scope=all|crates|none
    packages=<space-separated package names>   (empty unless scope=crates)
    mesh=true|false

`crates` means the crates whose files changed plus every workspace crate that
depends on them, directly or through others, by any dependency kind (a crate
whose tests use another through a dev-dependency is tested too). `all` means
a change that can affect every crate: the lockfile, the workspace manifest,
toolchain or tool configuration under core/ outside a crate, the CI workflow,
this script, the sandbox helpers' AppArmor script, or a path under core/ no
crate claims (a deleted crate, say).
`mesh` says whether the multi-process mesh suite (`aitvarasd`'s
`two_process` test) runs: on `all`, or when `aitvarasd`, mesh, sync or store
changed themselves, not merely as dependents.

    git -c core.quotepath=false diff --name-only BASE...HEAD | scripts/ci-core-select.py
    scripts/ci-core-select.py --metadata meta.json < files.txt   # tests
"""
import argparse
import json
import subprocess
import sys
from pathlib import PurePosixPath

CORE = "core"
# Outside core/ but read by the core job itself: changing them reruns everything.
WHOLE_WORKSPACE = {
    ".github/workflows/ci.yml",
    "scripts/ci-core-select.py",
    "scripts/ci-sandbox-profile.sh",
}
# Files outside a crate's directory that a crate's tests read or need.
EXTRA_INPUTS = {
    "scripts/pi-bundle.sh": "aitvaras-agents",
    "docs/features/agent-capabilities.md": "aitvaras-agents",
}
# The crates whose own changes run the multi-process mesh suite.
MESH_CRATES = {"aitvarasd", "aitvaras-mesh", "aitvaras-sync", "aitvaras-store"}


def load_metadata(path):
    if path:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    out = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"],
        cwd=CORE, capture_output=True, text=True, check=True).stdout
    return json.loads(out)


def workspace(meta):
    """Returns ({crate dir relative to the repo: name}, {name: set of dependents})."""
    root = PurePosixPath(meta["workspace_root"].replace("\\", "/"))
    members = set(meta["workspace_members"])
    packages = [p for p in meta["packages"] if p["id"] in members]
    names = {p["name"] for p in packages}
    dirs, dependents = {}, {name: set() for name in names}
    for p in packages:
        manifest = PurePosixPath(p["manifest_path"].replace("\\", "/"))
        dirs[str(PurePosixPath(CORE) / manifest.parent.relative_to(root))] = p["name"]
        for dep in p["dependencies"]:
            # A renamed dependency keeps the package's own name in `name`.
            if dep.get("path") and dep["name"] in names:
                dependents[dep["name"]].add(p["name"])
    return dirs, dependents


def owner(path, dirs):
    """The crate whose directory holds `path` (the deepest one), or None."""
    best = None
    for d, name in dirs.items():
        if path.startswith(d + "/") and (best is None or len(d) > len(best[0])):
            best = (d, name)
    return best[1] if best else None


def select(files, meta):
    dirs, dependents = workspace(meta)
    changed = set()
    for path in files:
        if not path:
            continue
        # A quoted path (git's core.quotepath) can't be matched; test everything.
        if path in WHOLE_WORKSPACE or path.startswith('"'):
            return "all", set(), True
        if path in EXTRA_INPUTS:
            changed.add(EXTRA_INPUTS[path])
            continue
        if not path.startswith(CORE + "/"):
            continue
        name = owner(path, dirs)
        if name is None:
            return "all", set(), True
        changed.add(name)
    if not changed:
        return "none", set(), False
    selected, todo = set(), list(changed)
    while todo:
        name = todo.pop()
        if name not in selected:
            selected.add(name)
            todo.extend(dependents.get(name, ()))
    return "crates", selected, bool(changed & MESH_CRATES)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--metadata", help="cargo metadata JSON (default: run cargo)")
    args = parser.parse_args()
    files = [line.strip() for line in sys.stdin]
    scope, packages, mesh = select(files, load_metadata(args.metadata))
    print(f"scope={scope}")
    print(f"packages={' '.join(sorted(packages))}")
    print(f"mesh={'true' if mesh else 'false'}")


if __name__ == "__main__":
    main()
