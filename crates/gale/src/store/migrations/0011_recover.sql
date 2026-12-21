-- Recover (R-RUN-6). `salvage` is set when a Run settled failed with its
-- work still there to land: an outbox bundle or an open PR. Such a Run
-- offers the Recover control.
ALTER TABLE runs ADD COLUMN salvage INTEGER NOT NULL DEFAULT 0;
