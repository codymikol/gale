# gale v1: Product Requirements

**Status:** accepted · **Date:** 2026-12-20
**Sources:** the wayfinder map ([gale, an orchestrator for spindrift Runs](https://github.com/codymikol/gale/issues/1)) and its closed tickets, [ADRs 0001–0012](adr/), and [`GLOSSARY.md`](../GLOSSARY.md). Words in **bold** that are capitalised (Run, Consumer, Prepare…) are glossary terms and mean exactly what the glossary says.

This document says **what** gale v1 does and how we will know it works. The ADRs say **why** the hard-to-reverse choices were made. Where a requirement follows from an ADR, it links to it instead of repeating it. Each requirement has an id (`R-…`) so implementation tickets can point at it.

---

## 1. Problem

[spindrift](https://github.com/jordansmall/spindrift) runs coding agents against a GitHub repo's issues, inside sandboxed **Boxes**. Each repo that uses it (a **Consumer**) runs its own spindrift daemon. An Operator with many Consumers on one machine therefore has many daemons:

- **Each daemon sizes itself alone.** None of them knows what the others are using, so the host is either under-used or overcommitted.
- **No single place shows what is running,** what is waiting and why, or what needs a human.
- **Controlling a Run** (stop it, cancel it, retry it) means finding the right daemon and the right shell.

## 2. Product

**gale** replaces the per-Consumer daemons with one service. It schedules and controls **Runs** for many Consumers on one **Host**, for one **Operator**, and offers a web app to watch and control them. gale drives each Consumer's own `spindrift` CLI. It does not use spindrift's daemon or its Go dashboard.

### 2.1 Who it is for

One **Operator**: a developer running spindrift for several repos (their own, their employer's, open source) on one workstation or server. They are comfortable with Nix, GitHub and a terminal, and want to see at a glance what needs them.

### 2.2 Goals

1. **Fill the host safely.** Launch as many Runs as declared memory allows, never more ([ADR 0003](adr/0003-greedy-launch-within-capacity.md)).
2. **One screen** shows every Consumer's issues, what is running, what is blocked and why, and what needs the Operator.
3. **Control from the browser:** Run next, Stop, Cancel, Force kill, Retry, Recover, Pause and Resume.
4. **Never harm a Run by accident.** Restarting or upgrading gale never kills a Run ([ADR 0006](adr/0006-gale-supervises-runs-through-files.md), [ADR 0012](adr/0012-gale-runs-as-a-user-service-that-never-kills-its-runs.md)), and gale writes only one label ([ADR 0002](adr/0002-gale-owned-terminal-label.md)).
5. **Keep secrets secret.** No Secret value ever reaches the browser, a log or gale's database ([ADR 0005](adr/0005-gale-resolves-secrets-and-holds-them-in-memory.md)).
6. **Rule nothing out** for multi-host or multi-user later ([ADR 0008](adr/0008-runs-go-through-a-host-seam.md), [ADR 0009](adr/0009-authentication-lives-outside-gale.md)).

### 2.3 Fixed constraints

- The backend is Rust (tokio + axum, `rusqlite`).
- The frontend uses plain Custom Elements, Shadow DOM and ES modules: no framework, no bundler and no npm build. The Rust binary embeds and serves it (`rust-embed`).
- A Consumer is a GitHub repo with a spindrift Consumer flake **at its root**. gale clones it into `~/.gale/repos/<name>`. There is no flake-path setting.
- Work is found by polling GitHub.
- v1 covers the **dispatch**, **research** and **recover** Kinds.

### 2.4 Out of scope for v1

- The butler queue and Chores.
- Trackers and forges other than GitHub. Polling sits behind a seam.
- Multi-host and multi-user (RBAC). There are seams, but only one `local` Host and one Operator.
- Authentication and IdP integration. A separate service will sit in front of gale. v1 has a token stopgap ([ADR 0009](adr/0009-authentication-lives-outside-gale.md)).
- Generating a Consumer flake, and Consumer flakes in a subdirectory.
- An Awake window (a time window for launches). Each Consumer's daemon setting is not honoured either.
- Each Consumer's `RESEARCH_RESERVATION`.
- The GitHub App manifest flow. The Operator creates the App by hand.
- Refreshing a Run's token without a refresh file.
- Webhook and email notifications, and a gale-wide activity feed.

---

## 3. User stories

| # | As the Operator, I want to… | So that… |
|---|---|---|
| US-1 | install gale as a user service with one Nix module | it starts at boot and survives upgrades without killing Runs |
| US-2 | open the printed login URL and land in the app | I don't manage passwords on a loopback service |
| US-3 | give gale a GitHub credential (a Token, or an App I created) | it can poll my repos and Runs can push |
| US-4 | add a Consumer by typing `owner/name` | gale clones it, checks it, Prepares it and starts working it |
| US-5 | see every Consumer's issues grouped and filtered by state group | I can tell at a glance what's running, queued, blocked or needs me |
| US-6 | see in words why an issue isn't running | "Touch-gated: touches src/api/** overlap #403" or "waits for Capacity" explains itself |
| US-7 | open an issue and watch its Run's live log | I can follow an agent without a terminal |
| US-8 | Stop, Cancel, Force kill, Retry or Recover a Run | I can steer work from the browser |
| US-9 | push an issue to the front with Run next | urgent work goes first |
| US-10 | Pause and Resume a Consumer, or all of gale | I can take a repo out of rotation |
| US-11 | see how Capacity is split and the order candidates will launch in | the scheduler is predictable |
| US-12 | set Secrets gale-wide or per Consumer, as a Command or a write-only Value | Runs get credentials without plaintext lying around |
| US-13 | change Capacity, the overhead, the Prepare reservation, the hold wait and retention | gale fits my machine |
| US-14 | be told by the tab title and browser notifications when something needs me or a Run ends | I don't have to watch the screen |
| US-15 | see a timeline of what happened to an issue or a Consumer, and who did it | I can reconstruct events |
| US-16 | remove a Consumer | its Clone goes and its history stays |

---

## 4. Requirements

### 4.1 Consumers and Clones ([ADR 0004](adr/0004-runs-launch-only-on-a-prepared-revision.md))

- **R-CON-1:** The Operator adds a Consumer by GitHub repo (`owner/name`). gale records it at once, then clones it in the background into `~/.gale/repos/<name>`. The clone is full and non-bare. `<name>` is the Consumer's name and its id in the API.
- **R-CON-2:** After cloning, gale checks the default branch tip for a root `flake.nix` exposing spindrift's Consumer outputs. If it is missing, Add Consumer fails with that reason and gale removes the Clone. Then gale runs the first Prepare (§4.4), and Add Consumer fails if it fails, for example below the supported spindrift floor.
- **R-CON-3:** A Consumer is not ready until it has a **Prepared revision**.
- **R-CON-4:** After the first clone, gale only ever runs `git fetch`: never reset, pull or clean, because `.spindrift/` lives at the Clone root. It fetches when the poll sees the default branch's `target.oid` differ from the Clone's `origin/<default>`, with at most one fetch at a time per Consumer.
- **R-CON-5:** Fetches authenticate with the Consumer's **Forge credential**, supplied per fetch (for example through `GIT_ASKPASS`). It is never written to `.git/config` or the remote URL.
- **R-CON-6:** Per-Consumer settings: an optional cap on concurrent Runs (no limit by default), and Paused.
- **R-CON-7:** Removing a Consumer requires that it has no live Runs, and otherwise fails with an error naming them. Removal deletes the Clone and the Consumer's Prepared state and Secrets. It keeps Run rows and Actions, attributed to the removed Consumer. Its Run directories age out under normal retention (§4.13). Re-adding the same repo makes a new Consumer.
- **R-CON-8:** Label names come from the Consumer's spindrift settings (`issues.labels.*`, `issues.research.verdicts`), read during Prepare. They are never hard-coded.

### 4.2 Polling ([Cheapest way to poll GitHub](https://github.com/codymikol/gale/issues/4), [ADR 0010](adr/0010-one-gale-credential-a-token-or-a-github-app.md))

- **R-POL-1:** gale polls every 60 s with one batched GraphQL query per 50 or fewer Consumers. Consumers are first grouped by the token that serves them (one per App installation, or a single Token), then split into batches.
- **R-POL-2:** Per Consumer, the query reads:
  - the open issues in the three label-filtered lists: dispatch (the configured label plus route labels), research and the recover trigger;
  - each issue's `number`, `updatedAt`, `body` and `issueDependenciesSummary { blockedBy totalBlockedBy }`;
  - the default branch `target.oid`.
- **R-POL-3:** Native open-blocker counts come from the same payload. For issues with no native links, `depends on #N` / `blocked by #N` / `## Blocked by` references in the body are resolved by one aliased `issue(number:){state}` query per 100 refs. Ended Runs' issues the poll did not read have their state asked with the same query per Consumer, and only a closed one is hidden.
- **R-POL-4:** The poll is a scheduling hint: spindrift still re-reads and claims the issue. Poll results are not persisted.
- **R-POL-5:** A Consumer that the gale credential cannot see is **Unreachable**: it is not polled, and the condition clears on its own. If the gale credential itself fails, polling stops for all of gale, and `status` says why.

### 4.3 The Queue and the Run model ([What is gale's model of a Run?](https://github.com/codymikol/gale/issues/6), [ADR 0001](adr/0001-gale-picks-issues.md), [ADR 0002](adr/0002-gale-owned-terminal-label.md))

- **R-RUN-1:** The Consumer's labels are its **Queue**, and gale keeps no queue of its own. Each Queue item has a status:
  - **eligible**;
  - **recover**, for the recover trigger label, or `agent-failed` with an unexpected reason (R-REC-1);
  - **Blocked**, when it has open blockers;
  - **Touch-gated**, when it overlaps live work, Stranded issues or other picks;
  - **Stranded** (R-REC-4).
- **R-RUN-2:** The touch gate is gale's. It compares each pick's declared `## Touches` and open-PR changed files against those of live Runs, Stranded issues and other picks in the same pass, using a Rust port of spindrift's `glob.Overlap`. The port is tested against a fixture of spindrift's `glob_test.go` cases at a recorded rev, and a CI job fails when upstream's `internal/glob` changes ([ADR 0011](adr/0011-one-supported-spindrift-range-with-a-rising-floor.md)).
- **R-RUN-3:** A Run's states:

  ```
  starting ──► running ──► gating ──► settled(complete | failed | recoverable | ambiguous)
     │            └ phases: initial, fix-pass-N, conflict-resolve
     ├──► declined        (spindrift wouldn't claim; no label)
     └──► startup-failed  (gale labels agent-startup-failed)
  any live ──► cancelled | lost
  overlays: stopping (after 1 SIGTERM), cancelling (after 2 SIGTERMs)
  ```

  Recover Runs go `starting → gating`. gale owns `starting`, `declined`, `startup-failed`, `cancelled`, `lost` and the overlays. It observes `running`, `gating` and `settled` from the fd-3 report. Labels win on any disagreement.
- **R-RUN-4:** Three consecutive declines of the same issue are a **Startup failure**. So are spindrift missing, the flake broken, and the Footprint eval failing. For a Startup failure, gale swaps on `agent-startup-failed`, creating the label if needed. It writes no other label.
- **R-RUN-5:** Two consecutive Startup failures make the Consumer **Unhealthy**, and gale stops launching for it until the Operator resumes it. Exit 5 (host-tainted) pauses launches host-wide.
- **R-RUN-6:** Operator controls, all recorded as **Actions**:

  | Where | Controls |
  |---|---|
  | an eligible Queue item | **Run next**: front of the order. It overrides Pause and the Consumer cap, but never Capacity or the touch gate, and gets the Capacity hold straight away |
  | starting, running or gating | **Stop** (one SIGTERM: drain and settle), **Cancel** (two SIGTERMs: abort and release) |
  | cancelling past a timeout | **Force kill**: SIGKILL, then remove the Box container `agent-<hash>-issue-<N>` |
  | failed, ambiguous, startup-failed | **Retry**: re-label to the Queue's eligible label |
  | failed with an outbox bundle or an open PR | **Recover**: launch `spindrift recover <N>` now |
  | a Consumer | **Pause** / **Resume** (Resume clears Unhealthy), and **Retry prepare** on a failed tip |
  | gale as a whole | **Pause** / **Resume** (see §6, gap G-2) |

### 4.4 Prepare ([ADR 0004](adr/0004-runs-launch-only-on-a-prepared-revision.md), [ADR 0011](adr/0011-one-supported-spindrift-range-with-a-rising-floor.md))

- **R-PRE-1:** When a Consumer's tip moves, gale **Prepares** it:
  1. it reads the spindrift release (the spindrift input's locked rev in `flake.lock`, then `.release-please-manifest.json` at that rev);
  2. it evaluates the Footprint, the Driver and the label settings with `nix eval`;
  3. it runs `spindrift build`.

  Eval always comes before build. A successful build makes the revision Prepared at once.
- **R-PRE-2:** Every child gale starts (Prepare, eval and Runs) runs from the Clone root on `git+file://<clone>?rev=<sha>&allRefs=1#`.
- **R-PRE-3:** Only one Prepare runs at a time per Host, and it holds a configurable reservation against Capacity (default 2 GiB). A newer tip replaces a Prepare that is queued or evaluating. A build that has started is never cancelled.
- **R-PRE-4:** A failed Prepare is retried up to 3 times with backoff, then the revision is marked failed. A newer tip or **Retry prepare** starts it again. A failed tip makes gale keep launching on the newest Prepared revision and flag the Consumer. That is separate from Unhealthy.
- **R-PRE-5:** Prepare fails when:
  - the spindrift release is below gale's supported floor (first floor `v0.39.1`);
  - the Clone root contains `harness.env` or `harness.<driver>.env`;
  - the root flake is missing;
  - spindrift falls back to building inside a container.

  A release newer than the tested range Prepares, with no warning.
- **R-PRE-6:** Prepare records the Box image tag (OCI) or the generation (bwrap) from spindrift's `==> image '<tag>'` output. When `nixInBox` is off, it also records the closure paths from the run input document.
- **R-PRE-7: Host preconditions.** gale checks that the Host can build Linux derivations by realizing a trivial derivation at startup, every 5 minutes and before each Prepare. On a miss the Host is **No Linux builder**: nothing Prepares or launches, queued Prepares wait without spending retries, and live Runs are untouched. It clears on its own.

### 4.5 Admission and Capacity ([ADR 0003](adr/0003-greedy-launch-within-capacity.md), [How does gale decide how many Runs to admit?](https://github.com/codymikol/gale/issues/7))

- **R-ADM-1: Footprint.** A Run's Footprint is the Consumer's declared Box memory limit, evaluated per revision, plus a per-Run overhead (default 1 GiB). If the flake leaves the limit unset, gale assumes 5g and passes `--memory-limit 5g` (see gap G-1).
- **R-ADM-2: Capacity.** Capacity is the runtime's total memory minus a 512 MiB reserve, or a figure the Operator sets. It is measured from `podman info`, `podman machine inspect`, `docker info`, `nerdctl info`, or `/proc/meminfo` plus cgroup v2 for bwrap. gale never overcommits. Observed free memory below the reserve also blocks new launches. If Capacity shrinks below what is in use, nothing new launches and the app shows the over-commit.
- **R-ADM-3: Order.** Each pass sorts candidates by Run next, then Kind (recover > research > dispatch), then Dispatch priority tier, then the Consumer launched least recently, then the oldest issue.
- **R-ADM-4: Greedy walk.** gale walks the order once and launches every candidate that fits free Capacity, its Consumer's cap, Pause and the touch gate. Every candidate gets a **position** and a **verdict**, such as "waits for Capacity: needs 9 GiB, 4 free", "Consumer cap 2/2" or "Consumer Paused".
- **R-ADM-5: Hold.** If the front candidate has waited longer than the hold wait (default 10 min), gale holds Capacity for it and launches nothing past it until it fits. Run next gets the hold at once.
- **R-ADM-6: When passes run.** A pass runs after every poll, when a Run ends, and after any Operator control. There is no other timer. Each pass publishes the whole Queue as one `queue` snapshot.

### 4.6 Launching and supervising Runs ([ADR 0006](adr/0006-gale-supervises-runs-through-files.md), [CLI surface](https://github.com/codymikol/gale/issues/2), [fd-3 must be a pipe](https://github.com/codymikol/gale/issues/14))

- **R-SUP-1: Launch.** A launch runs `nix run 'git+file://<clone>?rev=<prepared sha>&allRefs=1#' -- <kind> <N> --max-jobs 1 --max-parallel 1 --no-build` from the Clone root. It adds `--yes` where needed, `--memory-limit` per R-ADM-1 and `--gh-token-refresh-file` for App-backed Runs. Settings go as flags only: knob names are stripped from the child's environment, because a knob set as an env var makes spindrift exit 6.
- **R-SUP-2: Detach.** Each Run starts under `setsid` in a shell wrapper inside `~/.gale/runs/<run-id>/`.
  - spindrift's stdout and stderr go to files.
  - fd 3 is a real pipe with `SPINDRIFT_REPORT_FD=3`, copied by a relay into `report.jsonl`.
  - spindrift's own exit status is written atomically to `exit_code`.
  - gale records the pid and its start time.
- **R-SUP-3: Tailer.** gale tails `report.jsonl` from a saved offset.
  - It processes only `\n`-terminated lines of at most 4096 bytes, and skips malformed lines.
  - EOF means "nothing new yet". Exit is known only from `exit_code`, after which gale reads to EOF once more.
  - The outcome comes from the `settled` record and the issue's labels, never from the exit code. The failure reason comes from the Dispatch Record by `record_id`.
- **R-SUP-4: Exit detection.** It is the same before and after a restart. If `exit_code` exists, the Run has exited. If there is no `exit_code` and the pid is gone or its start time differs, the Run is **Lost**. Signals are sent only after the pid and start time match. On startup gale adopts every Run that hasn't ended. A host reboot makes them all Lost.
- **R-SUP-5: Missing image.** If `exit_code == 1`, the report is empty and the last stderr line matches spindrift's missing-image text (OCI ``image absent; run `spindrift build` ``, bwrap `nix store snapshot not found`), gale:
  - counts no Startup failure or decline;
  - probes the runtime;
  - re-Prepares the pinned revision;
  - relaunches.

  A second miss right after a successful re-Prepare is a Startup failure.
- **R-SUP-6: Probe before launch.** Before every bwrap launch and every recover launch, gale checks for the recorded image or generation (the snapshot dir, or the closure paths when `nixInBox` is off) and re-Prepares on a miss. The Connector sandbox image, and `recover`'s Box image if it vanishes after the probe, may be built inside the Run. gale accepts that.
- **R-SUP-7: Pass logs.** gale hardlinks each Pass log (`.spindrift/logs/issue-<N>[-fix-K|-conflict-resolve].log`) into `~/.gale/runs/<id>/pass/` as soon as it appears.

### 4.7 Recover, Lost and Stranded

- **R-REC-1: Automatic recover.** gale launches `spindrift recover <N>` automatically for:
  - the recover trigger label;
  - `agent-failed` with an *unexpected* reason: `relay-failed`, `fix-relay-failed`, `landing-failed`, `mergeable-unknown`, `rebase-push-retries-exhausted`, the `*-check-error` reasons, and `box-failed` only when an outbox bundle exists.

  Explicit failures are terminal. gale stops once `recover.json` says `gave_up`. Because `recover <N>` never writes `recover.json`, gale also stops after three automatic recovers of an `agent-failed` issue in a row, and shows it under Needs attention with the verdict "Automatic recover stopped after 3 attempts". The count is derived from gale's Runs and Actions, so it survives restarts. It resets when the Operator acts on the issue (Recover, Retry, Run next) or a dispatch Run of it settles. The Operator's Recover control works whatever the count ([ADR 0002](adr/0002-gale-owned-terminal-label.md)).
- **R-REC-2:** For an automatic recover, the Actor is gale.
- **R-REC-3:** For a Lost Run that gale started, gale removes the leftover Box container and leaves the labels alone.
- **R-REC-4: Stranded.** An issue spindrift shows as being worked, with no gale Run and a free claim lock, is **Stranded**. gale treats it as locked (it holds its touch-set and blocks its dependents) and shows it under Needs attention.

### 4.8 Secrets and credentials ([ADR 0005](adr/0005-gale-resolves-secrets-and-holds-them-in-memory.md), [ADR 0010](adr/0010-one-gale-credential-a-token-or-a-github-app.md))

- **R-SEC-1: Tiers and kinds.** A Secret is a spindrift secret name, set gale-wide or per Consumer, and the Consumer's entry wins. Each is a **Command** (preferred) or a **Value**.
  - Values live only in `0600` files under `~/.gale/secrets/`.
  - Commands are stored with the config.
- **R-SEC-2: Resolving.** Before a launch, gale resolves only the names the Run needs: the Driver's credential, plus `GH_TOKEN` when the Forge credential is a Secret.
  - It caches each value in memory with no expiry.
  - It drops a cached value on restart, on edit, delete, Test or Refresh, and on a Run ending that looks like an auth failure.
  - Values reach the child only through its environment. gale never writes `harness.env` or uses spindrift's `_CMD` mechanism.
- **R-SEC-3: Secrets unavailable.** If a needed Secret fails to resolve, the Consumer is **Secrets unavailable**:
  - admission and fetches skip it;
  - no issue is labelled, and it doesn't count toward Unhealthy;
  - gale retries every pass, and the condition clears on its own.
- **R-SEC-4: No secret goes out.** No Secret value is ever returned by the API, sent on a stream, logged or stored in SQLite. A Value goes from the browser to gale only, in a `PUT` body, and is never echoed back. Test and Refresh return `ok` or `failed` with a reason gale writes itself (`exit 1`, `timed out`, `empty output`), never the command's output.
- **R-SEC-5: The gale credential** is a **Token** (a PAT or `gh auth token`, as a Command or a Value) or an **App** (an App ID plus a private key as a Command or a Value).
  - Callers ask one seam for "the token for owner X".
  - An App lists its installations and mints 1-hour installation tokens, re-minted about every 45 minutes. A failed mint keeps the last good token and retries every 5 minutes.
  - Installations are re-listed on Refresh, on Add Consumer, and when a Consumer turns Unreachable.
  - A Token is dropped on edit, Test, Refresh or a 401, and re-resolved once. An expiry header raises a warning about 7 days ahead.
- **R-SEC-6: Forge credential.** A Run's Forge credential is the Consumer's own `GH_TOKEN` Secret, else the App's installation for its owner, else the gale-wide `GH_TOKEN` Secret. Fetches use the same one.
  - App-backed Runs get the token as `GH_TOKEN`, plus `--gh-token-refresh-file ~/.gale/tokens/<installation-id>`.
  - That file is `0600`, replaced by atomic rename and kept across restarts. It is the only credential gale writes to disk.
- **R-SEC-7: First start.** With no App configured, gale pre-fills both the Token-kind gale credential and the gale-wide `GH_TOKEN` Secret as the Command `gh auth token`, then tests them.

### 4.9 Hosts, Actors and authentication ([ADR 0008](adr/0008-runs-go-through-a-host-seam.md), [ADR 0009](adr/0009-authentication-lives-outside-gale.md))

- **R-HOST-1: The Host seam.** A Rust trait separates the scheduler from the Host.
  - **Scheduler side:** polling, picking, admission, the Run state machine and SQLite.
  - **Host side:** Clones, Prepare, Capacity, and launching, observing and signalling Runs.
  - The Host receives a fully resolved launch spec, including the Secret env. It never resolves Secrets or touches SQLite.
  - Clones, Prepared revisions and Capacity are keyed by (Consumer, Host), and every Run records its Host.
  - v1 has one Host, `local`.
- **R-AUTH-1: Binding.** gale binds to loopback only and refuses any other bind.
- **R-AUTH-2: Token login.** On first start gale writes `~/.gale/token` (`0600`) and prints a login URL on every start. The URL sets an `HttpOnly; SameSite=Strict` cookie that covers REST and SSE. Deleting the file and restarting rotates the token.
- **R-AUTH-3: Request checks.** Every request is checked against a `Host` header allowlist, and every non-GET against its `Origin`.
- **R-AUTH-4: The Actor.** Authentication middleware yields an **Actor**, which is the fixed `operator` in v1. Every control and change records its Actor (the Operator, or gale itself) as an **Action**. Nothing else is keyed by user.

### 4.10 Storage ([ADR 0006](adr/0006-gale-supervises-runs-through-files.md), [Storage and stack](https://github.com/codymikol/gale/issues/10))

- **R-STO-1: The database.** One SQLite file, `<data-dir>/gale.db`, in WAL mode, accessed through `rusqlite` owned by a single writer actor, with embedded forward-only migrations. It is the only source of config. It holds:
  - Consumers, Secret Commands and gale-wide settings;
  - Prepared revisions (sha, Footprint, status, image tag or generation, spindrift release);
  - Runs (Kind, issue, Host, state, timestamps, outcome, reason, pid and start time, report offset);
  - Startup-failure and Unhealthy counters, Actions and Notices.
- **R-STO-2: Run directories.** `~/.gale/runs/<run-id>/` holds `report.jsonl`, `exit_code`, `stdout.log`, `stderr.log` and `pass/`. The layout is a versioned contract: a newer gale must adopt Runs started by an older one.
- **R-STO-3: Not persisted:** resolved Secrets, poll results, and anything else that can be derived.
- **R-STO-4: Run ids** are ULIDs.

### 4.11 API ([ADR 0007](adr/0007-one-state-stream-and-per-run-log-streams-over-sse.md), [API and live updates](https://github.com/codymikol/gale/issues/11), [Activity and admission order](https://github.com/codymikol/gale/issues/21))

- **R-API-1: The state stream.** `GET /api/events` carries full snapshots of whatever changed: `run`, `consumer` (with `conditions`), `queue` (per Consumer, whole, with position and verdict), `secrets` (per scope), `notices` (the ~50 most recent) and `status`.
  - `status` holds Capacity per Host broken down by live Run Footprints, the Prepare reservation and any held Capacity with its candidate. It also holds the gale credential's health, poll health and Host conditions.
  - Event ids are monotonic. Clients resume with `Last-Event-ID`, or get `reset` when too far behind.
  - Every stream sends a keepalive every 15 s.
- **R-API-2: Log streams.** `GET /api/runs/{id}/log?from=<cursor>` is an SSE stream of tagged raw lines (`output`, `report`, and `pass` with its pass). It backfills about 64 KB. There is one tailer per watched Run, shared between viewers, and none when nobody is watching.
- **R-API-3: REST.** Controls return `202` with the current snapshot, and their outcome arrives on the stream. Errors are `{"error":{"code","message"}}` with a meaningful status (for example `409 not_running`, `409 pid_mismatch`, `409 has_live_runs`).

  ```
  GET    /api/consumers                         POST /api/consumers   {repo}
  GET    /api/consumers/{name}                  PATCH {cap}           DELETE
  POST   /api/consumers/{name}/pause|resume|retry-prepare
  POST   /api/consumers/{name}/run-next         {issue, kind}
  GET    /api/consumers/{name}/queue
  GET    /api/consumers/{name}/secrets          PUT|DELETE …/secrets/{secret}
  POST   /api/consumers/{name}/secrets/{secret}/test|refresh
  GET    /api/secrets                           PUT|DELETE /api/secrets/{secret}
  POST   /api/secrets/{secret}/test|refresh
  GET    /api/runs?consumer=&state=&kind=&before=      (cursor-paged)
  GET    /api/runs/{id}
  POST   /api/runs/{id}/stop|cancel|force-kill|retry|recover
  GET    /api/runs/{id}/log?from=<cursor>               (SSE)
  GET    /api/activity?issue=<consumer>/<n> | ?consumer=<name>   (newest first, limit)
  GET    /api/notices?limit=                    (newest first; R-NOT-1)
  GET    /api/status
  GET    /api/settings                          PUT   (see G-3)
  GET    /api/credential                        PUT;  POST /api/credential/test|refresh   (see G-3)
  POST   /api/pause|resume                      (gale-wide; see G-2)
  ```

### 4.12 Web app ([Layout](https://github.com/codymikol/gale/issues/13), [Activity and admission order](https://github.com/codymikol/gale/issues/21), [Notifications](https://github.com/codymikol/gale/issues/26), [Settings](https://github.com/codymikol/gale/issues/27))

Reference prototypes, which are throwaway: [`prototype/web-app-layout`](https://github.com/codymikol/gale/tree/prototype/web-app-layout/prototype/web-app) (`?variant=L`) and [`prototype/settings`](https://github.com/codymikol/gale/tree/prototype/settings/prototype/web-app) (`?variant=M`).

- **R-WEB-1: One screen, no pages.**
  - **Header:** the wordmark; Capacity as a sentence ("4 Runs are using 20 of 31 GiB.") with a hairline bar; a text filter; **Settings**; **Add Consumer**.
  - **State filter:** one choice of All, Needs attention, Running, Queued or Blocked, each with a count. Issues closed on the forge are hidden everywhere, All included, and are in no count, except that one with a live Run still shows under Running and All, so it can be stopped.
  - **Issue list:** grouped under Consumer headers.
  - **Right-hand panel:** addressed in the URL hash.
- **R-WEB-2: Consumer headers.** Each shows the name in display type, the repo, live Runs against the cap, the Footprint, the first condition as a sentence, and Pause / Resume. A Consumer with no matching issues stays visible.
- **R-WEB-3: Rows are issues, not Runs.**
  - Line 1 is the number and title. Line 2 is the status and its reason in words.
  - The Kind, age, and only the controls that status allows sit on the right.
  - The status groups are:

  | Group | Statuses |
  |---|---|
  | Needs attention | stranded, startup-failed, failed, ambiguous, recoverable, lost |
  | Running | starting, running, gating, stopping, cancelling |
  | Queued | eligible, recover |
  | Blocked | touch-gated, blocked |

  An open issue whose Run has ended (complete, declined, cancelled) is in no group above and appears only under All.

- **R-WEB-4: Panel routes.**
  - `#issue=<consumer>/<n>[&run=<id>]`: the title, status, controls, the latest Run's facts, earlier Runs, the Action timeline and the live log. It follows a newly started Run. The issue number links to the GitHub issue and the Consumer name to its GitHub repo.
  - `#consumer=<name>`:
    - the conditions, Pause / Resume and Retry prepare;
    - the facts: Prepared revision, tip, spindrift release, and Footprint;
    - **Settings:** Most Runs at once;
    - **Secrets:** each name it uses, with Edit for its own and Override for inherited ones;
    - **GitHub:** its Forge credential;
    - the Action timeline;
    - a two-step **Remove**, with the live-Runs error.
  - `#capacity`: Capacity split per Host (each live Run's Footprint, the Prepare reservation, held Capacity naming its candidate), then the candidates in walk order with position, Kind, tier, Footprint and verdict.
  - `#settings=<tab>`: the tabbed forms in R-WEB-5.
  - `#add`: the Add Consumer form.
- **R-WEB-5: Settings tabs.** Each tab is a form with **Save changes**, disabled until something changes.
  - **GitHub:**
    - the credential kind, its fields, status, Test, and Refresh installations;
    - the installations: owner, Consumers covered, requests left this hour, and owners with no installation along with the Consumers that makes Unreachable;
    - each Consumer's Forge credential;
    - the shared rate-limit warning under a Token.
  - **Secrets:** the gale-wide entries (name, its Command or when its Value was set, and status) with Edit, Test and Delete; Add; and the Consumers that have their own entries.
  - **Capacity:** the Capacity figure (empty means measured, with the measured figure shown), the per-Run overhead, the Prepare reservation and the hold wait.
  - **History:** the retention age.
  - **This browser:** Light / Dark / System, the notification permission button, and the Problems and Run endings toggles. Only the browser stores these.
- **R-WEB-6: Logs.** The live log is on a quieter surface. Each source has its own colour and a toggle. The view sticks to the bottom unless the Operator has scrolled up. At most one log stream is open at a time.
- **R-WEB-7: Look.** Variant H, "ledger":
  - Bricolage Grotesque for display text and Geist for everything else, both embedded and never fetched from a CDN, with tabular figures.
  - Status is the only colour, as 8 px dots, hollow for Queued and Blocked.
  - The Light palette is H and the Dark palette is L, "dim", all colours as tokens on the app root. System follows `prefers-color-scheme` live.
- **R-WEB-8: Structure.**
  - Components: `gale-app`, `gale-capacity`, `gale-state-filter`, `gale-issue-list`, `gale-panel`, `gale-issue-detail`, `gale-consumer-detail`, `gale-capacity-detail`, `gale-settings`, `gale-add-consumer` and `gale-log`.
  - One shared token stylesheet is adopted by every shadow root.
  - One `store.js` EventTarget owns the EventSource and a normalised cache.
  - Elements subscribe in `connectedCallback` and unsubscribe in `disconnectedCallback`.
- **R-WEB-9: First run.** With no working gale credential, the empty app asks for one first, then offers Add Consumer. Host conditions (no container runtime, No Linux builder) appear as sentences, never as a blank screen.

### 4.13 Notices and notifications ([Notifications](https://github.com/codymikol/gale/issues/26))

- **R-NOT-1: Notices.** gale records a **Notice** (id, level `problem` or `ending`, subject, text, time) in SQLite whenever a trigger fires, and keeps it forever.
  - **Ending:** one per Run ending, except Declined Runs and endings the Operator caused.
  - **Problem:** fires on a transition into a state that needs the Operator, again only after it clears and returns. The transitions are:
    - an issue entering Needs attention;
    - a Consumer becoming Unhealthy, Secrets unavailable or Unreachable;
    - a failed Prepare, including one below the floor;
    - an expiring or expired gale credential;
    - No Linux builder.
  - A saturated Host, a Run waiting for Capacity and the Operator's own Actions never raise a Notice.
- **R-NOT-2: Tab signals.** The tab title and favicon show the Needs attention count, for example `(3) gale`.
- **R-NOT-3: Browser notifications** are opt-in and fire only while a tab is open. There is no service worker.
  - A browser notifies only for ids newer than the last one it stored, using the id as the `tag`.
  - Endings are silent and dismiss themselves. Problems use `requireInteraction`.
  - Clicking a notification focuses the tab and opens its panel.

### 4.14 Packaging, upgrades and retention ([ADR 0012](adr/0012-gale-runs-as-a-user-service-that-never-kills-its-runs.md))

- **R-PKG-1: The flake** provides `packages.default` and one `services.gale` option set (`package`, `port`, `dataDir`, `logLevel`, `user`) behind two modules.
  - **home-manager:** a systemd user unit, or a launchd agent on macOS.
  - **NixOS:** `systemd.user.services.gale` with `ConditionUser` and lingering.
  - The unit sets `KillMode=process`, and the launchd agent sets `AbandonProcessGroup=true`.
  - The binary also runs on its own with `nix run .#gale`. `apps.default` is the spindrift CLI, because gale is its own **Consumer** and R-SUP-1 launches the flake's default app.
- **R-PKG-2: Bootstrap flags** are `--data-dir` (default `~/.gale`), `--port` and `--log-level`, each with a `GALE_*` env equivalent. There is no config file. The first start creates the data dir with mode `0700`.
- **R-PKG-3: Upgrades.** gale copies the DB to `gale.db.bak-<version>` before migrating. It refuses to start on a DB written by a newer gale. Runs survive through adoption.
- **R-PKG-4: Retention.** Every hour, gale prunes ended Run directories older than the retention age (default 30 days, gale-wide, stored in the DB), always keeping each Consumer's newest 20. A pruned Run's row is marked logs pruned. Live Runs are never pruned. Run rows, Actions and Notices are kept forever.

### 4.15 spindrift compatibility ([ADR 0011](adr/0011-one-supported-spindrift-range-with-a-rising-floor.md), [Dependency stability](https://github.com/codymikol/gale/issues/22))

- **R-SPN-1: One supported range.** gale supports one range of spindrift releases, from a floor (first `v0.39.1`) to the newest release it was tested with, with one code path for each spindrift detail it relies on. A gale release that adapts to a breaking spindrift change raises the floor.
- **R-SPN-2: Integration tests for internals.** gale has integration tests that pin every unversioned spindrift detail it depends on:
  - the fd-3 report and its `settled` states;
  - the `.spindrift/` layout;
  - the Box container name and the image-tag lines;
  - the missing-image text;
  - the bwrap snapshot layout;
  - the "no host Linux builder" line;
  - `glob.Overlap`.

---

## 5. Non-functional requirements

- **NF-1: Scale.** Comfortable at 100 Consumers and a few hundred Queue items. Polling uses about 3.6% of a 5,000/hour budget at 100 Consumers, and an admission pass takes milliseconds.
- **NF-2: Browser connections.** The app stays within HTTP/1.1's 6 connections per origin: one state stream, at most one log stream, and REST.
- **NF-3: Runs survive gale.** No gale restart, crash or upgrade terminates a Run, and the report pipe survives because the relay is detached.
- **NF-4: Secrecy.** It is testable that no response, event or log line contains a Secret value or a command's output.
- **NF-5: Platforms.** Linux (podman, docker, nerdctl, bwrap) and macOS (podman machine, docker, Rancher Desktop), on the Operator's own user account.

---

## 6. Decisions made in this PRD

The tickets left these open or inconsistent. The Operator accepted each one when reviewing this PRD (2026-12-20).

- **G-1: The assumed memory limit is gale-wide.** [How does gale decide how many Runs to admit?](https://github.com/codymikol/gale/issues/7) says the 5g assumed for a flake with no limit "can be changed per Consumer", but the chosen settings layout has no such field. This PRD keeps 5g gale-wide and fixed in v1, shown in the Consumer panel's Footprint fact. If it should be editable, it belongs in the Consumer panel's Settings.
- **G-2: gale-wide Pause.** The same ticket allows Pause "per Consumer or gale-wide", but neither prototype has a gale-wide control. This PRD adds `POST /api/pause|resume` and a Pause all / Resume all control in the `#capacity` panel. That panel and the exit-5 host-tainted pause both concern the Host, so they share a place.
- **G-3: The settings and credential APIs** were never specified. This PRD adds `GET/PUT /api/settings` (Capacity figure, overhead, Prepare reservation, hold wait, retention age), and `GET/PUT /api/credential` plus `POST /api/credential/test|refresh`. A credential response returns the kind, the App ID, the Command text and when a Value was set, never a key or token.
- **G-4: Retry prepare** comes from [Clone and flake builds](https://github.com/codymikol/gale/issues/8) but has no place in the prototypes. This PRD puts it in the Consumer panel, shown only when the tip has failed.
- **G-5: Labels are read during Prepare** (R-CON-8). The tickets require reading them but don't say when. Reading them during Prepare matches how the Footprint and Driver are read.

---

## 7. Acceptance criteria

v1 is done when each of these passes on a Linux host with podman, and the starred ones also pass on macOS with podman machine.

1. **★ Install and log in.** Enabling the home-manager module starts gale. The journal shows a login URL, which opens the app. With `gh` logged in, the GitHub tab shows a working Token and the gale-wide `GH_TOKEN` pre-filled as `gh auth token`.
2. **★ Add a Consumer.** Adding a repo with a root Consumer flake leads to Preparing, then a Prepared revision showing its spindrift release. Its `ready-for-agent` issues appear as Queued.
   - A repo with no root flake fails with that reason and leaves no Clone.
   - A repo locking spindrift below the floor fails Prepare with that reason.
3. **★ Launch within Capacity.** With Capacity set to 12 GiB and two Consumers whose Footprints are 6 GiB, at most two Runs are live at once.
   - The `#capacity` panel shows the split and every other candidate's verdict.
   - Run next on a Queued issue moves it to the front and holds Capacity for it.
4. **Order.** A recover candidate launches before a research one, and a research one before a dispatch one, whatever the Dispatch priority tier.
5. **Touch gate.** Two issues whose `## Touches` overlap never run together. The second shows "Touch-gated" with the overlapping issue.
6. **★ Follow a Run.** Opening a live issue shows its log streaming, with output, report and agent lines. The status moves starting → running → gating → settled, with the outcome taken from the `settled` record.
7. **★ Survive a restart.** Restarting the gale unit during a Run leaves the Run alive. After the restart, gale adopts it, and the log and status resume without gaps or duplicates.
8. **Lost.** Killing a Run's process tree while gale is down makes it Lost on the next start, with its container removed and its labels untouched.
9. **Controls.**
   - Stop drains and settles.
   - Cancel aborts with exit 7 and the issue returns to the Queue.
   - Force kill appears only after the Cancel timeout, and removes the container.
   - Retry re-labels.
   - Recover launches `recover <N>`.
   - Each control appears in the issue's Action timeline with the Operator as Actor.
10. **Startup failures.**
    - Breaking the flake's eval marks one issue `agent-startup-failed`.
    - A second failure makes the Consumer Unhealthy, after which nothing launches for it.
    - Resume clears it.
11. **Missing image.** Deleting a Prepared revision's Box image makes the next launch re-Prepare and relaunch, with no label written and no Startup failure counted.
12. **Broken tip.** Pushing a commit that fails Prepare keeps Runs launching on the previous Prepared revision, and the Consumer shows the failed-tip condition and Retry prepare.
13. **★ Secrets.**
    - A per-Consumer Command that fails makes only that Consumer Secrets unavailable, with no issue touched. Fixing it clears the condition on the next pass.
    - A Value can be replaced but never read back.
    - A test searching every API response, SSE event and log for a known Secret value finds nothing.
14. **GitHub App.**
    - With an App installed for one owner, that owner's Runs push as `<app>[bot]` using a refresh file that is re-minted.
    - A Consumer of an owner with no installation is Unreachable.
    - The GitHub tab shows both facts.
15. **★ Notifications.**
    - With notifications on, a Run ending raises one quiet notification.
    - A Consumer turning Unhealthy raises one that stays until dismissed.
    - A page reload replays neither.
    - The tab title shows the Needs attention count.
16. **Settings.** Changing Capacity, the overhead, the Prepare reservation, the hold wait or retention in Settings takes effect on the next pass or prune, and is recorded as an Action.
17. **Remove.** Removing a Consumer with live Runs fails with an error naming them. Once they have settled, removal deletes the Clone and keeps its Runs in history.
18. **Retention.** An ended Run directory older than the retention age is pruned unless it is among its Consumer's newest 20, and its row says logs pruned.
19. **Upgrade.** Installing a newer gale over an older DB takes a backup and migrates. Starting the older gale on the migrated DB refuses with a clear message.

---

## 8. Requests to spindrift (not blocking v1)

The Operator may file these upstream. Each one would let gale delete a workaround.

1. A dedicated exit code for a missing image, to replace matching stderr text.
2. `recover` honouring `--no-build`.
3. `spindrift build` realizing the Connector sandbox image (and `connector-host` on bwrap).
4. A public `spindrift.limits` flake output, to replace evaluating the launcher input document.
5. Versioning the fd-3 report, and `research` / `recover`, under `VERSIONING.md`.
6. A version flake output.
7. Optional: the launcher re-running `GH_TOKEN_CMD` on a timer, which would let gale stop writing token files.

## 9. Risks

- **Most of what gale reads is internal to spindrift** (§4.15) and has changed without a breaking marker before. The supported range, the integration tests and the `glob` CI check exist to catch this. Expect to raise the floor often until spindrift reaches 1.0.
- **Losing a bwrap generation:** a build can reclaim an in-flight Run's generation between Passes. spindrift accepts this, and only a GC in that gap loses work.
- **A Token shares one rate-limit bucket** between polling and every Run, so bursts can trip GitHub's secondary limits. The App is the recommended path.
- **A host reboot makes every live Run Lost** ([ADR 0006](adr/0006-gale-supervises-runs-through-files.md)).
