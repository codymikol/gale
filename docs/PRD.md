# gale: Product Requirements

**Status:** accepted 2026-12-20 · amended 2026-12-28 for Forgejo
**Sources:** the wayfinder maps ([gale, an orchestrator for spindrift Runs](https://github.com/codymikol/gale/issues/1) and [Forgejo support alongside GitHub](https://github.com/codymikol/gale/issues/76)) and their closed tickets, [ADRs 0001–0016](adr/), and [`GLOSSARY.md`](../GLOSSARY.md). Words in **bold** that are capitalised (Run, Consumer, Prepare…) are glossary terms and mean exactly what the glossary says.

This document says **what** gale does and how we will know it works. The ADRs say **why** the hard-to-reverse choices were made. Where a requirement follows from an ADR, it links to it instead of repeating it. Each requirement has an id (`R-…`) so implementation tickets can point at it. Where GitHub and Forgejo differ, a requirement says so in **On GitHub** and **On Forgejo** sub-bullets; everything else holds on every **Forge**.

---

## 1. Problem

[spindrift](https://github.com/jordansmall/spindrift) runs coding agents against a repo's issues on GitHub or Forgejo, inside sandboxed **Boxes**. Each repo that uses it (a **Consumer**) runs its own spindrift daemon. An Operator with many Consumers on one machine therefore has many daemons:

- **Each daemon sizes itself alone.** None of them knows what the others are using, so the host is either under-used or overcommitted.
- **No single place shows what is running,** what is waiting and why, or what needs a human.
- **Controlling a Run** (stop it, cancel it, retry it) means finding the right daemon and the right shell.

## 2. Product

**gale** replaces the per-Consumer daemons with one service. It schedules and controls **Runs** for many Consumers on one **Host**, for one **Operator**, and offers a web app to watch and control them. gale drives each Consumer's own `spindrift` CLI. It does not use spindrift's daemon or its Go dashboard.

### 2.1 Who it is for

One **Operator**: a developer running spindrift for several repos (their own, their employer's, open source) on one workstation or server. They are comfortable with Nix, their forge (GitHub, Codeberg or their own Forgejo) and a terminal, and want to see at a glance what needs them.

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
- A Consumer is a repo on one **Forge** with a spindrift Consumer flake **at its root**. A Forge is GitHub or one Forgejo instance (Codeberg included), named by its base URL. gale clones it into `~/.gale/repos/<name>`. There is no flake-path setting.
- Work is found by polling each Forge.
- v1 covers the **dispatch**, **research** and **recover** Kinds.

### 2.4 Out of scope

- The butler queue and Chores.
- Forges other than GitHub and Forgejo, such as GitLab. Gitea may work but is neither promised nor tested. Each Forge sits behind one seam ([ADR 0015](adr/0015-one-deep-forge-seam-with-a-generic-poller-per-forge.md)).
- Consumers whose issues and code are on different forges, or that use Jira or local trackers.
- Moving a Consumer from one Forge to another. Remove it and add it again.
- Any change to spindrift.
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
| US-3 | give gale a credential for each Forge (on GitHub a Token or an App I created, on Forgejo a Token) | it can poll my repos and Runs can push |
| US-4 | add a Consumer by picking its Forge and typing `owner/name`, or pasting its URL | gale clones it, checks it, Prepares it and starts working it |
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
| US-17 | add a Forgejo instance, such as Codeberg or my own, by its URL and one token | my Consumers there are worked alongside my GitHub ones |
| US-18 | see each Forge's health, poll interval and Consumers in one place | I can tell when an instance is Down or its credential has failed, and what that stops |

---

## 4. Requirements

### 4.1 Forges, Consumers and Clones ([ADR 0004](adr/0004-runs-launch-only-on-a-prepared-revision.md), [ADR 0013](adr/0013-one-gale-credential-per-forge-and-forge-tokens-scoped-to-their-forge.md), [Consumer identity](https://github.com/codymikol/gale/issues/80))

- **R-FRG-1: Forges.** gale stores each **Forge** it works with.
  - **GitHub** is built in, named `github`, always present and never removed.
  - **A Forgejo Forge** is a base URL plus its credentials. The base URL is the https form of the instance's `ROOT_URL`, which spindrift requires. It is normalised (lower-case scheme and host, default port and trailing slash dropped, https only), and a second Forge with the same normalised URL is refused.
  - **Its name** is short and fixed once saved: lower-case `[a-z0-9-]`, 1–32 characters, no leading `-`, unique, with `github` reserved. It is the Forge's id in the API and the UI. Add Forge suggests it from the host (`codeberg.org` → `codeberg`, `git.example.com` → `example`).
  - **Removing** a Forgejo Forge fails while any Consumer uses it (`409 has_consumers`). To rename one, remove it and add it again.
- **R-FRG-2: Add Forge.** Adding a Forgejo Forge takes three steps:
  1. the base URL and name;
  2. one token, as a Command or a Value. gale probes the URL and shows the Forgejo version and any published `RateLimit-Policy`;
  3. the checks: the instance answers and its `ROOT_URL` matches, the gale credential works (with its user), and `FORGEJO_TOKEN` resolves.

  The token fills both the Forge's gale credential and its `FORGEJO_TOKEN` Secret. Afterwards the two are edited separately. There is no default Command. The docs list the scopes the token needs: issue, repository and pull-request writes, plus `read:organization` for org labels.
- **R-FRG-3: Forge health.** Each Forge has one health, shown in its ledger row and on the state stream:
  - **Polling:** all is well;
  - **Credential failing:** its gale credential fails. Polling and launches stop for its Consumers only, and other Forges carry on;
  - **Down**, with how long: no request gets an answer (timeouts, connection errors, or only 5xx). Its Consumers keep their last known Queues, no new Runs start for them, live Runs are untouched, and it clears on the next good poll ([ADR 0014](adr/0014-forgejo-is-polled-by-diff-into-an-in-memory-picture.md));
  - **No Consumers:** it has none, so its health is not a problem. This keeps an install that uses only Forgejo from showing a permanent GitHub problem.
- **R-FRG-4: Forges are independent.** Each Forge polls in its own loop with its own timer and admission pass. A slow or Down Forge never delays another. Admission passes share one Capacity lock, so they never over-admit ([ADR 0015](adr/0015-one-deep-forge-seam-with-a-generic-poller-per-forge.md)).
- **R-CON-1:** The Operator adds a Consumer by picking its Forge (default `github`, or the only Forge) and typing `owner/name`, validated by that Forge's rules (Forgejo also allows `.` and `_` and owners up to 40 characters). Pasting an https URL instead selects the stored Forge whose base URL is its longest prefix at a `/` boundary. The rest must be exactly `owner/name`, with a trailing `.git` dropped. A URL that matches no Forge is refused with "add this Forge first", and Add Consumer never creates a Forge. A Consumer is identified by its Forge plus `owner/name`.
  - gale records it at once, then clones it in the background into `~/.gale/repos/<name>`. The clone is full and non-bare.
  - `<name>` is the Consumer's name and its id in the API, unique across every Forge. On a collision it falls back from `app` to `alice-app`, then `<forge>-alice-app`, then `<forge>-alice-app-2`.
- **R-CON-2:** After cloning, gale checks the default branch tip for a root `flake.nix` exposing spindrift's Consumer outputs. If it is missing, Add Consumer fails with that reason and gale removes the Clone. Then gale runs the first Prepare (§4.4), and Add Consumer fails if it fails, for example below the supported spindrift floor.
- **R-CON-3:** A Consumer is not ready until it has a **Prepared revision**.
- **R-CON-4:** After the first clone, gale only ever runs `git fetch`: never reset, pull or clean, because `.spindrift/` lives at the Clone root. It fetches when the poll sees the default branch's tip differ from the Clone's `origin/<default>`, with at most one fetch at a time per Consumer.
- **R-CON-5:** Fetches authenticate with the Consumer's **Forge credential**, supplied per fetch (for example through `GIT_ASKPASS`). It is never written to `.git/config` or the remote URL.
- **R-CON-6:** Per-Consumer settings: an optional cap on concurrent Runs (no limit by default), and Paused.
- **R-CON-7:** Removing a Consumer requires that it has no live Runs, and otherwise fails with an error naming them. Removal deletes the Clone and the Consumer's Prepared state and Secrets. It keeps Run rows and Actions, attributed to the removed Consumer. Its Run directories age out under normal retention (§4.13). Re-adding the same repo makes a new Consumer.
- **R-CON-8:** Label names come from the Consumer's spindrift settings (`issues.labels.*`, `issues.research.verdicts`), read during Prepare. They are never hard-coded.

### 4.2 Polling ([Cheapest way to poll GitHub](https://github.com/codymikol/gale/issues/4), [ADR 0010](adr/0010-one-gale-credential-a-token-or-a-github-app.md), [ADR 0014](adr/0014-forgejo-is-polled-by-diff-into-an-in-memory-picture.md), [ADR 0015](adr/0015-one-deep-forge-seam-with-a-generic-poller-per-forge.md))

Each Forge is polled through one seam: a `Forge` trait with a `GitHub` and a `Forgejo` adapter, one instance per Forge, driven by a generic Poller ([ADR 0015](adr/0015-one-deep-forge-seam-with-a-generic-poller-per-forge.md)). Every poll yields, per Consumer, its default branch tip, whether it is Unreachable, and its open issues with labels, bodies and native-blocker state, plus the Forge's health. Queues come from labels on gale's side. R-POL-1 to R-POL-3 are **On GitHub**, and R-POL-6 and R-POL-7 are **On Forgejo**.

- **R-POL-1 (On GitHub):** gale polls every 60 s with one batched GraphQL query per 50 or fewer Consumers. Consumers are first grouped by the token that serves them (one per App installation, or a single Token), then split into batches.
- **R-POL-2 (On GitHub):** Per Consumer, the query reads:
  - the open issues in the three label-filtered lists: dispatch (the configured label plus route labels), research and the recover trigger;
  - each issue's `number`, `updatedAt`, `body` and `issueDependenciesSummary { blockedBy totalBlockedBy }`;
  - the default branch `target.oid`.
- **R-POL-3 (On GitHub):** Native open-blocker counts come from the same payload. For issues with no native links, `depends on #N` / `blocked by #N` / `## Blocked by` references in the body are resolved by one aliased `issue(number:){state}` query per 100 refs. Ended Runs' issues the poll did not read have their state asked with the same query per Consumer, and only a closed one is hidden.
- **R-POL-4:** The poll is a scheduling hint: spindrift still re-reads and claims the issue. Poll results are not persisted.
- **R-POL-5:** A Consumer that its Forge's gale credential cannot see is **Unreachable**: it is not polled, and the condition clears on its own. If the gale credential itself fails, that Forge is Credential failing (R-FRG-3): polling stops for its Consumers only, and the Forge's health says why. Body references (`depends on #N`) always mean an issue on the same Forge.
- **R-POL-6 (On Forgejo): diff polling.** Forgejo has no GraphQL, so gale keeps an in-memory picture of each repo and updates it by diff ([ADR 0014](adr/0014-forgejo-is-polled-by-diff-into-an-in-memory-picture.md)).
  - A full paged list of open issues is read on start, every 30 minutes per Consumer (spread out), after a failed poll of that Consumer, and when its Forge comes back from Down.
  - Each poll reads one `since=` list of changed issues plus the default branch tip, about 2 requests per Consumer.
  - `/dependencies` is read only for changed issues.
  - Open-PR changed files for the touch gate are cached by head SHA.
  - gale never filters by `labels=`, because an undefined label returns every open issue, and it never creates a label that already exists, because `POST /labels` makes duplicates.
- **R-POL-7 (On Forgejo): pacing.** The interval starts at 60 s, and at most 4 requests are in flight per Forge. A tick is skipped while the previous poll is still running. The interval stretches so polling uses at most half of a published `RateLimit-Policy`, leaving the rest for Runs. A 429 honours `Retry-After` when one is sent, and otherwise doubles the interval. The current interval is shown with the Forge, with a warning past about 5 minutes and a mark when it was stretched to fit a rate limit.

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
- **R-RUN-4:** Three consecutive declines of the same issue are a **Startup failure**. So are spindrift missing, the flake broken, and the Footprint eval failing. For a Startup failure, gale swaps on `agent-startup-failed`, creating the label only if the Consumer's repo doesn't have it yet. It writes no other label.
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

- **R-SUP-1: Launch.** A launch runs `nix run 'git+file://<clone>?rev=<prepared sha>&allRefs=1#' -- <kind> <N> --max-jobs 1 --max-parallel 1 --no-build` from the Clone root. It adds `--yes` where needed, `--memory-limit` per R-ADM-1 and `--gh-token-refresh-file` for App-backed Runs. A Run on a Forgejo Forge also gets `--tracker forgejo --forge-backend forgejo --forgejo-base-url <base URL>`, and its claim, settle and exit codes are the same as on GitHub ([How does a launcher call spindrift for a Forgejo Run?](https://github.com/codymikol/gale/issues/77)). Settings go as flags only: knob names are stripped from the child's environment, because a knob set as an env var makes spindrift exit 6.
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

### 4.8 Secrets and credentials ([ADR 0005](adr/0005-gale-resolves-secrets-and-holds-them-in-memory.md), [ADR 0010](adr/0010-one-gale-credential-a-token-or-a-github-app.md), [ADR 0013](adr/0013-one-gale-credential-per-forge-and-forge-tokens-scoped-to-their-forge.md))

- **R-SEC-1: Tiers and kinds.** A Secret is a spindrift secret name, set gale-wide, per Forge or per Consumer, and the Consumer's entry wins. Each is a **Command** (preferred) or a **Value**.
  - The per-Forge tier holds only that Forge's token name: `GH_TOKEN` on GitHub, `FORGEJO_TOKEN` on a Forgejo Forge. gale refuses a gale-wide `GH_TOKEN` or `FORGEJO_TOKEN`, and shows a leftover one as "Not used: a forge token lives on its Forge", with only Remove.
  - A Consumer Secret named for another Forge's token is kept, but shown as not used by this Forge.
  - Values live only in `0600` files under `~/.gale/secrets/`.
  - Commands are stored with the config.
- **R-SEC-2: Resolving.** Before a launch, gale resolves only the names the Run needs: the Driver's credential, plus its Forge's token name (`GH_TOKEN` or `FORGEJO_TOKEN`) when the Forge credential is a Secret. A Run's env carries only its own Forge's token name: a Forgejo Run has `FORGEJO_TOKEN` and no `GH_TOKEN`, and the reverse for a GitHub Run.
  - It caches each value in memory with no expiry.
  - It drops a cached value on restart, on edit, delete, Test or Refresh, and on a Run ending that looks like an auth failure.
  - Values reach the child only through its environment. gale never writes `harness.env` or uses spindrift's `_CMD` mechanism.
- **R-SEC-3: Secrets unavailable.** If a needed Secret fails to resolve, the Consumer is **Secrets unavailable**:
  - admission and fetches skip it;
  - no issue is labelled, and it doesn't count toward Unhealthy;
  - gale retries every pass, and the condition clears on its own.
- **R-SEC-4: No secret goes out.** No Secret value is ever returned by the API, sent on a stream, logged or stored in SQLite. A Value goes from the browser to gale only, in a `PUT` body, and is never echoed back. Test and Refresh return `ok` or `failed` with a reason gale writes itself (`exit 1`, `timed out`, `empty output`), never the command's output.
- **R-SEC-5: The gale credential.** Each Forge has exactly one, and gale polls with it.
  - **On Forgejo** it is always a **Token**, as a Command or a Value. It is resolved once and held in memory, dropped on edit, Test, Refresh or a 401, and re-resolved once. Test is `GET /api/v1/user` and reports the token's user. There is no expiry warning, because Forgejo tokens don't expire.
  - **On GitHub** it is a **Token** (a PAT or `gh auth token`, as a Command or a Value) or an **App** (an App ID plus a private key as a Command or a Value), as below.
  - Callers ask one seam for "the token for owner X".
  - An App lists its installations and mints 1-hour installation tokens, re-minted about every 45 minutes. A failed mint keeps the last good token and retries every 5 minutes.
  - Installations are re-listed on Refresh, on Add Consumer, and when a Consumer turns Unreachable.
  - A Token is dropped on edit, Test, Refresh or a 401, and re-resolved once. An expiry header raises a warning about 7 days ahead.
- **R-SEC-6: Forge credential.** Fetches use the same credential as the Run, through askpass with the user `x-access-token`.
  - **On GitHub:** the Consumer's own `GH_TOKEN` Secret, else the App's installation for its owner, else the GitHub Forge's `GH_TOKEN` Secret.
  - **On Forgejo:** the Consumer's own `FORGEJO_TOKEN` Secret, else the Forge's `FORGEJO_TOKEN` Secret. The Forgejo gale credential never reaches a Run. There is no refresh file, so a Run keeps its token until it ends, and a rotated token takes effect at the next launch.
  - App-backed Runs get the token as `GH_TOKEN`, plus `--gh-token-refresh-file ~/.gale/tokens/<installation-id>`.
  - That file is `0600`, replaced by atomic rename and kept across restarts. It is the only credential gale writes to disk.
- **R-SEC-7: First start.** On a fresh install with no App configured, gale pre-fills both the GitHub Forge's Token-kind gale credential and its `GH_TOKEN` Secret as the Command `gh auth token`, then tests them. A Forgejo Forge is pre-filled by Add Forge instead (R-FRG-2). An upgraded install keeps its credential and pre-fills nothing (R-PKG-5).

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
  - Forges (name, base URL, gale credential), Consumers with their Forge, Secret Commands and gale-wide settings;
  - Prepared revisions (sha, Footprint, status, image tag or generation, spindrift release);
  - Runs (Kind, issue, Host, state, timestamps, outcome, reason, pid and start time, report offset);
  - Startup-failure and Unhealthy counters, Actions and Notices.
- **R-STO-2: Run directories.** `~/.gale/runs/<run-id>/` holds `report.jsonl`, `exit_code`, `stdout.log`, `stderr.log` and `pass/`. The layout is a versioned contract: a newer gale must adopt Runs started by an older one.
- **R-STO-3: Not persisted:** resolved Secrets, poll results (including each Forgejo repo's in-memory picture, rebuilt by a full list on start), Forge health, and anything else that can be derived.
- **R-STO-4: Run ids** are ULIDs.

### 4.11 API ([ADR 0007](adr/0007-one-state-stream-and-per-run-log-streams-over-sse.md), [API and live updates](https://github.com/codymikol/gale/issues/11), [Activity and admission order](https://github.com/codymikol/gale/issues/21))

- **R-API-1: The state stream.** `GET /api/events` carries full snapshots of whatever changed: `run`, `consumer` (with its Forge and `conditions`), `queue` (per Consumer, whole, with position and verdict), `forge` (per Forge: health, Down since, poll interval, whether it was stretched to fit a rate limit, Consumer count and its gale credential's health), `secrets` (per scope), `notices` (the ~50 most recent) and `status`.
  - `status` holds Capacity per Host broken down by live Run Footprints, the Prepare reservation and any held Capacity with its candidate. It also holds Host conditions. Credential and poll health are per Forge, on `forge`.
  - Event ids are monotonic. Clients resume with `Last-Event-ID`, or get `reset` when too far behind.
  - Every stream sends a keepalive every 15 s.
- **R-API-2: Log streams.** `GET /api/runs/{id}/log?from=<cursor>` is an SSE stream of tagged raw lines (`output`, `report`, and `pass` with its pass). It backfills about 64 KB. There is one tailer per watched Run, shared between viewers, and none when nobody is watching.
- **R-API-3: REST.** Controls return `202` with the current snapshot, and their outcome arrives on the stream. Errors are `{"error":{"code","message"}}` with a meaningful status (for example `409 not_running`, `409 pid_mismatch`, `409 has_live_runs`, `409 has_consumers`). A `{forge}` segment is the Forge's name. Consumer ids stay the flat gale-assigned name, with no Forge in the route.

  ```
  GET    /api/forges                            POST /api/forges      {name, base_url, credential}
  POST   /api/forges/probe                      {base_url}   (Add Forge step 2: version, RateLimit-Policy, ROOT_URL)
  GET    /api/forges/{forge}                    DELETE   (409 has_consumers; github can't be deleted)
  GET    /api/forges/{forge}/credential         PUT;  POST …/credential/test|refresh
  GET    /api/forges/{forge}/secrets            PUT|DELETE …/secrets/{secret}
  POST   /api/forges/{forge}/secrets/{secret}/test|refresh
  GET    /api/consumers                         POST /api/consumers   {forge, repo} | {url}   (forge defaults to github)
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
  POST   /api/pause|resume                      (gale-wide; see G-2)
  ```

### 4.12 Web app ([Layout](https://github.com/codymikol/gale/issues/13), [Activity and admission order](https://github.com/codymikol/gale/issues/21), [Notifications](https://github.com/codymikol/gale/issues/26), [Settings](https://github.com/codymikol/gale/issues/27))

Reference prototypes, which are throwaway: [`prototype/web-app-layout`](https://github.com/codymikol/gale/tree/prototype/web-app-layout/prototype/web-app) (`?variant=L`), [`prototype/settings`](https://github.com/codymikol/gale/tree/prototype/settings/prototype/web-app) (`?variant=M`) and, for Forges, [`prototype/forges-web`](https://github.com/codymikol/gale/tree/prototype/forges-web) (`/?variant=B#settings=forges`, from [How do Forges look in the web app?](https://github.com/codymikol/gale/issues/84)).

- **R-WEB-1: One screen, no pages.**
  - **Header:** the wordmark; Capacity as a sentence ("4 Runs are using 20 of 31 GiB.") with a hairline bar; a text filter; **Settings**; **Add Consumer**.
  - **State filter:** one choice of All, Needs attention, Running, Queued or Blocked, each with a count. Issues closed on the forge are hidden everywhere, All included, and are in no count, except that one with a live Run still shows under Running and All, so it can be stopped.
  - **Issue list:** grouped under Consumer headers.
  - **Right-hand panel:** addressed in the URL hash.
- **R-WEB-2: Consumer headers.** Each shows the name in display type, the repo (`owner/name` on GitHub, `<forge>: owner/name` on any other Forge), live Runs against the cap, the Footprint, the first condition as a sentence, and Pause / Resume. A Consumer with no matching issues stays visible.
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
  - `#issue=<consumer>/<n>[&run=<id>]`: the title, status, controls, the latest Run's facts, earlier Runs, the Action timeline and the live log. It follows a newly started Run. The issue number links to the issue on its Consumer's Forge, and the Consumer name to its repo there.
  - `#consumer=<name>`:
    - the conditions, Pause / Resume and Retry prepare;
    - the facts: Prepared revision, tip, spindrift release, and Footprint;
    - **Settings:** Most Runs at once;
    - **Secrets:** each name it uses, with Edit for its own and Override for inherited ones;
    - **Forge:** its Forge (linked to that Forge in the ledger), its Forge credential, and which token Secret applies (`GH_TOKEN` or `FORGEJO_TOKEN`);
    - the Action timeline;
    - a two-step **Remove**, with the live-Runs error.
  - `#capacity`: Capacity split per Host (each live Run's Footprint, the Prepare reservation, held Capacity naming its candidate), then the candidates in walk order with position, Kind, tier, Footprint and verdict.
  - `#settings=<tab>[&forge=<name>]`: the tabbed forms in R-WEB-5.
  - `#add`: the Add Consumer form: a row of Forge chips, each with its health mark and `github` first, then the `owner/name` or URL field (R-CON-1). Its last chip, **+ New Forgejo instance…**, opens Add Forge, and finishing it selects the new Forge.
  - **Add Forge** is a modal over the whole app with the three steps of R-FRG-2. It opens from the Forges ledger and from Add Consumer.
- **R-WEB-5: Settings tabs.** Each tab is a form with **Save changes**, disabled until something changes.
  - **Forges** (replaces v1's GitHub tab):
    - **The ledger:** one row per Forge, with its name and base URL, health (R-FRG-3), poll interval (warned past about 5 minutes, and marked when stretched to fit a rate limit) and Consumer count. Above it, a line counts the Forges that need attention, beside **+ Add Forge**.
    - **The selected Forge's detail** below the ledger. It opens on the first Forge with a problem, else on GitHub. It shows:
      - a problem banner when the Forge is Down or Credential failing, saying what that stops for its Consumers;
      - its base URL, health, poll and Consumers;
      - its gale credential. On GitHub this is v1's whole form: the credential kind, its fields, status, Test, Refresh installations, and the installations (owner, Consumers covered, requests left this hour, and owners with no installation along with the Consumers that makes Unreachable);
      - its Forge token Secret (`GH_TOKEN` or `FORGEJO_TOKEN`) with Test and Edit, and each of its Consumers' Forge credential;
      - the shared rate-limit warning when the gale credential and the token Secret are the same token;
      - on a Forgejo Forge, **Remove Forge**, disabled while any Consumer uses it.
    - A GitHub Forge with no Consumers reads as No Consumers with its health mark greyed out, and a failing credential there is labelled "not a problem until a Consumer uses this Forge".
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
  - Components: `gale-app`, `gale-capacity`, `gale-state-filter`, `gale-issue-list`, `gale-panel`, `gale-issue-detail`, `gale-consumer-detail`, `gale-capacity-detail`, `gale-settings`, `gale-forges`, `gale-add-forge`, `gale-add-consumer` and `gale-log`.
  - One shared token stylesheet is adopted by every shadow root.
  - One `store.js` EventTarget owns the EventSource and a normalised cache.
  - Elements subscribe in `connectedCallback` and unsubscribe in `disconnectedCallback`.
- **R-WEB-9: First run.** With no Consumers and no working gale credential on any Forge, the empty app offers both GitHub's credential and Add Forge first, then Add Consumer. Host conditions (no container runtime, No Linux builder) appear as sentences, never as a blank screen.

### 4.13 Notices and notifications ([Notifications](https://github.com/codymikol/gale/issues/26))

- **R-NOT-1: Notices.** gale records a **Notice** (id, level `problem` or `ending`, subject, text, time) in SQLite whenever a trigger fires, and keeps it forever.
  - **Ending:** one per Run ending, except Declined Runs and endings the Operator caused.
  - **Problem:** fires on a transition into a state that needs the Operator, again only after it clears and returns. The transitions are:
    - an issue entering Needs attention;
    - a Consumer becoming Unhealthy, Secrets unavailable or Unreachable;
    - a failed Prepare, including one below the floor;
    - a Forge's gale credential failing, expiring or expired, but only while that Forge has at least one Consumer;
    - a Forge staying Down for 5 minutes. Down shows at once in the ledger and on the stream, but a Forge that recovers sooner raises nothing;
    - No Linux builder.
  - A Forge problem raises **one** Notice for the Forge, keyed by it (`forge:<name>:down`, `forge:<name>:credential:rejected`), never one per Consumer it stops. Its Consumers raise no Unreachable Notice for it.
  - A saturated Host, a Run waiting for Capacity and the Operator's own Actions never raise a Notice.
- **R-NOT-2: Tab signals.** The tab title and favicon show the Needs attention count, for example `(3) gale`. It counts issues only: a Down or Credential failing Forge, like a Consumer condition, adds nothing to it and is told through its Notice.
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
- **R-PKG-5: Moving onto the GitHub Forge** ([ADR 0016](adr/0016-existing-data-moves-onto-the-github-forge-in-one-migration-and-a-removable-startup-step.md)). Migration 0016 moves a v1 database onto Forges:
  - it adds a `forges` table whose `github` row is always present, and moves the gale credential out of `settings` onto it;
  - it rebuilds `consumers` with a `forge` column and `UNIQUE (forge, repo)`, so Consumer names, Clone paths, Runs and Actions are unchanged;
  - it moves the gale-wide `GH_TOKEN` to the `forge:github` scope, and renames the Notice key `credential:rejected` to `forge:github:credential:rejected`, so a problem already held raises no second Notice.

  A removable startup step moves the matching Value files under `~/.gale/secrets/`. It is idempotent and resumes if interrupted. The upgrade is quiet: one gale-Actor Action ("Moved the gale credential and the gale-wide GH_TOKEN onto the GitHub Forge"), no Notice, no banner and no re-test.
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

### 4.16 Forge testing ([How is Forgejo support tested?](https://github.com/codymikol/gale/issues/85))

- **R-TST-1: The `forgejo` VM check.** A Linux Nix VM check, beside the lifecycle checks, runs nixpkgs `services.forgejo` (the current `forgejo` package) with gale's NixOS module. The `nix` and spindrift stubs from the cargo fixtures are on gale's PATH, so Prepare succeeds offline. The admin and token are made with `forgejo admin`, and repos are set up through the API.
  - **Contract section.** It pins the Forgejo facts gale and `FakeForgejo` rely on, so a nixpkgs bump that changes any of them fails the check:
    - an undefined label in `labels=` returns every open issue;
    - `POST /labels` creates duplicates;
    - `since=` includes the boundary;
    - label, body, state and dependency changes bump `updated_at`, and a dependency change bumps both issues;
    - `limit` is capped at 50;
    - a blocker the token can't see comes back HIDDEN.
  - **Flow section:**
    - Add Forge, then Add Consumer;
    - diff polling: a `ready-for-agent` label makes an issue Queued within one poll, closing it removes it, and a native dependency makes it Blocked;
    - Down: stopping Forgejo marks the Forge Down while its Consumers keep their Queues, and starting it again clears Down;
    - a Run through a stub launcher that records env and argv: `--tracker forgejo --forge-backend forgejo --forgejo-base-url`, `FORGEJO_TOKEN` and no `GH_TOKEN`. It settles, and gale's relabel lands on the real issue.
  - It does not cover 429 and `RateLimit-Policy` (default Forgejo has no limiter), or a real Prepare or Run.
- **R-TST-2: `FakeForgejo`.** A test fake (`tests/support/forgejo.rs`) with each of these as a named behaviour a test can switch on, its doc comment linking each one to its contract assertion:
  - the undefined-label quirk and duplicate `POST /labels`;
  - pages of at most 50 with `Link` and `X-Total-Count`;
  - `since=` including the boundary, on a fake clock with a server `Date` header;
  - `/dependencies`, including HIDDEN entries;
  - no ETag;
  - an optional `RateLimit-Policy`, and 429 with and without `Retry-After`;
  - timeouts, refused connections and 5xx, for Down;
  - 401 and 404 on a repo, and a renamed default branch.

  It reuses the git host fake for clones.
- **R-TST-3: One `Forge` contract suite**, generic over the trait (`observe` with tips, Reach, issues, blockers and health; `states`, `touches`, `relabel`, `test`). It runs against the in-memory adapter, `GitHub` over `FakeGitHub` and `Forgejo` over `FakeForgejo`, so the in-memory adapter can't drift from the real ones. Batching, App installations, the diff picture and pacing have adapter-only tests.
- **R-TST-4: GitHub is unchanged.** After migration 0016:
  - the existing GitHub cargo suite passes through the `GitHub` adapter with only mechanical edits (credential routes moving under a Forge, the `forge` field), and no GitHub assertion weakened;
  - a migration test from a checked-in v1 database fixture shows Consumer names, Clone paths, Runs and Actions identical, `GH_TOKEN` under `forge:github`, the credential out of `settings`, and exactly one Action and no Notice;
  - the Value-file startup step can run twice or be interrupted and resumed, and deleting its code breaks no other test.

  The bare-git test fake `FakeForge` is renamed `FakeGitHost` (and `gale.forge` becomes `gale.git`), so it can't be confused with a **Forge**. There is no live-GitHub test.

---

## 5. Non-functional requirements

- **NF-1: Scale.** Comfortable at 100 Consumers and a few hundred Queue items. On GitHub, polling uses about 3.6% of a 5,000/hour budget at 100 Consumers. On Forgejo, each Consumer costs about 2 requests per poll, so about 50 Consumers per instance fit at 60 s under Codeberg's published 2000 per 600 s. Past that the interval stretches rather than polling failing (R-POL-7). An instance with no published limit polls 100 Consumers at 60 s. An admission pass takes milliseconds.
- **NF-2: Browser connections.** The app stays within HTTP/1.1's 6 connections per origin: one state stream, at most one log stream, and REST.
- **NF-3: Runs survive gale.** No gale restart, crash or upgrade terminates a Run, and the report pipe survives because the relay is detached.
- **NF-4: Secrecy.** It is testable that no response, event or log line contains a Secret value or a command's output.
- **NF-5: Platforms.** Linux (podman, docker, nerdctl, bwrap) and macOS (podman machine, docker, Rancher Desktop), on the Operator's own user account.

---

## 6. Decisions made in this PRD

The tickets left these open or inconsistent. The Operator accepted each one when reviewing this PRD (2026-12-20).

- **G-1: The assumed memory limit is gale-wide.** [How does gale decide how many Runs to admit?](https://github.com/codymikol/gale/issues/7) says the 5g assumed for a flake with no limit "can be changed per Consumer", but the chosen settings layout has no such field. This PRD keeps 5g gale-wide and fixed in v1, shown in the Consumer panel's Footprint fact. If it should be editable, it belongs in the Consumer panel's Settings.
- **G-2: gale-wide Pause.** The same ticket allows Pause "per Consumer or gale-wide", but neither prototype has a gale-wide control. This PRD adds `POST /api/pause|resume` and a Pause all / Resume all control in the `#capacity` panel. That panel and the exit-5 host-tainted pause both concern the Host, so they share a place.
- **G-3: The settings and credential APIs** were never specified. This PRD adds `GET/PUT /api/settings` (Capacity figure, overhead, Prepare reservation, hold wait, retention age), and a credential API, now `GET/PUT /api/forges/{forge}/credential` plus `POST …/credential/test|refresh` (G-6). A credential response returns the kind, the App ID, the Command text and when a Value was set, never a key or token.
- **G-4: Retry prepare** comes from [Clone and flake builds](https://github.com/codymikol/gale/issues/8) but has no place in the prototypes. This PRD puts it in the Consumer panel, shown only when the tip has failed.
- **G-5: Labels are read during Prepare** (R-CON-8). The tickets require reading them but don't say when. Reading them during Prepare matches how the Footprint and Driver are read.

The Forgejo amendment left these open. The Operator accepted each one in [What do the forge-neutral PRD and glossary say?](https://github.com/codymikol/gale/issues/86) (2026-12-28).

- **G-6: The Forge API.** No ticket specified routes for Forges. This PRD adds `/api/forges` (list, add, probe, view, remove), moves the credential routes to `/api/forges/{forge}/credential` and the Forge token Secret to `/api/forges/{forge}/secrets`, and takes `{forge, repo}` or `{url}` on `POST /api/consumers`. The state stream gains a `forge` snapshot, and credential and poll health move from `status` onto it.
- **G-7: Forge problems and the attention signal.** A Down or Credential failing Forge raises one Problem Notice for the Forge, never one per Consumer, and adds nothing to the tab-title count, which stays the Needs attention issues. This matches how Consumer conditions are already told.
- **G-8: Down is notified after 5 minutes.** Down shows at once, but its Notice waits until the Forge has been Down for 5 minutes, so a brief blip on a public instance doesn't raise a notification that stays until dismissed.
- **G-9: A Consumer's Forge is shown beside its repo** as `<forge>: owner/name` on every Forge but GitHub, and the Consumer panel's GitHub section becomes Forge.

---

## 7. Acceptance criteria

gale is done when each of these passes on a Linux host with podman, and the starred ones also pass on macOS with podman machine. Criteria 1–19 are v1's. Criteria 20–24 and the Codeberg smoke test are Forgejo's.

1. **★ Install and log in.** Enabling the home-manager module starts gale. The journal shows a login URL, which opens the app. With `gh` logged in, Settings → Forges shows the GitHub Forge with a working Token and its `GH_TOKEN` pre-filled as `gh auth token`.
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
    - The GitHub Forge's detail in Settings → Forges shows both facts.
15. **★ Notifications.**
    - With notifications on, a Run ending raises one quiet notification.
    - A Consumer turning Unhealthy raises one that stays until dismissed.
    - A page reload replays neither.
    - The tab title shows the Needs attention count.
16. **Settings.** Changing Capacity, the overhead, the Prepare reservation, the hold wait or retention in Settings takes effect on the next pass or prune, and is recorded as an Action.
17. **Remove.** Removing a Consumer with live Runs fails with an error naming them. Once they have settled, removal deletes the Clone and keeps its Runs in history.
18. **Retention.** An ended Run directory older than the retention age is pruned unless it is among its Consumer's newest 20, and its row says logs pruned.
19. **Upgrade.** Installing a newer gale over an older DB takes a backup and migrates. Starting the older gale on the migrated DB refuses with a clear message. This is also run on a v1 database: its Consumers, Runs and history are unchanged, its credential and `GH_TOKEN` are on the GitHub Forge, and no Notice is raised.

These are passed by hand on Linux with podman against a local Forgejo instance. The starred one also passes on macOS.

20. **Add Forge.** Adding a Forgejo Forge with one token shows the instance's version, fills both its gale credential and its `FORGEJO_TOKEN` Secret, and shows all three checks passing.
21. **A Forgejo Queue.** Adding a Consumer on that Forge, by picker or by pasted URL, leads to a Prepared revision, and its `ready-for-agent` issues appear as Queued, with the repo shown as `<forge>: owner/name`.
22. **A Forgejo Run.** A real spindrift Run of a Forgejo issue pushes a branch and opens a PR on the instance, with `FORGEJO_TOKEN` and no `GH_TOKEN` in its env.
23. **Down.** Stopping the instance shows the Forge as Down, with how long, in the Forges ledger. Its Consumers keep their Queues and launch nothing. After 5 minutes one Notice is raised for the Forge, and starting the instance clears Down.
24. **★ Forges are independent.** While the Forgejo instance is Down, a GitHub Consumer keeps polling and launching Runs.

**Codeberg smoke test.** By hand, outside CI and with no secrets in the repo: add Codeberg as a Forge, add a test Consumer there, and check that its Queue appears, that the Forge shows Codeberg's rate limit, and that one Run opens a PR.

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
8. Optional: a Forgejo token refresh file, so a rotated `FORGEJO_TOKEN` reaches a live Run.

## 9. Risks

- **Most of what gale reads is internal to spindrift** (§4.15) and has changed without a breaking marker before. The supported range, the integration tests and the `glob` CI check exist to catch this. Expect to raise the floor often until spindrift reaches 1.0.
- **Losing a bwrap generation:** a build can reclaim an in-flight Run's generation between Passes. spindrift accepts this, and only a GC in that gap loses work.
- **A Token shares one rate-limit bucket** between polling and every Run, so bursts can trip GitHub's secondary limits. The App is the recommended path.
- **Forgejo quirks gale works around** (an undefined label returning every issue, duplicate labels, `since=` boundaries) are behaviour, not contract, and may change between Forgejo versions. The `forgejo` VM check's contract section (R-TST-1) catches this on a nixpkgs bump, but a Forge on another version can still differ.
- **Public instances throttle shared IPs.** On Codeberg, polling and every Run on one token share 2000 requests per 600 s, so many Consumers there stretch the poll interval.
- **A host reboot makes every live Run Lost** ([ADR 0006](adr/0006-gale-supervises-runs-through-files.md)).
