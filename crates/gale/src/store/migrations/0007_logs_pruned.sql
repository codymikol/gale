-- Retention (R-PKG-4): an ended Run whose directory was pruned keeps its
-- row, marked here, so the web app says its logs are gone.
ALTER TABLE runs ADD COLUMN logs_pruned INTEGER NOT NULL DEFAULT 0;
