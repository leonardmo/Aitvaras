-- How turns flow in a chat (chat.md: "Queue", "Stopped turns", "Usage
-- limits", "Wake-ups and schedules"; #202). Never edit this file once it is
-- on main: append a new numbered migration instead.

-- The text of the last message the user sent, for Retry.
ALTER TABLE chats ADD COLUMN last_input TEXT;

-- A stopped or failed turn pauses the queue. A turn the agent starts itself
-- in such a chat keeps it paused after it completes; the user's next
-- message, Continue or Retry resumes it.
ALTER TABLE chats ADD COLUMN queue_paused INTEGER NOT NULL DEFAULT 0;

-- Messages sent while a turn ran, waiting for theirs. They go out in `pos`
-- order. `held` is set while the user edits one: it and everything behind
-- it wait until the edit is saved or cancelled.
CREATE TABLE chat_queue (
    id         BLOB PRIMARY KEY,
    chat       BLOB NOT NULL,
    pos        INTEGER NOT NULL,
    text       TEXT NOT NULL,
    held       INTEGER NOT NULL DEFAULT 0,
    created_ms INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX chat_queue_by_chat ON chat_queue (chat, pos);

-- Continue, Retry and auto-continue, journaled in the same write as the
-- turn they start. One per stopped row, so a second click (or an
-- auto-continue after a click) never sends twice.
CREATE TABLE chat_attempts (
    chat       BLOB NOT NULL,
    after_seq  INTEGER NOT NULL,
    kind       TEXT NOT NULL,
    created_ms INTEGER NOT NULL,
    PRIMARY KEY (chat, after_seq)
) WITHOUT ROWID;

-- The chat part of the core's trigger system: turns that start later by
-- themselves. Stored, so they survive restarts and move with the chat.
--   auto_continue: one continuation after a usage limit, for `after_seq`.
--   wakeup: a wake-up the agent set, with its prompt.
-- `due_ms` is NULL when the time isn't known (a limit without a reset
-- time); such a trigger never fires by itself.
CREATE TABLE chat_triggers (
    id         BLOB PRIMARY KEY,
    chat       BLOB NOT NULL,
    kind       TEXT NOT NULL,
    due_ms     INTEGER,
    prompt     TEXT,
    after_seq  INTEGER,
    -- The user asked to keep this Mac awake until it fires.
    keep_awake INTEGER NOT NULL DEFAULT 0,
    created_ms INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX chat_triggers_by_chat ON chat_triggers (chat);
CREATE INDEX chat_triggers_by_due ON chat_triggers (due_ms);

-- Messages delivered from another device's outbox, so a resent delivery
-- (its reply was lost) never sends twice.
CREATE TABLE chat_deliveries (
    id         BLOB PRIMARY KEY,
    chat       BLOB NOT NULL,
    created_ms INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX chat_deliveries_by_chat ON chat_deliveries (chat);

-- Messages for a chat another device runs, waiting here while that device
-- is offline. They go out in order once it's back.
CREATE TABLE remote_outbox (
    id         BLOB PRIMARY KEY,
    device     TEXT NOT NULL,
    chat       BLOB NOT NULL,
    pos        INTEGER NOT NULL,
    text       TEXT NOT NULL,
    created_ms INTEGER NOT NULL
) WITHOUT ROWID;
CREATE INDEX remote_outbox_by_device ON remote_outbox (device, chat, pos);
