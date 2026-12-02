-- Chats and their transcripts (D11), and project folders (D22). Never edit
-- this file once it is on main: append a new numbered migration instead.

-- Chats owned by this device. Mirrors from other devices come later.
-- `rows` is the transcript's length; `rev` grows with every transcript
-- write, so a screen can ask for the rows changed since it last looked.
CREATE TABLE chats (
    id         BLOB PRIMARY KEY,
    project    BLOB NOT NULL,
    agent      TEXT NOT NULL,
    title      TEXT NOT NULL,
    session    TEXT,
    status     TEXT NOT NULL,
    unseen     INTEGER NOT NULL DEFAULT 0,
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL,
    rows       INTEGER NOT NULL DEFAULT 0,
    rev        INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
CREATE INDEX chats_by_project ON chats (project, updated_ms);

-- The transcript: Aitvaras's only record of a chat. One row per entry,
-- numbered from 1 without gaps. A row can change in place (a tool that
-- finishes, a card that is answered); its `rev` says when it last did.
CREATE TABLE transcript (
    chat BLOB NOT NULL,
    seq  INTEGER NOT NULL,
    rev  INTEGER NOT NULL,
    row  TEXT NOT NULL,
    PRIMARY KEY (chat, seq)
) WITHOUT ROWID;
CREATE INDEX transcript_by_rev ON transcript (chat, rev);

-- A project's folder on this device (D22, linked folder). Per device, so
-- not replicated.
CREATE TABLE project_folders (
    project BLOB PRIMARY KEY,
    path    TEXT NOT NULL
) WITHOUT ROWID;
