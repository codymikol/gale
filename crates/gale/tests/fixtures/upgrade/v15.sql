-- A gale database as schema 15 (migrations 0001-0015) leaves it, with the
-- data an Operator would have accumulated. Never regenerate it from newer
-- migrations: it stands for installs already in the wild.

CREATE TABLE settings (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
) STRICT;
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
CREATE TABLE secrets (
    scope        TEXT NOT NULL,
    name         TEXT NOT NULL,
    command      TEXT,
    value_set_at TEXT,
    PRIMARY KEY (scope, name),
    CHECK ((command IS NULL) <> (value_set_at IS NULL))
) STRICT;
CREATE TABLE consumers (
    id       INTEGER PRIMARY KEY,
    name     TEXT NOT NULL UNIQUE,
    repo     TEXT NOT NULL UNIQUE,
    added_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    cap      INTEGER CHECK (cap IS NULL OR cap > 0),
    paused   INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0, 1)),
    startup_failures INTEGER NOT NULL DEFAULT 0,
    unhealthy TEXT
) STRICT;
CREATE TABLE clones (
    consumer       TEXT NOT NULL,
    host           TEXT NOT NULL,
    state          TEXT NOT NULL CHECK (state IN ('cloning', 'cloned', 'failed')),
    reason         TEXT,
    default_branch TEXT,
    tip            TEXT,
    PRIMARY KEY (consumer, host)
) STRICT;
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
    knobs              TEXT,
    PRIMARY KEY (consumer, host, sha)
) STRICT;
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
    updated_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    logs_pruned     INTEGER NOT NULL DEFAULT 0,
    overlay         TEXT,
    overlay_ms      INTEGER,
    force_killed    INTEGER NOT NULL DEFAULT 0,
    salvage         INTEGER NOT NULL DEFAULT 0,
    failed_recover  INTEGER NOT NULL DEFAULT 0,
    reprepared      INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX runs_consumer ON runs (consumer, id);
CREATE INDEX runs_live ON runs (state) WHERE state IN ('starting', 'running', 'gating');
CREATE TABLE declines (
    consumer TEXT NOT NULL,
    issue    INTEGER NOT NULL,
    count    INTEGER NOT NULL,
    PRIMARY KEY (consumer, issue)
) STRICT;
CREATE TABLE notices (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    level   TEXT NOT NULL CHECK (level IN ('problem', 'ending')),
    subject TEXT NOT NULL,
    text    TEXT NOT NULL,
    at      TEXT NOT NULL,
    key     TEXT NOT NULL
) STRICT;
CREATE TABLE notice_holds (
    key   TEXT PRIMARY KEY,
    scope TEXT NOT NULL
) STRICT;
CREATE INDEX notice_holds_scope ON notice_holds (scope);
CREATE TABLE label_swaps (
    run TEXT PRIMARY KEY,
    consumer TEXT NOT NULL,
    issue INTEGER NOT NULL,
    remove TEXT NOT NULL
) STRICT;
PRAGMA user_version = 15;

-- `gale-fixture-token` is a script the test puts on the Command path, which
-- records that it ran.
INSERT INTO settings (key, value) VALUES
    ('credential', '{"kind":"token","command":"gale-fixture-token credential"}'),
    ('paused', 'false');

INSERT INTO secrets (scope, name, command, value_set_at) VALUES
    ('gale', 'GH_TOKEN', 'gale-fixture-token GH_TOKEN', NULL),
    ('gale', 'ANTHROPIC_API_KEY', 'gale-fixture-token ANTHROPIC_API_KEY', NULL),
    ('gale', 'FORGEJO_TOKEN', 'gale-fixture-token FORGEJO_TOKEN', NULL),
    ('consumer:gadgets', 'GH_TOKEN', 'gale-fixture-token gadgets', NULL);

INSERT INTO consumers (id, name, repo, added_at, cap, paused, startup_failures, unhealthy) VALUES
    (1, 'widgets', 'acme/widgets', '2026-03-01T09:00:00.000Z', 2, 0, 0, NULL),
    (2, 'gadgets', 'acme/gadgets', '2026-03-02T09:00:00.000Z', NULL, 1, 1, NULL),
    (5, 'other-widgets', 'other/widgets', '2026-05-07T09:00:00.000Z', 1, 0, 2,
     'Two Startup failures in a row.');

