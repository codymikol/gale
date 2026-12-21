-- A Paused Consumer launches nothing until the Operator resumes it
-- (R-CON-6). gale-wide Pause (G-2) is the `paused` key of `settings`.
ALTER TABLE consumers ADD COLUMN paused INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0, 1));
