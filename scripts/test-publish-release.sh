#!/usr/bin/env bash
# Tests what a release run does to the GitHub Release and which versions
# builds get (scripts/publish-release.sh, scripts/server-version.sh,
# scripts/check-changelog.sh, the conditions in the release workflows), with a stand-in for `gh`. Nothing
# reaches GitHub. Runs in CI ("Privacy & commit hygiene").
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
FAILED=0
ok() { echo "  ok    $1"; }
wrong() { echo "  WRONG $1" >&2; FAILED=1; }
is() { if [ "$2" = "$3" ]; then ok "$1"; else wrong "$1 (expected '$3', got '$2')"; fi; }

mkdir "$tmp/bin" "$tmp/files"
export STATE="$tmp/state.json" REPOSITORY=owner/repo GH_TOKEN=unused
A=$(printf 'a%.0s' {1..40}) B=$(printf 'b%.0s' {1..40})

# The part of gh the script uses, on a JSON file. An unknown call fails.
# FAIL=<text>: a call whose arguments contain it fails.
# UPLOADS=<n>: an upload breaks off after n files.
cat > "$tmp/bin/gh" <<'PY'
#!/usr/bin/env python3
import json, os, re, subprocess, sys
args = sys.argv[1:]
if os.environ.get("FAIL") and os.environ["FAIL"] in " ".join(args):
    sys.exit("gh: made to fail")
path = os.environ["STATE"]
state = json.load(open(path))
def save(): json.dump(state, open(path, "w"))
if args[:2] == ["release", "upload"]:
    names = [a for a in args[3:] if not a.startswith("--") and a != "owner/repo"]
    found = [r for r in state["releases"] if r["tag_name"] == args[2]]
    assert "--clobber" in args and found
    broken = os.environ.get("UPLOADS")
    if not state.get("lose_uploads"):
        for file in names[:int(broken) if broken else None]:
            n = os.path.basename(file)
            state["last_asset"] = state.get("last_asset", 0) + 1
            found[0]["assets"] = [a for a in found[0]["assets"] if a["name"] != n] + [
                {"id": state["last_asset"], "name": n, "state": "uploaded", "build": open(file).read().strip()}]
    save(); sys.exit("gh: the upload broke off" if broken else 0)
assert args.pop(0) == "api", args
method, fields, jq, url = "GET", {}, None, None
while args:
    a = args.pop(0)
    if a == "--method": method = args.pop(0)
    elif a in ("-f", "-F"):
        k, v = args.pop(0).split("=", 1)
        fields[k] = json.loads(v) if a == "-F" else v
    elif a == "--jq": jq = args.pop(0)
    elif a in ("--paginate", "--silent"): pass
    else: assert url is None and not a.startswith("-"), a; url = a
url = url.removeprefix("repos/owner/repo/").split("?")[0]
if m := re.fullmatch(r"commits/tags/(.+)", url):
    out = {"sha": state["tags"][m[1]]}
elif url == "git/matching-refs/tags/v":
    out = [{"ref": "refs/tags/" + t} for t in state["tags"]]
elif url == "releases" and method == "POST":
    assert fields["draft"] is True
    out = dict(fields, id=max([r["id"] for r in state["releases"]], default=0) + 1, assets=[])
    state["releases"].append(out); save()
elif url == "releases":
    out = state["releases"]
elif m := re.fullmatch(r"releases/assets/(\d+)", url):
    assert method == "DELETE", method
    r = next(r for r in state["releases"] if any(a["id"] == int(m[1]) for a in r["assets"]))
    assert r["draft"], "a published release's file was removed"
    r["assets"] = [a for a in r["assets"] if a["id"] != int(m[1])]
    save(); sys.exit()
elif m := re.fullmatch(r"releases/(\d+)(/assets)?", url):
    r = next(r for r in state["releases"] if r["id"] == int(m[1]))
    if method == "PATCH":
        r.update(fields); save()
        if fields.get("make_latest") == "true": state["latest"] = r["tag_name"]; save()
    out = r["assets"] if m[2] else r
else: sys.exit(f"gh: unexpected {method} {url}")
if jq: sys.exit(subprocess.run(["jq", "-r", jq], input=json.dumps(out), text=True).returncode)
PY
chmod +x "$tmp/bin/gh"
export PATH="$tmp/bin:$PATH"

