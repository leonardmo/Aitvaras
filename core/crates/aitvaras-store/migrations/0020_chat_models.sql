-- The model and effort each chat runs with (#282). Empty: the CLI's own
-- default, for chats from before this and for CLIs that list no models.
ALTER TABLE chats ADD COLUMN model TEXT NOT NULL DEFAULT '';
ALTER TABLE chats ADD COLUMN effort TEXT NOT NULL DEFAULT '';

-- The models each agent CLI on this device offers, as it reported them,
-- with the CLI version they came from: a new version asks again.
CREATE TABLE agent_models (
    agent      TEXT PRIMARY KEY NOT NULL,
    version    TEXT NOT NULL,
    models     TEXT NOT NULL,
    updated_ms INTEGER NOT NULL
) WITHOUT ROWID;
