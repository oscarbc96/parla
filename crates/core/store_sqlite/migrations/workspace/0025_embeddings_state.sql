-- The semantic index's model and row count, kept beside the table so a
-- batch of vectors need not scan it: the model purge runs only when the
-- model changed, and the cap check reads the count instead of counting.
-- The triggers keep `n` exact for every insert and delete, including the
-- ones the message triggers cascade. A NULL model purges on the next put.
CREATE TABLE embeddings_state (id INTEGER PRIMARY KEY CHECK (id = 1), model TEXT, n INTEGER NOT NULL);
INSERT INTO embeddings_state (id, model, n) SELECT 1, NULL, COUNT(*) FROM embeddings;
CREATE TRIGGER embeddings_count_ai AFTER INSERT ON embeddings BEGIN
  UPDATE embeddings_state SET n = n + 1;
END;
CREATE TRIGGER embeddings_count_ad AFTER DELETE ON embeddings BEGIN
  UPDATE embeddings_state SET n = n - 1;
END;
