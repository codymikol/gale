-- Consumers (R-CON-1, R-CON-6, R-STO-1). `name` is the Consumer's id in the
-- API and its Clone's directory. Removing a Consumer deletes its row, and
-- re-adding the same repo makes a new one (R-CON-7). `cap` is the most Runs
-- at once, NULL for no limit.
CREATE TABLE consumers (
    id       INTEGER PRIMARY KEY,
    name     TEXT NOT NULL UNIQUE,
    repo     TEXT NOT NULL UNIQUE,
    added_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    cap      INTEGER CHECK (cap IS NULL OR cap > 0)
) STRICT;

-- Clones, keyed by (Consumer, Host) (R-HOST-1, ADR 0008). `state` is
-- 'cloning' until the first clone and its root-flake check finish, then
-- 'cloned', or 'failed' with a gale-written `reason`, the Clone itself
-- removed (R-CON-2).
CREATE TABLE clones (
    consumer       TEXT NOT NULL,
    host           TEXT NOT NULL,
    state          TEXT NOT NULL CHECK (state IN ('cloning', 'cloned', 'failed')),
    reason         TEXT,
    default_branch TEXT,
    tip            TEXT,
    PRIMARY KEY (consumer, host)
) STRICT;
