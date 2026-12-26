-- min_binary: 1
-- Action records (PAR-304). `head` allocates `seq` inside the write
-- transaction, so `seq` order is commit order; `floor` is the highest `seq`
-- trimmed and `floor_id` the id of that record. No foreign keys: deleting a
-- workspace keeps its records.

CREATE TABLE action_state (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    head INTEGER NOT NULL,
    floor INTEGER NOT NULL,
    floor_id TEXT
);
INSERT INTO action_state (id, head, floor) VALUES (1, 0, 0);

CREATE TABLE actions (
    seq INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
    time INTEGER NOT NULL,
    workspace TEXT,
    action TEXT NOT NULL,
    actor_kind TEXT NOT NULL,
    actor_id TEXT,
    target_kind TEXT NOT NULL,
    target_id TEXT NOT NULL,
    source_ip TEXT,
    device_id TEXT,
    outcome TEXT NOT NULL,
    ids_json TEXT NOT NULL,
    counts_json TEXT NOT NULL
);
CREATE INDEX actions_time ON actions (time);
