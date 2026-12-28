# gale resolves secrets itself and holds them in memory

Amended by ADR 0013: one gale credential per Forge, and forge-token Secrets scoped to their Forge.

spindrift can run a secret's fetch command itself (`<SECRET>_CMD`, `SECRET_CMD`) at every launch. gale does not use that. Before it launches a Run, gale resolves each **Secret** the Run needs: the Consumer's `GH_TOKEN` plus the active Driver's credential, from the Consumer's entry or else the gale-wide one. When the gale credential is an App that covers the Consumer's owner and the Consumer has no `GH_TOKEN` entry of its own, the forge token comes from the App instead (ADR 0010). It keeps each resolved value in memory only and passes it to the child as a plain environment variable. A Value entry needs no resolving. A Command entry is run once and its output is cached.

A cached value is dropped only when gale restarts, the Operator edits, deletes, tests or refreshes that entry, or a Run of that Consumer ends in a way that looks like an auth failure. There is no time-based expiry.

## Considered Options

- **Pass `<SECRET>_CMD` through and let the launcher run it.** Rejected for two reasons. Vault commands such as `rbw` can prompt for a password, and one prompt per launch, every few seconds across many Consumers, is unusable. Also, a failing command would surface as a generic launch failure, which under ADR 0002 labels an innocent issue `agent-startup-failed` and counts toward Unhealthy.
- **Write `harness.env` into the Clone.** Rejected: it puts a file at rest inside the repo tree, and spindrift lets that file override the environment anyway.
- **Resolve fresh for every Run.** Rejected for the prompting reason above. Rotation is handled by the invalidation rules instead.

## Consequences

- If a Secret fails to resolve, the Consumer is **Secrets unavailable**. Admission and Clone fetches skip it, no issue is touched, it does not count toward Unhealthy, and gale tries again on every pass until it succeeds.
- Plaintext secrets live in gale's memory, in the child's environment, and, for Value entries, in `0600` files under `~/.gale/secrets/`. The one other credential gale writes to disk is the App's 1-hour installation tokens, in `0600` refresh files under `~/.gale/tokens/` that spindrift re-reads mid-Run (ADR 0010). They are never kept in gale's main state, returned by the API or logged. Commands are kept with ordinary config and shown in the web app.
- gale fails Prepare for a Clone that contains `harness.env` or `harness.<driver>.env` at its root, because that file would silently override what gale passes.
- Clone fetches authenticate with the Consumer's **Forge credential**, supplied per fetch and never written into `.git/config`. Polling uses the **gale credential** (ADR 0010).
