-- Run controls (R-RUN-6, R-RUN-3 overlays). `overlay` is gale's overlay on
-- a live Run: 'stopping' after one SIGTERM, 'cancelling' after two, NULL
-- otherwise; `overlay_ms` is when it was set (Unix milliseconds), which
-- times Force kill after a Cancel. `force_killed` is set once the Operator
-- SIGKILLed the Run, so its exit is not read as a Startup failure.
ALTER TABLE runs ADD COLUMN overlay TEXT;
ALTER TABLE runs ADD COLUMN overlay_ms INTEGER;
ALTER TABLE runs ADD COLUMN force_killed INTEGER NOT NULL DEFAULT 0;
