-- Secrets (R-SEC-1, R-STO-1). One row per entry, gale-wide (scope 'gale')
-- or per Consumer. A Command entry keeps its command here; a Value entry
-- keeps only when its Value was set: the Value itself lives in a 0600 file
-- under <data-dir>/secrets/ and never in SQLite (R-SEC-4).
CREATE TABLE secrets (
    scope        TEXT NOT NULL,
    name         TEXT NOT NULL,
    command      TEXT,
    value_set_at TEXT,
    PRIMARY KEY (scope, name),
    CHECK ((command IS NULL) <> (value_set_at IS NULL))
) STRICT;
