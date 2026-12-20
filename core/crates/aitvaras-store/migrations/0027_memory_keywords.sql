-- A per-device index over the winning memory text. The Rust tokenizer
-- backfills it in the same migration transaction as this schema change.
CREATE TABLE memory_keywords (
    memory  BLOB NOT NULL,
    keyword BLOB NOT NULL,
    PRIMARY KEY (memory, keyword)
) WITHOUT ROWID;

CREATE INDEX memory_keywords_by_word ON memory_keywords (keyword, memory);
