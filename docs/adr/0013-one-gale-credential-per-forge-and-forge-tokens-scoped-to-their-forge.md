# One gale credential per Forge, and forge-token Secrets scoped to their Forge

Amends ADR 0010 (one gale credential) and ADR 0005 (Secret tiers).

gale stores each **Forge** it works with. GitHub is built in. A Forgejo Forge is a base URL, which must be the https origin of the instance's `ROOT_URL` as spindrift requires, plus that Forge's credentials. A Forge cannot be removed while any Consumer uses it.

Each Forge has exactly one **gale credential**, which gale polls with:

- **GitHub:** a Token or an App, as in ADR 0010.
- **Forgejo:** always a Token, given as a Command or a Value. Forgejo has no App model.

Forge-token Secrets are scoped to their Forge. Secrets now have three scopes: gale-wide, per Forge, and per Consumer. The per-Forge scope holds only that Forge's token name (`GH_TOKEN` on GitHub, `FORGEJO_TOKEN` on a Forgejo Forge). Every other Secret, such as a Driver's credential, stays gale-wide or per Consumer. gale refuses a gale-wide `GH_TOKEN` or `FORGEJO_TOKEN`. Today's gale-wide `GH_TOKEN` moves onto the GitHub Forge.

A Run's **Forge credential**:

- **GitHub:** the Consumer's `GH_TOKEN` Secret, else the App's installation for its owner, else the GitHub Forge's `GH_TOKEN` Secret. This is ADR 0010's order, with the last tier moved onto the Forge.
- **Forgejo:** the Consumer's `FORGEJO_TOKEN` Secret, else the Forge's `FORGEJO_TOKEN` Secret. A Forgejo gale credential never reaches a Run, just as GitHub's Token kind doesn't.

Clone fetches use the same credential, through askpass with the user `x-access-token`. A Run's env carries only its own Forge's token name: `FORGEJO_TOKEN` and no `GH_TOKEN` for a Forgejo Run, and the reverse for a GitHub Run. A Consumer Secret named for another Forge's token is kept, but shown as not used by this Forge.

## Considered Options

- **The Forgejo gale credential also serves Runs, with no Secret tier.** Rejected. It would make Forgejo's model differ from GitHub's Token kind, where polling and Runs are configured separately and can use different tokens. The pre-fill below still gives one shared token by default.
- **A gale-wide `FORGEJO_TOKEN`, used only while there is a single Forgejo Forge.** Rejected. A Forgejo token works only on the instance that issued it, so adding a second instance would quietly break the setup or change its meaning.
- **A per-Forge scope for every Secret name.** Rejected. Nothing needs a per-Forge Driver credential, and it adds a tier to every lookup.
- **Leave GitHub's `GH_TOKEN` gale-wide.** Rejected. "Forge tokens live on their Forge" would then have a GitHub exception, and a gale-wide `GH_TOKEN` would be offered to Forgejo Consumers that can never use it.

## Consequences

- **Add Forge (Forgejo)** takes one Command or Value. It fills both the gale credential and the Forge's `FORGEJO_TOKEN` Secret, then tests both. The two are edited separately afterwards. There is no default Command, because Forgejo has no CLI everyone uses the way GitHub has `gh`. The docs list the scopes the token needs: issue, repository and pull-request writes, plus `read:organization` for org labels. Each Consumer added on an existing Forge needs no token of its own.
- **A Forgejo gale credential's lifetime** matches ADR 0010's Token kind. It is resolved once and held in memory, dropped on edit, Test, Refresh or a 401, and re-resolved once. Test is `GET /api/v1/user`, and it reports the token's user. There is no expiry warning, because Forgejo tokens don't expire and send no expiry header.
- **Rotation mid-Run:** spindrift has no Forgejo refresh file (spindrift ADR 0038), so a Forgejo Run keeps its token for the whole Run, and a rotated token takes effect at the next launch. The token files under `~/.gale/tokens/` stay specific to GitHub App installations.
- **Credential health is per Forge.** When a Forge's gale credential fails, polling and launches stop for that Forge's Consumers only, and `status` says which Forge and why. Other Forges carry on. A single repo the credential cannot see is still **Unreachable**.
- **Rate limits:** when the gale credential and the Forge's token Secret are the same token, polling and Runs share one rate-limit bucket. On Codeberg, that bucket is `RateLimit-Policy` 2000/600 s. The web app says so, as it does for GitHub's Token kind.
- **Store migration:** credentials and Secrets gain a Forge. The existing gale credential and the gale-wide `GH_TOKEN` move to the GitHub Forge.
