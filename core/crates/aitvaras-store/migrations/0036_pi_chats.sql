-- Chats on Pi (local-models.md, "Ask and Auto" and "Full access").

-- Which agents a chat's Full access was chosen for: 'cli' (Claude Code and
-- Codex, outside the sandbox), 'pi' (inside it) or 'piOutside' (the user
-- also let Pi leave it). NULL counts as 'cli', which is all there was.
ALTER TABLE chats ADD COLUMN full_access_for TEXT;

-- The last mode the user chose in a project for a chat on Pi, per device,
-- like project_modes for the other agents.
CREATE TABLE project_pi_modes (
    project BLOB NOT NULL PRIMARY KEY,
    mode    TEXT NOT NULL
) WITHOUT ROWID;
