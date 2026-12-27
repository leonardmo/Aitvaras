-- The user's devices that asked to use this one (D35, #624): one request
-- each, so asking again changes nothing. It gives nothing by itself. This
-- device only, never synced.
CREATE TABLE access_asks (
    mesh_id     TEXT PRIMARY KEY NOT NULL,
    asked_ms    INTEGER NOT NULL,
    -- When the user said no; it can't ask again for a while.
    declined_ms INTEGER,
    -- The user at this device was told.
    said        INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID, STRICT;
