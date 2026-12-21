-- The automatic recover cap (R-REC-1) counts only recovers of an
-- `agent-failed` issue, not those the recover trigger label asked for.
-- `failed_recover` marks a recover Run gale launched for such an issue.
-- Earlier automatic recovers are counted as before, so an issue already
-- at the cap stays there.
ALTER TABLE runs ADD COLUMN failed_recover INTEGER NOT NULL DEFAULT 0;
UPDATE runs SET failed_recover = 1 WHERE kind = 'recover' AND actor = 'gale';
