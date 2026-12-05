-- The semantic search index: one vector per message for the embeddings
-- model that made it (little-endian f32s). Only the newest messages are
-- kept (the app's cap); a vector goes with its message, and an edit drops
-- it so the new text is embedded again. Inserts into `messages` fire no
-- trigger here, so arrival costs nothing while the index is off.
CREATE TABLE embeddings (conversation_id TEXT NOT NULL, ts TEXT NOT NULL,
  ts_key INTEGER NOT NULL, model TEXT NOT NULL, dim INTEGER NOT NULL, vector BLOB NOT NULL,
  PRIMARY KEY (conversation_id, ts)) WITHOUT ROWID;
CREATE INDEX embeddings_ts ON embeddings (ts_key);
CREATE TRIGGER embeddings_message_ad AFTER DELETE ON messages BEGIN
  DELETE FROM embeddings WHERE conversation_id = old.conversation_id AND ts = old.ts;
END;
CREATE TRIGGER embeddings_message_au AFTER UPDATE OF plain ON messages
  WHEN old.plain IS NOT new.plain BEGIN
  DELETE FROM embeddings WHERE conversation_id = new.conversation_id AND ts = new.ts;
END;
