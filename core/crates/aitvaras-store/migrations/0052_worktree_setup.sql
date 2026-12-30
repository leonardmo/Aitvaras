-- Whether the project's setup command ran in a chat's worktree: 'due' in a
-- new one, then 'done' or 'failed'. NULL where there was nothing to run, and
-- in worktrees from before.
ALTER TABLE chat_worktrees ADD COLUMN setup TEXT;
