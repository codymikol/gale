# What is the cheapest way to poll GitHub for work across many repos?

Research for the wayfinder ticket of the same name (codymikol/gale#4), under the map
"Map: gale, an orchestrator for spindrift Runs". Researched 2026-12-19.

Sources: GitHub's official docs (docs.github.com, fetched 2026-12-19), live measurements
against `api.github.com` with `rateLimit { cost }` dry runs and `x-ratelimit-*` headers, and the
spindrift source at `jordansmall/spindrift@99acc6e` (read as data).

## Answer

Poll with **one batched GraphQL query per 50 Consumers, every 60 s**, using **one gale-wide
read-only token**.

- Per Consumer the query asks for the three label-filtered lists of open issues, each with
  `totalCount`, `number`, `updatedAt`, `body` and `issueDependenciesSummary { blockedBy }`.
  It asks for no nested connections.
- Measured cost: **about 0.03 points per Consumer per poll**. That is 1 point for up to about
  33 Consumers, 2 for 50, 3 for 100 and 6 for 200. 100 Consumers at 60 s cost about
  **180 points/hour, 3.6% of a 5,000-point budget**, and one request takes about 1.8 s.
- Native blockers cost nothing extra. `issueDependenciesSummary.blockedBy` is the number of
  *open* blockers, and it comes in the same payload.
- Body-declared blockers (`depends on #N`, `blocked by #N`, `## Blocked by` bullets) take a
  second query only when a candidate has no native links but has body refs. That query
  aliases up to 100 `issue(number:){state}` reads for **1 point**.
- REST conditional requests (ETag/304) come second. Unchanged polls are free, but you need
  three requests per Consumer per poll, and they run into the per-endpoint secondary limit.
  The search API, the Events API and webhooks are not fit to be the primary mechanism.
- Per-Consumer PATs buy **no extra budget**. Every PAT a user owns draws on that user's single
  5,000/hour bucket, which the Consumers' own Runs also spend.

## What spindrift actually needs found

spindrift itself polls per Consumer with REST. gale has to find the same set of issues.

| Queue | Signal | spindrift source |
|---|---|---|
| dispatch | open issues labelled with the Consumer's dispatch label, default `ready-for-agent`. The label is configurable through `LABEL` / `issues.labels.dispatch`. Route selectors add extra labels, ANDed. | `cmd/launcher/internal/inputdoc/flagtable_gen.go` (LABEL row); `connectors/github/reads.go` `labelsFilter`, `listQuery` |
| research | open issues labelled `agent-research` | `cmd/launcher/internal/forge/verdict.go` (`Dispatchable: "agent-research"`); `cmd/launcher/internal/doctor/labelmeta_gen.go` |
| recover | open issues labelled `agent-recover-trigger`. The Operator applies this label to adopt one issue's open PR. Recover is never an automatic sweep. | `cmd/launcher/internal/dispatchkind/kinds_gen.go` (`TriggerLabel`); `cmd/launcher/main.go` `recoverByNumber` doc comment |

**Blockers.** spindrift's `forge.DepsOfListed` reads the tracker's **native** dependencies
first, through `GET /repos/{o}/{r}/issues/{n}/dependencies/blocked_by`. **Only when there are
none**, or the lookup fails, does it parse the issue body. The two sources are never merged.
(`cmd/launcher/internal/forge/deps.go`; `connectors/github/reads.go` `dependencies`.)

The body grammar is in `cmd/launcher/internal/forge/blockers.go` `ParseBlockerRefs`:

- inline `depends on #N` and `blocked by #N`, case-insensitive, with an optional colon;
- a `## Blocked by` section of bullets, which may hold `#N`, `owner/repo#N` or issue URLs.
  Cross-repo refs are kept as foreign IDs.
- fenced code and inline code spans are ignored.

A blocker is satisfied once it is closed (`cmd/launcher/internal/waves/blocker.go`,
`Readiness.Ready`).

Sub-issues (`/parent`, `/sub_issues`) are read for context, not gating
(`connectors/github/reads.go` `subIssues`).

**spindrift's own polling, the baseline gale replaces:**

- The daemon's GitHub Demand probe runs every **60 s** (`cmd/launcher/internal/forge/github/demand.go`,
  `demandProbeInterval`). The `DAEMON_PROBE_INTERVAL` knob overrides it.
