-- A removed account's models are nobody's any more, and a failed read says why.
DELETE FROM agent_models
WHERE agent IN (SELECT id FROM agent_accounts WHERE state = 'removed');
-- Empty: the last read worked. An account that never listed any has a row
-- with an empty list and the reason.
ALTER TABLE agent_models ADD COLUMN problem TEXT NOT NULL DEFAULT '';
