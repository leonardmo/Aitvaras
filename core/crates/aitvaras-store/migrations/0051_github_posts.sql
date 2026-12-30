-- What agents posted on GitHub with the user's login (#686), so that a call
-- repeated after a lost connection posts nothing twice. This device only,
-- never synced. `post` is a hash of the target and the text; `address` is
-- NULL while nobody knows whether it arrived.
CREATE TABLE github_posts (
    chat       BLOB NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    post       TEXT NOT NULL,
    started_ms INTEGER NOT NULL,
    address    TEXT,
    PRIMARY KEY (chat, post)
) WITHOUT ROWID, STRICT;
