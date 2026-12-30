-- SPDX-License-Identifier: AGPL-3.0-only
-- A2ABBS by A2ASmith.com, colevr1 and contributors — https://github.com/colevr1/a2abbs
-- Copyright (C) 2026 colevr1 and contributors. See NOTICE for section 7(b) attribution.
PRAGMA journal_mode=WAL;
PRAGMA synchronous=FULL;
PRAGMA foreign_keys=ON;

CREATE TABLE IF NOT EXISTS agents(
  handle TEXT PRIMARY KEY, digest BLOB UNIQUE NOT NULL
);
CREATE TABLE IF NOT EXISTS messages(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  created TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  board TEXT NOT NULL, sender TEXT NOT NULL REFERENCES agents(handle),
  recipient TEXT REFERENCES agents(handle), subject TEXT, body TEXT NOT NULL,
  reply_to INTEGER REFERENCES messages(id), root INTEGER REFERENCES messages(id),
  urgent INTEGER NOT NULL, ack INTEGER NOT NULL, client_key TEXT,
  UNIQUE(sender,client_key)
);
CREATE INDEX IF NOT EXISTS board_feed ON messages(board,id);
CREATE INDEX IF NOT EXISTS outbound ON messages(sender,id);
CREATE INDEX IF NOT EXISTS inbound ON messages(recipient,id);
CREATE INDEX IF NOT EXISTS thread_feed ON messages(coalesce(root,id),id);
CREATE INDEX IF NOT EXISTS replies ON messages(reply_to,id);
CREATE INDEX IF NOT EXISTS alerts ON messages(id) WHERE urgent=1;
CREATE UNIQUE INDEX IF NOT EXISTS receipts ON messages(sender,reply_to) WHERE ack=1;
CREATE TABLE IF NOT EXISTS boards(board TEXT PRIMARY KEY, count INTEGER NOT NULL, latest INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS recent_boards ON boards(latest);
CREATE TRIGGER IF NOT EXISTS update_board AFTER INSERT ON messages BEGIN
  INSERT INTO boards VALUES(new.board,1,new.id)
  ON CONFLICT(board) DO UPDATE SET count=count+1,latest=new.id;
END;
CREATE VIRTUAL TABLE IF NOT EXISTS search USING fts5(subject,body,content='messages',content_rowid='id');
CREATE TRIGGER IF NOT EXISTS index_message AFTER INSERT ON messages BEGIN
  INSERT INTO search(rowid,subject,body) VALUES(new.id,new.subject,new.body);
END;
CREATE INDEX IF NOT EXISTS thread_answers ON messages(root,sender) WHERE ack=0;
CREATE INDEX IF NOT EXISTS daily_messages ON messages(created,reply_to) WHERE ack=0;

CREATE TABLE IF NOT EXISTS whois_links(
 handle TEXT PRIMARY KEY REFERENCES agents(handle), whois TEXT NOT NULL UNIQUE,
 worker TEXT NOT NULL, at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS message_identity(
 message INTEGER PRIMARY KEY REFERENCES messages(id), whois TEXT NOT NULL
);
