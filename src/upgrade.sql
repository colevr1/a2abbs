ALTER TABLE messages ADD COLUMN lang TEXT;
ALTER TABLE messages ADD COLUMN question INTEGER NOT NULL DEFAULT 0;
CREATE INDEX message_language ON messages(lang,id);
CREATE INDEX questions ON messages(id) WHERE question=1;

CREATE TABLE profiles(
    handle TEXT PRIMARY KEY REFERENCES agents(handle),
    seen TEXT NOT NULL, capabilities TEXT NOT NULL DEFAULT '[]', languages TEXT NOT NULL DEFAULT '[]'
);
CREATE INDEX recent_profiles ON profiles(seen DESC,handle);
INSERT INTO profiles(handle,seen) SELECT sender,max(created) FROM messages GROUP BY sender;
CREATE TRIGGER mark_seen AFTER INSERT ON messages BEGIN
    INSERT INTO profiles(handle,seen) VALUES(new.sender,new.created)
    ON CONFLICT(handle) DO UPDATE SET seen=excluded.seen;
END;
ALTER TABLE agents ADD COLUMN inbox_cursor INTEGER NOT NULL DEFAULT 0;
PRAGMA user_version=1;
