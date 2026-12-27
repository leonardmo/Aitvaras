-- The code of git projects on this device (#614; projects.md, "The code on
-- each device"). Never synced: only the user here, or a device that may use
-- this one, starts a download.

-- What this device knows about the project's folder here.
CREATE TABLE project_code (
    project BLOB PRIMARY KEY NOT NULL,
    state   TEXT NOT NULL,
    -- What is missing, for the user. Empty when nothing is.
    problem TEXT NOT NULL DEFAULT '',
    -- The download was asked for and isn't done.
    wanted  INTEGER NOT NULL DEFAULT 0,
    -- The device that asked. NULL: the user here, or a chat that runs here.
    asked_by TEXT
) WITHOUT ROWID;

-- The user put the project on this other device, so it may get the code
-- from here although it may not use this device. Or took it away (`put` 0):
-- `said` is when, so an older word that arrives late doesn't count. General
-- stands for every project of a device that may no longer use this one.
CREATE TABLE project_code_shares (
    project BLOB NOT NULL,
    device  TEXT NOT NULL,
    put     INTEGER NOT NULL,
    said    TEXT NOT NULL,
    PRIMARY KEY (project, device)
) WITHOUT ROWID;

-- What `device` still has to hear from here: set the code up (`about` is
-- the device itself), or that the user put the project on `about` (`put`)
-- or took it away again. `seq` tells a newer word from the one being sent.
CREATE TABLE project_code_asks (
    project BLOB NOT NULL,
    device  TEXT NOT NULL,
    about   TEXT NOT NULL,
    put     INTEGER NOT NULL,
    said    TEXT NOT NULL,
    seq     INTEGER NOT NULL,
    PRIMARY KEY (project, device, about)
) WITHOUT ROWID;

-- Chats that get a worktree of their own once the code is here.
CREATE TABLE chat_worktrees_wanted (
    chat BLOB PRIMARY KEY NOT NULL REFERENCES chats(id) ON DELETE CASCADE
) WITHOUT ROWID;
