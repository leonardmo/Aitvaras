-- Moving a chat between devices (D11, #162). Never edit this file once it
-- is on main: append a new numbered migration instead.

-- A note for the agent's next turn that hasn't gone out yet: the catch-up
-- after a Move. Cleared once the agent got it.
ALTER TABLE chats ADD COLUMN catch_up TEXT;
-- Set while a chat arrives from another device: the Move's ID. Such a chat
-- is hidden and runs nothing until its source commits the Move.
ALTER TABLE chats ADD COLUMN arriving BLOB;

-- Moves this device takes part in. The source's row decides who owns the
-- chat: 'committed' means the target does, anything else the source.
--   source: offered -> committed | aborted
--   target: staged -> ready -> owned | dropped (staged -> dropped too)
CREATE TABLE chat_moves (
    id           BLOB PRIMARY KEY,
    chat         BLOB NOT NULL,
    role         TEXT NOT NULL,
    peer         TEXT NOT NULL,
    state        TEXT NOT NULL,
    -- The source's chat status before it froze, restored on abort.
    prior_status TEXT,
    created_ms   INTEGER NOT NULL,
    updated_ms   INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX chat_moves_by_chat ON chat_moves (chat);
