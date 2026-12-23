-- Deleting a chat left what waited in its queue, its wake-ups and its
-- attempts behind (#473). Only of chats this device deleted itself and
-- doesn't have again; anything else without a chat stays.
DELETE FROM chat_queue WHERE chat IN (SELECT id FROM chat_tombstones WHERE owner = '')
    AND chat NOT IN (SELECT id FROM chats);
DELETE FROM chat_triggers WHERE chat IN (SELECT id FROM chat_tombstones WHERE owner = '')
    AND chat NOT IN (SELECT id FROM chats);
DELETE FROM chat_attempts WHERE chat IN (SELECT id FROM chat_tombstones WHERE owner = '')
    AND chat NOT IN (SELECT id FROM chats);
