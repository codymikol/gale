-- Notices (R-NOT-1): kept forever. `key` names the trigger that raised it.
CREATE TABLE notices (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    level   TEXT NOT NULL CHECK (level IN ('problem', 'ending')),
    subject TEXT NOT NULL,
    text    TEXT NOT NULL,
    at      TEXT NOT NULL,
    key     TEXT NOT NULL
) STRICT;

-- The problems that hold now: each raised a Notice when it began and
-- raises none again until it clears. `scope` is the snapshot that shows it.
CREATE TABLE notice_holds (
    key   TEXT PRIMARY KEY,
    scope TEXT NOT NULL
) STRICT;
CREATE INDEX notice_holds_scope ON notice_holds (scope);
