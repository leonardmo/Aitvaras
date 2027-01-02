-- The limit an auto-continue waits for ("5-hour limit"), as the newest
-- figures have it: the transcript keeps what was known when the turn stopped.
ALTER TABLE chat_triggers ADD COLUMN usage_limit TEXT;
