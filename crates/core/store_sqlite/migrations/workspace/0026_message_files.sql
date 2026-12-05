-- Which messages hold which file, so a `file_deleted` event finds its
-- messages by primary key instead of scanning every message with files.
-- The triggers keep it exact for every insert, update and delete on
-- `messages` (retention prune and conversation delete included); the files
-- blob is plain JSON, so SQL reads the ids. The backfill walks only the
-- rows the partial `messages_files` index lists (messages with files), one
-- pass inside this migration.
CREATE TABLE message_files (file_id TEXT NOT NULL, conversation_id TEXT NOT NULL,
  ts TEXT NOT NULL, PRIMARY KEY (file_id, conversation_id, ts)) WITHOUT ROWID;
INSERT OR IGNORE INTO message_files (file_id, conversation_id, ts)
  SELECT json_extract(j.value, '$.id'), m.conversation_id, m.ts
  FROM messages m, json_each(CAST(m.files AS TEXT)) j
  WHERE m.files IS NOT NULL AND json_extract(j.value, '$.id') IS NOT NULL;
CREATE TRIGGER message_files_ai AFTER INSERT ON messages WHEN new.files IS NOT NULL BEGIN
  INSERT OR IGNORE INTO message_files (file_id, conversation_id, ts)
    SELECT json_extract(j.value, '$.id'), new.conversation_id, new.ts
    FROM json_each(CAST(new.files AS TEXT)) j WHERE json_extract(j.value, '$.id') IS NOT NULL;
END;
CREATE TRIGGER message_files_au AFTER UPDATE OF files ON messages
  WHEN old.files IS NOT new.files BEGIN
  DELETE FROM message_files WHERE conversation_id = old.conversation_id AND ts = old.ts
    AND file_id IN (SELECT json_extract(j.value, '$.id') FROM json_each(CAST(old.files AS TEXT)) j);
  INSERT OR IGNORE INTO message_files (file_id, conversation_id, ts)
    SELECT json_extract(j.value, '$.id'), new.conversation_id, new.ts
    FROM json_each(CAST(new.files AS TEXT)) j WHERE new.files IS NOT NULL
    AND json_extract(j.value, '$.id') IS NOT NULL;
END;
CREATE TRIGGER message_files_ad AFTER DELETE ON messages WHEN old.files IS NOT NULL BEGIN
  DELETE FROM message_files WHERE conversation_id = old.conversation_id AND ts = old.ts
    AND file_id IN (SELECT json_extract(j.value, '$.id') FROM json_each(CAST(old.files AS TEXT)) j);
END;
