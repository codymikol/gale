# spindrift CLI surface for driving one Run

Question (gale ticket "Which spindrift CLI commands can gale use to start, follow and cancel one Run?"): which `spindrift` commands, exit codes, logs, machine-readable outputs, cancellation paths and override flags gale can rely on to drive a single Run for one Consumer.

Source: [jordansmall/spindrift](https://github.com/jordansmall/spindrift) at commit `99acc6e390204b10a25f1dc84399e9b47623bced` (v0.39.0, 2026-12-19). Paths below are relative to that repo; `ref.md` means `docs/reference.md`.

## TL;DR

- **Start**: `nix run <clone>#  -- dispatch <N> --max-jobs 1 --max-parallel 1` (and `research <N>`, `recover <N>` the same way). This is exactly how spindrift's own daemon starts each child, except the daemon omits `<N>` and lets the child discover the queue.
- **Exit code is not the Run outcome.** `0` means "dispatched work", not "merged". The issue's final state (`complete` / `failed` / `recoverable` / `ambiguous`) only arrives on the `settled` record of the report pipe (or via the issue's labels afterwards).
- **Follow**: hand the child a pipe on fd 3 and set `SPINDRIFT_REPORT_FD=3`. The launcher writes one JSON line per event (`image_build`, `box`, `model`, `ci_wait`, `settled`, `not_due`). Agent-level detail is the per-pass **Pass log** file under `<clone>/.spindrift/logs/`, which gale can tail.
- **There is no `--json` on dispatch/research/recover**, and `sdk/event` is not a wire stream: it is a Go vocabulary for Driver Connector authors.
- **Cancel**: SIGTERM/SIGINT the launcher. First signal = drain (no new claims; in-flight Box finishes *and settles*, which may mean hours of CI polling). Second signal = abort: reap the Box container, put the issue back to dispatchable, exit 7. SIGKILL skips all cleanup: gale must then `podman/docker rm -f` the Box by its derived name and fix the labels itself.
- **Overrides**: every baked `settings` knob can be overridden by its `--flag` on the command line. Setting a knob as an **env var** makes the launcher exit 6, so gale must keep knob names out of the child's environment.

## 1. Invoking from a Consumer flake checkout

- `apps.default` of every Consumer flake is the `spindrift` CLI (`lib/mkHarness.nix:2176-2179`). It is a shell wrapper that runs `launcher --input <baked run-input document> "$@"` (`lib/mkHarness.nix:1779-1795`). So `nix run <flakeref> -- <verb> ...` and `nix develop -c spindrift <verb> ...` (where the devShell includes `packages.spindrift`, `ref.md:2446-2447`) run the same binary with the same baked settings.
- spindrift's daemon is the reference for running it from outside. For each slot it runs (`cmd/launcher/internal/daemon/command.go:96-129`):
  ```
  nix run git+file://<abs checkout>?rev=<sha>&allRefs=1[#attr] -- <kind> --max-jobs 1 --max-parallel 1 [--base-branch <b>] [--box-signal-carrier <v>]
  ```
  - It pins the flakeref to a fetched commit (`pinnedFlakeref`, `command.go:194-207`) so a moving working tree is never evaluated (`ref.md:12720-12738`). gale's Clone could use the same trick, or simply keep the Clone clean.
  - It builds the child's env from its own minus every knob key in the input document's settings (`withoutKeys`, `command.go:120-126`), because a knob in the env is fatal (see section 6).
  - It sets `SPINDRIFT_REPORT_FD=3` and `SPINDRIFT_DAEMON_POOL_CHILD=1` (`command.go:10-29,125-126`). The pool-child marker makes the child skip the late-merge sweep, which the daemon runs itself through the hidden verb `__late-merge-sweep` (`command.go:20-34`). Without that marker, a plain `dispatch` runs `reconcile` at the end (`ref.md:31`).
- **cwd matters.** The Box container name and the logs are keyed by the launcher's cwd (section 5), so gale must start the child with cwd = the Clone.
- Verbs and usage (`cmd/launcher/subcommands_gen.go`):
  - `dispatch [--no-build] [--yes] [--continuous] [issue...]`
  - `research [--no-build] [--yes] [--continuous] [--self-contained] [issue...]`
  - `recover [issue]`
  - Also useful: `build` (build the image only, for an ahead-of-time image build), `preview [issue...]` (dry run), `doctor` (preflight; it also stops orphaned Connector sandboxes), `stats --json`.
