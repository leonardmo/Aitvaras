ALTER TABLE chat_queue ADD COLUMN attachments TEXT NOT NULL DEFAULT '[]';
ALTER TABLE chats ADD COLUMN last_input_attachments TEXT;
ALTER TABLE remote_outbox ADD COLUMN attachments TEXT NOT NULL DEFAULT '[]';
