# Existing data moves onto the GitHub Forge in one migration and a removable startup step

Implements the store side of ADR 0013 (one gale credential per Forge) and of how a Consumer is identified across Forges (its Forge plus `owner/name`).

Migration `0016` does the whole move in SQL:

- **A `forges` table:** `name` (the key, `github` reserved), `kind` (`github` or `forgejo`), `base_url` (unique, NULL only for GitHub, enforced by a CHECK), `credential` (the stored credential JSON that `settings.credential` held: kind, App ID, Command, when a Value was set) and `added_at`. The migration always inserts the `github` row, moves `settings.credential` into it (NULL if it was unset), and deletes that `settings` key. Fresh installs get the same row, so GitHub is never a special case in lookups.
- **`consumers` is rebuilt** (create, copy, drop, rename: SQLite can't drop a column's `UNIQUE`). It gains `forge TEXT NOT NULL REFERENCES forges(name)`, and `UNIQUE (forge, repo)` replaces `repo UNIQUE`. `name` stays unique across every Forge. Every existing row gets `forge = 'github'`, so names, Clone paths (`~/.gale/repos/<name>`), API ids, and the `consumer` text columns in `runs`, `revisions`, `actions`, `declines` and `label_swaps` carry over unchanged.
- **Secret scopes** become `gale`, `forge:<name>` and `consumer:<name>`. The `GH_TOKEN` row with scope `gale` becomes `forge:github`. Any other row scoped `gale` is left as it is. A gale-wide `FORGEJO_TOKEN` an Operator set before this change is kept, and shown as not used ("a forge token lives on its Forge") with only Remove offered.
- **Notice keys:** `credential:rejected` becomes `forge:github:credential:rejected` in `notice_holds` and `notices`, so a problem that already holds raises no second Notice. Keys scoped to a Consumer or an issue are unchanged.

Run history gets no `forge` column. A removed Consumer's Runs stay under its name, as they do today (R-CON-7).

**A startup step moves Value files.** SQL can't move files, so after migrating, gale runs a one-off step that can safely be repeated. It moves `secrets/gale/GH_TOKEN` to `secrets/forges/github/GH_TOKEN`, and `secrets/credential/` to `secrets/forges/github/credential/`, each by atomic rename, only when the old path exists and the new one doesn't. A crash between the migration committing and the rename just leaves the move for the next start. Every Forge's files then use one layout: `secrets/forges/<forge>/…`. The step is not part of the migration framework. Its comment says to delete it once no supported upgrade path starts below schema 16.

**First start:**

- **After an upgrade,** gale is quiet. It records one gale-Actor Action, "Moved the gale credential and the gale-wide GH_TOKEN onto the GitHub Forge". It shows no Notice or banner and runs no re-test. Pre-fill doesn't run, because the GitHub Forge already has a credential.
- **On a fresh install,** pre-fill stays as R-SEC-7 describes: the GitHub Forge's credential and `GH_TOKEN` are set to `gh auth token` and tested. A failing GitHub credential raises its Notice only while GitHub has at least one Consumer, so an install that uses only Forgejo doesn't show a permanent GitHub problem.

## Considered Options

- **Keep credentials in `settings` under `credential:<forge>`.** Rejected. A Forge has a lifecycle (Add, and Remove refused while it is in use) and a base URL, so it is a row, not a setting.
- **Give migrations an optional Rust step, as a permanent store feature.** Rejected in favour of a one-off startup step. This move is needed once, and the framework should not grow for it.
- **Leave GitHub's files at their old paths and point `forge:github` at them.** Rejected. Path code would carry a GitHub exception for ever.
- **Delete a gale-wide `FORGEJO_TOKEN` during the migration.** Rejected. Silently deleting a credential the Operator set is worse than leaving one visible stale row.
- **Add a `forge` column to `runs` and the other history tables.** Rejected. Names are unique across Forges while a Consumer exists, and history after a removal behaves as it does today.
- **A Notice telling the Operator about the upgrade.** Rejected. Nothing they need to do changes.
