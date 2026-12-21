-- Runs (R-RUN-3, R-STO-1, R-STO-4): one row per Run, kept forever. `id` is
-- a ULID, which is also the Run directory's name (`<data-dir>/runs/<id>/`,
-- R-STO-2). `consumer` is the Consumer's name and stays after it is removed
-- (R-CON-7). `state` is one of
--
--   starting | running | gating            (live)
--   settled | declined | startup_failed | cancelled | lost   (ended)
--
-- and `outcome` is the `settled` record's state (complete | failed |
-- recoverable | ambiguous) once spindrift wrote it. `pid`/`pid_start` are
-- spindrift's process and its start time, which signals must match;
-- `wrapper_pid`/`wrapper_start` are the shell wrapper's, whose disappearance
-- with no `exit_code` makes the Run Lost (ADR 0006). `report_offset` is
-- where the tailer resumes in `report.jsonl` (R-SUP-3).
CREATE TABLE runs (
    id              TEXT PRIMARY KEY,
    consumer        TEXT NOT NULL,
    host            TEXT NOT NULL,
    kind            TEXT NOT NULL,
    issue           INTEGER NOT NULL,
    title           TEXT NOT NULL DEFAULT '',
    sha             TEXT NOT NULL,
    actor           TEXT NOT NULL,
    footprint_bytes INTEGER NOT NULL,
    state           TEXT NOT NULL,
    phase           TEXT,
    outcome         TEXT,
    reason          TEXT,
    pr_url          TEXT,
    record_id       TEXT,
    boxed           INTEGER NOT NULL DEFAULT 0,
    pid             INTEGER,
    pid_start       TEXT,
    wrapper_pid     INTEGER,
    wrapper_start   TEXT,
    report_offset   INTEGER NOT NULL DEFAULT 0,
    exit_code       INTEGER,
    created_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    ended_at        TEXT,
    updated_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
) STRICT;

CREATE INDEX runs_consumer ON runs (consumer, id);
CREATE INDEX runs_live ON runs (state) WHERE state IN ('starting', 'running', 'gating');

-- Every knob name of a Prepared revision's run input document: stripped
-- from a Run's environment, since a knob set as an env var makes spindrift
-- exit 6 (R-SUP-1). JSON array; NULL for rows Prepared before this column.
ALTER TABLE revisions ADD COLUMN knobs TEXT;
