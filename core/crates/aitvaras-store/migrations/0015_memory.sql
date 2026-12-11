-- Memories (D20) are operations like all replicated data. This finds their
-- history without reading the whole log.
CREATE INDEX ops_by_kind ON ops (kind, field);
