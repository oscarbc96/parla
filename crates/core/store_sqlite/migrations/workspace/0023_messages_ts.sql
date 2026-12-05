-- A filtered search without text (only dates or has:) lists the newest
-- messages of every conversation. This index serves its order, so the read
-- stops at the limit instead of sorting the whole table.
CREATE INDEX messages_ts ON messages (ts_key, ts);
