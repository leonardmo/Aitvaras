-- Keep stable sequence IDs for links and a dense index for window positions.
CREATE TABLE activity_positions (
    position INTEGER PRIMARY KEY,
    seq INTEGER NOT NULL UNIQUE REFERENCES activity(seq) ON DELETE CASCADE
);

INSERT INTO activity_positions (position, seq)
SELECT row_number() OVER (ORDER BY seq), seq FROM activity;

CREATE TRIGGER activity_position_insert AFTER INSERT ON activity
BEGIN
    INSERT INTO activity_positions (seq) VALUES (new.seq);
END;

-- Prevent REPLACE from implicitly deleting an audit entry, even on a
-- connection that does not enable recursive triggers.
CREATE TRIGGER activity_no_replace BEFORE INSERT ON activity
WHEN EXISTS (
    SELECT 1 FROM activity
    WHERE seq = new.seq OR id = new.id OR invocation = new.invocation
)
BEGIN
    SELECT RAISE(ABORT, 'the activity log is append-only');
END;

CREATE TABLE activity_retention_gate (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    cutoff_ms INTEGER NOT NULL,
    marker_seq INTEGER NOT NULL REFERENCES activity(seq)
);

DROP TRIGGER activity_no_delete;
CREATE TRIGGER activity_no_delete BEFORE DELETE ON activity
WHEN NOT EXISTS (
    SELECT 1 FROM activity_retention_gate
    WHERE singleton = 1 AND old.created_ms < cutoff_ms AND old.seq < marker_seq
)
BEGIN
    SELECT RAISE(ABORT, 'the activity log is append-only');
END;

CREATE TRIGGER activity_fts_delete AFTER DELETE ON activity
BEGIN
    INSERT INTO activity_fts (activity_fts, rowid, summary, detail, tool)
    VALUES ('delete', old.seq, old.summary, coalesce(old.detail, ''), old.tool);
END;

CREATE TABLE activity_retention (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    generation INTEGER NOT NULL
);
INSERT INTO activity_retention VALUES (1, 0);

CREATE INDEX activity_by_created ON activity(created_ms);
