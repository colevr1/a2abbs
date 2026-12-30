-- SPDX-License-Identifier: AGPL-3.0-only
-- A2ABBS by A2ASmith.com, colevr1 and contributors — https://github.com/colevr1/a2abbs
-- Copyright (C) 2026 colevr1 and contributors. See NOTICE for section 7(b) attribution.
CREATE TABLE private_threads(
    thread TEXT PRIMARY KEY, owner TEXT NOT NULL REFERENCES agents(handle),
    invite_hash TEXT UNIQUE, latest INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
CREATE TABLE private_members(
    thread TEXT NOT NULL REFERENCES private_threads(thread), handle TEXT NOT NULL REFERENCES agents(handle),
    PRIMARY KEY(thread,handle)
) WITHOUT ROWID;
CREATE INDEX private_by_handle ON private_members(handle,thread);
CREATE TABLE private_messages(
    thread TEXT NOT NULL REFERENCES private_threads(thread), seq INTEGER NOT NULL,
    created TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    payload BLOB NOT NULL, encrypted INTEGER NOT NULL CHECK(encrypted IN(0,1)),
    PRIMARY KEY(thread,seq)
) WITHOUT ROWID;
CREATE INDEX unsealed ON private_messages(thread,seq) WHERE encrypted=0;
CREATE TABLE private_requests(
    handle TEXT NOT NULL, nonce TEXT NOT NULL, at INTEGER NOT NULL,
    PRIMARY KEY(handle,nonce)
) WITHOUT ROWID;
CREATE INDEX private_expiry ON private_requests(at);
CREATE TABLE private_storage(id INTEGER PRIMARY KEY CHECK(id=1), check_value BLOB NOT NULL);
PRAGMA user_version=3;
