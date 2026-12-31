## What and why

<!-- One or two sentences. Link the issue: Closes #… -->

## How it was verified

- [ ] `make check`
- [ ] `make test-mac app-mac` (if `apps/macos/` or `core/` changed)
- [ ] `make test-android app-android` (if `apps/android/` or `core/` changed)
- [ ] Isolated-profile run (if behavior is visible), see `docs/TESTING.md`, "Isolated profiles"

## Every platform

<!-- For changes to the product's code (AGENTS.md, "One design, every app"); otherwise delete these lines. What was built and tested on each, or why it doesn't apply. "Later" or an issue is no answer. -->
Mac: <what was built and tested>
Android: <what was built and tested>
Server: <what was built and tested>

## Design

<!-- Only for changes to an app's UI, a component spec or the catalog (AGENTS.md, "One design, every app"); otherwise delete this section. When an app or the spec is left out, write the line that applies, outside this comment ("No visible change" covers the others here, but not Mac, Android and Server above):
Not on Android: <on purpose, design/components/….md, "heading that says why">
Not on Mac: <the same>
Already on Mac: <#merged PR, when this is the missing half; also: Already on Android>
Fix on Mac only: <why the other app doesn't have the problem; also: Fix on Android only>
Spec unchanged: <the reason>
No visible change: <what it is>
-->

## Review

<!-- Copy both lines from the review-pr report (full SHA): the first after every round, the second once no Must fix is open. After a new round, delete the old `Reviewed up to` line. CI reads the last of each: same commit, no Must fix open, and `critical` where the review-pr skill requires it. -->
Review level: <standard or critical>, round <n>, up to <sha>, <n> Must fix open (<model>), <why>
Reviewed up to <sha>

## Not verified / follow-ups

<!-- Anything you could not check, or deliberately left out. -->

## Checklist

- [ ] No installation-specific data (hosts, IPs, names, paths, tokens)
- [ ] Hard rules in `AGENTS.md` still hold (autonomy policy, mail read-only, memory discipline)
- [ ] Docs and `docs/DECISIONS.md` updated if behavior or a decision changed
