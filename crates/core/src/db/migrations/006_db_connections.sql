CREATE TABLE db_connections (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    via TEXT NOT NULL CHECK (via IN ('ssh', 'direct')),
    host_id TEXT REFERENCES hosts (id) ON DELETE CASCADE,
    endpoint TEXT NOT NULL DEFAULT '',
    username TEXT NOT NULL DEFAULT '',
    password_enc BLOB,
    color TEXT,
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    updated_at INTEGER NOT NULL DEFAULT (unixepoch())
);
