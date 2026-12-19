# What gale depends on from spindrift, and how stable each dependency is

Ticket: [What does gale depend on from spindrift, and how stable is each dependency?](https://github.com/codymikol/gale/issues/22).
Research only; nothing here is a decision. This is the fact base for the
minimum supported contract.

Source: [jordansmall/spindrift](https://github.com/jordansmall/spindrift) at
`main` = `1620998` (`16209983045dfee800640e4886cc5b86d2d90eed`, 2026-12-19),
eight commits past `v0.39.0` (`c48b4ed`). `file:line` citations are at that
commit. Each history entry is `<short sha> <date> <subject> [first release tag
containing it]`, found with `git log -S`/`--follow` over the full history
(9,863 commits, 2026-06-30 to 2026-12-19). Any short sha resolves at
`https://github.com/jordansmall/spindrift/commit/<sha>`.

The list of dependencies comes from ADRs 0001 to 0009, the closed tickets and
the earlier research branches (`research/spindrift-cli-surface`,
`research/spindrift-report-fd-file`, `research/spindrift-missing-image`,
`research/spindrift-subdir-flake`, `research/run-resource-footprint`,
`research/spindrift-run-state`). This file does not repeat their detail. It
adds the history and stability of each item.

## Short answer

- **Versioning policy.** spindrift uses semver through release-please
  (`VERSIONING.md`). It is pre-1.0, so **any minor bump may break the public
  contract**, and patch bumps are meant to be fixes only. The *versioned*
  surface is narrow: the verbs `dispatch`, `build`, `preview` and `doctor`
  (names, flag names, exit codes), `perSystem.spindrift.*` options,
  `lib.mkHarness`/`lib.rosterLib`, `SPINDRIFT_*` names in `lib/env-schema.nix`,
  and a fixed list of label names. **Everything under `cmd/launcher/internal/*`
  is explicitly internal** and "may change without a version bump", as are log
  formatting and `mkHarness`'s `internals`.
- **Most of what gale relies on is outside that surface.** The fd-3 report
  pipe, the `.spindrift/` layout, the Box container name, the bwrap snapshot
  layout, the run input document, the missing-image stderr text, the
  "no host Linux builder" line, the `==> image '<tag>'` line,
  `glob.Overlap` and the `## Touches` / `## Blocked by` grammars are all
  internal. `research` and `recover` are not in the verb list, and neither are
  the recover labels.
- **The churn record is mixed.** The report pipe has only ever grown
  additively since `v0.19.1`. The exit-code table has never renumbered since
  `v0.1.1`, and each code was added at the end. The missing-image texts have
  not changed since they were written. But two things gale reads changed in
  *patch-or-minor releases without a `!` marker*: the Box name
  (`agent-issue-<N>` → `agent-<hash>-issue-<N>`, `v0.36.0`) and the recover
  trigger label (`agent-recover` → `agent-recover-trigger`, `v0.38.2`, a
  patch release). Both were documented in `MIGRATING.md`. Neither tripped the
  semver policy, because both are internal by its definition.
- **Labels are per-Consumer settings, not constants.** `ready-for-agent`,
  `agent-in-progress`, `agent-complete` and `agent-failed` are only the
  defaults of `issues.labels.{dispatch,inProgress,complete,failed}`, and the
  research verdict labels come from `issues.research.verdicts`. gale has to
  read them from each Consumer's resolved settings, not hard-code them.
- **Cheapest version read:** the Consumer's `flake.lock` (no eval, no build)
  gives the locked spindrift **rev**. Mapping it to a release needs either the
  input's `.release-please-manifest.json` (one eval-only read) or
  `nix run <flakeref> -- --version`, which prints
  `spindrift <version> (rev <Consumer shortRev>)`. That `rev` is the
  **Consumer's** commit, not spindrift's. Between releases the version string
  stays at the last release, so only the lock rev identifies an unreleased
  pin. spindrift publishes **no flake output carrying its version**.
- **Release practice.** 66 `v*` tags from `v0.1.1` (2026-07-07) to
  `v0.39.0` (2026-12-19), about one every 2.5 days, plus per-Connector tags
  (`github-v0.6.6`, `forgejo-v0.4.3`, ...). Releases are cut by merging a
  release-please PR, which tags `vX.Y.Z` and creates a GitHub Release.
  88 commits between `v0.1.1` and `v0.39.0` carry a `!` breaking marker, and
  `CHANGELOG.md` has 23 "BREAKING CHANGES" sections. The documented upgrade
  path is "move the flake input to the new tag"
  (`github:jordansmall/spindrift/vX.Y.Z`), but the default template pins
  `github:jordansmall/spindrift` with no ref, so most Consumers will lock an
  arbitrary `main` commit.

## Summary table

"Status" uses three values:

- **versioned**: inside `VERSIONING.md`'s public contract. A break needs a
  minor bump (pre-1.0) and a `!` marker.
- **documented, unversioned**: described in `docs/reference.md`, an ADR or
  `MIGRATING.md`, but internal by `VERSIONING.md`'s rules.
- **internal**: implementation detail. gale reads it from code only.

| # | Dependency | Introduced | Changed since? | Status |
|---|---|---|---|---|
| 1 | `apps.default` = CLI wrapper, run with `nix run <flakeref># -- <verb>` | `v0.1.1` | aliases `.#run`/`.#build` removed `v0.5.0` (`1044e2e`, `!`) | versioned (`mkHarness` return `{ apps }`) |
| 2 | Verb `dispatch <N>` (selective) | `v0.1.2` (`ab9a59f`, `42b342a`) | piped stdin no longer confirms (`52efb4d` `v0.26.0`, #4995); off-route issues also need `--yes` (`fcb55f2`, `v0.34.0`) | versioned |
| 3 | Verb `research <N>` | `v0.5.0` (`70bb24e`) | no incompatible change found | documented, unversioned (not in the verb list) |
| 4 | Verb `recover <N>` | `v0.1.2` (`2f7cf8d`, renamed from `engage`) | queue mode with no N `v0.23.2` (`f778920`); ignores `--no-build` | documented, unversioned |
| 5 | Verb `build` | `v0.1.1` (`ce03be9`) | no incompatible change found | versioned |
| 6 | `--no-build` | `v0.1.2` (`a735b14`) | no | versioned (dispatch flag) |
| 7 | `--max-jobs`, `--max-parallel`, `--memory-limit` | `v0.1.1` (`b5be8f2`, schema-derived flags) | empty `--memory-limit` disables `v0.14.0` (`ced1389`) | versioned |
| 8 | Exit codes 0 to 7 | 0/1 `v0.1.1`; 2,3 `c269e72` `v0.1.1`; 3 repurposed `b9ffbbe` `v0.3.0`; 4 `v0.4.0`; 5 `4c106a8` `v0.8.0`; 6 `d25591c` `v0.11.0`; 7 `e611841` `v0.19.0` | never renumbered; table moved to `internal/exitcode` `6f9c62b` `v0.31.0` | versioned for `dispatch`; the table lives in `internal/` |
| 9 | A knob in the env → exit 6 | warning `v0.5.0` (ADR 0020); error `c56e503` `v0.31.0` (`!`) | yes, warn → fatal | documented, versioned via exit codes |
| 10 | Two-signal stop: drain, then abort; exit 7 | `e611841`, `9b30c83` `v0.19.0` | no | documented, unversioned |
| 11 | fd-3 report: `SPINDRIFT_REPORT_FD`, FIFO check, close-on-exec, 4096-byte lines | `18fc65d` `v0.19.1` | no | documented as "daemon-to-child plumbing, not a knob": internal |
| 12 | Report events and fields | `box`, `settled` `v0.19.1`; `not_due` `v0.23.1`; `pass_log`, `pr_url`, `model` `v0.23.3`; `ci_wait` `v0.25.0`; `image_build` `v0.25.0`; `key_kind` `v0.39.0` | additive only, wire kept byte-identical across refactors | internal (ADR 0053) |
| 13 | `settled.state` ∈ `complete`/`failed`/`recoverable`/`ambiguous` | `v0.19.1` (`1d8729b`); `ambiguous` state since `v0.10.0` | no | internal |
| 14 | `SPINDRIFT_DAEMON_POOL_CHILD` | `1744955` `v0.33.0` | no | internal |
| 15 | `.spindrift/logs/` and Pass log names (`issue-<N>.log`, `-fix-<K>.log`, `-conflict-resolve.log`, `.prior-run.N`) | names `v0.1.1`; moved under `.spindrift/logs` `0034182` `v0.8.0`; `.prior-run.N` `fc7aaae` `v0.11.0` | moved once (`v0.8.0`) | documented, unversioned ("log formatting" is internal) |
| 16 | Claim lock `.spindrift/logs/issue-<N>.lock` | `1f98c98` `v0.20.0` | no | internal |
| 17 | `.spindrift/outbox/`, `.spindrift/dispatch-records.db`, `issue-<N>.recover.json` | outbox `v0.6.1`; DB `2e93806` `v0.24.0`; `recover.json` `5f8e341` `v0.23.2` | DB schema is at v6 internally (`dispatchrecord/store.go:122`) | internal |
| 18 | Label names (dispatch / in-progress / complete / failed) | `v0.1.1` (`e7bd37c`, `34230b3`) | names unchanged; **configurable per Consumer** | versioned (defaults) |
| 19 | Research labels (`agent-research`, `-in-progress`, verdict labels) | `v0.5.0` (`76fca9d`) | verdict set configurable (ADR 0022) | versioned (defaults) |
| 20 | Priority labels `agent-priority-*` | `a813869` `v0.10.0` | no | versioned |
| 21 | Recover trigger label | `agent-recover` early | **renamed to `agent-recover-trigger`**, `91fc516` `v0.38.2` (patch, no `!`) | unversioned |
| 22 | Box container name | `agent-issue-<N>` `v0.1.1` | **`agent-<sha256(realpath cwd)[:12]>-issue-<N>`**, `44151d9` `v0.36.0` (no `!`) | documented in `MIGRATING.md`, internal |
| 23 | OCI image tag `<imageName>:<store-hash>` | `72da237` `v0.1.1` | no | internal |
| 24 | `==> image '<tag>' already loaded` (and sibling lines) | `efad797` `v0.1.2`; "not found — building first" etc. `d13e641` `v0.19.0` | wording stable since `v0.3.0` (`5b5ce8b`) | internal (log formatting) |
| 25 | bwrap generation = basename of the agent-closure path; `.spindrift/nix-var-snapshot/<gen>/` | flat snapshot `28835a5` `v0.13.0`; per-closure dir `e8f35df` `v0.13.0` | **inner layout versioned by host DB** (`<gen>/db-<V>/nix/db/db.sqlite`), `745d578` `v0.30.1`; flat pre-`v0.30.1` dirs still accepted | internal (ADR 0042) |
| 26 | `.spindrift/nix-gcroots/<gen>/`, reclaim of other generations | gcroots `a1b57fb` `v0.30.1`; reclaim `e8f35df` `v0.13.0` | many fixes in `v0.30.1`, `v0.38.0` | internal |
| 27 | `perSystem.spindrift.infra.limits.memory` (`MEMORY_LIMIT`, default `5g`) | knob `429d48e` `v0.1.1` (default 4g); 5g `013cf16` `v0.5.0`; option path `9f7e580` `v0.9.0` (was `settings.sandbox.memoryLimit`) | default raised once, option path moved once, empty disables `v0.14.0` | versioned (option name, not its default) |
| 28 | Reading the memory limit: `launcher-run-input.json` `settings.MEMORY_LIMIT` | `da0b69e` `v0.5.0` | file name unchanged; only under `harness.internals` (`f8a9ca2` `v0.11.0`) | internal ("free to churn") |
| 29 | Missing image stderr, OCI: ``image absent; run `spindrift build` `` | `efad797` `v0.1.2` | never changed | internal |
| 30 | Missing image stderr, bwrap: `nix store snapshot not found at <path>; run "launcher build" first` | `28835a5` `v0.13.0` | text unchanged; `<path>` changed with #25 in `v0.30.1` | internal |
| 31 | `==> no host Linux builder; building the image inside a <img> container` | `884037f` `v0.1.1` | not changed since the Go launcher (`v0.1.1`) | internal |
| 32 | `recover` ignores `--no-build` | at least `v0.18.1` (`1e5510d` comment) | no | internal (`main.go` comment) |
| 33 | Connector sandbox image built lazily mid-Run | `0fca7df` `v0.32.0` | no | internal |
| 34 | `glob.Overlap` semantics | `4b86264` `v0.4.0` | **semantics changed** `daba020` `v0.23.2` (exact wildcard/class intersection, fail closed on malformed); memory fix `5b2b1c6` | internal |
| 35 | `## Touches` grammar and in-flight touch-set (declared + open PR files) | `5a2bfce`, `485b063` `v0.2.1` | code blocks ignored `v0.5.1`; overlap gate skipped for advise-only kinds `v0.30.1`; PR resolved by branch `v0.32.0` | internal |
| 36 | `## Blocked by` / native dependency grammar | `v0.1.x` | sentinels `v0.5.1`; `#N` line fix `v0.30.2`; **cross-repo blockers now block** `05f2826` `v0.36.2` | documented (`MIGRATING.md`), internal |
| 37 | `ISSUE_ROUTE` + selective dispatch | `fcb55f2` `v0.34.0` | new: off-route `dispatch <N>` aborts (exit 1) without `--yes` | versioned option, internal behaviour |
| 38 | `$PWD/harness.env` sourced by the wrapper | `e7bd37c` `v0.1.1` | no | documented, internal |
| 39 | `--version` | `4fbf0fe` `v0.1.2` | output format unchanged | versioned as a flag (`cliflags_gen.go:26`) |

## Detail per dependency

### CLI entry point, verbs and flags (rows 1 to 7)

- `apps.default` is the `spindrift` wrapper (`lib/mkHarness.nix:2176-2179`),
  which execs `launcher --input <run input document> "$@"`
  (`lib/mkHarness.nix:1779-1795`). `mkHarness`'s return value
  `{ image, spindrift, packages, apps }` is versioned (`VERSIONING.md`,
  "Flake options").
- `VERSIONING.md` lists **`dispatch`, `build`, `preview`, `doctor`** as the
  versioned verbs. `research` and `recover` are missing from the list even
  though both are documented verbs (`docs/reference.md`). The list has not
  been updated since `VERSIONING.md` was written in `eaa71a4` (`v0.1.1`),
  before either verb existed in its current form. gale should ask upstream to
  add them.
- Flags are generated from `lib/env-schema.nix` (`b5be8f2`, `v0.1.1`). A
  knob's flag name is derived from its env name (`MAX_JOBS` → `--max-jobs`),
  and `MIGRATING.md`'s generated table (`MIGRATING.md:3060-3100`) still lists
  `MAX_JOBS`/`--max-jobs`, `MAX_PARALLEL`/`--max-parallel`,
  `MEMORY_LIMIT`/`--memory-limit` with the same spelling they had at
  `v0.1.1`. No rename was found for any of the three.
- Selective `dispatch <N>`:
  - `--yes`/`--force` arrived with variadic args (`ab9a59f`, `v0.1.2`).
  - A piped `y` stopped confirming an unlabeled issue (`52efb4d`, `v0.26.0`, #4995,
    `MIGRATING.md:1644-1651`). Without a TTY, an unlabeled issue aborts
    non-zero unless `--yes` is given.
  - Since `fcb55f2` (`v0.34.0`) the same applies to issues outside
    `ISSUE_ROUTE` (`cmd/launcher/selective.go:94-125`; error text
    `aborted: unlabeled or off-route issue(s) not confirmed`). **gale's
    eligibility filter must apply the Consumer's `issues.route` too**, or a
    picked issue exits 1.
  - An issue evicted for an unmet blocker prints
    `no issues to dispatch after eviction` and returns **exit 0** with no
    `box` record (`selective.go:50-58`, `main.go:2014-2027`). A deferral by
    the touch gate returns exit 3. So a Declined Run shows up as either exit 3
    or exit 0 with no `box` record.
- `recover` strips `--no-build` without error and always builds
  (`cmd/launcher/main.go:2136-2144`). The comment that says so is at least as
  old as `1e5510d` (`v0.18.1`).

### Exit codes (rows 8 and 9)

- The enum (`cmd/launcher/internal/exitcode/exitcode.go:39-55`) is
  `Dispatched`=0, `Failed`=1, `QueueEmpty`=2, `NoneDispatchable`=3,
  `ImageStale`=4, `HostTainted`=5, `ConfigInvalid`=6, `SignalledStop`=7.
- History: 2 and 3 arrived together in `c269e72` (2026-07-06, `v0.1.1`), with
  3 first meaning "drained behind a barrier". `b9ffbbe` (2026-07-10, `v0.3.0`)
  gave 3 its current meaning, "open issues exist but none are dispatchable".
  The other codes were each appended: 4 (`07b3298`/`8b529f0`, `v0.4.0`),
  5 (`4c106a8`, `v0.8.0`), 6 (`d25591c`, `v0.11.0`), 7 (`e611841`,
  `v0.19.0`). **No code has been renumbered or removed.** The table was
  gathered into the `exitcode` package in `6f9c62b` (`v0.31.0`).
- `doctor` has its own table (`4a344b7`, `v0.11.0`, `!`). gale doesn't use it.
- Exit codes for `dispatch` are versioned; the package that holds them is
  `internal/`. Exit codes of `research`/`recover` are not explicitly
  versioned (see the verb list above).
- The knob-in-env rule went from a warning (ADR 0020, `v0.5.0`,
  `MIGRATING.md:3034`) to a fatal exit 6 in `c56e503` (`v0.31.0`, `!`;
  `MIGRATING.md:1287-1300`). Only `--version` still answers with a knob in
  the env.

### Signals (row 10)

- Drain on the first signal and exit 7: `e611841` (2026-09-19, `v0.19.0`).
  Abort on the second: `9b30c83` (same day, `v0.19.0`). The reclaim comment
  text ("Aborted on signal: reclaimed back to Dispatchable.") dates from
  `caf0062` (`v0.21.2`).
- No later behavioural change was found. Documented in
  `docs/reference.md` (two-stage latch), not in `VERSIONING.md`.

### fd-3 report (rows 11 to 14)

- Introduced in `18fc65d` "feat(report): give the child a report channel"
  (2026-09-22, `v0.19.1`), with `box` and `settled` emitted from `1d8729b`.
  The FIFO check (`S_IFIFO`), `CloseOnExec` and `MaxLine = 4096` are all
  present in that first commit, unchanged since.
- Events and fields have only been **added**:
  `not_due` (`cc2c393`, `v0.23.1`), `pass_log` on `box` (`d001661`),
  `pr_url` on `settled` (`5a8fab2`), `model` (`77aa555`, all `v0.23.3`),
  `ci_wait` (`991378e`, `v0.25.0`), `image_build` (`6a41c26`, `v0.25.0`),
  `key_kind` (`b72c695`, `v0.39.0`). `565491741` (`v0.20.2`) refactored the
  key type and states that records "stay byte-identical"
  (`cmd/launcher/internal/report/report.go:99-101`). The very first wire had
  `issue` without `omitempty`; it now has it, which matters only to a reader
  that requires the key on keyless `image_build`.
- Status: ADR 0053 and `docs/reference.md:14701-14716` call it
  "daemon-to-child plumbing, not a knob". `SPINDRIFT_REPORT_FD` is **not** in
  `lib/env-schema.nix`, so the `SPINDRIFT_*` clause of `VERSIONING.md` does
  not cover it. The package sits in `cmd/launcher/internal/report`. The
  in-repo consumer (the daemon) is shipped with the same commit as the child,
  so upstream has had no reason to version it.
- `SPINDRIFT_DAEMON_POOL_CHILD` arrived in `1744955` (`v0.33.0`). Internal.

### `.spindrift/` layout (rows 15 to 17)

- `cmd/launcher/internal/hostpaths/hostpaths.go` (created `b1ea1b8`,
  `v0.23.2`) holds `outbox/`, `mirror/`, `credentials/`, `logs/`,
  `late-merge-sweep.lock` and `dispatch-records.db`.
- Logs moved under `.spindrift/logs` in `0034182` (2026-07-28, `v0.8.0`).
  Before that they were elsewhere. The Pass-log name stems are older:
  `issue-<N>.log` (`v0.1.1`), `issue-<N>-fix-<K>.log` (`febc8ca`, `v0.1.1`),
  `issue-<N>-conflict-resolve.log` (`bc93d46`, `v0.1.1`). Now built at
  `cmd/launcher/internal/dispatch/box.go:208-216`.
- Prior-run quarantine `.prior-run.N`: `fc7aaae` (`v0.11.0`).
- Claim lock `issue-<N>.lock` (`dispatch/claim.go:19`): `1f98c98`
  (`v0.20.0`).
- `dispatch-records.db`: `2e93806` (`v0.24.0`). It has its own internal
  migration chain (`dispatchrecord/store.go:122`, v6). gale reads none of it
  directly in the current design.
- `issue-<N>.recover.json`: `5f8e341` (`v0.23.2`). gale defers recover give-up
  to it (ADR 0002).
- `MIGRATING.md` also records renames of Connector record files under
  `.spindrift/logs/` (`primary-*` → `connector-*`, #7468), which shows the
  directory's contents are treated as free to rename with a migration note.

### Labels (rows 18 to 21)

- `VERSIONING.md` versions the default names: `ready-for-agent`,
  `agent-in-progress`, `agent-complete`, `agent-failed`, the research set,
  `agent-priority-{critical,high,low}` and `agent-ambiguous-spec`.
  `agent-trigger` was removed from that list in `7eb2f4b` (`v0.11.0`, `!`).
- **They are only defaults.** `issues.labels.dispatch|inProgress|complete|failed`
  (`LABEL`, `IN_PROGRESS_LABEL`, `COMPLETE_LABEL`, `FAILED_LABEL`;
  `docs/flake-options.md:59-62`) and `issues.research.verdicts`
  (`docs/flake-options.md:65`) are per-Consumer settings. A Jira tracker in
  `status` mode uses no labels at all. gale has to read the resolved names
  from each Consumer's run input document (the same eval it does for the
  Footprint).
- The recover queue's trigger label is **not** in the versioned list. It was
  renamed `agent-recover` → `agent-recover-trigger` in `91fc516`
  (2026-12-11), shipped in patch release `v0.38.2` (`MIGRATING.md:74-85`).
  It is hard-coded in `dispatchkind/kinds_gen.go:169`, not configurable.
  The research CI trigger went through the same rename earlier
  (`agent-research-trigger`, #3603, `v0.19.0`).
- Priority labels resolve to tiers since `a813869` (`v0.10.0`).

### Container and image names (rows 22 to 24)

- Box name: `agent-issue-<N>` from the first launcher (`v0.1.1`), changed by
  `44151d9` "fix(dispatch): namespace Box names by checkout" (2026-11-28,
  `v0.36.0`) to `agent-<first 12 hex of sha256(realpath(cwd))>-issue-<N>`
  (`cmd/launcher/internal/dispatch/terminate.go:12-43`). On bwrap the same
  name is the `spindrift-<name>` cgroup. A `fix:` with no `!`; documented in
  `MIGRATING.md:415-438`, which warns that a Box started before the upgrade is
  invisible to the new launcher. gale's Force-kill fallback must know which
  form its pinned spindrift uses.
- OCI tag `"${imageName}:${imageHash}"` with `imageHash` = the image store
  path's hash (`lib/runners/oci.nix:43`, `lib/mkHarness.nix:1532-1544`):
  `72da237` (`v0.1.1`). Unchanged.
- `==> image '<tag>' already loaded` (`oci.go:198`) since `efad797`
  (`v0.1.2`); the early-return print `5b5ce8b` (`v0.3.0`); the "being realized
  elsewhere", "already realized elsewhere" and "not found — building first"
  lines from `d13e641` (`v0.19.0`). gale parses the tag out of these at
  Prepare (ADR 0004). All are log formatting, so internal.

### bwrap generation and snapshot layout (rows 25 and 26)

- Generation = `SafePathComponent(IMAGE_TAG)` = basename of the agent-closure
  store path (`runner/generation.go:24-33`,
  `runner/bwrap/generation.go:226-232`; `IMAGE_TAG = agentClosurePath` at
  `lib/runners/bwrap.nix:70-73`, issue #2667).
- Snapshot root `.spindrift/nix-var-snapshot/` arrived flat in `28835a5`
  (2026-08-30, `v0.13.0`) and was scoped per closure in `e8f35df` (same
  release, issue #2680).
- **Layout inside a generation changed in `v0.30.1`** (#6072, `745d578`,
  `d15d004`, `ca2fadb`, `43797e1`, `6d052e1`): the DB now sits at
  `<gen>/db-<V>/nix/db/db.sqlite`, versioned by the host DB, and `IsReady`
  picks the newest (`runner/bwrap/bwrap.go:243-275`,
  `generation.go:144-146, 591`). A flat pre-#6072 snapshot still counts as
  built. ADR 0004's probe ("check `.spindrift/nix-var-snapshot/<generation>/`")
  is only a directory check, which a failed snapshot's leftover dir would pass;
  spindrift itself checks for `db.sqlite` for exactly that reason (#2664).
- `nix-gcroots/<gen>/`: `a1b57fb` (2026-10-23, `v0.30.1`). Reclaim of other
  generations after a build: `e8f35df` (`v0.13.0`), reworked repeatedly
  through `v0.30.1` and `v0.38.0` (`generation.go` log above).
- All internal (ADR 0042, `cmd/launcher/internal/runner/bwrap`).

### Memory limit (rows 27 and 28)

- Knob `MEMORY_LIMIT` added in `429d48e` (2026-07-05) with default `4g`;
  raised to `5g` in `013cf16` (`v0.5.0`, issue #712). Empty disables since
  `ced1389` (`v0.14.0`).
- The flake option was `perSystem.spindrift.settings.sandbox.memoryLimit`
  and became `perSystem.spindrift.infra.limits.memory` in the domain-tree
  rework (`9f7e580`, `v0.9.0`; mapping at `MIGRATING.md:3163`). The option
  name is versioned; its default is not called out as such.
- The resolved value lives in `launcher-run-input.json`
  (`settings.MEMORY_LIMIT`), created by `da0b69e` (`v0.5.0`, ADR 0020), and is
  reachable only under `harness.internals` (`f8a9ca2`, `v0.11.0`), which is
  explicitly outside the contract. ADR 0003 already records this coupling.

### Missing-image and builder texts (rows 29 to 31)

- OCI: ``image absent; run `spindrift build` `` — one commit ever,
  `efad797` "feat(runner): add IsReady() to Runner interface" (2026-07-07,
  `v0.1.2`). Unchanged for 5.5 months.
- bwrap: `nix store snapshot not found at %s; run "launcher build" first` —
  one commit ever, `28835a5` (`v0.13.0`). The text is unchanged, but the path
  it names changed with the snapshot layout in `v0.30.1`.
- `==> no host Linux builder; building the image inside a %s container`
  (`runner/oci/oci.go:365`) — first in `884037f` (2026-07-02); every later
  hit is the bash→Go port within `v0.1.1`. Unchanged since.
- All are free text. A dedicated exit code or report event would replace
  them (already on gale's upstream wish list, ADR 0004).

### Touch gate and blockers (rows 34 to 36)

- `glob.Overlap` was added in `4b86264` (`v0.4.0`). Its **semantics changed**
  in `daba020` "fix(glob): intersect wildcard segments exactly" (`v0.23.2`,
  #4682): two wildcard segments that share a match now overlap, `[...]`
  classes are honoured, and a malformed pattern fails closed (overlaps).
  `5b2b1c6` kept that linear in memory. gale's Rust port must track this file
  (`cmd/launcher/internal/glob/glob.go`) and its tests.
- The touch-set for in-flight issues is declared `## Touches` paths **plus the
  open PR's changed files** (`waves/touches.go:10-20`, since `485b063`,
  `v0.2.1`). The overlap gate is skipped for advise-only kinds (research)
  since `5b53e5a` (`v0.30.1`), and is off unless `OVERLAP_GATE=defer`
  (`waves/touches.go:35-40`). gale's port needs the same three rules.
- `## Touches` grammar (`forge/touches.go`, `5a2bfce`, `v0.2.1`): heading
  `(?i)^#+\s*touches\s*:?\s*$`, bullets only, code contexts ignored since
  `d610e81` (`v0.5.1`).
- `## Blocked by` / native dependencies (`forge/blockers.go`) changed several
  times: sentinel bullets (`v0.5.1`), `#N` lines no longer closing the section
  (`c0d9983`, `v0.30.2`), and **cross-repo blockers now hold the dependent**
  (`05f2826`, `v0.36.2`; `MIGRATING.md:278-288`). gale's poller counts
  blockers itself, so it must follow these rules or selective dispatch will
  evict issues gale picked (exit 0, no `box`).

### Other (rows 32, 33, 37 to 39)

- Connector sandbox image (`0fca7df`, `v0.32.0`), realized lazily even under
  `--no-build`. Internal.
- `harness.env` sourcing from `$PWD` (`lib/mkHarness.nix:1722-1742`) dates
  from the first wrapper, `e7bd37c` (`v0.1.1`).

## Versions gale can read cheaply

| Source | What it gives | Cost | Caveats |
|---|---|---|---|
| Consumer `flake.lock` | `nodes.<input>.locked.rev` (spindrift commit) and `original.ref` if the Consumer pinned a tag | a JSON read; no Nix | The input name varies (`spindrift`, or e.g. `core` for `?dir=core` Consumers, `templates/core-connector/flake.nix:7`); find it by `locked.owner == "jordansmall" && locked.repo == "spindrift"`. A rev is not a version. The default template pins no ref (`templates/default/flake.nix:7`), so most locks name a `main` commit |
| `.release-please-manifest.json` at the locked rev | the `"."` entry, e.g. `"0.39.0"`; the same value is baked into every binary (`lib/harness-core.nix:12`) | one eval-only read of the already-fetched input, e.g. `builtins.readFile "${(builtins.getFlake "<flakeref>").inputs.spindrift.sourceInfo.outPath}/.release-please-manifest.json"` (not run) | Reports the **last release** for any commit between releases (the manifest only moves on a release PR). Use `sourceInfo.outPath` for `?dir=` inputs |
| `nix run <flakeref> -- --version` | `spindrift 0.39.0 (rev <Consumer shortRev>)` (`cmd/launcher/flags.go:20-26`) | builds the wrapper and launcher (already built by Prepare); runs before the knob-env check (`main.go:2262-2276`) | `rev` is the **Consumer** flake's `self.shortRev` (`lib/flakeModule.nix:983`), not spindrift's. Same last-release caveat |
| derivation names | `spindrift-launcher-<version>` (`lib/mkHarness.nix:1698`) | eval of the derivation graph | internal, same caveats |
| A flake output | none | — | `flakeModule` publishes only `packages`, `apps`, `formatter`, `spindrift.driverDeprecations` (`lib/flakeModule.nix:1148-1153`). Nothing carries a version |

So the best key for a "minimum supported contract" check is the **locked
rev**, with the manifest version as the human-readable label. A rule like
"spindrift ≥ X" can be checked by asking whether the locked rev contains the
commit that introduced X (`git merge-base --is-ancestor` against a spindrift
mirror), or, coarser, by comparing the manifest version.

## Release and tag practice

- release-please in manifest mode (`.github/workflows/release-please.yml`,
  `.release-please-manifest.json`), Conventional Commits. A human merges the
  release PR; release-please then tags `vX.Y.Z` and creates the GitHub
  Release. Connectors under `connectors/*` are versioned separately with
  prefixed tags (`github-v0.6.6`, `claude-v0.4.3`, ...).
- 66 `v*` tags from `v0.1.1` (2026-07-07) to `v0.39.0` (2026-12-19). Every
  tag is reachable from `main`; there are no release branches.
- Pre-1.0 rules (`VERSIONING.md`): `feat!`/`fix!` → minor; `feat`/`fix` →
  patch. In practice breaking changes land roughly every minor: 88 `!`
  commits and 23 BREAKING sections over 39 minors. Internal changes that hit
  gale (Box name, recover label) went out as plain `fix:` commits, one of
  them in a patch release.
- `MIGRATING.md` (3,302 lines, newest first) has an entry for every
  user-visible change, internal or not. It is the most reliable changelog for
  gale's purposes.

## Implications for gale (for the contract ticket)

1. The safe core, both versioned and historically stable: `apps.default`,
   `dispatch`/`build`, `--no-build`, `--max-jobs`, `--max-parallel`,
   `--memory-limit`, exit codes 0 to 7, `infra.limits.memory`, default label
   names, `--version`.
2. Stable in practice but unversioned: the fd-3 report (additive since
   `v0.19.1`), the two-signal stop, the Pass-log names, the missing-image
   texts, the image tag. Worth asking upstream to promote, starting with the
   report pipe and the `research`/`recover` verbs.
3. Unversioned and recently changed, so gale must branch on the pinned
   version or avoid them: Box name (`v0.36.0`), recover trigger label
   (`v0.38.2`), bwrap snapshot layout (`v0.30.1`), `glob.Overlap`
   (`v0.23.2`), cross-repo blockers (`v0.36.2`), `ISSUE_ROUTE` confirmation
   (`v0.34.0`).
4. Labels and routes must be read per Consumer from the resolved settings,
   not hard-coded.
5. A natural floor is `v0.36.0` (Box naming by checkout, which ADR 0004's
   one-Clone-per-Consumer model assumes) or `v0.38.2` if gale relies on the
   recover trigger label. Everything else gale uses is older.
