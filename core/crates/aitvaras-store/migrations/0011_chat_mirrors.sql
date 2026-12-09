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
-- The chat's Moves as JSON: each previous owner's signed handover, in
-- order (NULL: never moved). Mirrors carry it, so any device can check a
-- new owner's claim, whoever relays it.
ALTER TABLE chats ADD COLUMN handovers TEXT;
-- On the source of a Move: its signed handover (with the earlier ones),
-- sent to the target only once the Move commits.
ALTER TABLE chat_moves ADD COLUMN handovers TEXT;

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
    continued_owner TEXT,
    -- The owner's certificate and its signature over the head, and the
    -- handovers (JSON) that prove its ownership: relayed as they are.
    cert            BLOB NOT NULL,
    sig             BLOB NOT NULL,
    handovers       TEXT NOT NULL DEFAULT '[]'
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
    -- The owner's signature over the row (with the head's certificate).
    sig       BLOB NOT NULL,
    PRIMARY KEY (chat, seq)
) WITHOUT ROWID;
CREATE INDEX mirror_rows_by_rev ON mirror_rows (chat, rev);

-- Chats deleted by their owner, signed by it. Kept and passed on, so a
-- deletion reaches every device through any other. A tombstone removes
-- only copies from its own line of owners (the same owner and hops, or an
-- owner its handovers pass through), so a forged one buries nothing else.
CREATE TABLE chat_tombstones (
    id         BLOB NOT NULL,
    -- The deleting owner's mesh ID (hex); '' for this device, which signs
    -- when it passes the tombstone on.
    owner      TEXT NOT NULL,
    hops       INTEGER NOT NULL,
    deleted_ms INTEGER NOT NULL,
    cert       BLOB,
    sig        BLOB,
    handovers  TEXT NOT NULL DEFAULT '[]',
    PRIMARY KEY (id, owner, hops)
) WITHOUT ROWID;
