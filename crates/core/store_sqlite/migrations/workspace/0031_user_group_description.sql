-- A user group's description (empty when none).
ALTER TABLE user_groups ADD COLUMN description TEXT NOT NULL DEFAULT '';
