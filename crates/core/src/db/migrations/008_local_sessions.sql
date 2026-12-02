CREATE TABLE local_sessions (
    id TEXT PRIMARY KEY,
    folder TEXT NOT NULL,
    name TEXT NOT NULL,
    command TEXT NOT NULL,
    sort INTEGER NOT NULL DEFAULT 0
);
