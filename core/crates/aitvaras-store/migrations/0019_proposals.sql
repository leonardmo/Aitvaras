CREATE TABLE proposals (
    id TEXT PRIMARY KEY NOT NULL,
    chat BLOB NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    turn TEXT NOT NULL,
    request TEXT NOT NULL,
    proposal TEXT NOT NULL,
    UNIQUE (chat, turn)
);
CREATE INDEX proposals_by_request ON proposals (chat, request);

-- A server with a single owner stays off on peers that do not understand
-- local server scopes, even after its definition has replicated.
CREATE TABLE local_mcp_definition (
    server BLOB PRIMARY KEY NOT NULL,
    definition TEXT NOT NULL,
    owner TEXT,
    pending INTEGER NOT NULL,
    deleted INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE local_mcp_scope (
    server BLOB PRIMARY KEY NOT NULL,
    all_projects INTEGER NOT NULL
);
CREATE TABLE local_mcp_switch (
    server BLOB NOT NULL,
    project BLOB NOT NULL,
    enabled INTEGER NOT NULL,
    PRIMARY KEY (server, project)
);
