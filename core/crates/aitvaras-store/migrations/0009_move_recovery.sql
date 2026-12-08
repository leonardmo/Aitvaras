-- Explicitly unpairing a source makes its fully received Moves recoverable.
ALTER TABLE chat_moves ADD COLUMN recovery_requested INTEGER NOT NULL DEFAULT 0;
