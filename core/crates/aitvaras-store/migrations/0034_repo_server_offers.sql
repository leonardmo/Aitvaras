-- Project folders whose own list of MCP servers (`.mcp.json`) the user was
-- offered on this device. The offer comes once; Settings and the agent can
-- still add a server later.
CREATE TABLE repo_server_offers (folder TEXT NOT NULL PRIMARY KEY);
