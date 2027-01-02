-- The agents' own SSH keys (D48). What devices say about them travels signed
-- in the op log; these tables hold what this device checked and took.

-- The approval key of a Mac or phone. One per device.
CREATE TABLE approval_keys (
    device TEXT PRIMARY KEY NOT NULL,
    -- NULL: the device turned it off.
    key    TEXT,
    -- 0: an approval device still has to confirm it.
    counts INTEGER NOT NULL CHECK (counts IN (0, 1)),
    -- The newest word of the device about it. An older one never counts again.
    at_ms  INTEGER NOT NULL
) WITHOUT ROWID, STRICT;

-- The servers set up for the agents' keys.
CREATE TABLE agent_servers (
    -- Made from the user and the host keys there, so those never change.
    id      TEXT PRIMARY KEY NOT NULL,
    name    TEXT NOT NULL,
    account TEXT NOT NULL,
    address TEXT NOT NULL,
    port    INTEGER NOT NULL,
    keys    TEXT NOT NULL,
    -- The device that said so; only it can change or remove the entry.
    signer  TEXT NOT NULL,
    at_ms   INTEGER NOT NULL,
    gone    INTEGER NOT NULL CHECK (gone IN (0, 1))
) WITHOUT ROWID, STRICT;

-- How agents use them, as the user chose it last on any device.
CREATE TABLE agent_server_choices (
    server     TEXT PRIMARY KEY NOT NULL,
    agents_key INTEGER NOT NULL CHECK (agents_key IN (0, 1)),
    -- How long one approval is. NULL: until turned off.
    seconds    INTEGER,
    notify     INTEGER NOT NULL CHECK (notify IN (0, 1)),
    at_ms      INTEGER NOT NULL
) WITHOUT ROWID, STRICT;

-- What this device itself said, to say it again when another one wrote over it
-- in the log. Never synced.
CREATE TABLE agent_key_words (
    entity    BLOB PRIMARY KEY NOT NULL,
    statement TEXT NOT NULL
) WITHOUT ROWID, STRICT;

-- The approvals this device holds for its chats. Never synced.
CREATE TABLE agent_certificates (
    number       TEXT PRIMARY KEY NOT NULL,
    chat         BLOB NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    server       TEXT NOT NULL,
    place        TEXT NOT NULL,
    certificate  TEXT NOT NULL,
    -- The login key it is for. Another one makes it worthless.
    login        TEXT NOT NULL,
    approver     TEXT NOT NULL,
    approver_key TEXT NOT NULL,
    -- Seconds since 1970.
    ends         INTEGER NOT NULL,
    -- The only command it runs, if it is for one.
    command      TEXT
) WITHOUT ROWID, STRICT;
CREATE INDEX agent_certificates_by_chat ON agent_certificates (chat, server);
