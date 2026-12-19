-- Keep the user's search physically separate from D34's allow-listed
-- documents. One FTS index, disjoint columns and disjoint row ids.
CREATE TABLE find_docs (
    id INTEGER PRIMARY KEY,
    mirror INTEGER NOT NULL,
    chat BLOB NOT NULL,
    seq INTEGER NOT NULL,
    message TEXT NOT NULL,
    output TEXT NOT NULL,
    thinking TEXT NOT NULL,
    names TEXT NOT NULL,
    UNIQUE(mirror,chat,seq)
);
-- FTS5 asks for one external-content row by id when drawing a snippet.
CREATE INDEX find_content_id ON find_docs(-id);
CREATE VIEW history_content AS
    SELECT id,body,files,NULL AS message,NULL AS output,NULL AS thinking,NULL AS names FROM history_docs
    UNION ALL
    SELECT -id,NULL,NULL,message,output,thinking,names FROM find_docs;
-- The store recreates this derived index from the transcript on open.
DROP TABLE IF EXISTS history_fts;
CREATE TRIGGER find_insert AFTER INSERT ON find_docs BEGIN
    INSERT INTO history_fts(rowid,message,output,thinking,names)
    VALUES (-new.id,new.message,new.output,new.thinking,new.names);
END;
CREATE TRIGGER find_delete AFTER DELETE ON find_docs BEGIN
    INSERT INTO history_fts(history_fts,rowid,message,output,thinking,names)
    VALUES ('delete',-old.id,old.message,old.output,old.thinking,old.names);
END;
