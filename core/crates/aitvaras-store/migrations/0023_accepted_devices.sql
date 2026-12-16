-- The keys this device accepts as the user's own (D9). Local: every device
-- decides for itself, from records signed with device keys. A row stays
-- after the device was removed, since what it signed before still counts
-- for chats it handed on; the removal in the op log wins over it.
CREATE TABLE accepted_devices (
    mesh_id  TEXT PRIMARY KEY NOT NULL,
    -- 'screen' or 'server'; NULL until the device said it (upgraded only).
    role     TEXT CHECK (role IN ('screen', 'server')),
    name     TEXT NOT NULL DEFAULT '',
    -- 1: trusted before devices needed an approval.
    upgraded INTEGER NOT NULL DEFAULT 0
) STRICT;

-- Signed records whose signature was checked here, by what they say and
-- who signed. Kept apart from the op log, where any syncing device could
-- overwrite them.
CREATE TABLE device_proofs (
    kind    TEXT NOT NULL,
    mesh_id TEXT NOT NULL,
    role    TEXT NOT NULL,
    signer  TEXT NOT NULL,
    at_ms   INTEGER NOT NULL,
    record  TEXT NOT NULL,
    PRIMARY KEY (kind, mesh_id, role, signer)
) STRICT;
