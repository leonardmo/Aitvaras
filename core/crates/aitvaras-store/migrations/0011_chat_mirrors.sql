-- Read-only mirrors of other devices' chats, chat deletions and links
-- between chats (D11, #161). Never edit this file once it is on main:
-- append a new numbered migration instead.

-- How often this chat changed owners: a Move adds one. A mirror from a
-- later owner replaces one from an earlier owner.
ALTER TABLE chats ADD COLUMN hops INTEGER NOT NULL DEFAULT 0;
-- Set on a chat started with Continue from mirror: the chat it continues
-- and the mesh ID (hex) of the device that owned it.
ALTER TABLE chats ADD COLUMN continued_from BLOB;
ALTER TABLE chats ADD COLUMN continued_owner TEXT;

-- One row per chat this device mirrors. `owner_rev` is the owner's
-- transcript revision through which every row is here; `rev` is this
-- device's own counter for the rows, so screens read changes the same way
-- as for a chat of their own.
CREATE TABLE mirrors (
    id              BLOB PRIMARY KEY,
    owner           TEXT NOT NULL,
    owner_name      TEXT NOT NULL,
    hops            INTEGER NOT NULL,
    project         BLOB NOT NULL,
    agent           TEXT NOT NULL,
    title           TEXT NOT NULL,
    status          TEXT NOT NULL,
    mode            TEXT NOT NULL,
    created_ms      INTEGER NOT NULL,
    updated_ms      INTEGER NOT NULL,
    owner_rev       INTEGER NOT NULL DEFAULT 0,
    rows            INTEGER NOT NULL DEFAULT 0,
    rev             INTEGER NOT NULL DEFAULT 0,
    branch          TEXT,
    continued_from  BLOB,
    continued_owner TEXT
) WITHOUT ROWID;
CREATE INDEX mirrors_by_project ON mirrors (project, updated_ms);

CREATE TABLE mirror_rows (
    chat      BLOB NOT NULL,
    seq       INTEGER NOT NULL,
    -- The owner's revision of this row, so an older copy never replaces a
    -- newer one.
    owner_rev INTEGER NOT NULL,
    rev       INTEGER NOT NULL,
    row       TEXT NOT NULL,
    PRIMARY KEY (chat, seq)
) WITHOUT ROWID;
CREATE INDEX mirror_rows_by_rev ON mirror_rows (chat, rev);

-- Chats deleted by their owner. Kept and passed on, so a deletion reaches
-- every device, also through the server.
CREATE TABLE chat_tombstones (
    id         BLOB PRIMARY KEY,
    deleted_ms INTEGER NOT NULL
) WITHOUT ROWID;
