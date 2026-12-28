# Forgejo is polled by diff into an in-memory picture, one loop per Forge

Forgejo has only REST: no GraphQL, no ETags, and no bulk dependency reads. If gale polled it the way it polls GitHub, each poll would cost the repo, the branch, one list per label (because `labels=` ANDs labels and returns every open issue when the repo lacks one), and one `/dependencies` per issue. That is about 15 requests per Consumer per minute, which exhausts Codeberg's 2000 per 600 s at about ten Consumers.

Instead, gale holds each Forgejo Consumer's open issues in memory, with their labels and bodies, and keeps that picture current by diff. It is never persisted (R-POL-4), and Queues are worked out from labels on gale's side.

- **Build:** a full paged `GET /issues?state=open&type=issues` on start, every 30 minutes for each Consumer (spread out), after a failed poll of that Consumer, and when its Forge comes back from **Down**.
- **Diff:** each poll makes one `GET /issues?state=all&type=issues&since=<T>`, where `T` is the previous poll's server `Date` minus a few seconds. `since` filters on `updated_unix` and includes the boundary, so overlap only repeats issues. Forgejo bumps `updated_unix` on label, body, state and dependency changes, and a dependency change bumps both issues.
- **Branch tip:** each poll makes one `GET /branches/{default}`. `GET /repos/{o}/{r}` runs only on build or after a 404/401, and tells a renamed default branch apart from an **Unreachable** repo.
- **Native blockers:** `/dependencies` is read only for a Queue issue that is new or whose `updated_at` changed. A blocker in any watched repo is known closed from that repo's diff. Any other blocker on the Forge costs one `GET /issues/{n}` per poll, only while it blocks a Queue issue. A blocker the credential can't see ("HIDDEN") counts as open.
- **Body references and ended Runs' issues** are answered from the picture: an issue that isn't open there counts as closed.
- **Open-PR files** for the touch gate are fetched at pick time, cached by head SHA, and not polled.

Each Forge polls in its own loop with its own timer, health and admission pass, so a slow or Down instance never delays GitHub or another Forge. A tick is skipped while the previous poll is still running. At most 4 requests are in flight per Forge. The interval starts at 60 s and stretches so polling uses at most half of a published `RateLimit-Policy`, leaving the rest for Runs on the same token or IP. A 429 means honouring `Retry-After` when it is sent, and otherwise doubling the interval. The current interval is shown in `status`, with a warning past about 5 minutes. In steady state each Consumer costs about 2 requests per poll, so about 50 Codeberg Consumers fit at 60 s.

A Forge that answers no request at all (timeouts, connection errors or only 5xx) is **Down**: a condition of the Forge, not of its Consumers' credential or reach. Its Consumers keep their last known Queues, no new Runs start for them, and it clears on the next good poll.

## Considered Options

- **One request per label list per poll, like GitHub's query shape.** Rejected: about 7 requests per Consumer before blockers, plus a label-list guard against the undefined-label quirk.
- **One gale-wide poll tick across all Forges.** Rejected: the slowest instance would set the pace for everyone.
- **A fixed or Operator-set interval.** Rejected: rate limits vary by instance, and Codeberg's is per IP or per token (unverified), so gale has to fit the budget it is given.
- **Marking every Consumer Unreachable when an instance is down.** Rejected: Unreachable means the credential can't see one repo, which is the wrong diagnosis.
