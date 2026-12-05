-- MCP settings and bounded logs (#123). Never edit this file once it is on
-- main: append a new numbered migration instead.

-- Settings kinds keep only the newest op per field (ops.rs); this finds an
-- op's siblings without a scan.
CREATE INDEX ops_by_field ON ops (kind, entity, field);

-- Grants made before this migration: keep only the op each register holds.
DELETE FROM ops
WHERE kind = 'grant'
  AND NOT EXISTS (
      SELECT 1 FROM registers r
      WHERE r.kind = ops.kind AND r.entity = ops.entity AND r.field = ops.field
        AND r.wall = ops.wall AND r.counter = ops.counter AND r.device = ops.device
  );

-- Reads aren't effects, so they get no activity entry each (D14). They are
-- counted per chat, turn and tool instead: one row per tool a turn read
-- with, whatever the number of calls. Owned by this device, deleted with
-- the chat's cleanup.
CREATE TABLE read_rollups (
    chat     BLOB NOT NULL,
    turn     TEXT NOT NULL,
    tool     TEXT NOT NULL,
    count    INTEGER NOT NULL,
    first_ms INTEGER NOT NULL,
    last_ms  INTEGER NOT NULL,
    PRIMARY KEY (chat, turn, tool)
) WITHOUT ROWID;
