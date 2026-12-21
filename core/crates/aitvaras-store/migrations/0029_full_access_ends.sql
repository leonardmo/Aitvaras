-- Full access ends (chat.md, "Modes"): when it does, and the mode the chat
-- goes back to then. Never edit this file once it is on main: append a new
-- numbered migration instead.

-- Unix ms. NULL in a Full access chat (one that arrived by a Move, or from
-- before this migration) counts as ended, so it goes back at its next turn.
ALTER TABLE chats ADD COLUMN full_access_until_ms INTEGER;
-- 'ask' or 'auto'; NULL goes back to Auto.
ALTER TABLE chats ADD COLUMN mode_before TEXT;
