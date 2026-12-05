-- Unread mentions in a conversation's threads, kept apart from its own
-- mentions, so the cached sidebar paints the same badge as the provider.
ALTER TABLE conversations ADD COLUMN thread_mentions INTEGER NOT NULL DEFAULT 0;
