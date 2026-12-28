-- Which repositories agents may read with the user's own login (#686). This
-- device only, never synced.

-- The remote of a project's folder, as it was before an agent ran there or
-- as the user confirmed it; empty: there was none. An agent may change the
-- repository's own settings, never this.
CREATE TABLE project_remotes (
    project BLOB PRIMARY KEY NOT NULL,
    address TEXT NOT NULL
) WITHOUT ROWID, STRICT;

-- Other repositories the user allowed in a chat, as `host/owner/name`.
CREATE TABLE chat_repositories (
    chat       BLOB NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    repository TEXT NOT NULL,
    PRIMARY KEY (chat, repository)
) WITHOUT ROWID, STRICT;
