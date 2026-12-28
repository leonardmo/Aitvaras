-- The versions of an agent CLI on one of the user's devices for which
-- this device already showed that it limits the user (#637). This device only,
-- never synced.
CREATE TABLE agent_limits_seen (
    device  TEXT NOT NULL,
    agent   TEXT NOT NULL,
    version TEXT NOT NULL,
    PRIMARY KEY (device, agent, version)
) WITHOUT ROWID, STRICT;
-- The CLI's version at the last read of its models, when that failed; empty
-- otherwise.
ALTER TABLE agent_models ADD COLUMN tried TEXT NOT NULL DEFAULT '';
