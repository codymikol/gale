# Where spindrift keeps Run state, and which daemon duties gale takes over

Research for the ticket "Where does spindrift keep Run state, and which daemon duties does gale take over?" (map: "Map: gale, an orchestrator for spindrift Runs").

**Source:** [jordansmall/spindrift](https://github.com/jordansmall/spindrift) at commit `99acc6e390204b10a25f1dc84399e9b47623bced`. Every path below is relative to that tree. `ref.md:N` means `docs/reference.md` line N.

## Answer in brief

- **The tracker is the record of a Run.** The labels (`ready-for-agent` → `agent-in-progress` → `agent-complete` / `agent-failed` / `agent-ambiguous-spec`) are the dispatch state, and the claim is a label swap. Everything else sits in the Consumer checkout's `.spindrift/` directory, which is resolved from the launcher's working directory. It holds the outbox bundles, per-issue claim locks, recover attempt records, Pass logs and the Dispatch Records SQLite file. The PR (draft/ready, CI, merged) is the third piece of state.
- **The launcher does nearly all the Run logic, not the daemon.** Readiness against blockers, the touch-set overlap gate, cross-family filtering, the claim, the merge gate, settle and recover eligibility all run inside each `spindrift <kind>` child. The daemon is a driving loop around it. It handles slots, pins each child to a revision, probes Demand, orders kinds, passes the discovery baton, runs the late-merge sweep, and keeps the lock, status file and event stream. It also handles self-update and halts.
- **gale should drive the same CLI children and keep the labels as the source of truth.** gale's own store should hold scheduling and observation state only: slots, children, events, logs. The labels and `.spindrift/` remain the record of a Run.

## 1. Where Run state lives

### 1a. Issue Tracker labels: the dispatch state

| Label | Meaning | Who sets it |
|---|---|---|
| `ready-for-agent` (`LABEL`) | Dispatchable; the only label discovery queries | Human |
| `agent-in-progress` | Claimed: a Box is running, CI is polling, or landing (rebase / conflict-resolve) is still in flight | Launcher claim |
| `agent-complete` | Landing settled: green and `MERGE_MODE` done, or already-resolved | Launcher settle |
| `agent-failed` | Box failed, CI red after fixes, relay or draft-PR exhausted, unreviewed, etc. | Launcher settle |
| `agent-ambiguous-spec` | Pre-implement gate halted on a contradictory spec | Launcher settle |
| `agent-trigger` | CI entry point (`agent-dispatch.yml`) | Human |
| `agent-recover-trigger` | Operator asserts no live runner owns this issue: adopt its PR and re-gate | Human |
| `agent-research`, `agent-research-in-progress`, `agent-research-failed`, verdict labels | Research family, independent of work | Human / launcher |
| `agent-recoverable` | `Recoverable` state (push-only `local` forge) | Launcher |

Sources:
- Lifecycle diagram and rules: `ref.md:6977-7243`.
- Label names: `lib/labels.nix` (research family at lines 72-84, `agent-recoverable` at 216, `agent-recover-trigger` at 272).
- Canonical states (`Dispatchable`, `InProgress`, `Complete`, `Failed`, `Recoverable`, `Ambiguous`) and how each tracker maps them: `CONTEXT.md:808-838`.

Key facts:
- **The claim is a blind label swap.** `LabelClaimer.Claim` calls `TransitionState(num, Dispatchable, InProgress)`, and a concurrent claimant gets `ErrAlreadyClaimed`, which is treated as a skip (`cmd/launcher/internal/waves/claimer.go:33-50`). The daemon docs say the protocol has "no precondition against a concurrent claimant" (`ref.md:12848-12856`).
- **Re-running dispatch is safe because of the labels.** Discovery matches only `ready-for-agent`, so in-progress issues are never re-selected (`ref.md:6999-7003`).
- **A bare `agent-in-progress` carries no liveness signal and is never adopted automatically** (`ref.md:7219-7234`, `ref.md:8823-8845`).
- **The swaps are best-effort.** A killed launcher can strand an issue on `agent-in-progress` (`ref.md:8823-8830`).

### 1b. The Consumer checkout's `.spindrift/` directory (host side)

Every path is `<pwd>/.spindrift/...`, where pwd is the directory the launcher runs in (`cmd/launcher/internal/hostpaths/hostpaths.go:1-58`). For gale, that directory is the Clone.

| Path | What it is | Source |
|---|---|---|
| `outbox/<key>/seam.bundle` | Git bundle of a read-only Box's branch, waiting for the host to relay it. The work survives a failed relay. | `hostpaths.go:8-16`; `cmd/launcher/internal/recoverrecord/recoverrecord.go:51-59`; `ref.md:7099-7107` |
| `logs/issue-<n>.lock` | Per-issue **host claim**: a non-blocking `flock`. The kernel drops it when the holder dies, so it never goes stale. This is the liveness proof that recover relies on. | `cmd/launcher/internal/dispatch/claim.go:16-50`; `ref.md:7228-7234` |
| `logs/issue-<n>.recover.json` | Recover attempt record: `count`, `last`, `bundle` hash, `gave_up`, `last_error`. Drives backoff and give-up. | `recoverrecord.go:25-117` |
| `logs/issue-<n>.log`, `-fix-<k>.log`, `-conflict-resolve.log`, `.prior-run.N` | Pass logs. The launcher re-scans them for `SPINDRIFT_OUTCOME` lines. Recover, usage accounting and outcome resolution find them by these fixed names. | `ref.md:7187-7198`; `ref.md` "How `box` and `settled` reach the stream" (~14740-14755) |
| `logs/issue-<n>.warnings` | Settle warnings | `ref.md:7190-7198` |
| `logs/daemon/<start>-slot<N>-<kind>.log` | Daemon child log (stdout/stderr of the child). Never pruned. | `ref.md:14673-14696`; `cmd/launcher/internal/daemon/pool.go:661` |
| `logs/freshness-stale-rev`, `logs/*.audit.jsonl` | Freshness guard; connector audit | `cmd/launcher/internal/freshness/guard.go:40`; `cmd/launcher/internal/connectorrecord/connectorrecord.go:60` |
| `dispatch-records.db` | SQLite store of Dispatch Records (who claimed what, revision, cost, settle reason). Read by `spindrift stats` and the butler. | `hostpaths.go:55-58`; `CONTEXT.md` **Dispatch Record**; `cmd/launcher/internal/dispatchrecord/store.go:324` |
| `late-merge-sweep.lock` | Lock plus timestamp keeping late-merge sweeps at least 15 minutes apart | `hostpaths.go:40-45`; `ref.md:12828-12845` |
| `credentials/`, `mirror-*/`, `mirror-*.lock` | Per-process credential dir and host-seeded mirrors. Lock-guarded, and swept on the next start if a crashed launcher left them. | `hostpaths.go:18-33`; `ref.md:6203-6212` |
| `accum.git`, `issues/` | Local forge accumulation repo and local tracker (out of gale v1 scope) | `cmd/launcher/internal/forge/local/strategy.go:68` |
| `nix-var-snapshot`, `nix-gcroots`, `nix-host-prebuild.lock`, `registry-probe-cache.json` | Runtime caches (bwrap / OCI) | `cmd/launcher/internal/runner/bwrap/generation.go:54-69`; `cmd/launcher/internal/runner/oci/registryprobecache.go:57` |

**Daemon-only files** live in the checkout's *git dir*, not `.spindrift/`: `spindrift-daemon.lock`, `spindrift-daemon.status` and `spindrift-daemon.events` (`cmd/launcher/internal/daemon/lock.go:19`, `status.go:22`, `events_file.go:17`; `ref.md:12922-12960`, `ref.md:13222`, `ref.md:14656-14671`). gale replaces these with its own state.

**Image realize lock** at `<TMPDIR>/spindrift-image-<hash>.lock` is host-wide and keyed by image reference. It serializes cold image builds across Consumers that share an image (`ref.md:12957-12990`).

### 1c. In-Box state (lost when the Box dies)

The run-state handoff between passes (`RunState`: slices, last verdict, scout brief path, findings) is a temp file *inside the Box*. Its own comment says it is "written to a tmp file outside the repo" (`cmd/launcher/internal/runstate/runstate.go:12-16`). It does not survive a Box crash and is not something gale can resume. The only durable outputs of a Box are its pushed or bundled branch, its Pass log and its `SPINDRIFT_OUTCOME` line.

### 1d. Code Forge state

The `agent/issue-N` branch, the draft or ready PR, its CI status, and whether it merged. Dependency readiness keys off **the blocker's PR actually being merged**, not off `agent-complete` (`ref.md:7053-7054`; `cmd/launcher/internal/waves/blocker.go:95-108,185-241`). The touch-set gate also reads open PRs' changed files (`ref.md:6036-6051`; `cmd/launcher/internal/waves/touches.go:14-89`). The PR body's `Closes #N` closes the issue (`ref.md:6158-6159`).

## 2. What is safe to re-run if gale crashes or restarts mid-Run

Base this on what the launcher already tolerates:

- **Re-invoking `spindrift dispatch` or `research` is always safe.** Discovery skips anything already `agent-in-progress` (`ref.md:6999-7003`). A concurrent claim loser just skips (`claimer.go:33-50`).
- **Never auto-reset a bare `agent-in-progress`.** It cannot tell a stranded issue from one a live runner (gale's own surviving child, CI, or a human) is still committing to. Adopting it risks force-pushing or merging over in-flight work (`ref.md:7219-7224`, `ref.md:8827-8832`, issue #600). After a restart, gale must therefore find out whether its own children are still alive. The test is whether the per-issue `flock` is still held: `.spindrift/logs/issue-<n>.lock` under the Clone (`dispatch/claim.go:22-27`).
- **Recover is the safe adoption path.** It works under these rules:
  - Bare `spindrift recover` touches only `agent-failed` issues that have a relayable outbox bundle, a genuine `status=ready` self-report, no open PR, and a host claim it can take (`ref.md:7225-7234`).
  - With `agent-recover-trigger`, it adopts the open PR and re-gates it.
  - It never downgrades an `agent-complete` (`ref.md:7235-7243`).
  - Attempts are bounded by `MAX_RECOVER_ATTEMPTS` with backoff in `issue-<n>.recover.json` (`recoverrecord.go:91-117`).
  - Running recover repeatedly is idempotent.
- **Stop children gently and in two stages.** A child launcher treats SIGTERM/SIGINT as two stages:
  - **First signal (drain):** start nothing new, and let in-flight Boxes finish *and settle*, CI wait included.
  - **Second signal (abort):** reap the Boxes and release their issues back to `ready-for-agent`, never to `Failed`. Pushed branches and PRs stay, and a comment links them.
  - Both exit 7 (`ref.md:12305` table, `ref.md:12400-12430`; `CONTEXT.md` **Stop signal** / **Abort signal**).
  - A gale restart that SIGKILLs children instead strands issues on `agent-in-progress`. Child processes should therefore not die with gale. The daemon hands children their log file directly, so "a daemon killed outright does not take its children down" (`ref.md:14673-14678`). gale should do the same, using separate process groups and no pipes that must stay open. On restart it should re-attach by checking the claim locks.
- **`.spindrift/` must persist and stay per-Clone.** Outbox bundles, recover records, claim locks and Pass logs are the inputs recover needs. Wiping or re-cloning the Clone while a Run is unsettled loses stranded work. Every child for a Consumer must run with the Clone as its working directory, because `.spindrift` is resolved from pwd.
- **The late-merge sweep is safe at any time.** It only observes, and the timestamp file throttles it (`ref.md:12828-12845`; `CONTEXT.md` **Reconcile**).

## 3. Daemon duties gale inherits

The daemon is `cmd/launcher/daemon` plus `cmd/launcher/internal/daemon`, documented at `ref.md:12658-14820`. Each child it starts is:

```
nix run git+file://<repo>?rev=<pinned>#<DAEMON_APP> -- <kind> --max-jobs 1 --max-parallel 1 [--base-branch <b>]
```

with `SPINDRIFT_REPORT_FD=3` and `SPINDRIFT_DAEMON_POOL_CHILD=1` in its environment (`cmd/launcher/internal/daemon/command.go:101-131`).

### Duties gale must re-implement

1. **Pool and concurrency.** One slot runs one single-Box child; `MAX_PARALLEL` is the cap (`ref.md:12799-12826`). gale replaces this with capacity-driven slots across Consumers, sized from each flake's Box resources.
2. **Revision pinning.** Each slot fetches the `BASE_BRANCH` tip (fetch only, never pull) and pins its child to it. Concurrent resolutions share a single fetch in flight (`ref.md:12722-12745`). In gale this applies to the Clone.
3. **Demand polling (this covers "research polling").** The daemon counts each kind's dispatchable label cheaply instead of spawning children to find out:
   - github: one conditional, ETag'd request every 60 s.
   - forgejo: `X-Total-Count`, every 3 m.
   - The count is advisory: the child still discovers and claims.
   - Sources: `ref.md:13679-13700`; `CONTEXT.md` **Demand**; `cmd/launcher/daemon/demand.go`.
   - Research is just another kind whose Demand is the count of `agent-research`. gale owns this polling and can batch it across repos, as the map requires.
4. **Start budget.** A kind may have at most `Ready` minus already-starting children in discovery at once (`ref.md:13824-13840`; `CONTEXT.md` **Start budget**).
5. **Kind ordering.** `recover` runs first; then research or work depending on `RESEARCH_RESERVATION`; the butler runs last (`ref.md:13492-13565`, `ref.md:13591-13608`).
6. **Recover kind, auto-recovery of stranded outbox bundles.** Every 20 s the daemon:
   - scans `.spindrift/outbox/*` on the host filesystem, using `recoverrecord.Eligible` for Due/backoff;
   - leaves out issues a live child is working;
   - starts a bare `spindrift recover` child when anything is eligible;
   - backs off on an exit 2 (`ref.md:13529-13565`; `cmd/launcher/daemon/demand.go:239-320`).

   It is enabled only on an `OutboxRelayCapable` forge (github or forgejo) (`ref.md:12672-12686`).
7. **`agent-recover-trigger` pickup.** The daemon counts open issues with that label next to the outbox bundles, so the label works without the `agent-recover.yml` workflow. The child (`recoverQueueOne`) takes the oldest labeled issue first, clears the label, claims, and adopts the PR (`ref.md:13566-13590`; `cmd/launcher/recover_queue.go:27-60`). gale counts the label as part of its polling and starts `spindrift recover`. It should note the race with the workflow if both are installed (`ref.md:13582-13589`).
8. **Discovery baton.** Only one issue-keyed child may be between start and "announced a Box" at a time. Without this, two children list the queue together, both claim the same issue, and the loser rotates the winner's log aside (issue #3633). That makes the winner's settle read an empty log and park a green run as `agent-failed` (`ref.md:12848-12920`). gale needs the same serialization **per Consumer**: it applies per Clone, because the logs are per `.spindrift`. Release the baton on the child's `box` report record or on child exit.
9. **Late-merge sweep.** The daemon runs `__late-merge-sweep` every 15 minutes, outside the slots. Pool children skip it because of `SPINDRIFT_DAEMON_POOL_CHILD` (`ref.md:12828-12845`; `command.go:20-34`). If gale sets that marker it must run the sweep itself. If it doesn't, each child sweeps at its end, throttled by the timestamp file.
10. **Report-pipe consumer.** The daemon reads JSON records on fd 3: `box` (issue, phase, pass_log, record_id), `settled` (pr_url, record_id, note), `model`, `ci_wait`, `image_build` (`ref.md:14703-14800`; `cmd/launcher/internal/report`). This is gale's live feed for the web app, and it needs no log scraping.
11. **Child environment hygiene.** Strip knobs that the input document sets. A stray non-secret knob in the child's environment makes it exit 6 (config-invalid). Send `BOX_SIGNAL_CARRIER` as a flag (`ref.md:13071-13100`; `command.go:68-150`).
12. **Exit-code interpretation and failure handling.** The exit codes are 0 work, 2 empty, 3 none dispatchable, 4 stale, 5 host-tainted, 6 config-invalid and 7 stopped (`ref.md:12297-12310`; `cmd/launcher/internal/exitcode`). The daemon also applies per-kind idle backoff, an unclassified-failure breaker, and halts (`ref.md`, **Failures** ~13878; `internal/daemon/backoff.go`, `breaker.go`).
13. **Graceful stop and abort forwarding** (see §2), plus the startup doctor preflight (`ref.md`, **Startup preflight** ~13151).
14. **Self-change halt and restart in place** (`ref.md:13914-14162`). gale is a separate binary, so this mostly drops out. gale still pins children per revision, so a merged change to the launcher takes effect at the next child.
15. **Observability files.** Instance lock, status file, events file and child logs (`ref.md:12922-12960`, `13222`, `14580-14696`). gale replaces these with its own store and web app. It still needs some exclusion so that no other `spindrift` daemon drives the same Clone.
16. **Awake window**, optional (`ref.md` ~14526).

### Duties gale gets free by invoking the CLI (stay in the child)

- **Blocker readiness.** Native dependencies or `## Blocked by`; ready means the blocker's PR merged or the issue closed (`cmd/launcher/internal/waves/blocker.go:24-108`; `CONTEXT.md` **Readiness**, **Wave**). The daemon never checks blockers itself.
- **Touch-set overlap gate.** Declared `## Touches` plus in-progress PRs' changed files; the default is `defer` (`ref.md:5994-6051`; `cmd/launcher/internal/waves/touches.go:35-89`). The gate is built from the tracker's in-progress set, which is why "nothing coordinates which issue each slot picks up, and nothing needs to" (`ref.md:12815-12822`).
- **Cross-family filter.** Work skips issues that carry research's in-progress label, and research does the reverse (`ref.md:13610-13640`).
- **Claim, merge gate, self-heal, settle, label swaps, recover eligibility** (`ref.md:6052-6160`, `6977-7243`).

**Caveat on pre-picking an issue.** If gale picks the issue itself and runs selective `spindrift dispatch <n>`, the label filter is bypassed. Blocker eviction still holds (`cmd/launcher/selective.go:17-21,44`). The overlap gate does not appear in that path, and on a claimed `--issue-number` path it writes a blocked-claim marker instead (`ref.md:6015-6019`). The simplest course is to start *kind* children without an issue number, as the daemon does, and let the launcher discover and claim.

## 4. Source of truth: gale or spindrift's labels?

**spindrift's labels, plus the Clone's `.spindrift/`, should stay the source of truth for Run state. gale's store should be a derived cache and scheduler log.** The reasons:

1. **Other writers can't be removed.** CI workflows (`agent-dispatch.yml`, `agent-recover.yml`), humans re-labelling to retry, and hand-run `spindrift` all read and write the labels. spindrift's design is that independent claimants coordinate *through the tracker* and that "daemon-side bookkeeping of who's working what would only be a second copy of that state to keep in sync" (`ref.md:12815-12826`).
2. **The launcher, which gale does not replace, reads the labels.** Discovery, the claim, the overlap gate, cross-family filtering and recover all decide from labels and PR state. A gale-side truth that disagreed with the labels would be ignored or contradicted by the children.
3. **Liveness already has a correct local mechanism.** The kernel-dropped `flock` claim under `.spindrift/logs/` gives it, and gale should read it rather than invent its own.
4. **The map's constraint** is that gale drives each Consumer's own `spindrift` CLI.

gale *owns*:
- slot and capacity allocation;
- which child runs for which Consumer and kind;
- child PIDs and log paths;
- Demand counts and backoff;
- the event history fed by the fd-3 report records;
- Operator intents, such as pause or a stop request.

gale should reconcile its view from labels, PR state and the claim locks after any restart, and never write a dispatch label except through the CLI (`recover`, or the documented manual re-label that an Operator triggers).

## Open points for later tickets

- Whether gale sets `SPINDRIFT_DAEMON_POOL_CHILD` and runs the late-merge sweep itself, or lets children sweep.
- The baton is per Clone. Confirm whether the image realize lock (TMPDIR, keyed by image) contends across Consumers that share a spindrift image.
- The fd-3 record schema is "first cut", with no versioned contract beyond tolerance for unknown events. This bears on the "spindrift version drift" item in the map.
