-- The agents set up on this device and their accounts (#344). This device
-- only, never synced: each has its own CLI home and sign-in here. `id` is
-- the backend name chats store: `claude` or `codex` for the first account
-- (Aitvaras's default home), `claude@<random>` for the others. An id is
-- never used again, also after a rename or removal, so an account never
-- takes over another one's sessions.
CREATE TABLE agent_accounts (
    id         TEXT PRIMARY KEY,
    kind       TEXT NOT NULL,
    name       TEXT NOT NULL,
    -- unchecked: from before accounts; kept if its CLI is installed.
    state      TEXT NOT NULL CHECK (state IN ('unchecked', 'active', 'removed')),
    created_ms INTEGER NOT NULL
) WITHOUT ROWID;

-- A new install starts with no agents. A database that was in use keeps
-- those it could use so far.
INSERT INTO agent_accounts (id, kind, name, state, created_ms)
    SELECT 'claude', 'claude', '', 'unchecked', 0 WHERE EXISTS (SELECT 1 FROM registers)
    UNION ALL
    SELECT 'codex', 'codex', '', 'unchecked', 0 WHERE EXISTS (SELECT 1 FROM registers);
