-- Files the user's devices send each other (D51). This device only, never
-- synced. `sent_files`: what waits here until the other device has it.
CREATE TABLE sent_files (
    id BLOB PRIMARY KEY NOT NULL,
    device TEXT NOT NULL,
    name TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    note TEXT,
    chat_title TEXT,
    agent TEXT,
    created_ms INTEGER NOT NULL,
    -- Why it can't arrive; then it isn't sent again by itself.
    problem TEXT
) STRICT;

-- What arrived here. A deleted one keeps its id, so that an answer that got
-- lost never brings it back.
CREATE TABLE received_files (
    device TEXT NOT NULL,
    id BLOB NOT NULL,
    device_name TEXT NOT NULL,
    name TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    note TEXT,
    chat_title TEXT,
    agent TEXT,
    received_ms INTEGER NOT NULL,
    opened INTEGER NOT NULL DEFAULT 0,
    deleted INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (device, id)
) STRICT;