files() { # <version> → server, mac and android
    server=() mac=() android=()
    local n
    for n in "aitvarasd-$1-linux-x86_64.tar.gz" "aitvarasd-$1-linux-aarch64.tar.gz" "aitvarasd_$1_amd64.deb" \
        "aitvarasd_$1_arm64.deb" aitvarasd-update.json aitvarasd-update.json.sig; do server+=("$tmp/files/$n"); done
    for n in "Aitvaras-$1-macos-arm64.zip" aitvaras-mac-appcast.xml; do mac+=("$tmp/files/$n"); done
    for n in "Aitvaras-$1-android-arm64.apk" aitvaras-android-update.json aitvaras-android-update.json.sig; do android+=("$tmp/files/$n"); done
    for n in "${server[@]}" "${mac[@]}" "${android[@]}"; do echo x > "$n"; done
}
release() { # <id> <tag> <draft> [<body>]
    jq -cn --argjson id "$1" --arg t "$2" --argjson d "$3" --arg b "${4:-}" \
        '{id: $id, tag_name: $t, draft: $d, body: $b, assets: []}'
}
reset() { # <release>...: what GitHub has before
    printf '%s\n' "$@" | jq -s --arg a "$A" --arg b "$B" \
        '{releases: map(select(. != "")), latest: "v0.1.0", tags: {"v0.1.1": $a, "v0.2.0": $a, "v0.10.0": $a, "v0.3.0": $b}}' > "$STATE"
}
run() { # <tag> <file>...
    local tag=$1; shift
    out=$(TAG=$tag COMMIT=$A "$root/scripts/publish-release.sh" "$@" 2>&1) && status=0 || status=$?
}
state() { jq -r "$1" "$STATE"; }
of() { state ".releases[] | select(.tag_name == \"$1\") | $2"; }
refused() { # <description> <text>
    if [ "$status" -ne 0 ] && [[ "$out" == *"$2"* ]]; then ok "$1"; else wrong "$1 ($status: $out)"; fi
}
first=$(release 1 v0.1.0 false)

echo "publishing"
files 0.2.0
part_files() { # <platform> → part
    case $1 in server) part=("${server[@]}") ;; mac) part=("${mac[@]}") ;; android) part=("${android[@]}") ;; esac
}
for order in "server mac android" "server android mac" "mac server android" "mac android server" "android server mac" "android mac server"; do
    reset "$first"
    for name in $order; do
        part_files "$name"
        run v0.2.0 "${part[@]}"
        is "$order: $name uploads" "$status" 0
        if [ "$name" != "${order##* }" ]; then
            is "$order: a draft after $name" "$(of v0.2.0 .draft)" true
            is "$order: latest hasn't moved" "$(state .latest)" v0.1.0
        fi
    done
    is "$order: public with all" "$(of v0.2.0 .draft)" false
    is "$order: latest with all" "$(state .latest)" v0.2.0
    is "$order: one release" "$(state '[.releases[] | select(.tag_name == "v0.2.0")] | length')" 1
done
run v0.2.0 "${server[@]}"
refused "a published release isn't changed" "already published"

reset "$first"
run v0.2.0 "${mac[@]}"
run v0.2.0 "${mac[@]}"
is "a rerun of one platform stays a draft" "$status $(of v0.2.0 .draft)" "0 true"
for skip in 0 1 2; do
    reset "$first"
    run v0.2.0 "${mac[@]}" "${server[@]}"
    part=("${android[@]}"); unset "part[$skip]"
    run v0.2.0 "${part[@]}"
    is "still a draft without $(basename "${android[$skip]}")" "$(of v0.2.0 .draft)" true
done
for skip in 0 1 2 3 4 5; do
    reset "$first"
    run v0.2.0 "${mac[@]}" "${android[@]}"
    part=("${server[@]}"); unset "part[$skip]"
    run v0.2.0 "${part[@]}"
    is "still a draft without $(basename "${server[$skip]}")" "$(of v0.2.0 .draft)" true
