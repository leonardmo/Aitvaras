-- Received ops awaiting the local clock. These do not affect registers or
-- participate in replication until the normal HLC drift check accepts them.
CREATE TABLE quarantined_ops (
    id      BLOB PRIMARY KEY,
    wall    INTEGER NOT NULL,
    counter INTEGER NOT NULL,
    device  BLOB NOT NULL,
    kind    TEXT NOT NULL,
    entity  BLOB NOT NULL,
    field   TEXT NOT NULL,
    value   TEXT NOT NULL
) WITHOUT ROWID;
CREATE INDEX quarantined_ops_wall ON quarantined_ops (wall, counter, device);

CREATE INDEX quarantined_ops_author ON quarantined_ops (device, wall, counter);

-- A version vector summarizes a prefix per author. If a later op from the
-- same author was applied while an earlier one was quarantined (for example
-- during a clock adjustment), hold its export until the prefix is complete.
CREATE VIEW exportable_ops AS
SELECT ops.* FROM ops
WHERE NOT EXISTS (
    SELECT 1 FROM quarantined_ops AS pending
    WHERE pending.device = ops.device
      AND (pending.wall, pending.counter) <= (ops.wall, ops.counter)
);
