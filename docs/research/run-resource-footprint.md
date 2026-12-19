# Research: Run resource footprint and host capacity

Ticket: "How much memory does one Run need, and how much can the host give?"
(codymikol/gale#5). Research only; nothing here is a decision.

All spindrift citations are pinned to commit
[`99acc6e`](https://github.com/jordansmall/spindrift/tree/99acc6e390204b10a25f1dc84399e9b47623bced) of `jordansmall/spindrift`.

## Short answer

- **What one Run needs.** spindrift declares one per-Box memory cap,
  `perSystem.spindrift.infra.limits.memory` (`MEMORY_LIMIT`, default `5g`), and
  one process cap, `infra.limits.pids` (`PIDS_LIMIT`, default `2048`). There is
  **no CPU knob**. The only CPU bound is in-Box nix's `cores = 4`. A Run peaks
  at **one Box at a time**. Fix Boxes and conflict-resolve Boxes run one after
  another, never beside the first Box. Subagents live inside the Box and share
  its cap. Outside the cap, each launcher process adds up to a few **Connector
  sandboxes**, each hard-capped at `512m`, plus the uncapped host-side launcher
  process itself.
- **How gale can read it without a Run.** The value isn't published as a flake
  output. It is baked into the Launcher input document
  (`launcher-run-input.json`, `settings.MEMORY_LIMIT`), which is only reachable
  through the `apps.<system>.default` derivation graph. There are three options:
  dig it out of the derivation graph with eval only (works today, but couples
  gale to spindrift internals), ask spindrift to expose it as a flake output
  (clean), or have **gale set it**: every knob is also a CLI flag that beats the
  flake value, so gale can pass `--memory-limit` itself.
- **How much the host can give.** It depends on the runtime: `podman info`
  (`host.memTotal`/`memAvailable`/`cpus`/`cgroupControllers`), `podman machine
  inspect` (`Resources.Memory` in MiB, `Resources.CPUs`), `docker info` /
  `nerdctl info` (`MemTotal` in bytes, `NCPU`), `rdctl list-settings`
  (`virtualMachine.memoryInGB`, `numberCPUs`). bwrap has no daemon, so gale
  reads `/proc/meminfo` and the cgroup v2 files directly.
- **spindrift's own sizing rule**, which gale could adopt:
  `VM RAM >= MEMORY_LIMIT × MAX_PARALLEL + 512 MiB`. That is the `spindrift
  doctor` `podman-machine-memory` check.

## 1. What a Consumer flake declares

### The knobs

| Flake option | Env / input-doc key | CLI flag | Default | Source |
|---|---|---|---|---|
| `perSystem.spindrift.infra.limits.memory` | `MEMORY_LIMIT` | `--memory-limit` | `5g` | [docs/flake-options.md L144](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/docs/flake-options.md), [lib/env-schema.nix `memoryLimit`](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/lib/env-schema.nix) |
| `perSystem.spindrift.infra.limits.pids` | `PIDS_LIMIT` | `--pids-limit` (pattern) | `2048` | same |
| `perSystem.spindrift.dispatch.maxParallel` | `MAX_PARALLEL` | `--max-parallel` | `3` | [docs/flake-options.md L119](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/docs/flake-options.md) |
| `perSystem.spindrift.infra.runtime` | `RUNTIME` | — | `"podman"` | `"podman" \| "docker" \| "rancher" \| "bwrap"`, [docs/flake-options.md L177](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/docs/flake-options.md) |
| `perSystem.spindrift.infra.nix.inBox` | — | — | `true` | bakes nix with a "`cores=4`-bounded config", [docs/flake-options.md L173](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/docs/flake-options.md) |

- The `5g` default is empirical. "#712: one `nix build .#checks-inbox` peaks
  near 3.7 GiB RSS, so a 4g cap got OOM-killed; 5g leaves real headroom"
  ([lib/env-schema.nix, `memoryLimit` comment](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/lib/env-schema.nix)).
- **An empty string disables the limit** (`emptyDisables = true`). spindrift's
  own dogfood config "leaves it unset on native Linux" (same comment).
  **gale must handle a Consumer that declares no memory figure.** It needs an
  Operator-set fallback per Consumer or globally.
- The `--memory-limit` flag name is confirmed by the launcher's own error text:
  "pass an empty --memory-limit or set infra.limits.memory to empty to disable
  the limit" ([cmd/launcher/internal/runner/limits.go](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/cmd/launcher/internal/runner/limits.go)).
- **CPU:** no `--cpus`/`cpu.max` knob exists anywhere in the flake options or
  the runner code. The OCI runner passes only `--pids-limit` and `--memory`
  ([cmd/launcher/internal/runner/oci/oci.go L569-573](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/cmd/launcher/internal/runner/oci/oci.go)).
  The bwrap runner writes only `pids.max`/`memory.max`
  ([cmd/launcher/internal/runner/bwrap/bwrap.go](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/cmd/launcher/internal/runner/bwrap/bwrap.go),
  `CgroupControllers`). ADR 0042 names nix.conf `cores` as the CPU-side bound:
  "nix.conf bounds `cores` (the dominant consumer — a Box's nix defaults to one
  job across all host cores)"
  ([docs/adr/0042-…](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/docs/adr/0042-the-bwrap-box-gets-in-box-nix-from-an-ephemeral-overlay-store.md)).

### How each runtime enforces it

- **OCI (podman/docker/rancher):** a hard `--memory=<MEMORY_LIMIT>` on
  `run` ([oci.go L572-573](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/cmd/launcher/internal/runner/oci/oci.go)).
- **bwrap:** a per-Box cgroup v2 `memory.max`, but only "when the host delegates
  a writable cgroup subtree, else best-effort (warns and proceeds uncapped)"
  ([flake-options L144](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/docs/flake-options.md); ADR 0042 "Resource
  containment is layered and best-effort, and never gates parallelism"). Under
  bwrap without delegation, the declared figure is **advisory only**. gale's
  arithmetic still holds, but nothing stops a Box from going over it.
- **Rootless podman** needs the memory and pids controllers delegated to the
  user's systemd slice. Podman's troubleshooting guide §26, "Running containers
  with resource limits fails with a permissions error", says "non-root users do
  not have resource limit delegation permissions" on some systemd systems, and
  the fix is a `user@.service.d/delegate.conf` with `Delegate=memory pids cpu
  cpuset` ([podman troubleshooting.md](https://github.com/containers/podman/blob/main/troubleshooting.md)).
  gale can detect this with `podman info` → `host.cgroupControllers`.

### Reading the value without running a Run

The flake module publishes only `packages`, `apps`, `formatter` and
`spindrift.driverDeprecations` per system
([lib/flakeModule.nix L1148-1153](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/lib/flakeModule.nix)). The resolved
knobs live in `runInputDocumentFile`, a `writeText "launcher-run-input.json"`
holding `settings`, `artifacts`, `drivers` and `backends`
([lib/mkHarness.nix L1682-1689](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/lib/mkHarness.nix)). The generated
wrapper hands it to the launcher with `--input`
([mkHarness.nix L1795](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/lib/mkHarness.nix)). It is exposed only under
`harness.internals`, which is "free to churn" and not a flake output
([mkHarness.nix L2095](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/lib/mkHarness.nix)). The perSystem options themselves
are visible only through flake-parts `debug = true`, which spindrift's own
check uses ([flakeModule.nix L888](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/lib/flakeModule.nix)), but a Consumer
can't be expected to set it.

There are three options, from most to least coupled:

1. **Eval-only digging (works today, fragile).** `nix eval` the Consumer
   flake's `apps.<system>.default.program`, take its string context
   (`builtins.getContext`) to get the wrapper's `.drv`, then
   `nix derivation show -r` it and find the `launcher-run-input.json`
   derivation. A `writeText` derivation carries its body in the derivation's
   `text` env var, so the JSON (and `settings.MEMORY_LIMIT`) can be read
   without building anything. *Not verified by running.* It depends on the
   internal file name, and gale doesn't run Consumer code during research.
2. **Upstream a public output.** Ask spindrift to publish something like
   `spindrift.limits = { memory; pids; maxParallel; runtime; }` beside the
   existing `spindrift.driverDeprecations`. Then `nix eval --json
   <clone>#spindrift.<system>.limits` is cheap and stable.
3. **gale owns the number.** Precedence is "flag > flake `settings` > baked
   default" ([docs/reference.md L391-395](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/docs/reference.md)). gale could
   always pass `--memory-limit <x>` (and `--max-parallel 1 --max-jobs 1`) when
   it invokes a Consumer's CLI. That makes the reservation it schedules against
   the same cap the runtime enforces, at the cost of overriding the Consumer's
   own value. This combines well with 1 or 2: read the declared value as the
   default, then pass it explicitly so the two can't drift.

## 2. What else adds to a Run's footprint

| Component | Inside the Box cap? | Concurrent with the Box? | Size |
|---|---|---|---|
| Driver session and **subagents** (scout, reviewer, filer, worker, review-axis) | **Yes**. They are rendered by the Driver inside the Box ([lib/roster.nix](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/lib/roster.nix); "self-review (reviewer subagent)" inside a Driver pass, [docs/reference.md ~L6075](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/docs/reference.md)) | yes | shares `MEMORY_LIMIT` |
| In-Box nix builds | Yes | yes | the 3.7 GiB measured peak above |
| bwrap tmpfs overlay store and tmpfs `/nix/var` (ADR 0042) | Yes, when a cgroup exists. Kernel: "A memory area is charged to the cgroup which instantiated it", and tmpfs is swap-backed memory counted in `memory.stat` ([kernel cgroup-v2](https://docs.kernel.org/admin-guide/cgroup-v2.html)) | yes | grows with what the Box builds or substitutes |
| **Fix Boxes** (red CI → up to `MAX_FIX_ATTEMPTS`=3) | each is its own Box with the same cap | **No.** The merge gate runs "back on the host" after the Box exits, and the launcher "dispatches up to `MAX_FIX_ATTEMPTS` fix boxes on the same branch and re-gates after each" ([docs/reference.md L1049, ~L6090, L7123](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/docs/reference.md)) | ≤ `MEMORY_LIMIT`, serial |
| Conflict-resolve Box (`MERGE_MODE=immediate`) | own Box | No. It is part of the post-Box landing path ([reference.md ~L6087, L7017](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/docs/reference.md)) | ≤ `MEMORY_LIMIT`, serial |
| **Connector sandboxes** | No. They have their own fixed cap: `SandboxMemoryLimit = "512m"`, `SandboxPidsLimit = "128"` ([cmd/launcher/internal/runner/limits.go](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/cmd/launcher/internal/runner/limits.go)) | yes, for the life of the launcher process | "one per backend row, lazily on that row's first load" plus "Driver Connectors … share one sandbox" ([reference.md §Connector sandbox ~L4769](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/docs/reference.md)). Expect about 2-3 × ≤512 MiB per launcher process. These are caps; real use is lower ("each capped near 64 MiB by connectorhost") |
| **Launcher** (host Go process, merge-gate polling) | No, uncapped | yes, for the whole Run | not measured in spindrift docs |
| Image build / `BWRAP_HOST_PREBUILD` host eval | No | at first Run or after a flake change | host-side nix. The prebuild costs "about 65 s for `checks-inbox`" ([flake-options L149](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/docs/flake-options.md)). Memory isn't documented, which ties to the map's "Image builds" open item |

**Peak per Run ≈ `MEMORY_LIMIT` (one Box) + Connector sandboxes (≤ 512 MiB
each) + launcher RSS.** Fix and conflict Boxes don't stack. They do extend how
long the Run holds its reservation, including during CI polling when no Box is
running. gale may choose to release the Box reservation between passes.

spindrift's daemon uses the same model. Each slot is "one single-Box launcher
invocation", forced by `ChildCommand` appending `--max-jobs 1 --max-parallel 1`,
so "an operator's `MEMORY_LIMIT` × `MAX_PARALLEL` sizing … still bounds the
daemon's real peak" ([reference.md ~L12805-12816](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/docs/reference.md)). gale
should invoke each Run the same way, with `--max-jobs 1 --max-parallel 1`, so a
Run is exactly one Box at a time.

## 3. How much the host can give, per runtime

| Runtime | Command | Memory field | CPU field | Notes / source |
|---|---|---|---|---|
| podman, native Linux (rootful or rootless) | `podman info --format json` | `host.memTotal`, `host.memFree`, `host.memAvailable` (bytes) | `host.cpus` | also `host.cgroupVersion`, `host.cgroupControllers`. If `memory` is missing from the controllers, `--memory` can't be enforced rootless. [podman-info(1)](https://docs.podman.io/en/latest/markdown/podman-info.1.html) |
| podman machine (macOS/Windows) | `podman machine inspect` (JSON array) | `Resources.Memory`, **MiB** ("Memory (in MiB)", [podman-machine-init(1)](https://docs.podman.io/en/latest/markdown/podman-machine-init.1.html); spindrift parses it as MiB, […/oci/podmanmachine.go](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/cmd/launcher/internal/runner/oci/podmanmachine.go)) | `Resources.CPUs` | [podman-machine-inspect(1)](https://docs.podman.io/en/latest/markdown/podman-machine-inspect.1.html). That page's template example wrongly labels Memory "bytes". `podman info` run against the machine reports the VM's `memTotal` as well |
| docker (Engine or Desktop) | `docker info --format '{{json .}}'` | `MemTotal`: "Total amount of physical memory available on the host, in bytes" | `NCPU`: "The number of logical CPUs usable by the daemon", read at daemon start | [Engine API v1.47 SystemInfo](https://docs.docker.com/reference/api/engine/version/v1.47.yaml), [docker info](https://docs.docker.com/reference/cli/docker/system/info/). Under Docker Desktop, "host" is the VM |
| rancher (nerdctl) | `nerdctl info --format '{{json .}}'` | `MemTotal` (Docker-compatible output) | `NCPU` | `info` is marked Docker-compatible, and `--mode=native` gives more ([nerdctl command reference](https://github.com/containerd/nerdctl/blob/main/docs/command-reference.md)) |
| rancher (VM size) | `rdctl list-settings` | `virtualMachine.memoryInGB` | `virtualMachine.numberCPUs` | [rdctl reference](https://docs.rancherdesktop.io/references/rdctl-command-reference/) |
| bwrap | none (no daemon, no VM) | `/proc/meminfo` `MemAvailable`; the ceiling is the lowest `memory.max` from gale's own cgroup up to the delegation root; current use is `memory.current` | `sched_getaffinity`/`nproc`, `cpu.max` on the same ancestors | [kernel cgroup-v2](https://docs.kernel.org/admin-guide/cgroup-v2.html): `memory.max` "Memory usage hard limit", `memory.current` "total amount of memory currently being used by the cgroup and its descendants", `cpu.max` "$MAX $PERIOD … 'max' … no limit". spindrift's delegation probe is the model to follow: walk up to the outermost writable ancestor whose `cgroup.subtree_control` lists `memory pids` ([bwrap.go `cgroupParentDir`](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/cmd/launcher/internal/runner/bwrap/bwrap.go)) |

Points for gale's capacity model:

- **The VM is the budget on macOS and Windows.** spindrift's rule is: "fails when
  the active podman machine's RAM is smaller than `MEMORY_LIMIT` ×
  `MAX_PARALLEL` (plus a fixed 512MiB VM overhead): that mismatch lets the VM's
  own OOM-killer kill an in-box build — or … the whole VM — before any single
  container's `--memory` cap ever bites" ([docs/reference.md "Podman machine
  RAM" L12466](https://github.com/jordansmall/spindrift/blob/99acc6e390204b10a25f1dc84399e9b47623bced/docs/reference.md)). With the defaults that comes to
  15872 MiB. Connector sandboxes also run inside the VM and aren't in that
  formula.
- **A total isn't the same as what's free.** `memTotal`/`MemTotal`/VM size is a
  static ceiling. Other Consumers' Runs, other host work, and an uncapped bwrap
  Box all eat into it. gale should combine (a) a static budget from the totals
  minus a reserve with (b) the sum of its own live reservations, and can
  optionally cross-check against `memAvailable`/`MemAvailable` before admitting
  a Run.
- **Several Consumers may use different runtimes on one host.** A podman
  machine and bwrap on the host would draw from different pools, so gale needs
  one budget per runtime pool, not one host-wide number.
- `NCPU` is read once, at daemon start. Re-query periodically if it matters.

## Open points for later tickets

- Launcher RSS and the real Connector-sandbox RSS aren't documented anywhere.
  They need a measurement (a prototype ticket) before gale can pick a per-Run
  overhead constant.
- Image build memory, especially the container-fallback build on macOS (ADR
  0004) that runs inside the VM, is unmeasured. This ties to the map's "Image
  builds" item.
- Whether gale passes `--memory-limit` itself (option 3) or trusts the
  Consumer's value is a design decision for grilling.
