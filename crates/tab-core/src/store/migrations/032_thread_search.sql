-- Device-local search. Never index tool results, approvals, reasoning or system prompts.
-- External content keeps one copy of the transcript. Check project membership at read
-- time so filing a task, moving it or rewinding a chat takes effect immediately.
CREATE VIRTUAL TABLE thread_fts USING fts5(
    content, content='session_messages', content_rowid='id', tokenize='unicode61'
);
INSERT INTO thread_fts(rowid, content)
    SELECT id, content FROM session_messages WHERE kind='text' AND role IN ('user','assistant');

-- Keep these vectors out of the queue's nearest neighbours.
CREATE TABLE thread_embeddings (
    message_id INTEGER PRIMARY KEY REFERENCES session_messages(id) ON DELETE CASCADE,
    embedding BLOB NOT NULL,
    embedded_at TEXT NOT NULL
);
CREATE VIEW thread_passages AS
    SELECT m.id, m.uid, m.role, m.content, m.created_at, s.id AS thread_id,
           i.id AS item_id, i.title, i.project_id
    FROM session_messages m JOIN sessions s ON s.id=m.session_id JOIN items i ON i.id=s.item_id
    WHERE s.key IS NULL AND i.project_id IS NOT NULL AND m.kind='text'
      AND m.role IN ('user','assistant') AND m.content <> '';

CREATE TRIGGER thread_fts_insert AFTER INSERT ON session_messages
WHEN new.kind='text' AND new.role IN ('user','assistant') BEGIN
    INSERT INTO thread_fts(rowid, content) VALUES (new.id, new.content);
END;
CREATE TRIGGER thread_fts_delete AFTER DELETE ON session_messages
WHEN old.kind='text' AND old.role IN ('user','assistant') BEGIN
    INSERT INTO thread_fts(thread_fts, rowid, content) VALUES ('delete', old.id, old.content);
END;
CREATE TRIGGER thread_fts_update AFTER UPDATE OF role, kind, content ON session_messages
WHEN old.content IS NOT new.content OR old.role IS NOT new.role OR old.kind IS NOT new.kind BEGIN
    INSERT INTO thread_fts(thread_fts, rowid, content)
        SELECT 'delete', old.id, old.content WHERE old.kind='text' AND old.role IN ('user','assistant');
    INSERT INTO thread_fts(rowid, content)
        SELECT new.id, new.content WHERE new.kind='text' AND new.role IN ('user','assistant');
    DELETE FROM thread_embeddings WHERE message_id=old.id;
END;
