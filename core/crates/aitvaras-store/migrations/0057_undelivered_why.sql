-- Why a kept message can't go out any more (#494): the chat's project, the
-- chat or its device is gone. What was marked before is about a project.
-- The names are kept with it, since their records may be gone.
ALTER TABLE remote_outbox ADD COLUMN problem TEXT;
ALTER TABLE remote_outbox ADD COLUMN chat_title TEXT;
ALTER TABLE remote_outbox ADD COLUMN device_name TEXT;
UPDATE remote_outbox SET problem = 'project' WHERE undelivered = 1;
-- Sent once without an answer: it may have arrived, so after a Move it isn't
-- sent to the chat's new device by itself.
ALTER TABLE remote_outbox ADD COLUMN tried INTEGER NOT NULL DEFAULT 0;
