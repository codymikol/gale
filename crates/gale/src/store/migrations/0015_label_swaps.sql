-- A Startup failure's label swap (R-RUN-4, ADR 0002) that gale has not
-- written to GitHub yet. Kept until GitHub takes it, so a refused swap is
-- retried, also after a restart. `remove` is a JSON array of the labels
-- to take off.
CREATE TABLE label_swaps (
    run TEXT PRIMARY KEY,
    consumer TEXT NOT NULL,
    issue INTEGER NOT NULL,
    remove TEXT NOT NULL
) STRICT;
