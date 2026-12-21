-- A Run whose revision gale Prepared again for a missing Box image
-- (R-SUP-5): a second miss is a Startup failure, also across a restart.
ALTER TABLE runs ADD COLUMN reprepared INTEGER NOT NULL DEFAULT 0;