INSERT INTO clones (consumer, host, state, reason, default_branch, tip) VALUES
    ('widgets', 'local', 'cloned', NULL, 'main', '1111111111111111111111111111111111111111'),
    ('gadgets', 'local', 'cloned', NULL, 'trunk', '2222222222222222222222222222222222222222'),
    ('other-widgets', 'local', 'failed', 'The repo has no root flake.', NULL, NULL);

-- Not at any tip, so a start raises no Notice for them.
INSERT INTO revisions (consumer, host, sha, state, attempts, reason, updated_at) VALUES
    ('widgets', 'local', '4444444444444444444444444444444444444444', 'failed', 1,
     'The overlay did not evaluate.', '2026-04-01T09:50:00.000Z'),
    ('gadgets', 'local', '5555555555555555555555555555555555555555', 'failed', 3,
     'The build failed.', '2026-04-02T09:50:00.000Z');

-- The tips are Prepared so that a start queues no Prepare: with no real repo to
-- build, it would fail and raise a Notice.
INSERT INTO revisions (consumer, host, sha, state, release, spindrift_rev, driver, runtime,
                       nix_in_box, labels, prepared_at, updated_at) VALUES
    ('widgets', 'local', '1111111111111111111111111111111111111111', 'prepared', 'v0.39.1', 'v0.39.1', 'oci', 'podman', 0,
     '{"dispatch":"agent","in_progress":"agent-in-progress","complete":"agent-complete","failed":"agent-failed","verdicts":[]}',
     '2026-04-01T09:00:00.000Z', '2026-04-01T09:00:00.000Z'),
    ('gadgets', 'local', '2222222222222222222222222222222222222222', 'prepared', 'v0.39.1', 'v0.39.1', 'oci', 'podman', 0,
     '{"dispatch":"agent","in_progress":"agent-in-progress","complete":"agent-complete","failed":"agent-failed","verdicts":[]}',
     '2026-04-02T09:00:00.000Z', '2026-04-02T09:00:00.000Z');

INSERT INTO declines (consumer, issue, count) VALUES
    ('widgets', 7, 2),
    ('removed-long-ago', 3, 1);

-- For a removed Consumer, so a start drops it without asking GitHub.
INSERT INTO label_swaps (run, consumer, issue, remove) VALUES
    ('01HQ0000000000000000000002', 'removed-long-ago', 3, '["agent-ready"]');

INSERT INTO runs (id, consumer, host, kind, issue, title, sha, actor, footprint_bytes, state,
                  outcome, reason, pr_url, boxed, exit_code, created_at, ended_at, updated_at) VALUES
    ('01HQ0000000000000000000001', 'widgets', 'local', 'implement', 7, 'Add a knob',
     '1111111111111111111111111111111111111111', 'gale', 6442450944, 'settled', 'complete', NULL,
     'https://github.com/acme/widgets/pull/8', 1, 0, '2026-04-01T10:00:00.000Z',
     '2026-04-01T10:30:00.000Z', '2026-04-01T10:30:00.000Z'),
    ('01HQ0000000000000000000002', 'removed-long-ago', 'local', 'implement', 3, 'Fix it',
     '3333333333333333333333333333333333333333', 'operator', 6442450944, 'startup_failed', NULL,
     'exit 6', NULL, 0, 6, '2026-04-02T10:00:00.000Z', '2026-04-02T10:00:05.000Z',
     '2026-04-02T10:00:05.000Z');

INSERT INTO actions (id, at, actor, consumer, issue, run, what, detail) VALUES
    (1, '2026-03-01T09:00:00.000Z', 'operator', 'widgets', NULL, NULL, 'consumer_add',
     'Added acme/widgets as the Consumer widgets.'),
    (2, '2026-04-01T10:00:00.000Z', 'gale', 'widgets', 7, '01HQ0000000000000000000001', 'launch',
     'Launched an implement Run.'),
    (3, '2026-04-03T10:00:00.000Z', 'operator', NULL, NULL, NULL, 'secret_set',
     'Set the gale-wide Secret GH_TOKEN to a Command.');

INSERT INTO notices (level, subject, text, at, key) VALUES
    ('problem', 'settings=github', 'The gale credential stopped working: GitHub rejected the token (401)',
     '2026-05-01T10:00:00.000Z', 'credential:rejected'),
    ('problem', 'consumer=other-widgets', 'other-widgets: Unhealthy.', '2026-05-07T10:00:00.000Z',
     'consumer:other-widgets:unhealthy');

INSERT INTO notice_holds (key, scope) VALUES
    ('credential:rejected', 'status'),
    ('consumer:other-widgets:unhealthy', 'consumer:other-widgets');
