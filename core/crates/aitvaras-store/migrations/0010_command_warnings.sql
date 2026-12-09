-- Warnings about a command (D30), as JSON lists: names on a card, the text
-- the user reads on an activity entry.
ALTER TABLE approvals ADD COLUMN warnings TEXT NOT NULL DEFAULT '[]';
ALTER TABLE activity ADD COLUMN warnings TEXT NOT NULL DEFAULT '[]';
