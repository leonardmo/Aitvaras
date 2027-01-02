-- Reviews with fresh eyes (chat.md): a subchat that only reads looks at what
-- a chat changed.

-- 1: a review. It changes nothing for good, also without its parent.
ALTER TABLE chats ADD COLUMN reads_only INTEGER NOT NULL DEFAULT 0;

-- The last review of a chat. This device only, never synced.
CREATE TABLE reviews (
    chat      BLOB PRIMARY KEY NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    reviewer  BLOB NOT NULL,
    -- It covers the rows after this one
    since     INTEGER NOT NULL,
    -- up to this one.
    upto      INTEGER NOT NULL,
    -- What came of it (JSON). NULL: nothing yet.
    result    TEXT,
    -- The user passed the findings on or took the card away.
    dismissed INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
CREATE INDEX reviews_reviewer ON reviews(reviewer);
