-- A proposal belongs to the creator. A completed delivery must remain
-- idempotent even after the user deletes either chat.
CREATE TABLE worker_cards (
    creator BLOB PRIMARY KEY REFERENCES chats(id) ON DELETE CASCADE,
    worker BLOB NOT NULL UNIQUE,
    card TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE worker_starts (worker BLOB PRIMARY KEY, creator BLOB NOT NULL, started INTEGER NOT NULL) WITHOUT ROWID;
