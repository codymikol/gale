-- GitHub becomes the built-in `github` Forge (ADR 0016).
-- First, while what it moves is still where it was. A fresh install has
-- nothing to move and records nothing.
INSERT INTO actions (actor, what, detail)
SELECT 'gale', 'forge_move',
       'Moved the gale credential and the gale-wide GH_TOKEN onto the GitHub Forge'
WHERE EXISTS (SELECT 1 FROM settings WHERE key = 'credential')
   OR EXISTS (SELECT 1 FROM secrets WHERE scope = 'gale' AND name = 'GH_TOKEN');

CREATE TABLE forges (
    name       TEXT PRIMARY KEY NOT NULL,
    kind       TEXT NOT NULL CHECK (kind IN ('github', 'forgejo')),
    base_url   TEXT UNIQUE,
    credential TEXT,
    added_at   TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    CHECK ((kind = 'github') = (base_url IS NULL)),
    CHECK ((name = 'github') = (kind = 'github'))
) STRICT;

INSERT INTO forges (name, kind, credential)
VALUES ('github', 'github', (SELECT value FROM settings WHERE key = 'credential'));
DELETE FROM settings WHERE key = 'credential';

UPDATE secrets SET scope = 'forge:github' WHERE scope = 'gale' AND name = 'GH_TOKEN';

-- Rebuilt because SQLite cannot drop the UNIQUE on `repo`.
CREATE TABLE consumers_new (
    id               INTEGER PRIMARY KEY,
    name             TEXT NOT NULL UNIQUE,
    forge            TEXT NOT NULL REFERENCES forges (name),
    repo             TEXT NOT NULL,
    added_at         TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    cap              INTEGER CHECK (cap IS NULL OR cap > 0),
    paused           INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0, 1)),
    startup_failures INTEGER NOT NULL DEFAULT 0,
    unhealthy        TEXT,
    UNIQUE (forge, repo)
) STRICT;
INSERT INTO consumers_new
    (id, name, forge, repo, added_at, cap, paused, startup_failures, unhealthy)
SELECT id, name, 'github', repo, added_at, cap, paused, startup_failures, unhealthy
FROM consumers;
DROP TABLE consumers;
ALTER TABLE consumers_new RENAME TO consumers;

-- So a problem that already holds raises no second Notice.
UPDATE notice_holds SET key = 'forge:github:credential:rejected' WHERE key = 'credential:rejected';
UPDATE notices SET key = 'forge:github:credential:rejected' WHERE key = 'credential:rejected';
