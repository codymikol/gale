-- Startup-failure and Unhealthy counters (R-RUN-4, R-RUN-5, R-STO-1).
-- `startup_failures` counts the Consumer's Startup failures in a row; a Run
-- that gets its Box resets it, and so does Resume. `unhealthy` is the
-- sentence saying why it is Unhealthy, NULL when it is not.
ALTER TABLE consumers ADD COLUMN startup_failures INTEGER NOT NULL DEFAULT 0;
ALTER TABLE consumers ADD COLUMN unhealthy TEXT;

-- Declines in a row of one issue: the third is a Startup failure. Any
-- other ending of that issue's Run clears its row.
CREATE TABLE declines (
    consumer TEXT NOT NULL,
    issue    INTEGER NOT NULL,
    count    INTEGER NOT NULL,
    PRIMARY KEY (consumer, issue)
) STRICT;