- **Selective `dispatch <N>`** bypasses the `ready-for-agent` label filter, but dependency edges still apply: an unmet blocker skips the issue (`cmd/launcher/selective.go` header comment). If the issue is unlabeled or off-route and stdin is not a TTY, it refuses unless `--yes` is given; a piped "y" never confirms (`selective.go:135-143`). `research <N>` has the same semantics (`ref.md:21`).
- `recover <N>` re-runs the merge gate for one issue. It adopts a stranded `agent-in-progress` issue or lands a parked outbox bundle, and runs **no Box** (`ref.md:28`; `report.go` notes that a recover `box` record has no pass log). `recover` with no number works the queue (`ref.md:29`).
- `--no-build` fails fast if the image is missing instead of building it (`ref.md:16`). It is useful if gale builds images ahead of time with `spindrift build`.

## 2. Exit codes

The table lives in `cmd/launcher/internal/exitcode/exitcode.go` (`DispatchTable`). It is documented at `ref.md:12297-12312`.

| exit | name | stable label | meaning |
|---|---|---|---|
| 0 | Dispatched | `dispatched` | work was dispatched / recover landed. **Not** "the Run succeeded". |
| 1 | Failed | `error` | anything unclassified (bad args are also 1, `ref.md:308`) |
| 2 | QueueEmpty | `queue-empty` | nothing to do (queue modes; `recover` with no issue and nothing eligible) |
| 3 | NoneDispatchable | `none-dispatchable` | open issues exist but none could start. Selective dispatch returns it when every listed issue was deferred (e.g. blocked), `main.go:2007-2025` |
| 4 | ImageStale | `image-stale` | continuous mode only: launcher or image is stale relative to the tip |
| 5 | HostTainted | `host-tainted` | the image can never converge; halt |
| 6 | ConfigInvalid | `config-invalid` | bootstrap rejected the config (missing setting, incompatible flags, **a knob env var set**) before claiming anything |
| 7 | SignalledStop | `signalled-stop` | an operator stop (either stage) |

Per verb:
- `dispatch <N>`: 0 / 3 / 7 / 1 (`selectiveDispatchExitCode`, `cmd/launcher/main.go:2014-2026`), plus 6 from bootstrap (`bootstrapExitCode`, `main.go:2064-2073`).
- `recover <N>`: 0 = landed, 7 = stopped, 1 = failed. On failure the reason goes to stderr and to the `recover-reason` GitHub output (`cmdRecover`, `main.go:1969-1983`). A hand-run `recover <N>` that fails prints `status=failed note=<cause>` (`ref.md:9394-9397`).
- `doctor` has its own table (0 healthy; 2 config; 3 auth/connectivity; 4 required labels missing) (`ref.md:310-356`).

**The Run's outcome is separate from the exit code.** `ref.md:14639` (the `settled` event): "a `child_finish` reports how the *child process* ended, a `settled` reports what the *issue* ended up at, and the two can disagree (a child can exit `dispatched` for an issue that itself settles `failed`)."

## 3. Logs and streaming

- **Launcher stdout/stderr**: human-readable progress. The daemon redirects them straight to a per-child file, `.spindrift/logs/daemon/<startUTC>-slot<N>-<kind>.log`, with no copying in between. That file is "the only record of a Dispatch that failed outside its Box: a build failure, a claim race, red CI, a merge-gate refusal" (`ref.md:14675-14700`). The child sees a regular file, not a TTY. gale should capture these streams itself.
- **Pass logs**: one file per Box pass, under the cwd: `.spindrift/logs/issue-<N>.log` (initial pass), `issue-<N>-fix-<K>.log`, `issue-<N>-conflict-resolve.log`. Before a new Dispatch of the same issue, the earlier run's log is rotated to `<pass_log>.prior-run.N` (`ref.md:14745-14760`; `CONTEXT.md:1270-1274`). The content is the Driver CLI's own output, plus spindrift's host-written `spindrift_op` lines (`sdk/event/protocol_gen.go`, `KindHostOp`). The file grows while the Box runs, so gale can tail it to stream the transcript live. Decoding it needs the Driver's grammar (for claude, its stream JSON).
- Sidecars: `issue-<N>.warnings` (settle warnings, untruncated) and `issue-<N>.recover.json` (queue-mode recover attempts) (`ref.md:7133, 9376`).
- After the fact, `spindrift stats --json` prints one Dispatch Record per line, built from the logs under `.spindrift` (`ref.md:33`).

