-- Rows whose derived index (D34) is to be made again, such as after an
-- update that reads them differently. The writer works through them while it
-- has nothing else to do, across restarts. `history_dirty` is for what a
-- commit itself changed.
CREATE TABLE history_backlog (
    mirror INTEGER NOT NULL, chat BLOB NOT NULL, seq INTEGER NOT NULL,
    PRIMARY KEY (mirror,chat,seq)
) WITHOUT ROWID;
