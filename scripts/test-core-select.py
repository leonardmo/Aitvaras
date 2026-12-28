#!/usr/bin/env python3
"""Regression tests for scripts/ci-core-select.py (docs/TESTING.md, "PR gate").

Runs against a small fixed workspace, so the cases don't move when crates are
added, and, when cargo is installed, against the real workspace too. Runs in
CI next to the privacy and workflow checkers' tests.
"""
import json
import os
import shutil
import subprocess
import sys
import tempfile

ROOT = subprocess.run(["git", "rev-parse", "--show-toplevel"],
                      capture_output=True, text=True, check=True).stdout.strip()
SCRIPT = os.path.join(ROOT, "scripts", "ci-core-select.py")
WS = "/repo/core"


def package(name, directory, deps=()):
    """deps: (name, kind) pairs; kind None (normal), "dev" or "build"."""
    return {
        "name": name,
        "id": f"path+file://{WS}/{directory}#{name}@0.1.0",
        "manifest_path": f"{WS}/{directory}/Cargo.toml",
        "dependencies": [
            {"name": d, "kind": k, "path": f"{WS}/crates/{d}"} for d, k in deps
        ] + [{"name": "serde", "kind": None}],
    }


# model <- sync <- store <- aitvarasd; testkit is a dev-dependency of store
# and depends on model itself; tools is a leaf nothing depends on.
PACKAGES = [
    package("aitvaras-model", "crates/aitvaras-model"),
    package("aitvaras-sync", "crates/aitvaras-sync", [("aitvaras-model", None)]),
    package("aitvaras-testkit", "crates/aitvaras-testkit", [("aitvaras-model", None)]),
    package("aitvaras-store", "crates/aitvaras-store",
            [("aitvaras-model", None), ("aitvaras-sync", None), ("aitvaras-testkit", "dev")]),
    package("aitvaras-tools", "crates/aitvaras-tools", [("aitvaras-model", None)]),
    package("aitvarasd", "bins/aitvarasd",
            [("aitvaras-store", None), ("aitvaras-model", "build")]),
]
FIXTURE = {
    "workspace_root": WS,
    "workspace_members": [p["id"] for p in PACKAGES],
    "packages": PACKAGES,
}

failed = False


def run(files, metadata=None):
    args = [sys.executable, SCRIPT] + (["--metadata", metadata] if metadata else [])
    out = subprocess.run(args, input="\n".join(files) + "\n", capture_output=True,
                         text=True, check=True, cwd=ROOT).stdout
    result = dict(line.split("=", 1) for line in out.splitlines())
    return result["scope"], set(result["packages"].split()), result["mesh"] == "true"


def expect(what, files, scope, packages=(), mesh=False, metadata=None):
    global failed
    got = run(files, metadata)
    want = (scope, set(packages), mesh)
    if got == want:
        print(f"  ok    {what}")
    else:
        print(f"  WRONG {what}: expected {want}, got {got}", file=sys.stderr)
        failed = True


with tempfile.TemporaryDirectory() as tmp:
    meta = os.path.join(tmp, "metadata.json")
    with open(meta, "w", encoding="utf-8") as f:
        json.dump(FIXTURE, f)

    def case(what, files, scope, packages=(), mesh=False):
        expect(what, files, scope, packages, mesh, metadata=meta)

    print("Fixed workspace:")
    case("a leaf crate runs only its own tests",
         ["core/crates/aitvaras-tools/src/lib.rs"], "crates", ["aitvaras-tools"])
    case("the model crate runs every crate that depends on it",
         ["core/crates/aitvaras-model/src/ids.rs"], "crates",
         ["aitvaras-model", "aitvaras-sync", "aitvaras-testkit", "aitvaras-store",
          "aitvaras-tools", "aitvarasd"])
    case("dependents through a dev-dependency are tested",
         ["core/crates/aitvaras-testkit/src/lib.rs"], "crates",
         ["aitvaras-testkit", "aitvaras-store", "aitvarasd"], mesh=False)
    case("a store change runs the mesh suite",
         ["core/crates/aitvaras-store/migrations/0009_x.sql"], "crates",
         ["aitvaras-store", "aitvarasd"], mesh=True)
    case("a sync change runs the mesh suite",
         ["core/crates/aitvaras-sync/src/lib.rs"], "crates",
         ["aitvaras-sync", "aitvaras-store", "aitvarasd"], mesh=True)
    case("an aitvarasd change runs the mesh suite",
         ["core/bins/aitvarasd/src/main.rs"], "crates", ["aitvarasd"], mesh=True)
    case("a crate's manifest counts as the crate",
         ["core/crates/aitvaras-tools/Cargo.toml"], "crates", ["aitvaras-tools"])
    case("two leaf changes run both",
         ["core/crates/aitvaras-tools/src/a.rs", "core/bins/aitvarasd/tests/x.rs"],
         "crates", ["aitvaras-tools", "aitvarasd"], mesh=True)
    case("a lockfile change runs everything", ["core/Cargo.lock"], "all", mesh=True)
    case("a lockfile change wins over a leaf change",
         ["core/crates/aitvaras-tools/src/lib.rs", "core/Cargo.lock"], "all", mesh=True)
    case("the workspace manifest runs everything", ["core/Cargo.toml"], "all", mesh=True)
    case("nextest configuration runs everything", ["core/.config/nextest.toml"], "all", mesh=True)
    case("a toolchain file runs everything", ["core/rust-toolchain.toml"], "all", mesh=True)
    case("the CI workflow runs everything", [".github/workflows/ci.yml"], "all", mesh=True)
    case("this selection script runs everything", ["scripts/ci-core-select.py"], "all", mesh=True)
    case("the sandbox profile script runs everything", ["scripts/ci-sandbox-profile.sh"], "all", mesh=True)
    case("a path no crate claims runs everything",
         ["core/crates/aitvaras-gone/src/lib.rs"], "all", mesh=True)
    case("a quoted path runs everything",
         ['"core/crates/aitvaras-tools/src/\\303\\244.rs"'], "all", mesh=True)
    case("a crate name prefix is not its directory",
         ["core/crates/aitvaras-model-extra/src/lib.rs"], "all", mesh=True)
    case("files outside core/ test nothing",
         ["apps/macos/App.swift", "docs/TESTING.md", ""], "none")
    case("a doc a crate's tests read runs that crate",
         ["docs/features/agent-capabilities.md"], "crates", ["aitvaras-agents"])
    case("the script that unpacks Pi runs the crate with Pi's live tests",
         ["scripts/pi-bundle.sh"], "crates", ["aitvaras-agents"])

    if shutil.which("cargo"):
        print("Real workspace:")

        def check(what, ok):
            global failed
            print(f"  {'ok   ' if ok else 'WRONG'} {what}", file=sys.stdout if ok else sys.stderr)
            failed |= not ok

        scope, packages, mesh = run(["core/crates/aitvaras-model/src/lib.rs"])
        check("aitvaras-model runs its dependents, aitvarasd among them, without the mesh suite",
              scope == "crates" and mesh is False
              and {"aitvaras-model", "aitvaras-store", "aitvarasd"} <= packages)
        scope, packages, mesh = run(["core/bins/aitvarasd/src/main.rs"])
        check("aitvarasd runs alone, with the mesh suite",
              (scope, packages, mesh) == ("crates", {"aitvarasd"}, True))
        check("the lockfile runs everything", run(["core/Cargo.lock"]) == ("all", set(), True))
    else:
        print("cargo not installed; real-workspace cases skipped")

sys.exit(1 if failed else 0)
