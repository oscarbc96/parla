-- The conversation the main window showed last; kept by Parla so a restart
-- reopens it. One row at most.
CREATE TABLE local_last_open (
    id INTEGER PRIMARY KEY CHECK (id = 0),
    conversation_id TEXT NOT NULL
);
