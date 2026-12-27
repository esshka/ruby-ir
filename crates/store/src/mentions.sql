CREATE TABLE mentions (
    path TEXT NOT NULL REFERENCES files(path) ON DELETE CASCADE,
    ordinal INTEGER NOT NULL, kind TEXT NOT NULL, within TEXT NOT NULL,
    name TEXT NOT NULL, receiver TEXT, via TEXT, line INTEGER NOT NULL,
    PRIMARY KEY(path,ordinal)
) WITHOUT ROWID;
CREATE INDEX mentions_by_name ON mentions(name);
PRAGMA user_version = 3;
