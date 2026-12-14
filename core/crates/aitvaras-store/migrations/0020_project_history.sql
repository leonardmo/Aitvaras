-- Derived entirely on this device. A head may arrive after its rows.
-- NULL means an older signed head with unknown archive status.
ALTER TABLE mirrors ADD COLUMN archived INTEGER;
ALTER TABLE mirrors ADD COLUMN archive_sig BLOB;

-- A tool may read a chat-only attachment without spelling out its path.
-- Also handle out-of-order mirror deliveries.
CREATE TABLE history_attachments (
    mirror INTEGER NOT NULL, chat BLOB NOT NULL, seq INTEGER NOT NULL,
    PRIMARY KEY (mirror,chat,seq)
) WITHOUT ROWID;

CREATE TABLE history_docs (
    id INTEGER PRIMARY KEY,
    mirror INTEGER NOT NULL,
    chat BLOB NOT NULL,
    seq INTEGER NOT NULL, -- zero is the title
    kind TEXT NOT NULL,
    body TEXT NOT NULL,
    files TEXT NOT NULL,
    UNIQUE (mirror, chat, seq)
);
CREATE VIRTUAL TABLE history_fts USING fts5(
    body, files, content='history_docs', content_rowid='id',
    tokenize='unicode61 remove_diacritics 2'
);
INSERT INTO history_fts(history_fts, rank) VALUES ('secure-delete', 1);
CREATE TRIGGER history_insert AFTER INSERT ON history_docs BEGIN
    INSERT INTO history_fts(rowid,body,files) VALUES (new.id,new.body,new.files);
END;
CREATE TRIGGER history_delete AFTER DELETE ON history_docs BEGIN
    INSERT INTO history_fts(history_fts,rowid,body,files) VALUES ('delete',old.id,old.body,old.files);
END;

-- Coalesce mutations in a writer batch. Deleting a chat, a Move and
-- pruning mirrors take the same path as an ordinary row replacement.
CREATE TABLE history_dirty (
    mirror INTEGER NOT NULL, chat BLOB NOT NULL, seq INTEGER NOT NULL,
    PRIMARY KEY (mirror,chat,seq)
) WITHOUT ROWID;
CREATE TRIGGER history_chats_insert AFTER INSERT ON chats BEGIN
    INSERT INTO history_dirty VALUES (0,new.id,0) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER history_chats_update AFTER UPDATE OF title ON chats BEGIN
    INSERT INTO history_dirty VALUES (0,new.id,0) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER history_chats_delete AFTER DELETE ON chats BEGIN
    INSERT INTO history_dirty VALUES (0,old.id,0) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER history_transcript_insert AFTER INSERT ON transcript BEGIN
    INSERT INTO history_dirty VALUES (0,new.chat,new.seq) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER history_transcript_update AFTER UPDATE OF row ON transcript BEGIN
    INSERT INTO history_dirty VALUES (0,new.chat,new.seq) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER history_transcript_delete AFTER DELETE ON transcript BEGIN
    INSERT INTO history_dirty VALUES (0,old.chat,old.seq) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER history_mirrors_insert AFTER INSERT ON mirrors BEGIN
    INSERT INTO history_dirty VALUES (1,new.id,0) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER history_mirrors_update AFTER UPDATE OF title ON mirrors BEGIN
    INSERT INTO history_dirty VALUES (1,new.id,0) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER history_mirrors_delete AFTER DELETE ON mirrors BEGIN
    INSERT INTO history_dirty VALUES (1,old.id,0) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER history_mirror_rows_insert AFTER INSERT ON mirror_rows BEGIN
    INSERT INTO history_dirty VALUES (1,new.chat,new.seq) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER history_mirror_rows_update AFTER UPDATE OF row ON mirror_rows BEGIN
    INSERT INTO history_dirty VALUES (1,new.chat,new.seq) ON CONFLICT DO NOTHING;
END;
CREATE TRIGGER history_mirror_rows_delete AFTER DELETE ON mirror_rows BEGIN
    INSERT INTO history_dirty VALUES (1,old.chat,old.seq) ON CONFLICT DO NOTHING;
END;
