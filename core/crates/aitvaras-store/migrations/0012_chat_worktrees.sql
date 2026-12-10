-- Chat worktrees (#204, chat.md "Git, worktrees, forge"). Never edit this
-- file once it is on main: append a new numbered migration instead.

-- The registry: which chat works in which worktree on this device. One
-- chat has at most one worktree. Paths are per device, so nothing here is
-- replicated. `gone` is set when git no longer lists the worktree; the
-- chat then offers to recreate it from its branch.
CREATE TABLE chat_worktrees (
    chat        BLOB PRIMARY KEY,
    -- The main checkout the worktree belongs to.
    repo        TEXT NOT NULL,
    path        TEXT NOT NULL UNIQUE,
    branch      TEXT NOT NULL,
    -- The commit it started from, and the branch that commit was on.
    base        TEXT NOT NULL,
    base_branch TEXT,
    gone        INTEGER NOT NULL DEFAULT 0,
    created_ms  INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX chat_worktrees_by_repo ON chat_worktrees (repo);

-- Where a project's chat worktrees go on this device, when not the
-- default `~/Aitvaras/Worktrees/<project>`.
CREATE TABLE project_worktree_roots (
    project BLOB PRIMARY KEY,
    path    TEXT NOT NULL
) WITHOUT ROWID;
