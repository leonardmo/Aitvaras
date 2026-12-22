---
name: ship
description: Finish a change in this repo — run the checks, commit only the intended files, push the branch and open a squash-auto-merging PR. Use when a task is done and the user wants it landed, or says "ship it".
---

# Ship a change

Follow `AGENTS.md` → "How work flows". Steps:

1. **Branch.** If you are on `main`, create a branch first:
   `git switch -c <agent>/<topic>`. Never push to `main` directly.
2. **Check.** Run `make check`. If anything under `App/` or `project.yml`
   changed, run `make smoke` instead. Fix failures; never skip a check.
3. **Stage.** Review `git status` and stage only files that belong to this
   task. Leave other agents' untracked or modified files alone. Read
   `git diff --cached` once in full.
4. **Privacy.** If the diff touches fixtures, docs, logs, screenshots or
   connector configuration, run the `privacy-auditor` subagent and fix what
   it reports. If your tool doesn't know it by name, start a subagent on a
   small, cheap model that follows `.claude/agents/privacy-auditor.md`.
5. **Commit.** Write an imperative subject of 72 characters or fewer and a
   body that says why. Add no attribution trailers; the commit-msg hook
   rejects them. If the change can't affect the package tests or the app
   build, end the message with `CI-Build: skip (<reason>)`; if only the
   package tests can't catch anything new, use
   `CI-Build: skip-package (<reason>)` (`AGENTS.md`, "Skipping the builds").
6. **Update and push.** `git fetch origin`, then `git rebase origin/main`
   before the PR exists, or `git merge origin/main` once it is open (a rebase
   would drop the commit its review is recorded for). On conflicts in migrations
   or `D<n>` numbers, follow the collision rules. Then
   `git push -u origin HEAD`.
7. **PR.** Run `gh pr create --fill` (edit the body: what changed, how it was
   verified, what wasn't verified).
8. **Review.** Run the `review-pr` skill on it (`review-pr <n>`, or
   `review-pr <n> critical` if the PR is security-relevant); otherwise it decides
   the level, and it picks the model, for every provider. After each round, copy
   its `Review level` line into the PR description and delete an older
   `Reviewed up to` line. Fix every Must fix, push, and
   run the same command again; it reviews what is left. With none open,
   add its `Reviewed up to <sha>` line below it and run `gh pr merge --auto --squash`.
9. **Report** the PR link and CI state. If CI goes red, read the failing
   job log (`gh run view --log-failed`) and fix it on the same branch.
10. **Clean up** once the PR has merged: from another checkout, run
   `scripts/clean-worktrees.sh done <this worktree>` (`AGENTS.md`, step 6).
   If you stop before it merges, run `make clean` in the worktree.
