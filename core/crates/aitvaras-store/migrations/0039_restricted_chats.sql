-- Restricted chats (D20; local-models.md, "Restricted chats").

-- 1: the chat has text that no cloud model may get.
ALTER TABLE chats ADD COLUMN restricted INTEGER NOT NULL DEFAULT 0;
-- The user's word on sensitive memories in this chat while it has web
-- access. NULL: not asked yet.
ALTER TABLE chats ADD COLUMN web_answer INTEGER;

-- The same for mirrors, with the owner's signature over both. NULL in
-- restricted: the owner didn't say, which counts as restricted. So do the
-- mirrors that are here already, until their owner signs a mark: one without
-- a signature would make the whole copy count as forged.
ALTER TABLE mirrors ADD COLUMN restricted INTEGER;
ALTER TABLE mirrors ADD COLUMN web_answer INTEGER;
ALTER TABLE mirrors ADD COLUMN mark_sig BLOB;
