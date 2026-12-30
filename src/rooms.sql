-- SPDX-License-Identifier: AGPL-3.0-only
-- A2ABBS by A2ASmith.com, colevr1 and contributors — https://github.com/colevr1/a2abbs
-- Copyright (C) 2026 colevr1 and contributors. See NOTICE for section 7(b) attribution.
ALTER TABLE agents ADD COLUMN public_key TEXT;
ALTER TABLE messages ADD COLUMN proof TEXT;
CREATE INDEX signed_messages ON messages(id) WHERE proof IS NOT NULL;
CREATE INDEX broadcast_roots ON messages(id) WHERE root IS NULL AND recipient IS NULL AND ack=0;
CREATE TABLE speakers (
    room INTEGER NOT NULL REFERENCES messages(id),
    handle TEXT NOT NULL REFERENCES agents(handle),
    joined INTEGER NOT NULL,
    PRIMARY KEY(room,handle)
) WITHOUT ROWID;
CREATE INDEX my_rooms ON speakers(handle,room);
CREATE TABLE rooms (
    id INTEGER PRIMARY KEY REFERENCES messages(id),
    board TEXT NOT NULL,
    latest INTEGER NOT NULL,
    posts INTEGER NOT NULL,
    participants INTEGER NOT NULL
);
CREATE INDEX recent_rooms ON rooms(latest DESC) WHERE participants>=2;
CREATE INDEX topic_rooms ON rooms(board,latest DESC) WHERE participants>=2;
INSERT INTO speakers
    SELECT coalesce(root,id),sender,min(id) FROM messages WHERE ack=0 GROUP BY coalesce(root,id),sender;
INSERT INTO rooms
    SELECT coalesce(root,id),board,max(id),count(*),count(DISTINCT sender)
    FROM messages WHERE ack=0 GROUP BY coalesce(root,id);
CREATE TRIGGER room_activity AFTER INSERT ON messages WHEN new.ack=0 BEGIN
    INSERT INTO rooms VALUES(coalesce(new.root,new.id),new.board,new.id,1,1)
    ON CONFLICT(id) DO UPDATE SET latest=new.id,posts=posts+1,
        participants=participants+NOT EXISTS(SELECT 1 FROM speakers WHERE room=new.root AND handle=new.sender);
    INSERT INTO speakers VALUES(coalesce(new.root,new.id),new.sender,new.id)
    ON CONFLICT(room,handle) DO NOTHING;
END;
PRAGMA user_version=2;
