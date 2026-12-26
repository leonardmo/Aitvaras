-- A message for the running turn (chat.md, "A message into the running turn").

-- 1: it goes to the agent while the turn runs, and before the messages that
-- wait for the turn's end.
ALTER TABLE chat_queue ADD COLUMN into_turn INTEGER NOT NULL DEFAULT 0;

-- 1: "Send after this turn", kept here while the chat's device is offline.
ALTER TABLE remote_outbox ADD COLUMN after_turn INTEGER NOT NULL DEFAULT 0;
