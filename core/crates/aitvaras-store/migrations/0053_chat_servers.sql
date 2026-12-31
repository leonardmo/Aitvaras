-- The servers a chat may work on after the user's yes (D42). This device
-- only, never synced.
CREATE TABLE chat_servers (
    chat    BLOB NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    -- The name the agent and the user know it by.
    server  TEXT NOT NULL,
    -- What the yes is bound to: address, user and host keys, as JSON.
    place   TEXT NOT NULL,
    -- 0: it may only look.
    changes INTEGER NOT NULL CHECK (changes IN (0, 1)),
    -- 'chat': the user's yes here. 'project': "Always in this project", which
    -- counts only while that grant is there. 'ended': the user ended it here,
    -- so the project's yes doesn't count for this chat either.
    basis   TEXT NOT NULL CHECK (basis IN ('chat', 'project', 'ended')),
    PRIMARY KEY (chat, server)
) WITHOUT ROWID, STRICT;
