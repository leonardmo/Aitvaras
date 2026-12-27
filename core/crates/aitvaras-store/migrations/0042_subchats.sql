-- Subchats (#595; chat.md, "Subchats").

-- The chat a subchat stands under. NULL: a chat of its own.
ALTER TABLE chats ADD COLUMN parent BLOB;
-- The device that chat was last known on. NULL: here, or not known.
ALTER TABLE chats ADD COLUMN parent_device TEXT;
-- What that device last said about it (JSON). Only used while the parent
-- isn't on this device; NULL counts as the strictest.
ALTER TABLE chats ADD COLUMN parent_state TEXT;
-- What that device really said while it may not use this one (D35). It counts
-- in full once it may again.
ALTER TABLE chats ADD COLUMN parent_said TEXT;
-- Up to which row, and except for which unread messages, the parent's
-- requests are answered by a report (JSON).
ALTER TABLE chats ADD COLUMN parent_answered TEXT;
-- Whether the last turn was the parent's: one that goes on with it is, too.
ALTER TABLE chats ADD COLUMN parents_turn INTEGER NOT NULL DEFAULT 0;
-- The report of a turn that goes on by itself (JSON): the parent only gets
-- it when that comes to nothing.
ALTER TABLE chats ADD COLUMN held_report TEXT;
-- Only where both are here. Nothing stored says which device the parent of
-- another one is on, so nobody could check its words: it stays a chat of its
-- own, and still counts as started by Aitvaras.
UPDATE chats SET parent = (SELECT creator FROM worker_starts
    WHERE worker = chats.id AND started = 1
    AND creator IN (SELECT id FROM chats));
CREATE INDEX chats_parent ON chats(parent) WHERE parent IS NOT NULL;
-- Full access of a subchat ends with its parent's at the latest. None had
-- that end until now.
UPDATE chats SET mode = CASE mode_before WHEN 'ask' THEN 'ask' ELSE 'auto' END,
    full_access_until_ms = NULL, mode_before = NULL, full_access_open = 0,
    full_access_for = NULL
    WHERE parent IS NOT NULL AND mode = 'fullAccess';

-- The subchats of this device's own chats, wherever they run. It outlives
-- the subchat, so its last reports still have an address. Never synced.
CREATE TABLE subchats (
    child BLOB PRIMARY KEY NOT NULL,
    parent BLOB NOT NULL,
    device TEXT,
    -- It was started from here, not brought by a Move of its parent: its
    -- device may report without being allowed to use this one (D35).
    sent INTEGER NOT NULL DEFAULT 0,
    -- What that device last confirmed to know about the parent.
    told TEXT
) WITHOUT ROWID;
CREATE INDEX subchats_parent ON subchats(parent);
INSERT INTO subchats (child, parent)
    SELECT id, parent FROM chats WHERE parent IN (SELECT id FROM chats);
DROP TABLE sent_workers;

-- What waits to be told to a chat's parent or subchat. It isn't in a
-- transcript, so it survives the chat it is about.
CREATE TABLE subchat_posts (
    id BLOB PRIMARY KEY NOT NULL,
    source BLOB NOT NULL,
    target BLOB NOT NULL,
    device TEXT,
    project BLOB NOT NULL,
    -- Its text comes from a restricted chat.
    restricted INTEGER NOT NULL,
    post TEXT NOT NULL,
    created_ms INTEGER NOT NULL
);

-- Questions and proposals of subchats that a parent has first. On the
-- subchat's device until the user has it (until_ms at the latest), on the
-- parent's until it answered or passed it on.
CREATE TABLE subchat_asks (
    ask BLOB NOT NULL,
    -- The chat here that this row is for.
    chat BLOB NOT NULL,
    other BLOB NOT NULL,
    kind TEXT NOT NULL,
    until_ms INTEGER,
    seen INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (ask, chat)
) WITHOUT ROWID;

-- Several start cards at once.
CREATE TABLE subchat_cards (
    worker BLOB PRIMARY KEY NOT NULL,
    creator BLOB NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    card TEXT NOT NULL,
    created_ms INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
CREATE INDEX subchat_cards_creator ON subchat_cards(creator);
INSERT INTO subchat_cards (worker, creator, card) SELECT worker, creator, card FROM worker_cards;
DROP TABLE worker_cards;

-- A copy's parent, with the owner's signature. NULL: the owner didn't say.
ALTER TABLE mirrors ADD COLUMN parent BLOB;
ALTER TABLE mirrors ADD COLUMN parent_sig BLOB;
