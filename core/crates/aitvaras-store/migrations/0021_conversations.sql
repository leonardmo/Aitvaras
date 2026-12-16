-- The transcript is the mailbox. Moving or deleting it also moves or
-- deletes the outbox, receipt record and pending turn context.
CREATE INDEX conversation_rows ON transcript(chat, json_extract(row,'$.message.id'))
 WHERE CASE WHEN json_valid(row) THEN json_extract(row,'$.row') = 'conversation' ELSE 0 END;
