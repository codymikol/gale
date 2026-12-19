# How does gale detect a `--no-build` Run whose Box image is missing?

Ticket: [codymikol/gale#16](https://github.com/codymikol/gale/issues/16).
Source: spindrift at upstream `main` = `30ebb76` (`30ebb76cdb8b43f6febf18ff2cb503b533df58a2`).
All `file:line` citations are at that commit.

## Short answer

The image check runs in spindrift's `bootstrap`, **before any issue is
claimed**. For `dispatch` and `research`, a missing image makes the child
print one stderr line and exit **1**, with **no fd-3 records at all**. Exit 1
is spindrift's generic `Failed` code, so the stderr line is the only thing
that marks the cause. There is no dedicated exit code and no report event.

| Runtime | Exit | Last stderr line | fd-3 records | Claim taken? |
|---|---|---|---|---|
| podman, docker (also rancher, nerdctl) | 1 | ``image absent; run `spindrift build` `` | none | no |
| bwrap, `nixInBox` on (the default) | 1 | `nix store snapshot not found at <dir>/db.sqlite; run "launcher build" first` | none | no |
| bwrap, `nixInBox` off | no pre-claim check. The Run starts, and the Box fails if the store closure was collected | `settled` with state `failed`, reason `box-failed` | **yes**: spindrift labels the issue `agent-failed` |

Two exceptions change the picture:

- **`recover` ignores `--no-build`.** It always builds a missing image itself
  (`main.go:2144`), which ADR 0004 forbids.
- **bwrap with `nixInBox` off has no readiness check.** A collected closure
  only shows up after the claim, as an ordinary Box failure.

## The `--no-build` path

`bootstrap(connectors, stdout, ensureReady, kind, selfContained)` is the
shared prologue of `recover`, `dispatch`, `research` and the butler verbs
(`cmd/launcher/bootstrap.go:60-64`). Near its end it calls
`r.EnsureReady()` (build if absent) or, under `--no-build`, `r.IsReady()`
(check only), and returns the error unchanged (`bootstrap.go:147-153`).

- `dispatch` passes `!parsed.noBuild` (`cmd/launcher/main.go:2170`).
  `research` does the same (`main.go:2182`). On error, both print the error
  as one stderr line and return `bootstrapExitCode(err)` (`main.go:2171-2173`,
  `:2183-2186`).
- `bootstrapExitCode` maps every error except `errConfigInvalid` to
  `exitcode.Failed` (`main.go:2065-2074`). An image error does not wrap
  `errConfigInvalid`, so the exit is `Failed`.
- `exitcode.Failed` is 1. The `Dispatch` enum runs `Dispatched`=0, `Failed`=1,
  `QueueEmpty`=2, `NoneDispatchable`=3, `ImageStale`=4, `HostTainted`=5,
  `ConfigInvalid`=6, `SignalledStop`=7
  (`cmd/launcher/internal/exitcode/exitcode.go:39-55`).
  - `ImageStale` (4) is **not** this case. Only continuous mode returns it,
    when the loaded image goes stale mid-loop
    (`cmd/launcher/internal/waves/continuous.go:35-39`, `:575`;
    `main.go:2052-2053`). A one-shot `--no-build` child never returns it.
- `recover` ignores `--no-build` and always passes `ensureReady=true`.
  `parseIssuePositionals` strips the flag without error
  (`cmd/launcher/flags.go:62-68`), and the handler hardcodes `true`. Its own
  comment says "noBuild and yes are dispatch/research knobs recover has no
  use for" (`main.go:2136-2144`). A `recover` Run whose image is missing
  therefore **builds it inside the Run**, emitting the `image_build`
  `started`/`finished` pair (see below).

### Claim ordering

Nothing is claimed before `bootstrap` returns:

- The label claim (`Dispatchable -> InProgress`) is made by
  `LabelClaimer.Claim` (`cmd/launcher/internal/waves/claimer.go:36-54`). It is
  called per issue inside `dispatchWave` (`waves/engine.go:119`), which only
  runs after `bootstrap` has returned a `launchContext`.
- The per-issue host flock `.spindrift/logs/issue-<N>.lock` is taken in
  `Dispatch.Run` (`cmd/launcher/internal/dispatch/box.go:226-235`) and, for
  recover, in `main.go:1376`. Both come after `bootstrap`.

So for podman, docker, and bwrap with `nixInBox` on, a missing image leaves
the issue's labels and claim exactly as gale found them.

### fd-3 records

`report.Install(report.FromEnv(...))` runs first in `mainRun`
(`main.go:2262-2265`), so the reporter is live. But no code between there and
`IsReady` emits a record. Every `report.*` emit site is listed below. Each is
either after the claim or on the build path:

- `report.Box`: `dispatch/box.go:338` (in `announce`, after `ClaimIssue`),
  `main.go:1479`, `recover_queue.go:132`.
- `report.Settled`: `settle/gate.go:365`.
- `report.Model`, `report.CIWait`, `report.NotDue`: in the Box, settle and
  butler.
- `report.ImageBuild`: only on the **build** paths, `oci.go:219-222` (inside
  `realizeImage`) and `bwrap.go:1558-1559` (inside `ensureReady`). `IsReady`
  never reaches them.

A `--no-build` image miss therefore produces an **empty** `report.jsonl`. The
same holds for every other `bootstrap` failure (config, gates, network), so
an empty report alone does not identify the cause.

## Per runtime

### podman, docker, rancher, nerdctl (OCI adapter)

```go
// cmd/launcher/internal/runner/oci/oci.go:121-134
func (a *ociAdapter) imagePresent(image string) bool {
	inspect := exec.Command(a.cli, "image", "inspect", image)
	inspect.Stdout = io.Discard
	inspect.Stderr = io.Discard
	return inspect.Run() == nil
}

func (a *ociAdapter) IsReady() error {
	if a.imagePresent(a.boxImg.tag) {
		return nil
	}
	return errors.New("image absent; run `spindrift build`")
}
```

- stderr gets exactly ``image absent; run `spindrift build` `` as its last
  line. The tag is **not** named.
- `imagePresent` treats **any** non-zero `image inspect` as "absent". A
  stopped docker daemon, a stopped podman machine on macOS, or a socket
  permission error all produce the same message. The only runtime
  prerequisite spindrift checks before this is "CLI on PATH"
  (`cmd/launcher/internal/runner/validate.go:41-53`).
- The tag is `"${imageName}:${imageHash}"`, where `imageHash` is the image
  store path's hash (`lib/runners/oci.nix:43`, `lib/mkHarness.nix:1532-1544`).
  It changes whenever the image derivation changes, so each Prepared
  revision with a different image has its own tag, and older tags are not
  removed when a new one is loaded.
- Pruning: tagged images are not "dangling", so a plain
  `podman image prune` / `docker image prune` leaves them. `prune -a`,
  `system prune -a`, `podman system reset`, or recreating the podman machine
  removes them. (This is the runtimes' documented prune semantics, not
  spindrift code.)
- **Race after the check.** If the image disappears between `IsReady` and the
  Box's `podman/docker run`, the run args carry no `--pull=never`. Only the
  Connector-sandbox probe sets it (`oci.go:519` vs `oci.go:590`), so the
  runtime tries to pull the tag from a registry and fails inside the Box. That
  is after the claim and settles as `box-failed`. The window is small.
- `spindrift build` is idempotent. With the image present it prints
  `==> image '<tag>' already loaded` and exits 0 (`oci.go:196-201`).
  Otherwise it takes the per-image lock and re-probes (`oci.go:207-215`), then
  builds and loads.
- The **Connector sandbox image** is not covered by `spindrift build`, which
  only calls the Box adapter's `EnsureReady` (`main.go:989-1004`). It is
  realized lazily mid-Run by `ensureSandboxImage` (`oci.go:616-634`), even
  under `--no-build`. That is a second image built inside a Run.

### bwrap

The closure store paths are written into the input document as plain strings,
with their string context discarded (`lib/mkHarness.nix:1559-1575`). They are
therefore **not** in the launcher's runtime closure, and `nix run` of the
launcher does not keep them alive. The only GC roots are the indirect
`--out-link` roots that spindrift itself creates under
`<pwd>/.spindrift/nix-gcroots/<generation>/` (`bwrap/generation.go:179-212`,
`:57-63`). Here `pwd` is gale's Clone. The generation is derived from
`IMAGE_TAG`, which for bwrap is the agent-closure store path
(`lib/runners/bwrap.nix:70-73`, `bwrap.go:196`).

`IsReady` checks only the nix-in-box snapshot, and only when `nixInBox` is on
(`cmd/launcher/internal/runner/bwrap/bwrap.go:243-274`):

- `nixInBox` off (`nixConfigFile == ""`): `IsReady` returns nil at once
  (`bwrap.go:249-251`). Nothing checks that `agentFiles`, `agentEnv`,
  `passwd`, `group` or the syscall filter still exist.
- `nixInBox` on (the default; `lib/structural-options-doc.nix:97-103`): it
  stats `<snapshot dir>/db.sqlite`. If the file is missing, the error is
  `nix store snapshot not found at <path>; run "launcher build" first`
  (`bwrap.go:266`). If it is a directory, the error is
  `... is a directory, not a file; run "launcher build" first` (`:271`). Any
  other stat error gives `checking nix store snapshot at <path>: <err>`
  (`:268`). Note that it says `launcher build`, not `spindrift build`.
- `IsReady` does not stat the store paths, unlike `EnsureReady`'s
  `generationReady` (`bwrap.go:1768-1786`). If the snapshot exists but the
  closure was garbage-collected, for example because root registration failed
  (it is best-effort, `generation.go:203-210`) or someone removed
  `.spindrift/nix-gcroots`, `IsReady` passes.

**When the closure is gone but `IsReady` passed**, the Run goes ahead:
`Dispatch.Run` claims the flock, `LabelClaimer` has already set
`agent-in-progress`, and `announce` emits a `box` record (`dispatch/box.go:226-243`, `:331-338`).
`bwrapAdapter.Run` then tries to re-root the missing generation. This is
best-effort and only warns (`bwrap.go:384-403`, called at `:1061`). After that
it execs `bwrap --ro-bind <agentEnv>/bin /bin --ro-bind <agentFiles>/agent /agent ...`
(`bwrap.go:451-453`). bubblewrap refuses a missing bind source and exits
non-zero. Its own message is something like `bwrap: Can't find source path ...`;
that text comes from bubblewrap and was not checked at this commit. The Box's
stderr goes to the Pass log (`bwrap.go:1097`), not to the launcher's stderr.
`runner.AsRunError` wraps the exit as `exit status N` (`runner/runner.go:238-251`).
The wave then settles the issue with `settle.ForReason(ReasonBoxFailed)`
(`waves/engine.go:146-150`). That reason maps to state `failed`
(`dispatchrecord/reason.go:39`, `:142`), so gale sees a `settled` record with
state `failed` and the note `exit status 1` (`dispatch/result.go:181-195`),
and spindrift writes `agent-failed` on the issue. Unless gale parses the Pass
log, this looks like any other Box failure.

**Generation reclaim is the realistic way a bwrap closure goes missing under
gale.** A successful `spindrift build`/`EnsureReady` calls `reclaimStale`
(`bwrap.go:239`, `:1525-1550`). `reclaimStaleSnapshots` removes every other
generation's snapshot dir **and its GC-roots dir** under the Clone's
`.spindrift/`, unless a live Box holds its lock (`bwrap.go:1788-1798`). If
gale Prepares revision B, every older Prepared revision A whose closure
differs loses its snapshot (so `IsReady` fails on A with `nixInBox` on) and
its roots (so the next `nix-collect-garbage` can delete A's closure).

## What gale should do

1. **Classify the miss from the stderr text, only when the report is empty.**
   gale knows a `--no-build` Run hit a missing image when all of these hold:
   - `exit_code` is `1`,
   - `report.jsonl` has no records, so nothing was claimed or built,
   - the last non-empty stderr line matches either
     ``image absent; run `spindrift build` `` (OCI) or
     `^nix store snapshot (not found at|at) .*; run "launcher build" first$`
     (bwrap).

   The issue has not been touched in any of these cases, so gale owes it
   nothing. It does not count a Startup failure, does not label the issue,
   and does not count a Declined.

2. **Re-Prepare, then relaunch.** Run `spindrift build` for the Run's pinned
   revision under the normal Prepare reservation, then relaunch the same pick.
   The build is idempotent, so it costs almost nothing when the image is in
   fact present.
   - Guard against a loop. If the same revision misses again right after a
     successful re-Prepare, stop treating it as a missing image. Count it as
     a Startup failure (ADR 0002). That covers the case where `image inspect`
     fails for some reason other than absence.
   - On OCI, probe the runtime first (`podman info` / `docker info`), or run
     `<cli> image inspect <tag>` itself and keep its stderr. Then a stopped
     daemon or podman machine is reported as a host problem, not as a missing
     image. Otherwise the re-Prepare fails while loading, and after three
     retries (ADR 0004) marks a perfectly good revision failed. gale can read
     the tag from the run input document (`internals.runInputDocumentFile`,
     `lib/mkHarness.nix:2096-2117`; not part of the versioned Consumer
     contract) or from the build's `==> image '<tag>' ...` stdout line.

3. **Do not launch `recover` with `--no-build` and assume no build happens.**
   `recover` builds a missing image inside the Run (`main.go:2144`). gale
   should either check the image itself before launching a recover Run, or
   accept that a recover Run may emit `image_build` `started`/`finished` and
   briefly use more than its Footprint. Upstream, `recover` could honour
   `--no-build`.

4. **bwrap: stop reclaim from orphaning fallback revisions, or recheck
   before launch.** Under ADR 0004 gale falls back to an older Prepared
   revision while the tip is broken. On bwrap, any successful build of a
   different closure drops the older generations' snapshots and GC roots.
   Options:
   - Before launching on a bwrap Consumer, gale checks
     `<Clone>/.spindrift/nix-var-snapshot/<generation>/` itself, or simply
     re-runs `spindrift build` for that revision when it was not the last one
     built.
   - Order Prepare as "evaluate Footprint, then build", so a revision is never
     built (and reclaiming its siblings) and then marked failed.
   - With `nixInBox` off there is no pre-claim signal at all. gale must check
     the closure paths itself (they are in the input document as
     `AGENT_FILES`, `AGENT_ENV`, etc.; `lib/runners/bwrap.nix:60-86`), or
     accept that a collected closure turns into an `agent-failed` issue.

## Risks and caveats

- **Text matching is the contract.** spindrift has no exit code or record for
  "image missing". The two messages are plain `errors.New`/`fmt.Errorf`
  strings (`oci.go:133`, `bwrap.go:266`, `:271`) with no stability promise.
  Pin the spindrift version, and add a gale test that fails when the text
  changes. Asking upstream for a dedicated exit code (for example
  `ImageAbsent`) would remove the guesswork.
- **OCI "absent" may not mean absent.** Any `image inspect` failure prints
  the same line (`oci.go:121-127`).
- **Exit 1 without records is crowded.** Every non-config `bootstrap` error,
  such as git-push or network gates, credentials or runner construction,
  also exits 1 with an empty report. Without the stderr match, gale cannot
  tell them apart.
- **Post-claim misses look like ordinary failures.** On bwrap with a
  collected closure, or OCI after the image vanishes between check and run,
  spindrift settles `box-failed` and labels `agent-failed`. gale can only
  learn the cause by reading the Pass log, and the issue already needs the
  Operator.
- **The `recover` and Connector sandbox builds** happen inside a Run despite
  `--no-build` (above). They contradict ADR 0004's "gale never builds a Box
  image inside a Run".
