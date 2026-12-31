-- The servers a chat may work on after the user's yes (D39). This device
-- only, never synced.
CREATE TABLE chat_servers (
    chat    BLOB NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    -- The name the agent and the user know it by.
    server  TEXT NOT NULL,
    -- What the yes is bound to: address, user and host keys, as JSON.
    place   TEXT NOT NULL,
    -- 0: it may only look.
    changes INTEGER NOT NULL CHECK (changes IN (0, 1)),
    PRIMARY KEY (chat, server)
) WITHOUT ROWID, STRICT;
