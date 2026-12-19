-- Shared with another organisation (conversations) and from another
-- organisation (members, with its name when known). Forward-only; existing
-- rows read as not external.
ALTER TABLE conversations ADD COLUMN external INTEGER NOT NULL DEFAULT 0;
ALTER TABLE members ADD COLUMN external INTEGER NOT NULL DEFAULT 0;
ALTER TABLE members ADD COLUMN org TEXT;
