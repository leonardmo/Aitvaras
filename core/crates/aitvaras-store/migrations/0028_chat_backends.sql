-- Switching the agent in a running chat (#282). A backend is an agent
-- (later with its account profile). `ran` names the backend whose native
-- session `session` is; it differs from `agent` while a switch the user
-- picked waits for the chat's next turn.
ALTER TABLE chats ADD COLUMN ran TEXT NOT NULL DEFAULT '';
UPDATE chats SET ran = agent;
-- The model and effort `ran` runs with while the switch waits, for a turn
-- that still runs there (a summary for the new agent).
ALTER TABLE chats ADD COLUMN ran_model TEXT NOT NULL DEFAULT '';
ALTER TABLE chats ADD COLUMN ran_effort TEXT NOT NULL DEFAULT '';
-- While a switch's catch-up waits for the provider's acknowledgment: the
-- rows its backend had seen before. Switching away before it arrives parks
-- the backend there, so nothing it never got counts as seen.
ALTER TABLE chats ADD COLUMN catch_up_from INTEGER;

-- The chat's other backends: each keeps its native session (NULL: none or
-- it can't be resumed) and how many transcript rows it had seen, so
-- switching back resumes it and catches it up on the rest only.
CREATE TABLE chat_backends (
    chat    BLOB NOT NULL REFERENCES chats(id) ON DELETE CASCADE ON UPDATE CASCADE,
    backend TEXT NOT NULL,
    session TEXT,
    seen    INTEGER NOT NULL,
    PRIMARY KEY (chat, backend)
) WITHOUT ROWID;

-- The context window each CLI last reported for a model on this device:
-- the catch-up handover's budget is a quarter of it.
CREATE TABLE model_windows (
    agent  TEXT NOT NULL,
    model  TEXT NOT NULL,
    window INTEGER NOT NULL,
    PRIMARY KEY (agent, model)
) WITHOUT ROWID;

-- A message held back until the user answers the over-budget handover card.
CREATE TABLE chat_handover_waits (
    chat BLOB PRIMARY KEY REFERENCES chats(id) ON DELETE CASCADE ON UPDATE CASCADE,
    wait TEXT NOT NULL
) WITHOUT ROWID;
