CREATE TABLE constants (
    path TEXT NOT NULL REFERENCES files(path) ON DELETE CASCADE,
    name TEXT NOT NULL, PRIMARY KEY(path,name)
) WITHOUT ROWID;
PRAGMA user_version = 2;
