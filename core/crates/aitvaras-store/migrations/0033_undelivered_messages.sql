-- A message kept for a chat on another device that can't go there any more:
-- that device answered that the chat's project is gone (#345). It stays,
-- so the user sees it, and isn't sent again.
ALTER TABLE remote_outbox ADD COLUMN undelivered INTEGER NOT NULL DEFAULT 0;
