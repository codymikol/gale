# One deep Forge seam, with a generic Poller per Forge

GitHub and Forgejo sit behind one `Forge` trait in `src/forge/`, with a `GitHub` and a `Forgejo` adapter. There is one adapter instance per stored Forge, and it carries the Forge's name and base URL. The seam is deep: the adapter answers in gale's terms, not in its API's query shapes, because the two forges differ most in exactly what the seam hides (batching versus diffing, token grouping, where blockers come from).

The interface:

- **`observe(consumers)`** returns, per Consumer, the default branch tip, its Reach, and its open issues with labels, bodies and native-blocker state, plus one health for the whole Forge: Ok, Failing, Stopped (its gale credential failed) or **Down**.
- **`states(refs)`** answers whether issues named by body references are open.
- **`touches(asks)`** returns bodies and open-PR files for the touch gate. The forge-neutral loop calls it every poll. Each adapter decides how fresh its answer is: GitHub asks every time (R-RUN-2), and Forgejo answers from a cache keyed by head SHA (ADR 0014).
- **`relabel(repo, issue, add, remove, create)`** is the only write. `create` is set only for `agent-startup-failed`, and the adapter creates that label when it is missing.
- **`run_forge(consumer)`** gives a Run its token Secret name, its resolved Forge credential (ADR 0013's order), any refresh file, its spindrift flags, and the clone URL and askpass user.
- **Its gale credential:** `test()`, `view()` and `changes()`.
- **`issue_url(repo, n)`**, and the Forge's name for user-facing wording.

Behind the GitHub adapter: GraphQL batching, grouping Consumers by App installation, the 401 re-resolve, minting and refresh files, the App tier of the Forge credential, and expiry warnings. Behind the Forgejo adapter: ADR 0014's diff picture, pacing by rate limit and 429s, guarding against duplicate labels, and the PR-files cache.

Forge-neutral, shared by both:

- **The generic Poller:** `poll.rs` becomes a generic Poller, one instance per Forge, paced by the adapter's `next_interval()`. It handles the parts around the Queue: building Queues, Unreachable bookkeeping, fetching on a new tip, events and per-Forge `status.poll`.
- **List membership:** which of dispatch, research, recover, failed and in progress an issue is in is worked out from its labels on gale's side, for both forges. GitHub may still query per list, but it returns the union.
- **Admission:** each Forge runs its own admission pass after its poll. All passes take capacity through one gale-wide, serialised lock, so a slot goes to whichever pass runs first.
- **Credentials:** a forge-neutral Token holder (Command or Value, held in memory, re-resolved once on a 401). A Forgejo gale credential is only that. GitHub adds the App on top.
- **Body references:** parsing is scoped to the Consumer's Forge. `#n` and `owner/name#n` always count. The URL form counts only under that Forge's base URL, and a URL pointing to another Forge is not a reference at all.

Tests of the Poller and admission use an in-memory `Forge` adapter. Each HTTP adapter is tested against its own HTTP fake.

## Considered Options

- **A shallow trait mirroring today's `GitHub` methods (`poll`, `resolve`, `touches`, `reachable`).** Rejected: Forgejo would have to fake GraphQL-batch answers, and token grouping and the 401 retry would stay in the loop, though only GitHub has installations.
- **Moving GitHub's touch-sets to pick time as well, so both forges behave the same.** Rejected: it would change GitHub's behaviour (R-RUN-2) for no gain. The timing stays inside each adapter.
- **One gale-wide admission pass over every Forge's last known Queues.** Rejected: it would amend ADR 0014's per-Forge loop. Greedy admission (ADR 0003) was never fair across Consumers anyway.
- **Treating another Forge's issue URL as an unresolvable blocker.** Rejected: Consumers whose issues span forges are out of scope, so such a link is just a link.
