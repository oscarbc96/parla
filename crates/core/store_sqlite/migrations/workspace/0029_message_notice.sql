-- A provider notice ("X started a call") renders without an author header.
-- Rows stored before this column read as ordinary messages.
ALTER TABLE messages ADD COLUMN notice INTEGER NOT NULL DEFAULT 0;
