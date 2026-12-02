-- Schema v1 of the rewrite (D10). Never edit this file once it is on main:
-- append a new numbered migration instead (`make rules` checks it).
--
-- IDs are 16-byte UUID blobs everywhere. Timestamps of the replicated log
-- are hybrid-logical-clock triples (wall ms, counter, device blob).

-- Per-device values: the device ID and the newest HLC timestamp.
CREATE TABLE meta (
    key   TEXT PRIMARY KEY,
    value BLOB NOT NULL
) WITHOUT ROWID;

-- Replicated data (D8): every change is an immutable operation. Applying the
-- same operations in any order gives the same registers.
CREATE TABLE ops (
    id      BLOB PRIMARY KEY,
    wall    INTEGER NOT NULL,
    counter INTEGER NOT NULL,
    device  BLOB NOT NULL,
    kind    TEXT NOT NULL,
    entity  BLOB NOT NULL,
    field   TEXT NOT NULL,
    value   TEXT NOT NULL
) WITHOUT ROWID;

-- The current value of every field: the op with the greatest timestamp wins
-- (per-field last-writer-wins). Deletion is the field `deleted` set to true.
CREATE TABLE registers (
    kind    TEXT NOT NULL,
    entity  BLOB NOT NULL,
    field   TEXT NOT NULL,
    value   TEXT NOT NULL,
    wall    INTEGER NOT NULL,
    counter INTEGER NOT NULL,
    device  BLOB NOT NULL,
    PRIMARY KEY (kind, entity, field)
) WITHOUT ROWID;

-- Approval cards (owned by this device). `seq` keeps the order they were
-- created in; `state` mirrors the tag of `state_json` for queries.
CREATE TABLE approvals (
    seq             INTEGER PRIMARY KEY,
    id              BLOB NOT NULL UNIQUE,
    invocation      BLOB NOT NULL UNIQUE,
    project         BLOB,
    tool            TEXT NOT NULL,
    tool_title      TEXT NOT NULL,
    definition_hash TEXT NOT NULL,
    risk            TEXT NOT NULL,
    summary         TEXT NOT NULL,
    detail          TEXT NOT NULL,
    provenance      TEXT NOT NULL,
    created_ms      INTEGER NOT NULL,
    state           TEXT NOT NULL,
    state_json      TEXT NOT NULL
);
CREATE INDEX approvals_pending ON approvals (state) WHERE state = 'pending';

-- The activity log (D14), owned by this device. Append-only: the triggers
-- below refuse every update and delete. One entry per invocation.
-- `seq` is the rowid: with no deletes it runs 1, 2, 3, … without gaps.
CREATE TABLE activity (
    seq        INTEGER PRIMARY KEY,
    id         BLOB NOT NULL UNIQUE,
    invocation BLOB NOT NULL UNIQUE,
    project    BLOB,
    tool       TEXT NOT NULL,
    risk       TEXT NOT NULL,
    summary    TEXT NOT NULL,
    detail     TEXT,
    outcome    TEXT NOT NULL,
    provenance TEXT NOT NULL,
    created_ms INTEGER NOT NULL
);

CREATE TRIGGER activity_no_update BEFORE UPDATE ON activity
BEGIN
    SELECT RAISE(ABORT, 'the activity log is append-only');
END;

CREATE TRIGGER activity_no_delete BEFORE DELETE ON activity
BEGIN
    SELECT RAISE(ABORT, 'the activity log is append-only');
END;

-- Full-text search over the activity log; case- and diacritic-insensitive.
CREATE VIRTUAL TABLE activity_fts USING fts5 (
    summary, detail, tool,
    content = 'activity', content_rowid = 'seq',
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TRIGGER activity_fts_insert AFTER INSERT ON activity
BEGIN
    INSERT INTO activity_fts (rowid, summary, detail, tool)
    VALUES (new.seq, new.summary, coalesce(new.detail, ''), new.tool);
END;
