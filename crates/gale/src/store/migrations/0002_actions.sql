-- Actions (R-AUTH-4, R-STO-1): every control and change, with its Actor.
-- `consumer` is NULL for gale-wide Actions; `issue` is NULL for Actions on a
-- Consumer as a whole. `detail` is a sentence for the timeline; it must never
-- hold a Secret value (NF-4).
CREATE TABLE actions (
    id       INTEGER PRIMARY KEY,
    at       TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    actor    TEXT    NOT NULL CHECK (actor IN ('operator', 'gale')),
    consumer TEXT,
    issue    INTEGER,
    run      TEXT,
    what     TEXT    NOT NULL,
    detail   TEXT    NOT NULL
) STRICT;

CREATE INDEX actions_by_issue ON actions (consumer, issue, id);
