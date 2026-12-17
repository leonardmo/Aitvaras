## What and why

<!-- One or two sentences. Link the issue: Closes #… -->

## How it was verified

- [ ] `make check`
- [ ] `make app` (if `App/` or `project.yml` changed)
- [ ] Isolated-profile run (if behavior is visible), see `docs/TESTING.md`, "Isolated profiles"

## Review

<!-- After the review-pr skill, with no Must fix open, copy both lines from its report (full SHA). CI checks the second. -->
Review level: <standard or critical> (<model>), <why>
Reviewed up to <sha>

## Not verified / follow-ups

<!-- Anything you could not check, or deliberately left out. -->

## Checklist

- [ ] No installation-specific data (hosts, IPs, names, paths, tokens)
- [ ] Hard rules in `AGENTS.md` still hold (autonomy policy, mail read-only, memory discipline)
- [ ] Docs and `docs/DECISIONS.md` updated if behavior or a decision changed
