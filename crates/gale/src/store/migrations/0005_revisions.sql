-- Revisions gale Prepared or is Preparing, keyed by (Consumer, Host, sha)
-- (R-PRE-1, R-STO-1, R-HOST-1). `state` is 'preparing' while attempts
-- remain, 'prepared' once `spindrift build` succeeded, or 'failed' after the
-- last attempt, with a gale-written `reason`. `attempts` counts the failed
-- ones. The facts are filled when a revision is Prepared:
--
-- - `release`: the locked spindrift's release, `0.39.1`;
-- - `memory_limit_bytes`: the Box memory limit, NULL when the flake leaves
--   it unset (gale assumes 5g);
-- - `labels`: the label names, as JSON (R-CON-8);
-- - `image_tag` (OCI) or `generation` (bwrap), and on bwrap without in-Box
--   Nix, `closure_paths` as a JSON array (R-PRE-6).
CREATE TABLE revisions (
    consumer           TEXT NOT NULL,
    host               TEXT NOT NULL,
    sha                TEXT NOT NULL,
    state              TEXT NOT NULL CHECK (state IN ('preparing', 'prepared', 'failed')),
    attempts           INTEGER NOT NULL DEFAULT 0,
    reason             TEXT,
    release            TEXT,
    spindrift_rev      TEXT,
    memory_limit_bytes INTEGER,
    driver             TEXT,
    runtime            TEXT,
    nix_in_box         INTEGER,
    labels             TEXT,
    image_tag          TEXT,
    generation         TEXT,
    closure_paths      TEXT,
    prepared_at        TEXT,
    updated_at         TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (consumer, host, sha)
) STRICT;
