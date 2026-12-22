-- Which of the user's other devices may use this one (D35): run chats here,
-- move chats here, browse its folders, sign its agents in, change its
-- settings. A row says yes; a device without one may not. This device only,
-- never synced: nobody else's log can let a device in here.
CREATE TABLE device_access (
    mesh_id TEXT PRIMARY KEY NOT NULL
) WITHOUT ROWID, STRICT;

-- Devices paired before this rule could use each other, and still can.
INSERT INTO device_access (mesh_id) SELECT mesh_id FROM accepted_devices;

-- The workers this device started on others: a worker reports back to its
-- creator here even if its device may not use this one. Never synced.
CREATE TABLE sent_workers (
    worker BLOB PRIMARY KEY NOT NULL,
    creator BLOB NOT NULL,
    mesh_id TEXT NOT NULL
) WITHOUT ROWID, STRICT;
