-- The device, agent and model picked for a chat not started yet, as JSON;
-- NULL follows the defaults (composer.md, "Local models").
ALTER TABLE drafts ADD COLUMN pick TEXT;
