# What Forgejo API call replaces each GitHub call gale makes?

Research for the wayfinder ticket of the same name (codymikol/gale#78), under the map
"Map: Forgejo support alongside GitHub" (codymikol/gale#76). Researched 2026-12-28.

Sources:

- gale at `origin/main` `edc6352` (`crates/gale/src`), for the inventory.
- Forgejo's OpenAPI document as Codeberg serves it, `https://codeberg.org/swagger.v1.json`.
  Codeberg reported `/api/v1/version` = `17.0.0-179-813be22+gitea-1.22.0`.
- Forgejo source on `codeberg.org/forgejo/forgejo`, branch `forgejo` at `3371d343`. Files cited
  below are paths in that tree.
- Live, unauthenticated requests to `https://codeberg.org/api/v1` against the public
  `forgejo/forgejo` repo, made 2026-12-28 to check headers and filter behaviour.
- spindrift's own Forgejo Connector, `jordansmall/spindrift` `origin/main` `0702e73d5`
  (`connectors/forgejo/*.go`, `connectors/forgejo/routes.nix`, `docs/reference.md`), read as
  prior art.

Nothing here was tested with an authenticated token. Where a claim needs one, it is marked
**unverified**.

## Answer

Forgejo has **no GraphQL API** (the swagger has no `/graphql` path) and **no GitHub App
equivalent**. Every GitHub GraphQL query gale sends becomes several REST calls *per repo* or
*per issue*. Every call has a REST equivalent except the App calls, `/rate_limit` and the token
expiration header.

| # | gale today (GitHub) | Forgejo REST replacement | Gap / quirk |
|---|---|---|---|
| 1 | Token Test: `GET /rate_limit`, reads `github-authentication-token-expiration` (`github.rs:62`) | `GET /api/v1/user` (needs `read:user`), or `GET /api/v1/repos/{o}/{r}` per Consumer (needs `read:repository`) | No free endpoint and no expiry header. Forgejo tokens carry no expiry field (`AccessToken` schema: `id name scopes sha1 token_last_eight created_at repositories`). |
| 2 | App: `GET /app`, `GET /app/installations`, `POST /app/installations/{id}/access_tokens` (`github.rs:146-194`) | none | Forgejo has no App installations or minted installation tokens, so the App kind of gale credential has no Forgejo counterpart. |
| 3 | `GET /rate_limit` for budget left (`github.rs:198`) | none in Forgejo. Codeberg sends `RateLimit` / `RateLimit-Policy` headers on every answer. | See [Rate limits](#rate-limits). |
| 4 | `Poll`: per repo, `defaultBranchRef { name target { oid } }` (`github.rs:392`) | `GET /repos/{o}/{r}` → `default_branch` (and `empty`), then `GET /repos/{o}/{r}/branches/{branch}` → `commit.id` | Two requests per repo, not one alias in a batch of 50. |
| 5 | `Poll`: five label lists per repo, `issues(states: OPEN, labels: [l], first: 50, orderBy: UPDATED_AT DESC)` with `number title updatedAt body labels(first:50){name}` (`github.rs:405`) | `GET /repos/{o}/{r}/issues?state=open&type=issues&labels=<l>&sort=recentupdate&limit=50`, once per list | Five requests per repo. A label name the repo (or its org) lacks is **dropped from the filter, and every open issue comes back** (see [Labels in filters](#labels-in-filters)). The page cap is 50 by default, which matches gale's `LIST_FIRST = 50`. |
| 6 | `Poll`: `issueDependenciesSummary { blockedBy totalBlockedBy }` on every listed issue (`github.rs:379`) | `GET /repos/{o}/{r}/issues/{n}/dependencies`, once per issue | There is no count on the issue object, so this is one extra request per listed issue. The answer has no `X-Total-Count`. If the repo has dependencies turned off, the answer is 404. |
| 7 | `Refs`: `issue(number:){ state }` for body-declared blockers and ended Runs' issues (`github.rs:731`, `poll.rs:970`) | `GET /repos/{o}/{r}/issues/{n}` → `state` (`open` / `closed`) | One request per issue (GitHub aliases 100). It also answers for a PR number (`pull_request` is non-null then). An issue gale cannot see answers 404. |
| 8 | `Refs`: `blockedBy(first:10){ nodes { number state repository { nameWithOwner } } }` (`github.rs:735`) | the same `/dependencies` call as row 6: `number`, `state`, `repository.full_name` | Already fetched in row 6. A blocker in a repo the token cannot read comes back as `title: "HIDDEN"` with zero values (`issue_dependency.go`). |
| 9 | `Touches`: `issue(number:){ body }` (`github.rs:801`) | `body` from the row 5 list, or `GET /repos/{o}/{r}/issues/{n}` for a live Run's issue the poll did not list | |
| 10 | `Touches`: `pullRequests(headRefName: $branch, states: OPEN, first: 1){ files(first:100){ path } }` (`github.rs:802`) | `GET /repos/{o}/{r}/pulls?state=open&head=<branch>&limit=1`, then `GET /repos/{o}/{r}/pulls/{n}/files?limit=50&page=1..2` → `filename` | 100 files take two pages, because the page cap is 50. The `head` filter works on Codeberg v17, but spindrift's Connector says Forgejo's list "has no head filter" and walks every PR, so check which version added it (**unverified**). Another route is `GET /pulls/{base}/{head}`. |
| 11 | `Reach`: `repository(owner,name){ id }`, 50 aliased, NOT_FOUND/FORBIDDEN → Unreachable (`github.rs:832`) | `GET /repos/{o}/{r}` per repo: 200 can see it, 404 cannot (missing, private and hidden, or no access), 401 bad token | See [Probing repo visibility](#probing-repo-visibility). |
| 12 | Startup failure label create: `POST /repos/{r}/labels {name,color,description}`, 422 = exists (`github.rs:516`) | `GET /repos/{o}/{r}/labels` (paged) to look for the name, then `POST /repos/{o}/{r}/labels {name, color:"#b60205", description}` only if it is missing | **Forgejo does not refuse a duplicate name.** It creates a second label (see [Label writes](#label-writes)). The colour needs a leading `#` (spindrift `createLabel`). |
| 13 | Add a label by name: `POST /repos/{r}/issues/{n}/labels {labels:[name]}` (`github.rs:539`, `:584`) | `POST /repos/{o}/{r}/issues/{n}/labels {labels:[name]}`. Names or ids both work, but not a mix. | A name that does not resolve is **silently skipped** with 200. |
| 14 | Remove a label by name: `DELETE /repos/{r}/issues/{n}/labels/{name}`, 404 tolerated (`github.rs:554`, `:596`) | `DELETE /repos/{o}/{r}/issues/{n}/labels/{identifier}` (name or id) → 204 | A label not defined in the repo or org answers **422**, not 404. A defined label the issue lacks answers 204. spindrift avoids DELETE-by-name for names containing `/` (see below). `PUT .../labels` (replace all) is the alternative. |
| 15 | Issue comments | `GET` / `POST /repos/{o}/{r}/issues/{n}/comments` | **gale makes no comment calls today.** `GET` takes no `page`/`limit` and returns the whole thread. |

What gale reads from touches: only the issue's **body**, parsed with `touches::parse` for a
`## Touches` section, plus the **paths of the changed files** of the open PR whose head is the
Run's branch (`poll.rs:880-955`, `github.rs:781`).

Per-poll request count for one Consumer with a Prepared revision, from the table:
2 (repo + branch) + 5 (lists) + 1 per listed issue (dependencies) + 1 per body-declared blocker
or unlisted ended-Run issue not yet known closed + 2–3 per touch-gated item or live Run
(PR list + files, plus an issue read when it was not listed). Compare GitHub, where 50
Consumers share one `Poll` request.

## The inventory (GitHub calls gale makes)

All HTTP to GitHub lives in `crates/gale/src/github.rs`. No other module builds a request
(grep for `reqwest` and `.request(`). REST calls send `Authorization: Bearer`,
`accept: application/vnd.github+json` and `x-github-api-version: 2022-11-28`. GraphQL goes to
`POST {api}/graphql`.

| Method (github.rs) | Endpoint / query | Called from | Purpose |
|---|---|---|---|
| `check` :62 | `GET /rate_limit` | `credential.rs:622` (Token Test/Refresh) | Does the token work (401 → Rejected)? Reads the expiry header. |
| `app_slug` :146 | `GET /app` (JWT) | `credential.rs:840` | The App slug, for `<slug>[bot]`. |
| `installations` :157 | `GET /app/installations?per_page=100&page=N` (≤50 pages) | `credential.rs:841` | The owner → installation map. |
| `mint` :181 | `POST /app/installations/{id}/access_tokens` | `credential.rs:878` | A 1-hour installation token, written to the refresh file. |
| `requests_left` :198 | `GET /rate_limit` → `resources.core.remaining` | `credential.rs:891` | Budget shown per installation. |
| `swap_startup_failed` :508 | `POST /repos/{r}/labels`, `POST /repos/{r}/issues/{n}/labels`, `DELETE /repos/{r}/issues/{n}/labels/{name}` ×k | `app.rs:583`, from the `label_swaps` table (`store/migrations/0015_label_swaps.sql`), retried until accepted | ADR 0002: put `agent-startup-failed` on, take the Queue's labels off. |
| `relabel` :572 | `POST .../issues/{n}/labels`, `DELETE .../labels/{name}` ×k | `controls.rs:77` (Retry) | Put the eligible label back on, take failed / in-progress / startup-failed off. |
| `poll` :660 | GraphQL `Poll`, ≤50 repos aliased: `defaultBranchRef` plus five `issues(...)` lists | `poll.rs:733` | R-POL-1/2: Queue lists and the default branch tip. |
| `resolve` :706 | GraphQL `Refs`, ≤100 aliased `issue(number){state}` / `blockedBy(first:10)` | `poll.rs:810`, `poll.rs:970` | R-POL-3: body-declared blocker states, naming native blockers, whether ended Runs' issues are closed. |
| `touches` :781 | GraphQL `Touches`, ≤50 aliased `issue{body}` + `pullRequests(headRefName,OPEN,first:1){files(first:100){path}}` | `poll.rs:886` | R-RUN-2: touch-sets. |
| `reachable` :832 | GraphQL `Reach`, ≤50 aliased `repository{id}` | `poll.rs:690` (every `RECHECK_EVERY` = 5 min) | Clears Unreachable. |

GitHub-specific constants outside `github.rs`:

- `consumers.rs:40` `GITHUB = "https://github.com"` is the clone base, so a clone is `{git_url}/{owner}/{name}.git`. Forgejo's `Repository.clone_url` has the same shape under the instance's base URL.
- `blockers.rs:124` treats only `https://github.com/owner/repo/issues/N` bullets as cross-repo refs. spindrift's own grammar is now host-aware (`cmd/launcher/internal/forge/blockers.go` `ForeignRef`, `trackerHost`).
- `spindrift.rs:487` `FORGE_SECRET = "GH_TOKEN"`. A Forgejo Run takes `FORGEJO_TOKEN` (see [Token scopes](#token-scopes)).
- `Repo::parse` (`consumers.rs`) checks GitHub's owner/name rules: an owner of 1–39 characters, alphanumerics and `-` only.
- `notices.rs` and `status.rs` hold GitHub wording (`settings=github`, "GitHub rejected the token (401)").

## Listing a Queue by labels, and closed issues

`GET /repos/{owner}/{repo}/issues` (`issueListIssues`, `routers/api/v1/repo/issue.go` `ListIssues`):

- `state`: `open` (default), `closed` or `all`.
- `type=issues` drops PRs. Without it, PRs are listed too, and an issue carries `pull_request: null`.
- `labels`: a comma-separated list of names, resolved against the repo's labels and, for an org-owned repo, the org's labels (`GetLabelIDsInRepoByNames` + `GetLabelIDsInOrgByNames`).
- `sort`: `latest` (default, created desc), `recentupdate`, `oldest`, `leastupdate` and others. `recentupdate` gives updated desc, the same as gale's `orderBy: UPDATED_AT DESC`. A live call confirmed the most recently updated issue came first.
- `since` / `before` are RFC 3339 updated-at bounds.
- Each issue in the answer has `number title body state labels[] updated_at closed_at pull_request repository{full_name}`. Labels are not truncated (GitHub's query asked for the first 50).
- The listing runs through the issue indexer (`issue_indexer.SearchIssues`), not a plain DB query.

### Labels in filters

- **Several labels are ANDed.** The swagger text says "any of these labels", but the handler puts each id into `IncludedLabelIDs`. Live on `forgejo/forgejo`: `labels=bug/new-report` → `X-Total-Count: 155`, `forgejo/ui` → 417, both together → 46. gale passes exactly one label per list, so this only matters if a list ever holds two labels (GitHub's GraphQL `labels:` is OR).
- **An unknown name is dropped, not matched as nothing.** Live: `labels=Kind/Bug` (not defined on that repo) answered `X-Total-Count: 1729`, every open issue. spindrift hit the same thing (spindrift #3944, #3952). Its Connector reads the repo and org label registry first (`allDefined`/`labelUnion`) and re-checks each issue's labels on the client (`hasAll`). A Consumer whose `agent-recover-trigger` label was never created would otherwise see every open issue on that list.

### Closed issues

The lists ask `state=open`, so closed issues never appear in them, just as with GitHub. Where
gale must learn that an issue closed (body-declared blockers, an ended Run's issue that left
the lists), `GET /repos/{o}/{r}/issues/{n}` returns `state: "closed"` and `closed_at`. Forgejo
records no close reason. spindrift's `labeledPage` keeps `ClosedNotPlanned` false for that
reason. A PR number also answers on that path, with `pull_request` set.

## Issue dependencies (native blockers)

- `GET /repos/{o}/{r}/issues/{n}/dependencies` lists the issues that block `n`. `GET .../blocks` is the reverse. Both take `page`/`limit` (capped at `MAX_RESPONSE_ITEMS`) and answer `IssueListWithoutPagination`: no `Link`, no `X-Total-Count` (live check confirmed).
- Each entry is a full `Issue` with `state` and `repository.full_name`, so open and total counts (GitHub's `blockedBy` / `totalBlockedBy`) and the blockers' names all come from one call per issue. Open and closed blockers both appear.
- If the repo has dependencies turned off (`IsDependenciesEnabled`), the call answers **404**, the same as a missing issue.
- A blocker the token cannot read comes back as `Title: "HIDDEN"` with zero number and repo, or with only number, title and state when the caller can write the issue.
- Instance defaults (`custom/conf/app.example.ini`, `modules/setting/service.go`): `DEFAULT_ENABLE_DEPENDENCIES = true` and `ALLOW_CROSS_REPOSITORY_DEPENDENCIES = true`. Cross-repo dependencies are therefore possible by default.
- spindrift reads them the same way: `connectors/forgejo/tracker.go` `nativeDeps` → `links(t, n, "dependencies")`, every page. It reports a foreign entry as `owner/repo#N` and falls back to body refs when the list is empty. Its reference also says "A dependency into another repo holds the dependent as unresolvable, because `forgejo` cannot read another repo's issues yet."

## Label writes

- **Add** (`POST .../issues/{n}/labels`, `AddIssueLabels`): `labels` is all ints (ids) or all strings (names). A mix answers 400. Names resolve against the repo, then the org. An unknown name is dropped and the answer is still 200 with the issue's labels, so a caller must check the answer to know the label went on. Needs write access to issues (403 otherwise).
- **Remove** (`DELETE .../issues/{n}/labels/{identifier}`, `DeleteIssueLabel`): the identifier is tried as a repo label name, then an org label name, then a numeric repo label id. A label the repo/org does not define answers **422**. A defined label the issue does not carry answers 204, because `deleteIssueLabel` returns nil when no row was deleted. gale today treats 404 as fine. On Forgejo the "label does not exist" case is 422.
- **Replace** (`PUT .../issues/{n}/labels`) sets the whole label set. spindrift's `editLabels` does read-modify-`PUT` rather than DELETE by name, "a DELETE by name would carry the escaped "/" of a name like agent/ready, which the Connector host refuses". That refusal is spindrift's sandbox, not Forgejo. Whether Forgejo's router decodes a `%2F` in `{identifier}` was not tested (**unverified**). Removing by numeric id, from `GET /repos/{o}/{r}/labels`, avoids the question. Read-then-PUT is not atomic.
- **Create** (`POST /repos/{o}/{r}/labels`, `CreateLabel` → `issues_model.NewLabel` → `db.Insert`): there is **no uniqueness check, and the `Label` table has no unique index on name**. A second create makes a duplicate label. GitHub's "422 means it exists" idiom therefore does not carry over: list first, then create. `color` is `#rrggbb` (normalized by `label.NormalizeColor`). Needs repo write on issues or PRs.
- **Ids vs names:** reads and filters take names. Add and remove take names or ids. Issue *create* takes ids only (spindrift `fileIssue`: "Forgejo's create takes label IDs"). gale creates no issues.

## Comments

gale makes **no** comment calls (none in `github.rs`, none found by grepping the crate). For completeness:

- `GET /repos/{o}/{r}/issues/{n}/comments` takes `since`/`before` only, no `page`/`limit`, and spindrift notes it "ignores page and limit (#3978)".
- `POST` the same path with `{body}` → 201.

## Conditional requests

Forgejo's API sends **no `ETag` and no `Last-Modified`**. Live: neither header on
`/repos/forgejo/forgejo` or `/issues`. `If-Modified-Since` set to the future still got 200.
`cache-control: max-age=0, private, must-revalidate`. spindrift's `tracker_scan.go` says the
same: "Forgejo sends no ETag or Last-Modified, so no conditional request makes it free." The
nearest substitute is the `since=<RFC 3339>` filter on the issue list, which returns only issues
updated after a time.

## Pagination

- `page` (1-based) and `limit` on most lists. `limit` is capped at `[api] MAX_RESPONSE_ITEMS` (default **50**). The default page size is `DEFAULT_PAGING_NUM` (default 30) (`modules/setting/api.go`, `app.example.ini`, `routers/api/v1/utils/page.go`). Codeberg's `GET /api/v1/settings/api` answers `max_response_items: 50, default_paging_num: 30`, and a live `limit=100` returned 50 issues. Any instance's caps can be read from `/settings/api`.
- Lists send `X-Total-Count` and an RFC 8288 `Link` header with `next`/`last`/`first`/`prev` (live: `access-control-expose-headers: Link, X-Total-Count`). PR files also send `X-Page`, `X-PerPage`, `X-PageCount`, `X-HasMore`.
- spindrift does not trust a short page to mean the end ("Forgejo caps `limit` below pageSize on some instances"). It reads until an empty page, or until `rel="next"` is absent.

## Rate limits

- **Forgejo itself:** no API rate limiter in the default config. `app.example.ini` has no rate-limit setting, and `routers/api/v1/api.go` has no limiter middleware. There is no `/rate_limit` endpoint. A self-hosted instance with the default config therefore limits nothing at the API, unless a reverse proxy in front does.
- **Codeberg:** every answer carries IETF-draft headers. Unauthenticated and live: `ratelimit-policy: "baseline";q=2000;w=600` and `ratelimit: "baseline";r=1996;t=600`. Read by the draft's grammar, that is a quota of 2000 requests per 600-second window, with `r` remaining and `t` seconds to reset. Forgejo's source has no limiter, so they must come from something in front of Codeberg's Forgejo (an inference: the responses also carry `x-backend-name`). No Codeberg documentation of the policy was found (docs.codeberg.org has no rate-limit page). Whether an authenticated token gets a different policy is **unverified**. Codeberg users report being limited, especially when unauthenticated (NixOS Discourse "Dealing with Codeberg rate limits", Codeberg/Community#2912).
- Arithmetic from row counts above, for orientation only: at 60 s polls, one Consumer with no listed issues costs 7 requests/min, about 70 per 600 s window. The fixed part alone (repo + branch + five lists) means about 28 such Consumers would fill a 2000/600 s window, before any per-issue dependency, state or touch calls.

## Token scopes

Forgejo scopes (`models/auth/access_token_scope.go`) are `read:`/`write:` × `activitypub, admin,
misc, notification, organization, package, issue, repository, user`, plus `all` and
`public-only`. A token can also be limited to listed repositories (`CreateAccessTokenOption.repositories`).
The level needed is set by HTTP method: GET needs `read`, and POST/PUT/PATCH/DELETE need `write`
(`requiredScopeLevel` in `api.go`). Route groups:

- `/repos/{o}/{r}/issues/**`, `/repos/{o}/{r}/labels/**` and `/repos/issues/search` need the **issue** category.
- `/repos/{o}/{r}` and `/repos/{o}/{r}/branches/**`, `/pulls/**` (including `/files`) need the **repository** category.
- `/user` needs the **user** category.
- `/orgs/{org}/labels` needs the organization category. spindrift needs `read:organization` to see org-level labels.
- `/version` and `/settings/api` sit outside any scope group.

What gale's own calls need, from that mapping: `read:repository` (repo, branch, PR list and
files), `read:issue` (lists, issue reads, dependencies) and `write:issue` (label create, add
and remove). Add `read:organization` to check org-level labels, and `read:user` to use
`GET /user` as the Test. The status code for a token missing a scope was not tested
(**unverified**).

A Run's token: spindrift's forgejo backend takes one `FORGEJO_TOKEN` (env, `_CMD` or
`SECRET_CMD`) that "authorizes the Connector's requests (tracker and forge) and core git". It is
read at each use from the process env, and the launcher runs a `_CMD` once at launch
(`docs/reference.md`, MIGRATING "SPINDRIFT_FORGEJO_CONNECTOR_TOKEN is removed"). spindrift's
docs refer to "both scope sets" without listing scope names in the files read. From the routes
the Connector sends (`connectors/forgejo/routes.nix`: PR open/merge/patch, review replies,
issue create/patch/comments/labels, label create, branch delete, commit statuses, Actions job
logs, org labels), a Run needs write on issue and repository, and read on organization. There
is no Forgejo counterpart to `--gh-token-refresh-file`. spindrift's quickstart checks a pasted
token with a live probe, because "Forgejo PATs have no sniffable prefix"
(`cmd/launcher/internal/forge/forgejo/quickstart_token.go`).

Auth header: swagger's `AuthorizationHeaderToken` is `Authorization: token <t>`. spindrift
documents "the Bearer/`token` auth scheme", so both are accepted.

## Probing repo visibility

`GET /api/v1/repos/{owner}/{repo}` (`repoGet`):

- 200 means the token can see it. `permissions{admin,push,pull}` shows what it may do, and `has_issues`, `has_pull_requests`, `internal_tracker`/`external_tracker`, `archived` and `empty` show whether the repo is usable.
- 404 means it does not exist, or the token cannot see it. Private repos are not distinguished (`repoAssignment` → `ctx.NotFound()`). Live, a nonexistent repo answered `404 {"message":"The target couldn't be found."}`.
- 401 means a bad token.
- spindrift's probe is this same call (`trackerProbe` in `tracker_scan.go`: "one authenticated read of the repository"). It reports the status for the caller to judge.
- Other routes also answer 404 when the repo is visible: the issue routes when the issues unit is off or the repo uses an external tracker (`mustEnableIssuesOrPulls`, `mustEnableLocalIssuesIfIsIssue`), and `/dependencies` when dependencies are off. A 404 on those is not proof that the repo is Unreachable.
- There is no batch form, so it is one request per Unreachable Consumer per recheck.

## Open points left unverified

- What an authenticated token sees from Codeberg's `RateLimit-Policy`, and the documented numbers.
- Which Forgejo version added `head=` to `GET /pulls` (it works on Codeberg v17, but spindrift's Connector assumes it is absent).
- Whether `DELETE .../labels/{identifier}` accepts `%2F` in a name.
- The status code for a token missing a scope (likely 403).