- The probe is a REST count with `If-None-Match` on page 1, sorted `updated desc`. The sort
  is "load-bearing", because relabelling an old issue bumps its `updated_at`
  (`connectors/github/checks.go` `count`, `countQuery`).
- The probe counts *labelled* issues and does not check blockers. When issues exist but none
  can be dispatched, a "jam gate" backs off from `DAEMON_IDLE_FLOOR` (5 m) to
  `DAEMON_IDLE_CAP` (30 m) (`flagtable_gen.go`).
- gale can do better here. The dependency summary makes the "labelled but all blocked" case
  visible in the same poll, at no extra cost.

## The limits that matter (GitHub docs)

- **GraphQL primary limit.** A user gets 5,000 points/hour, and that includes PATs. A GitHub
  App installation gets 5,000/hour, plus 50 per repo over 20 repos, plus 50 per org user over
  20 users, up to 12,500. Cost is the sum of the requests each connection needs, assuming
  every `first:` is filled, divided by 100 and rounded, with a **minimum of 1**. Scalars and
  non-connection objects add nothing. Calls are limited to **500,000 nodes** and time out
  after **10 s**, and a timeout deducts extra points.
  [GraphQL rate and query limits](https://docs.github.com/en/graphql/overview/rate-limits-and-query-limits-for-the-graphql-api)
- **Secondary limits.** At most 100 concurrent requests, across REST and GraphQL. At most
  **900 points/min per REST endpoint** and **2,000 points/min for GraphQL**, where each read
  request is 1 point. At most 90 s of CPU per 60 s, of which no more than 60 s may be GraphQL.
  (Same page.)
- **REST primary limit.** 5,000 requests/hour per user, and "all of these requests"
  (PATs and apps acting for the user) "count towards your personal rate limit". An
  installation token gets 5,000/hour or more.
  [REST rate limits](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api)
- **Conditional requests.** "Making a conditional request does not count against your primary
  rate limit if a 304 response is returned and the request was made while correctly authorized."
  [REST best practices](https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api#use-conditional-requests)
  Verified live: three `If-None-Match` GETs of a label-filtered issues list each returned 304,
  and `x-ratelimit-used` stayed at 18. GraphQL is `POST`, so it has no 304 path.
- **Search.** 30 requests/min, in its own bucket. At most 1,000 results per search. The query
  text is limited to 256 characters, not counting qualifiers, and to five AND/OR/NOT operators.
  Results may be `incomplete_results` on timeout.
  [REST search](https://docs.github.com/en/rest/search/search)
- **Events API.** Supports ETag polling and honours `X-Poll-Interval` (60 s). It returns at
  most 300 events from the last 30 days, and "event latency can be anywhere from 30s to 6h".
  [REST events](https://docs.github.com/en/rest/activity/events)
- **Webhooks.** A receiver must answer 2XX within 10 s. "GitHub does not automatically
  redeliver failed deliveries." Local testing needs a proxy such as smee.io.
  [Handling webhook deliveries](https://docs.github.com/en/webhooks/using-webhooks/handling-webhook-deliveries),
  [Handling failed deliveries](https://docs.github.com/en/webhooks/using-webhooks/handling-failed-webhook-deliveries)
- **Dependencies API.** `GET .../issues/{n}/dependencies/blocked_by` exists, and the issue
  object carries `issue_dependencies_summary { blocked_by, total_blocked_by, ... }`.
  [Issue dependencies](https://docs.github.com/en/rest/issues/issue-dependencies),
  [Issues](https://docs.github.com/en/rest/issues/issues). GraphQL introspection describes
  `IssueDependenciesSummary.blockedBy` as "Count of issues this issue is blocked by" and
  `totalBlockedBy` as "(open and closed)". So `blockedBy` counts **open** blockers. Verified
  live: the REST list for `ready-for-agent` returns the summary for each issue.
- **Fine-grained PATs.** "Each token is limited to access resources owned by a single user or
  organization."
  [Managing PATs](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens)

## Options compared, with measured cost

All GraphQL costs below come from `rateLimit(dryRun:true){cost nodeCount}`, with the per-repo
fragment repeated N times. Each list asks for `first:50`, except the "lean" variant, which asks
for `first:20`.

| Shape (per Consumer: 3 label lists) | N=1 | 10 | 25 | 50 | 100 | 200 |
|---|---|---|---|---|---|---|
| Lean: `totalCount number updatedAt` | 1 | 1 | 1 | 2 | 3 | – |
| **Recommended:** + `body` + `issueDependenciesSummary` | 1 | – | – | 2 (7,500 nodes) | 3 (15,000 nodes) | 6 |
| Full: + nested `blockedBy(first:10){state}` | 1 | 10 | 26 | 52 | 103 | – |

- A real 100-Consumer recommended query took about 1.8 s wall time. With bodies it returned
  about 830 KB, because the sample repo was large. The lean variant took about 1.4 s.
- The nested `blockedBy` connection raises the cost about 35 times, since it is counted per
  potential issue. The summary gives the gating answer for free.
- Resolving body refs costs 1 point for 100 aliased `repository{issue(number:){state}}` reads
  (dry run: cost 1, nodeCount 0).

**1. Batched GraphQL (recommended).**
- Cost is **≈0.03 pt/Consumer/poll**. It is the same whether or not anything changed.
- At 60 s, 100 Consumers use 180 pt/h (3.6%), 500 use about 900 pt/h (18%), and 1,000 use
  about 1,800 pt/h (36%).
- The secondary limit counts 1 point per request, so one request per 50 Consumers per minute
  is negligible.
- It returns bodies and the open-blocker count in one round trip, and cross-owner Consumers
  fit in one query if the token can see them.
- Downside: there is no 304, so you pay a little on every poll.

**2. REST with conditional requests.**
- You need 3 requests per Consumer per poll, because REST `labels=` is an AND filter and
  cannot OR the three labels.
- An unchanged poll costs **0** primary. A changed list costs 1 (plus pages). In steady
  state that is very cheap.
- But every 304 still counts as a request against the **900/min per-endpoint secondary limit**.
  The docs do not exempt 304s, and all these calls share the `/repos/{o}/{r}/issues` endpoint.
  At 60 s that caps out near 300 Consumers. Latency also grows with N round trips, against
  one for GraphQL.
- You need the ETag cache plus a periodic unconditional refresh. spindrift uses `fresh`
  when a count is contradicted.
- It is not known whether a blocker closing changes the *dependent's* list ETag. The summary
  is in the payload, but closing a blocker may not bump the dependent's `updated_at`. This is
  **unverified**, because testing it would mean mutating issues.

**3. Search API (`is:issue is:open label:ready-for-agent,agent-research,agent-recover-trigger repo:a repo:b …`).**
- One request can span many repos or a whole `user:` or `org:`. It sits in its own
  30/min bucket and spends no core points.
- Rejected as the primary mechanism:
  - the index lags behind writes;
  - `incomplete_results` can drop matches;
  - there is a hard cap of 1,000 results;
  - the label OR loses per-queue `totalCount`;
  - it returns no `issue_dependencies_summary` guarantee beyond the issue object.
- It is reasonable as an occasional "is there anything anywhere?" check, not as the
  scheduler's source of truth.

**4. Events API / webhooks.**
- Events: the documented latency of 30 s to 6 h disqualifies them.
- Webhooks are the cheapest of all, at zero polling. But they need a publicly reachable
  receiver (or a relay such as smee.io, or a tunnel), and GitHub never redelivers failed
  deliveries automatically. A single host that may sit behind NAT therefore still needs a
  polling sweep for correctness.
- Treat webhooks as an optional later *accelerator* that triggers an immediate GraphQL poll
  of one Consumer, behind the same polling seam. Do not treat them as the source of truth.

## Recommended design

1. **Poller seam.** Have one `WorkSource` per tracker backend (the map keeps non-GitHub
   trackers behind a seam). Its GitHub implementation runs one GraphQL query per chunk of
   **≤50 Consumers**. Chunks keep node counts and the 10 s timeout far away. Run chunks
   sequentially, not concurrently.
2. **Per Consumer, per poll**, read the three label lists. Use each Consumer's *configured*
   dispatch label and route labels, which come from its spindrift config, rather than
   hard-coding `ready-for-agent`. Order by `UPDATED_AT DESC`, with `first:50`. Read
   `totalCount`, `number`, `updatedAt`, `body` and `issueDependenciesSummary { blockedBy totalBlockedBy }`
   (recover: `number updatedAt` only).
3. **Gating, mirroring spindrift's precedence:**
   - if `totalBlockedBy > 0`, the issue is blocked iff `blockedBy > 0`;
   - otherwise, parse the body with spindrift's grammar and resolve any refs. Batch them into
     one aliased `issue(number:){state}` query per poll, at 1 point per 100 refs, cross-repo
     refs included. Cache closed refs, because closed is terminal enough to cache.
4. **Cadence.** Poll every **60 s**, which matches spindrift's GitHub default. Back off a
   Consumer to 5 m after repeated errors. The budget allows 30 s or faster for 100 Consumers,
   but Runs take minutes, so 60 s is plenty.
5. **Authority.** gale's poll is a *scheduling hint*. The `spindrift` CLI still re-reads and
   claims the issue. If a Run finds nothing, gale should force a fresh poll of that Consumer,
   not loop.
6. **Budget guard.** Read `x-ratelimit-remaining` and `x-ratelimit-reset` from each response.
   Slow the cadence when the remaining budget falls below a threshold, because Runs share the
   bucket (see below).

## One token per Consumer, or a gale-wide read token?

**Use a gale-wide read token.**

- Rate limits are per *user*, not per token. "All of these requests count towards your
  personal rate limit of 5,000 requests per hour", and GraphQL is likewise "per user. This
  includes requests made with a personal access token" (docs above).
- So N repo-scoped PATs from one Operator give N × 0 extra budget. They also force N separate
  queries, which removes the batching win, because each token sees one repo.
- Worse, those PATs are the same bucket the Consumers' Runs (merge gate, labels, PRs) spend.
  Polling with them competes directly with Run traffic.
- spindrift's per-Consumer PATs stay what they are: Box and Run credentials, which the
  spindrift README asks to be scoped to one Target repo. gale should not reuse them to poll.

Token shape:

- **v1:** one fine-grained PAT with **Issues: read** and **Metadata: read** on the Consumer
  repos. A fine-grained PAT covers one resource owner only. Consumers under several owners
  need one read token per owner, and gale then batches per owner. A classic PAT with `repo`
  scope spans owners but is over-broad.
- **Better, when budget matters:** a GitHub App installation token. Its budget is separate
  from the Operator's personal bucket and grows by +50/hour per repo over 20, up to 12,500.
  It also gives read-only, repo-selectable access. It is one installation per owner, too.
  This is also the route to webhooks later.

## Open / unverified

- Whether closing a blocker changes the dependent issue's `updatedAt` or the REST list ETag.
  The recommended design does not depend on it: GraphQL re-reads `blockedBy` on every poll.
- Whether REST 304s count toward the 900/min per-endpoint secondary limit. The docs are silent;
  the design above assumes they do.
- Where gale reads each Consumer's configured dispatch label and routes. That depends on the
  spindrift CLI surface ticket.
