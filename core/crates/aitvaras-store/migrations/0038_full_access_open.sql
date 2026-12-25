-- Full access until the user turns it off, and modes that count from the
-- next call (chat.md, "The mode is saved per chat").

-- 1: this chat's Full access has no time limit. Only then may
-- full_access_until_ms be NULL in a Full access chat that hasn't ended.
ALTER TABLE chats ADD COLUMN full_access_open INTEGER NOT NULL DEFAULT 0;

-- The mode the project remembered before Full access, to go back to when a
-- chat there gets no time limit.
ALTER TABLE project_modes ADD COLUMN before_full TEXT;
ALTER TABLE project_pi_modes ADD COLUMN before_full TEXT;

-- 1: no grant covers this card's call, so it offers only Allow once.
ALTER TABLE approvals ADD COLUMN once_only INTEGER NOT NULL DEFAULT 0;

-- No mode waits for a turn's end any more. A waiting Ask or Auto was the
-- user's choice to have less running alone, so it applies now; a waiting
-- Full access never survived a restart.
UPDATE chats SET mode = mode_next, full_access_until_ms = NULL,
    mode_before = NULL, full_access_for = NULL
    WHERE mode_next IN ('ask', 'auto');
-- The column stays, unused: SQLite can't drop one while the history
-- triggers name a table that is created later.
UPDATE chats SET mode_next = NULL;
