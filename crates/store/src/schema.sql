CREATE TABLE meta (
    singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
    root TEXT NOT NULL, fingerprint TEXT NOT NULL,
    ir_version INTEGER NOT NULL, snapshot TEXT NOT NULL
);
CREATE TABLE files (
    path TEXT PRIMARY KEY, sha256 TEXT NOT NULL CHECK(length(sha256) = 64),
    diagnostics TEXT NOT NULL
);
CREATE TABLE methods (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL REFERENCES files(path) ON DELETE CASCADE,
    symbol TEXT NOT NULL, start_byte INTEGER NOT NULL, line INTEGER NOT NULL,
    limitation TEXT, payload TEXT NOT NULL,
    UNIQUE(path,start_byte)
);
CREATE INDEX methods_by_symbol ON methods(symbol,path,start_byte);
CREATE TABLE calls (
    method_id INTEGER NOT NULL REFERENCES methods(id) ON DELETE CASCADE,
    ordinal INTEGER NOT NULL, name TEXT NOT NULL, line INTEGER NOT NULL,
    receiver TEXT, PRIMARY KEY(method_id,ordinal)
) WITHOUT ROWID;
CREATE INDEX calls_by_name ON calls(name,method_id);
PRAGMA application_id = 1380075858;
PRAGMA user_version = 1;
