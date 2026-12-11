-- The settings registry (#232, D16). Never edit this file once it is on
-- main: append a new numbered migration instead.
--
-- All-devices and project settings are replicated op-log registers
-- (src/settings.rs). This table holds this device's own settings, which
-- never leave it: one JSON value per setting id. A missing row means the
-- default; a value this version doesn't accept is kept and ignored.
CREATE TABLE device_settings (
    id    TEXT PRIMARY KEY,
    value TEXT NOT NULL
) WITHOUT ROWID;

-- What the user last chose in a project for new chats (agent, model,
-- effort), per device like project_modes, which keeps the mode.
CREATE TABLE project_choices (
    project BLOB NOT NULL,
    setting TEXT NOT NULL,
    value   TEXT NOT NULL,
    PRIMARY KEY (project, setting)
) WITHOUT ROWID;
