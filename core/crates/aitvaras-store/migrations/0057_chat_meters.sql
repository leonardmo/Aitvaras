-- What a chat's agent said last about its context and its speed, so that both
-- are there after a restart. This device only, never synced.
CREATE TABLE chat_meters (
    chat     BLOB PRIMARY KEY REFERENCES chats(id) ON DELETE CASCADE,
    -- The backend and the model that said it.
    agent    TEXT NOT NULL,
    model    TEXT NOT NULL,
    -- Tokens in use; NULL after a compaction, until the agent says it again.
    used     INTEGER,
    "window" INTEGER,
    -- Tokens per second of the last answer that was long enough to measure.
    speed    INTEGER
) WITHOUT ROWID, STRICT;
