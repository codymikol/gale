# One gale credential, either a token or a GitHub App that also serves Runs

Amended by ADR 0013: one gale credential per Forge, and forge-token Secrets scoped to their Forge.

gale holds one **gale credential** for GitHub, which is one of two kinds:

- **Token:** a personal token (a classic PAT, or `gh auth token`), given as a Command or a Value.
- **App** (recommended): a GitHub App ID plus its private key, with the key given as a Command or a Value. gale lists the App's installations, mints a 1-hour installation token for each owner, and re-mints it before it expires.

Code that needs GitHub access asks one seam for "the token for owner X". With a Token, every owner gets the same token. With an App, each owner gets its own installation's token. The poller groups Consumers by the token that serves them first, and only then splits each group into GraphQL batches of 50 or fewer. A Consumer that no installation covers is **Unreachable**.

The App also gives Runs their token. A Run's **Forge credential** is chosen in this order:

1. the Consumer's own `GH_TOKEN` Secret;
2. else the App, if it has an installation for the Consumer's owner;
3. else the gale-wide `GH_TOKEN` Secret.

Clone fetches use the same credential. For an App-backed Run, gale passes the current installation token as `GH_TOKEN` and launches with `--gh-token-refresh-file ~/.gale/tokens/<installation-id>`. spindrift's launcher re-reads that file before every Connector request and every git operation, and keeps the last good token if a read fails. That flag is the only route by which a token can change during a Run started by the launcher. spindrift's `GH_TOKEN_CMD` is run once per launch, and only spindrift's daemon re-runs it.

## Considered Options

- **A Token only, with an App seam left for later.** Rejected: spindrift documents a shared PAT tripping GitHub's secondary rate limits during dispatch, CI-polling and merge bursts. One personal token across many concurrent Runs and gale's polling is exactly that case. Each App installation has its own rate-limit bucket.
- **Fine-grained PATs, one per owner.** Rejected as the main path: each is scoped to one owner, so with many owners the Operator has many to create and keep rotating. They are not forbidden, because a Token is opaque to gale.
- **Use the App only for polling, with Runs on Secrets.** Rejected once spindrift's refresh file was found: the 1-hour expiry was the only obstacle, and the App leaves the Operator with one thing to configure.
- **A separate read-only App for polling.** Rejected: it doubles the setup and isolates nothing, because the writer App can already read.
- **Have spindrift re-run `GH_TOKEN_CMD` on a timer in the launcher** (the plumbing exists for the daemon). Rejected for v1: it needs a spindrift change, and the command would need either the App's private key or a callback into gale. A possible upstream request, if gale ever needs to stop writing token files.
- **The App manifest flow** to create the App with one click. Deferred: it needs a callback route and setup state. In v1 the Operator creates the App by hand from documented settings.

## Consequences

- The App's permissions are spindrift's write set:
  - read and write on Issues, Pull requests and Contents;
  - read on Metadata, Checks and Commit statuses;
  - Actions and the others only when a Consumer's flake turns on features that need them;
  - no webhook.
- PRs, comments and merges from App-backed Runs show as `<app>[bot]`. Nothing in spindrift checks who authored a PR, and commit authorship comes from `GIT_USER_NAME`/`GIT_USER_EMAIL`. The token never enters the Box, because spindrift's Launcher makes every GitHub call and every push on the host.
- Installation token files are the one credential gale writes to disk (amends ADR 0005). There is one file per installation, `0600`, outside every Clone, replaced by atomic rename, and shared by that owner's Runs. gale re-mints about every 45 minutes. When a mint fails, the old token stays and gale retries every 5 minutes. The files survive a gale restart, so Runs that outlive one (ADR 0006) keep working as long as gale returns within about an hour. A Run that outlives its token because gale was down longer fails on its next write and follows the normal recover path.
- The `--gh-token-refresh-file` setting is a flag, never an env var: spindrift treats it as a knob and exits 6 if it is exported.
- **Token lifetimes:**
  - **Token kind:** resolved once and held in memory. It is dropped on edit, Test or Refresh, or on a 401, and re-resolved once. If that fails, polling stops for all of gale and the web app says why. A `github-authentication-token-expiration` header raises a warning in `status` about 7 days ahead.
  - **App kind:** the key is resolved the same way, installation tokens are re-minted on a timer, and installations are re-listed on Refresh, on Add Consumer, and when a Consumer turns Unreachable.
- On first start with no App, gale pre-fills both the Token-kind gale credential and the gale-wide `GH_TOKEN` Secret as the Command `gh auth token`, shows them in the web app, and tests them right away. That token never expires, so a Run never needs it refreshed. Rotation takes effect at the next launch.
- With a Token, polling and every Run share one rate-limit bucket, and the web app says so.
- **The settings screen shows:**
  - the kind;
  - the App ID and the key (write-only);
  - each installation, with its owner, how many Consumers it covers and its rate-limit budget left;
  - Test, Refresh and status;
  - for each Consumer, which **Forge credential** its Runs use.