## 4. Machine-readable output

- **Report pipe (the one gale wants).** `cmd/launcher/internal/report/report.go`. Set `SPINDRIFT_REPORT_FD=<fd>` to the write end of a pipe (the daemon uses fd 3, as the first `ExtraFiles` entry). The launcher checks with `fstat` that the fd is a FIFO (otherwise it prints one stderr line and does not report), marks it close-on-exec, and writes one JSON object per line. A line is at most 4096 bytes; `note` is clipped and ends in `…` when cut (`report.go:1-27, 417-445`). It is documented as "daemon-to-child plumbing, not a knob" (`ref.md:14701-14716`), so it is internal and not a versioned public contract. Record events (`report.go:155-168`; wire fields at `report.go:102-120`):
  - `image_build` `{state: started|finished}`: no issue key. The image builds during bootstrap.
  - `box` `{issue, phase: initial|fix-pass-N|conflict-resolve|recover, pass_log, record_id}`: one per Box pass. It also tells gale which Pass log to tail.
  - `model` `{issue, model, model_role}`: the active model changed.
  - `ci_wait` `{issue, pr_url, run_url}`: the host is waiting on CI for this PR.
  - `settled` `{issue, state: complete|failed|recoverable|ambiguous, note, pr_url, record_id}`: **the Run outcome**, written exactly once per issue at the end of settle (`ref.md:14639`).
  - `not_due`: butler/ledger kinds only.
  - Readers should ignore unknown events and skip malformed lines, as the daemon does (`ref.md:14728-14736`).
