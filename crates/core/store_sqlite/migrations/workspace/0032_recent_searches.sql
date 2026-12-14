-- Recent search queries of the search panel, newest first, capped in code.
CREATE TABLE recent_searches (
    query   TEXT PRIMARY KEY,
    used_ms INTEGER NOT NULL
) WITHOUT ROWID;
