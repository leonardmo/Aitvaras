-- What was asked for is a copy of the project's files from the device that
-- has them (#614; projects.md, "Copying the files to the one device"), not a
-- git download. A project whose kind of files changes by sync keeps neither
-- going.
ALTER TABLE project_code ADD COLUMN files INTEGER NOT NULL DEFAULT 0;
