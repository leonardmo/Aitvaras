-- Model servers the user already runs, such as Ollama (#508). This device
-- only, never synced: `localhost` and a home network are its own.
-- `confirmed` is set only by the user: what kind of server it was and in
-- which network (by a network card or tunnel, not only its address) when
-- they said that it runs on their own machine and passes nothing on.
CREATE TABLE model_servers (
    id         BLOB PRIMARY KEY,
    name       TEXT NOT NULL,
    address    TEXT NOT NULL UNIQUE,
    confirmed  TEXT,
    created_ms INTEGER NOT NULL
) WITHOUT ROWID;
