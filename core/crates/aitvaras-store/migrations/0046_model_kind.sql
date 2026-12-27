-- The kind of model a chat follows (#637): the name its CLI gives the newest
-- model of a kind ("opus"), as it was when the chat's model was chosen.
-- Empty: the chat has one version, or the CLI's own default.
ALTER TABLE chats ADD COLUMN model_kind TEXT NOT NULL DEFAULT '';
