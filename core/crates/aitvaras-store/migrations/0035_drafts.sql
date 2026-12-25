-- Unsent messages, one per chat and one per project for a chat not started
-- yet. Only on the device they are typed on: never in the op log, a mirror
-- or a Move. `chat` may run on another device.
CREATE TABLE drafts (
    kind        TEXT NOT NULL CHECK (kind IN ('chat', 'project')),
    id          BLOB NOT NULL,
    text        TEXT NOT NULL,
    -- IDs of staged attachments, as a JSON list.
    attachments TEXT NOT NULL DEFAULT '[]',
    updated_ms  INTEGER NOT NULL,
    PRIMARY KEY (kind, id)
) WITHOUT ROWID;
