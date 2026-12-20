-- gale-wide settings (R-STO-1). Typed accessors live in Rust; values are JSON.
CREATE TABLE settings (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
) STRICT;
