-- Restricted chats (D20; local-models.md, "Restricted chats").

-- 1: the chat has text that no cloud model may get.
ALTER TABLE chats ADD COLUMN restricted INTEGER NOT NULL DEFAULT 0;
-- The user's word on sensitive memories in this chat while it has web
-- access. NULL: not asked yet.
ALTER TABLE chats ADD COLUMN web_answer INTEGER;

-- The same for mirrors, with the owner's signature over both. NULL in
-- restricted: the owner didn't say, so the text goes to nobody.
ALTER TABLE mirrors ADD COLUMN restricted INTEGER;
ALTER TABLE mirrors ADD COLUMN web_answer INTEGER;
ALTER TABLE mirrors ADD COLUMN mark_sig BLOB;
-- The copies that are here now: no chat was restricted when they were made.
-- They can't get a mark, because a mark without its signature makes the whole
-- copy count as forged. Every later head clears this.
ALTER TABLE mirrors ADD COLUMN before_marks INTEGER NOT NULL DEFAULT 0;
UPDATE mirrors SET before_marks = 1;
