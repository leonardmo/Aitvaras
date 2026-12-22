## What and why

<!-- One or two sentences. Link the issue: Closes #… -->

## How it was verified

- [ ] `make check`
- [ ] `make app` (if `App/` or `project.yml` changed)
- [ ] Isolated-profile run (if behavior is visible), see `docs/TESTING.md`, "Isolated profiles"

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
