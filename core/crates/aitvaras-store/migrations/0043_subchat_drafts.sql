-- A subchat not started yet has its message, too, one per parent chat
-- (#595; chat.md, "Drafts"). SQLite can't change a CHECK in place, and a
-- rename would check triggers of tables made after the migrations.
CREATE TEMP TABLE kept AS SELECT * FROM drafts;
DROP TABLE drafts;
CREATE TABLE drafts (
    kind        TEXT NOT NULL CHECK (kind IN ('chat', 'project', 'subchat')),
    id          BLOB NOT NULL,
    text        TEXT NOT NULL,
    -- IDs of staged attachments, as a JSON list.
    attachments TEXT NOT NULL DEFAULT '[]',
    updated_ms  INTEGER NOT NULL,
    -- The device, agent and model picked for a chat not started yet, as JSON;
    -- NULL follows the defaults (composer.md, "Local models").
    pick        TEXT,
    PRIMARY KEY (kind, id)
) WITHOUT ROWID;
INSERT INTO drafts (kind, id, text, attachments, updated_ms, pick)
    SELECT kind, id, text, attachments, updated_ms, pick FROM temp.kept;
DROP TABLE temp.kept;