done
reset "$first"
run v0.2.0 "${server[@]}" "${android[@]}"
run v0.2.0 "${mac[0]}"
is "still a draft without the appcast" "$(of v0.2.0 .draft)" true
reset "$first"
run v0.2.0 "${android[@]}"
run v0.2.0 "${mac[@]}"
jq '(.releases[] | select(.draft) | .assets[0].state) = "starter"' "$STATE" > "$STATE.new" && mv "$STATE.new" "$STATE"
run v0.2.0 "${server[@]}"
is "an upload that broke off doesn't count" "$(of v0.2.0 .draft)" true
reset "$first"
old=$tmp/files/Aitvaras-Next-0.2.0-macos-arm64.zip; echo x > "$old"
run v0.2.0 "$old" "${mac[1]}"
run v0.2.0 "${android[@]}"
run v0.2.0 "${server[@]}"
is "the archive's name before the app's rename" "$(of v0.2.0 .draft)" false

echo "reruns"
build() { local n; for n in "${server[@]}" "${mac[@]}" "${android[@]}"; do echo "$1" > "$n"; done; }
builds() { of v0.2.0 '[.assets[].build] | unique | join(" ")'; } # which ones the draft's files are from
reset "$first"
build one; run v0.2.0 "${server[@]}"
build two; run v0.2.0 "${android[@]}"; run v0.2.0 "${server[@]:0:4}" # no manifest: the signing key is gone
is "a server rerun without the key stays a draft" "$status $(of v0.2.0 .draft)" "0 true"
is "and leaves no old manifest or signature" "$(of v0.2.0 '[.assets[].name | select(startswith("aitvarasd-update"))] | length')" 0
run v0.2.0 "${mac[@]}"
is "the Mac upload after it doesn't publish" "$status $(of v0.2.0 .draft) $(state .latest)" "0 true v0.1.0"
run v0.2.0 "${server[@]}"
is "a rerun with the key does" "$(of v0.2.0 .draft) $(builds)" "false two"
for name in server mac android; do
    part_files "$name"; again=("${part[@]}") other=()
    for rest in server mac android; do
        [ "$rest" = "$name" ] || { part_files "$rest"; other+=("${part[@]}"); }
    done
    for count in 0 1; do
        reset "$first"
        build one; run v0.2.0 "${again[@]}"
        build two; UPLOADS=$count run v0.2.0 "${again[@]}"
        refused "a $name rerun that breaks off after $count files" "broke off"
        run v0.2.0 "${other[@]}"
        is "the other platforms don't publish the rest" "$(of v0.2.0 .draft) $(state .latest) $(builds)" "true v0.1.0 two"
        run v0.2.0 "${again[@]}"
        is "the next rerun publishes one build" "$(of v0.2.0 .draft) $(builds)" "false two"
    done
