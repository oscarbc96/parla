-- When the provider's drafts were last read and merged (local clock, Unix
-- seconds); kept by Parla so a restart can tell a draft the provider dropped
-- from one it never had. One row at most.
CREATE TABLE local_drafts_synced (
    id INTEGER PRIMARY KEY CHECK (id = 0),
    synced_at INTEGER NOT NULL
);