- **`--json`** exists only on `stats` (and the daemon's `status` verb). `dispatch`/`research`/`recover` have none (`subcommands_gen.go`).
- **`sdk/event`** is "the published copy of the canonical event vocabulary (ADR 0065) for Connector authors" (`sdk/event/event.go`). It is a Go type (`Kind`: start, text, reasoning, tool_call, tool_result, usage, model, error, unparsed, result, host_op) that a Driver's decoder derives from Pass-log lines inside the launcher. It is **not** emitted on any stream gale can read. gale could reuse the vocabulary if it decodes Pass logs itself, but the decoders live in spindrift core, not in the SDK.
- The daemon's own JSONL event stream (stdout plus the Events file; `child_start`, `child_finish`, ...) belongs to `apps.daemon`, which gale does not use. It is still a useful model for gale's own events (`ref.md:14625-14660`).

## 5. Cancelling a Run and cleaning up

Two-stage signal latch, the same for one-shot dispatch, selective dispatch, research and recover, and on both the OCI and bwrap runtimes (`ref.md:12364-12430`):

1. **First SIGTERM or SIGINT = drain.** The launcher claims nothing new and waits for the in-flight Box *and its whole settle*, including the merge gate's CI watch. That can take up to `(MAX_FIX_ATTEMPTS+1) × (1+MAX_REBASE_ATTEMPTS)` CI poll windows of `MERGE_POLL_TIMEOUT` each (about 16 h at the defaults). Then it tears down and exits 7. It prints a line when the drain begins.
2. **Second signal (any mix of TERM/INT) = abort.** The launcher reaps every in-flight Box and releases each issue from in-progress back to dispatchable (research goes back to `agent-research`). The aborted issue is never marked complete or failed, and it gets a comment ("Aborted on signal: reclaimed back to Dispatchable.", `cmd/launcher/internal/terminate/reclaim.go`). Exit 7. Further signals do nothing. For `recover`: a first signal before adoption exits 7 without parking; an abort during the CI watch reaps and releases (`ref.md:12409-12413, 9403-9410`).
3. **SIGKILL** (or a crash) skips all of this. The issue can be stranded on `agent-in-progress` with nothing running, and spindrift never fixes that by itself (`ref.md:8823-8846`).

So for "cancel now", gale sends **two** signals (TERM, then TERM again) to the launcher process. It should send them to the launcher PID, not to the `nix run` process group, so that the launcher's teardown can run.

**Box/container identity**, needed for SIGKILL fallback cleanup. Box name = `agent-<first 12 hex of sha256(realpath(cwd))>-issue-<N>` (`cmd/launcher/internal/dispatch/terminate.go:13-43`). The namespace keeps Consumers apart on one host (issue #7378). `Factory.Kill` calls the runner's Kill. On OCI this inspects the container by name and runs `<podman|docker> rm -f <id>`; a missing container is not an error (`cmd/launcher/internal/runner/oci/oci.go:1184-1214`). Box containers are **not** started with `--rm` (`oci.go:519`); the launcher reaps them itself. If a stale container with that name exists, the next launch hits a name collision and skips the issue (`ErrAlreadyRunning`, `oci.go:1203-1209`). That is one more reason gale's SIGKILL fallback must `rm -f agent-<hash>-issue-<N>` and then reset the issue's labels (or run `recover <N>` if a PR exists).

## 6. Overrides gale must control

- Precedence: a `--flag` on the command line beats the baked run-input document: "Every `settings`-baked knob above can be re-pointed at dispatch time with its `--flag`" (`ref.md:5214-5221`). Exceptions: subagent model tiers that are baked into the image.
- **A knob set as an environment variable makes the launcher exit 6** (`doctor` exits 2) (ADR 0020, issue #6623; `ref.md:5062-5068`). Secrets are the exception: they stay env-only (`GH_TOKEN`, `GH_TOKEN_CMD`, `CLAUDE_CODE_OAUTH_TOKEN`, `SECRET_CMD`, ...; `ref.md:5070-5140`). gale must strip knob env names from the child's environment the way the daemon does.
- Flags gale will want to pin per invocation:
  - `--max-parallel 1` (`MAX_PARALLEL`, default 3, `lib/env-schema.nix:86-94`) and `--max-jobs 1` (`MAX_JOBS`, default 0 = uncapped, `lib/env-schema.nix:914-922`). The daemon pins both "so the guarantee does not depend on which one a dispatch path honours" (`command.go:114-118`).
  - `--base-branch <b>` (the daemon's `--feature-branch` uses it).
  - Leave `--continuous` unset. It is deprecated, and selective dispatch ignores it anyway.
  - `--box-signal-carrier` is env-only/per-run in schema terms, but it must still travel as a flag (`command.go:66-88`).
- `MEMORY_LIMIT` × `MAX_PARALLEL` is what the `podman-machine-memory` doctor check sizes against (`ref.md:12466-12475`). With `--max-parallel 1`, each launcher holds one Box of `MEMORY_LIMIT`, which fits gale's capacity model.
- Full list of flags: `spindrift --help --all` / `man spindrift`; generated table in `cmd/launcher/cliflags_gen.go`.

## Implications for gale

1. One Run = one `nix run <Clone>#  -- {dispatch|research|recover} <N> --max-jobs 1 --max-parallel 1` child, cwd = Clone, with a report pipe on fd 3, a knob-free environment, and secrets in the env (or `*_CMD`).
2. The Run outcome comes from the `settled` record, not from the exit code. The exit code classifies the *process* (0/1/3/6/7).
3. Live view = report records plus tailing the Pass log named by each `box` record. gale keeps launcher stdout/stderr as its own per-Run log.
4. Stop = one TERM (graceful, possibly hours). Cancel = two TERMs. The fallback after SIGKILL is `rm -f agent-<hash>-issue-<N>` plus label repair.
5. Risk: `SPINDRIFT_REPORT_FD`, the `__late-merge-sweep` verb and the pool-child marker are internal daemon plumbing, not a versioned public contract. The "spindrift version drift" item on the map should treat them as part of gale's minimum CLI contract, and spindrift upstream should be asked to make them stable.