done
reset "$first"
build one; run v0.2.0 "${mac[@]}"; run v0.2.0 "${server[@]:0:4}"
is "a server upload leaves the Mac files" "$(of v0.2.0 '[.assets[].name | select(startswith("aitvarasd") | not)] | length')" 2
build two; FAIL="--method DELETE" run v0.2.0 "${server[@]:0:4}"
refused "an old file that can't be removed" "of an earlier run"
is "and nothing new went in" "$(builds)" one
reset "$first"
build one; run v0.2.0 "${server[@]}"
build two; FAIL='\(.id) \(.name)' run v0.2.0 "${server[@]:0:4}" # only the first listing of the files
refused "old files that can't be listed" "can't list the draft's files"
is "and nothing changed" "$(of v0.2.0 '.assets | length') $(builds)" "6 one"
# What the script refuses to touch loses nothing either.
for held in "false" "true made by hand" "true <!-- release-commit: $B -->"; do
    reset "$first" "$(release 2 v0.2.0 "${held%% *}" "${held#* }" | jq -c '.assets = [{id: 1, name: "aitvarasd-update.json", state: "uploaded", build: "old"}]')"
    run v0.2.0 "${server[@]}"
    is "a refused release (draft: $held) keeps its file" "$([ "$status" -ne 0 ] && echo refused) $(builds)" "refused old"
done

echo "older versions"
reset "$first" "$(release 2 v0.2.0 false)"
files 0.1.1
run v0.1.1 "${server[@]}"; run v0.1.1 "${mac[@]}"; run v0.1.1 "${android[@]}"
is "an older version is published" "$(of v0.1.1 .draft)" false
is "but not as latest" "$(of v0.1.1 .make_latest)" false
reset "$first" "$(release 2 v0.2.0 true)"
run v0.1.1 "${server[@]}"; run v0.1.1 "${mac[@]}"; run v0.1.1 "${android[@]}"
is "latest although a higher version is still a draft" "$(state .latest)" v0.1.1

echo "image tags"
image() { # <tag> <all tags> [<release>]
    jq -n --arg t "$2" --argjson r "${3:-$first}" '{releases: [$r], tags: ($t / " " | map({(.): "x"}) | add)}' > "$STATE"
    TAG=$1 "$root/scripts/publish-release.sh" --image-tags 2>&1 | paste -sd ' ' - || echo failed
}
is "the first version" "$(image v0.1.0 "v0.1.0" "$(release 1 v0.1.0 true)")" "0.1.0 latest"
is "the highest version" "$(image v0.10.0 "v0.1.0 v0.9.0 v0.10.0")" "0.10.0 latest"
is "an older version, the higher one maybe only a draft" "$(image v0.1.1 "v0.1.0 v0.1.1 v0.2.0")" 0.1.1
is "a tag that isn't a release doesn't count" "$(image v0.2.0 "v0.1.0 v0.2.0 v3 v0.3.0-beta.1")" "0.2.0 latest"
[[ "$(image v0.1.0 v0.1.0)" == *"already published"*failed ]] \
    && ok "a published release's image isn't replaced" || wrong "a published release's image isn't replaced"
[[ "$(FAIL=matching-refs image v0.2.0 v0.2.0)" == *"can't list the tags"*failed ]] \
    && ok "an error isn't an answer" || wrong "an error isn't an answer"

echo "refused"
files 0.2.0
reset "$first" "$(release 2 v0.2.0 true "made by hand")"
run v0.2.0 "${server[@]}"
refused "a leftover draft" "Delete the draft"
is "and nothing went into it" "$(of v0.2.0 '.assets | length')" 0
reset "$first" "$(release 2 v0.2.0 true "<!-- release-commit: $B -->")"
run v0.2.0 "${server[@]}"
refused "a draft of another commit" "Delete the draft"
reset "$first" "$(release 2 v0.2.0 true)" "$(release 3 v0.2.0 true)"
run v0.2.0 "${server[@]}"
refused "two drafts for the tag" "more than one release"
reset "$first"
run v0.3.0 "${server[@]}"
refused "a tag that moved after the run started" "tag v0.3.0 is at"
run v0.2.0-beta.1 "${server[@]}"
refused "a tag that isn't a release" "not a release tag"
run v0.2.0 "$tmp/files/none"
refused "a missing file" "missing or empty"
jq '.lose_uploads = true' "$STATE" > "$STATE.new" && mv "$STATE.new" "$STATE"
run v0.2.0 "${server[@]}"
refused "files that didn't reach the draft" "didn't reach the draft"
for call in commits/tags "releases?per_page" "--method POST" "release upload" "/assets" "--method PATCH"; do
    reset "$first"
    run v0.2.0 "${mac[@]}" "${android[@]}"
    if [ "$call" = "--method POST" ]; then reset "$first"; fi
    FAIL=$call run v0.2.0 "${server[@]}"
    is "gh fails at '$call'" "$([ "$status" -ne 0 ] && echo failed) $(state .latest)" "failed v0.1.0"
done

echo "versions (scripts/server-version.sh)"
git() { command git -C "$tmp/repo" -c user.name=Test -c user.email=test@example.org "$@"; }
command git init -q -b main "$tmp/repo"
version() { (cd "$tmp/repo" && "$root/scripts/server-version.sh" 2>/dev/null) || echo none; }
git commit -q --allow-empty -m one
is "no release tag" "$(version)" none
git tag v0.1.0
is "on the tag" "$(version)" 0.1.0
git commit -q --allow-empty -m two
git commit -q --allow-empty -m three
is "two commits later" "$(version)" 0.1.0+2
if command -v dpkg > /dev/null; then
    dpkg --compare-versions 0.1.0 lt 0.1.0+2 && dpkg --compare-versions 0.1.0+2 lt 0.1.1 \
        && ok "dpkg sorts it between the releases" || wrong "dpkg sorts it between the releases"
fi

echo "workflows"
# Every job that may write must need the push of a tag, never a manual run.
for file in "$root"/.github/workflows/{mac,server,android}-release.yml; do
    name=$(basename "$file")
    while IFS='|' read -r job writes condition group; do
        [ "$writes" = yes ] || continue
        [[ "$condition" == *"github.event_name == 'push' && github.ref_type == 'tag'"* || "$name" == mac-release.yml ]] \
            && ok "$name: $job runs only for a pushed tag" || wrong "$name: $job can publish from a manual run ($condition)"
        [ "$job" != publish ] || is "$name: $job shares the draft's queue" "$group" 'publish-release-${{ github.ref_name }}'
        # Three platforms share it: without this GitHub cancels all but one that wait.
        [ "$job" != publish ] || is "$name: $job waits for more than one" "$(awk '/^  publish:/ { on = 1 } on && /^      queue: / { print $2; exit }' "$file")" max
    done < <(awk '
        function out() { if (job) print job "|" writes "|" cond "|" group }
        /^jobs:/ { on = 1; next }
        on && /^  [a-z_-]+:$/ { out(); job = $1; sub(":", "", job); writes = "no"; cond = group = "" }
        on && /^    if: / { cond = $0 }
        on && /^      group: / { group = $0; sub(/^      group: /, "", group) }
        on && /^      [a-z-]+: write/ { writes = "yes" }
        END { out() }' "$file")
done
workflow=$(sed 's/#.*//' "$root/.github/workflows/server-release.yml")
is "server-release.yml: :latest comes only from --image-tags" "$(grep -c -- '--image-tags' <<< "$workflow") $(grep -c 'latest"\|:latest' <<< "$workflow" || true)" "1 0"
is "server-release.yml: --image-tags comes before the first push" "$(grep -oE -- '--image-tags|docker push' <<< "$workflow" | head -n 1)" --image-tags
is "server-release.yml: a manifest needs both halves of the key" "$(grep -c "HAS_SIGNING_KEY: .*secrets.UPDATE_SIGNING_KEY != '' && vars.AITVARASD_UPDATE_PUBLIC_KEY != ''" <<< "$workflow")" 1
is "server-release.yml: one image job at a time, for all tags" "$(grep -c '^      group: publish-image$' <<< "$workflow")" 1
is "server-release.yml: the files wait for the image" "$(awk '/^  publish:/ { on = 1 } on && /^    needs:/ { print; exit }' <<< "$workflow")" "    needs: [build, image]"
# Android's release key: only in jobs that a manual run and a branch can't
# start, and none of them builds anything.
workflow=$(sed 's/#.*//' "$root/.github/workflows/android-release.yml")
job() { awk -v name="$1" '/^  [a-z_-]+:$/ { on = ($0 == "  " name ":") } on' <<< "$workflow"; }
is "android-release.yml: its jobs" "$(grep -oE '^  [a-z_-]+:$' <<< "$(sed -n '/^jobs:/,$p' <<< "$workflow")" | tr -d ' :' | tr '\n' ' ')" "ready build sign publish "
for name in ready sign; do
    is "android-release.yml: $name has the key's environment" "$(job $name | grep -c '^    environment: release$')" 1
    is "android-release.yml: $name runs only for a pushed tag" "$(job $name | grep '^    if: ' | grep -c "github.event_name == 'push' && github.ref_type == 'tag'")" 1
    is "android-release.yml: $name builds nothing" "$(job $name | grep -cE 'make |gradle|cargo|npm|rust-toolchain' || true)" 0
done
for name in build publish; do
    is "android-release.yml: $name has no secret" "$(job $name | grep -c 'secrets\.\|environment:' || true)" 0
done
is "android-release.yml: the package is checked before its manifest is signed" \
    "$(job sign | grep -oE 'android-sign|android-check|android-manifest|sign-update-manifest|upload-artifact' | tr '\n' ' ')" \
    "android-sign android-check android-manifest sign-update-manifest upload-artifact "
is "android-release.yml: against the pinned certificate" "$(job sign | grep -c 'PINNED: ${{ vars.ANDROID_SIGNING_CERT_SHA256 }}')" 1
is "mac-release.yml has no manual run" "$(sed 's/#.*//' "$root/.github/workflows/mac-release.yml" | grep -c workflow_dispatch || true)" 0

echo "changelog"
# Each workflow's own Version step, run in the repository made above.
mkdir -p "$tmp/repo/scripts"
cp "$root"/scripts/{check-changelog,mac-version,server-version,android-version}.sh "$tmp/repo/scripts/"
cd "$tmp/repo"
version_step() { # <workflow>: the step's script
    awk '/^      - / { on = ($0 ~ /name: Version$/); body = 0 }
        on && body { sub(/^          /, ""); print }
        on && /^        run: \|$/ { body = 1 }' "$root/.github/workflows/$1"
}
tag_run() { # <workflow> [<tag> [<event>]] → the version it goes on with, or "stops"
    : > "$tmp/output"
    version_step "$1" > "$tmp/version.sh"
    REF_TYPE=tag REF_NAME=${2:-v1.2.3} EVENT=${3:-push} GITHUB_OUTPUT="$tmp/output" \
        bash -e "$tmp/version.sh" > "$tmp/out" 2>&1 && sed -n 's/^version=//p' "$tmp/output" || echo stops
}
for name in mac-release.yml server-release.yml android-release.yml; do
    printf '## [Unreleased]\n\n### Fixed\n\n## [1.2.3] - 2026-01-31\n\n- A bug.\n\n## [1.2.2] - 2026-01-01\n' > CHANGELOG.md
    is "$name: a version with its heading" "$(tag_run "$name")" 1.2.3
    while IFS='|' read -r what text; do
        printf '%b' "$text" > CHANGELOG.md
        is "$name: $what" "$(tag_run "$name")" stops
        grep -q '::error::CHANGELOG.md ' "$tmp/out" || wrong "$name: $what, but not because of the changelog"
    done <<'CASES'
only Unreleased|## [Unreleased]\n\n- 1.2.3 is next\n
an empty changelog|
another version|## [1.2.30] - 2026-01-31\n## [11.2.3] - 2026-01-31\n## [1.2.3.4] - 2026-01-31\n
a version that only looks alike|## [1x2y3] - 2026-01-31\n
no date|## [1.2.3]\n
a date still to fill in|## [1.2.3] - YYYY-MM-DD\n
a smaller heading|### [1.2.3] - 2026-01-31\n
entries still under Unreleased|## [Unreleased]\n\n### Fixed\n\n- A bug.\n\n## [1.2.3] - 2026-01-31\n
the heading twice|## [1.2.3] - 2026-01-31\n## [1.2.3] - 2026-02-01\n
CASES
    rm CHANGELOG.md
    is "$name: no changelog at all" "$(tag_run "$name")" stops
    is "$name: the check comes before anything is built" \
        "$(sed 's/#.*//' "$root/.github/workflows/$name" | grep -oE 'check-changelog|cargo build|brew install|xcodebuild|docker build|make [a-z]' | head -n 1)" check-changelog
done
: > "$tmp/output"
is "android-release.yml: a manual run has the checkout's version" "$(tag_run android-release.yml main workflow_dispatch)" 0.1.0
is "android-release.yml: and its code counts the commits" "$(sed -n 's/^code=//p' "$tmp/output")" 1000002
is "server-release.yml: a manual run needs no heading" "$(tag_run server-release.yml main workflow_dispatch)" 0.1.0+2
# The file's own headings; what waits under Unreleased is fine between releases.
for released in $(sed -n 's/^## \[\([0-9.]*\)\].*/\1/p' "$root/CHANGELOG.md"); do
    sed '/^## \[Unreleased\]/,/^## \[[0-9]/{/^- /d;}' "$root/CHANGELOG.md" > CHANGELOG.md
    scripts/check-changelog.sh "$released" > /dev/null && ok "CHANGELOG.md: $released" || wrong "CHANGELOG.md: $released"
done
cd "$root"

[ "$FAILED" -eq 0 ] && echo "✓ release publishing tests passed"
exit "$FAILED"
