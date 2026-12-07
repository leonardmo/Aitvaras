-- Each chat's mode and who started it (#150). Never edit this file once it
-- is on main: append a new numbered migration instead.

-- The mode (D14): 'ask', 'auto' or 'fullAccess'. Chats from before this
-- migration ran in Auto.
ALTER TABLE chats ADD COLUMN mode TEXT NOT NULL DEFAULT 'auto';
-- 1 when the user started the chat. Only such a chat may run in Full
-- access without Aitvaras's sandbox (D31); chats Aitvaras starts itself
-- never leave it. Every chat so far was started by the user.
ALTER TABLE chats ADD COLUMN user_started INTEGER NOT NULL DEFAULT 1;

-- The last mode the user chose in a project; it preselects new chats there.
-- Per device, like the chats themselves.
CREATE TABLE project_modes (
    project BLOB PRIMARY KEY,
    mode    TEXT NOT NULL
) WITHOUT ROWID;
