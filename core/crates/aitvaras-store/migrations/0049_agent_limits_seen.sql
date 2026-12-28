-- The version of an agent CLI on one of the user's devices for which this
-- device already showed that it limits the user (#637). This device only,
-- never synced.
CREATE TABLE agent_limits_seen (
    device  TEXT NOT NULL,
    agent   TEXT NOT NULL,
    version TEXT NOT NULL,
    PRIMARY KEY (device, agent)
) WITHOUT ROWID, STRICT;
-- The CLI's version when its models couldn't be read and it is too old for
-- Aitvaras; empty otherwise.
ALTER TABLE agent_models ADD COLUMN too_old TEXT NOT NULL DEFAULT '';
