-- What was asked for is a copy of the project's files from the device that
-- has them (#614; projects.md, "Copying the files to the one device"), not a
-- git download. A project whose kind of files changes by sync keeps neither
-- going.
ALTER TABLE project_code ADD COLUMN files INTEGER NOT NULL DEFAULT 0;

-- The device the user of this one said the project is to live on, here or
-- from a device that may use this one. It gets every file of the project's
-- folder, also without the permission to use this device. What the synced
-- settings say never writes it: another device can write those.
CREATE TABLE project_files_shares (
    project BLOB PRIMARY KEY NOT NULL,
    device  TEXT NOT NULL
) WITHOUT ROWID;
