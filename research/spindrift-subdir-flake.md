# Does spindrift work with a Consumer flake in a subdirectory when run from the Clone root?

Ticket: [codymikol/gale#15](https://github.com/codymikol/gale/issues/15).
Source: spindrift at upstream `origin/HEAD` = `30ebb76` (`30ebb76cdb8b43f6febf18ff2cb503b533df58a2`).
All `file:line` citations are at that commit. Nix behaviour was checked
empirically with Nix 2.35.6 (see *Experiment* below).

## Verdict: yes for every Run path. Two narrow paths in Prepare break, plus one in-Box limitation and one guard gap.

Running `nix run 'git+file://<clone>?rev=<sha>&dir=<flake path>#' -- dispatch <N> …`
with the **Clone root** as the working directory works. Nothing on a
Run's path needs the working directory to be the flake directory:

- the launcher is a store path. Its knobs and artifacts are baked into the
  `--input` document, so it finds nothing through the working directory;
- `.spindrift/`, `harness.env` and the Box namespace are all keyed to the
  working directory, and the Clone root is the right key for gale;
- the Box clones the Target repo from a remote, never from the host working
  directory;
- Nix resolves `self` to the subdirectory, so files the Consumer flake reads
  next to itself (for example the Route baseline) are found.

Where spindrift **does** assume that the flake sits at the root of the working
directory:

1. **`BWRAP_HOST_PREBUILD`** (bwrap runtime only, opt-in, during `spindrift build`):
   it builds `git+file://<pwd>?rev=<rev>#<attr>` with no `dir=`. With a
   subdirectory flake this fails. It is best-effort, so it only prints a
   warning and the pre-build is skipped.
2. **The OCI container-build fallback** (only on a host with no Linux builder,
   for example macOS without `nix.linux-builder`): it mounts `pwd` at
   `/workspace` and runs `nix build '.#packages.x86_64-linux.<image>'`. With a
   subdirectory flake this fails. Even with a root flake it builds the
   Clone's **working tree**, not the pinned rev. ADR 0004 says gale never
   moves that working tree, so the fallback would build the wrong revision.
3. **In-Box devShell probe** (independent of gale's working directory): the Box
   only looks for `flake.nix` at the root of the Target clone (`/work`). A
   subdirectory Consumer flake's devShell is never found, so the Driver runs
   on the image's baked toolchain. The `prefetch` hook also runs at the repo
   root.
4. **Merge guard gap**: the default `MERGE_GUARD_PATHS` protects
   `spindrift-connector-routes.json` only at the repo root. A subdirectory
   Consumer's Route baseline (`<dir>/spindrift-connector-routes.json`) is not
   guarded by default.

The freshness probe (`git+file://<pwd>?rev=…#attr`, also no `dir=`) assumes a
root flake too, but it only runs under continuous dispatch and `preview`.
gale never uses either, because it always names the issue.

## Evidence

### What is keyed to the working directory (correct for gale at the Clone root)

- **`.spindrift/`** is `filepath.Join(pwd, ".spindrift", …)` for the outbox,
  mirror, credentials, logs, the Dispatch Records DB and the late-merge lock
  (`cmd/launcher/internal/hostpaths/hostpaths.go:9-58`). The same holds for the
  bwrap snapshots and gcroots (`cmd/launcher/internal/runner/bwrap/generation.go:54,62,69`)
  and the OCI registry probe cache (`cmd/launcher/internal/runner/oci/registryprobecache.go:57`).
  `pwd` is `os.Getwd()` in `bootstrap` (`cmd/launcher/bootstrap.go:66`). Nothing
  resolves it to the git toplevel or to the flake directory. So gale's "one
  `.spindrift/` per Clone" holds exactly as long as every child of a Consumer
  starts in the same directory.
- **Box namespace**: `BoxNamespace` hashes `pwd` (after symlink resolution), "not
  the repo root: a launcher started from a subdirectory or another worktree
  gets a different namespace" (`cmd/launcher/internal/dispatch/terminate.go:12-29`).
  `MIGRATING.md:401-406` says the same: start every launcher for one
  Consumer from one directory, or it cannot find that Consumer's orphan Boxes.
  So gale must **always** use the Clone root, for Prepare too, never sometimes
  the flake directory.
- **`harness.env`**: the CLI wrapper sources `$PWD/harness.env` (and
  `$PWD/harness.<driver>.env`) "since the harness is a store path with no
  working tree" (`lib/mkHarness.nix:1722-1742`). From the Clone root only a
  root-level `harness.env` is read, which is the case ADR 0005's Prepare
  check already rejects. A `harness.env` next to a subdirectory flake is
  ignored. That is harmless for gale, which passes Secrets through the
  environment.
- **Host-side git**: the local forge's accumulation repo is seeded from `pwd`'s
  checkout (`cmd/launcher/bootstrap.go:220-235`), and the bwrap `pinnedRev`
  runs `git -C <pwd> rev-parse` (`cmd/launcher/internal/runner/bwrap/bwrap.go:1592-1605`).
  Git finds the repository from any directory inside it, so both work from the
  Clone root.

### What does not depend on the working directory

- **Knobs and image identity** come from the `--input` document baked into the
  store-path wrapper (`lib/mkHarness.nix:1785-1800`: `exec … launcher --input
  ${runInputDocumentFile}`). The OCI `IsReady`/`EnsureReady` path inspects the
  baked tag and builds the baked `.drv` (`cmd/launcher/internal/runner/oci/oci.go:129-134,196-202,228`).
  bwrap realizes baked closure `.drv`s (`cmd/launcher/internal/runner/bwrap/bwrap.go:2008-2018`).
  `--no-build` (`IsReady`) touches nothing path-relative.
- **The launcher's revision** is `self.shortRev` (`lib/flakeModule.nix:983`), which
  Nix takes from the `rev=` in the flakeref, whatever `dir=` says.
- **The Box's repository** is cloned inside the Box from the host-seeded bare
  mirror mounted at `/repo` (`cmd/launcher/box/clone.go:16-31`,
  `cmd/launcher/internal/boxclone/boxclone.go:31-46`,
  `cmd/launcher/internal/runner/mount.go:23-25`). For github/forgejo that mirror
  is fetched from the remote (`cmd/launcher/internal/forge/git/mirror.go:16-58`,
  `cmd/launcher/bootstrap.go:303-335`). CONTEXT.md:32-36: the Target repo is
  "never read from a host checkout". The Box's work dir is `/work`, the full
  repo root (`cmd/launcher/box/configure.go:32-34`).
- **Route baseline** is read at eval time as `self.outPath +
  "/spindrift-connector-routes.json"` (`lib/flakeModule.nix:87`). For a `dir=`
  flake, `self.outPath` **is** the subdirectory (see *Experiment*), so the file
  is read next to the subdirectory `flake.nix`.

### Where spindrift assumes a root flake

- **`HermeticFlakeRef`** is `git+file://%s?rev=%s#%s` built from `pwd`, with no
  `dir` (`cmd/launcher/internal/runner/nixeval.go:10-14`). It has three callers:
  - `NixEvaluator.Eval` / `NixRealizer` → `freshness.Probe` / `RealizeTip`
    (`cmd/launcher/internal/freshness/probe.go:118-147`). They are only reached from
    `runContinuousDispatch` (`cmd/launcher/main.go:1629-1631`, gated on
    `resolveOrigin == OriginDiscovered && ContinuousDispatch`; `OriginDiscovered`
    means no issue number was given, `main.go:1172-1177`) and from `preview`
    (`cmd/launcher/preview.go:25,135`). **gale never reaches them** while it passes
    an issue number.
  - bwrap `runHostPrebuild`: `nix path-info --derivation
    HermeticFlakeRef(a.pwd, rev, a.hostPrebuild)`
    (`cmd/launcher/internal/runner/bwrap/bwrap.go:1625-1650`), called from
    `prebuildOnHost`, which only warns on failure (`bwrap.go:1578-1585`).
    `BWRAP_HOST_PREBUILD` defaults to empty and is bwrap-only
    (`lib/runners/bwrap.nix:100-110`).
- **OCI container-build fallback**: `buildInContainer` runs `<cli> run -v
  <pwd>:/workspace -w /workspace … nix build '<flakeAttr>'`
  (`cmd/launcher/internal/runner/oci/oci.go:347-384`). `flakeAttr` is
  `.#packages.<linux>.<image>` (`lib/preambles.nix:11,115`). It is reached
  only when the host `nix build` fails with a no-builder error (`oci.go:228-245`).
  The Connector sandbox image goes through the same `realizeImage`, **mid-Run**
  (`oci.go:616-635`), so `--no-build` does not keep a Run away from it.
- **In-Box devShell probe**: `toolchain.Decide` stats `<workDir>/flake.nix` and
  runs `nix develop .#<name>` in `workDir`
  (`cmd/launcher/internal/toolchain/toolchain.go:76-107`). `PrefetchCmd` runs the
  hook with `cmd.Dir = workDir` (`toolchain.go:157-170`). `workDir` is `/work`
  (`cmd/launcher/box/box.go:672-692`). There is no knob for a devShell
  directory: `DEV_SHELL_NAME` and `DEV_SHELL_PROBE_TIMEOUT` are the only ones
  (`lib/env-schema.nix:274-292`).
- **Merge guard default**: `.github/**,…,spindrift-connector-routes.json`
  (`lib/env-schema.nix:176`), matched with root-anchored doublestar
  semantics (`cmd/launcher/internal/glob/glob.go:14-19`).
- **spindrift's own daemon** does not support a subdirectory flake at all. It
  resolves `repoRoot` with `git rev-parse --show-toplevel`
  (`cmd/launcher/daemon/main.go:431-436`) and builds children as
  `git+file://<repoRoot>?rev=<rev>&allRefs=1` with no `dir`
  (`cmd/launcher/internal/daemon/command.go:101-131,196-206`). gale replaces
  the daemon, so this does not bind gale. It does show that upstream's
  supported layout is a root flake, so subdirectory Consumers are less
  well tested upstream.

## Experiment (Nix 2.35.6)

A repo with `sub/flake.nix`, `sub/x.json` and `rootfile`. It was cloned, a new
commit was added upstream, and the clone was **only fetched** (local `main` stays
on the old commit, the new tip exists only on `origin/main`), as in ADR 0004.

- `nix flake metadata 'git+file://<clone>?rev=<new tip>&dir=sub'` succeeds.
  It locks `dir: sub`, `rev: <new tip>`. On this Nix, `allRefs=1` is **not**
  needed for a rev that only a remote-tracking ref holds.
- Building a probe derivation from that flakeref gave:
  `self.outPath = …-source/sub`, `toString ./. = …-source/sub`,
  `self.sourceInfo.outPath = …-source` (the whole repo), `self.rev = <new tip>`,
  and `pathExists (self.outPath + "/x.json") = true`.

## What gale must do

1. **Keep the Clone root as the working directory for every spindrift child,
   Prepare included.** The Box namespace and `.spindrift/` are keyed to it.
   Mixing in the flake directory would split one Consumer into two namespaces.
2. **Keep `dir=<flake path>` in the flakeref, and add `allRefs=1`.**
   That gives `git+file://<clone>?rev=<sha>&allRefs=1&dir=<flake path>`.
   Nix 2.35 did not need `allRefs`, but spindrift's own daemon adds it on
   purpose for exactly this fetch-only layout ("the resolved tip lives on a
   remote-tracking ref the local checkout's own branch may lag behind",
   `command.go:196-199`). It costs nothing and protects against Nix versions
   whose git fetcher checks the rev against `ref`.
3. **Always pass the issue number** (never a discovering dispatch), so the
   freshness probe is never reached. ADR 0001 already does this.
4. **Prepare must fail clearly, not silently, on the two Prepare-time root
   assumptions:**
   - Require a host that can realize Linux derivations (a native Linux host
     or a configured Linux builder). Without one, `spindrift build` falls
     back to the container build, which builds the Clone's stale working
     tree at its root. That is wrong for **every** Consumer under ADR 0004,
     not only subdirectory ones. gale can check this in Prepare, or treat the
     "no host Linux builder; building the image inside a … container" line as
     a Prepare failure.
   - Warn that `BWRAP_HOST_PREBUILD` is ignored (it will warn and skip) for a
     subdirectory Consumer flake.
5. **Tell the Operator about the in-Box limits when adding a subdirectory
   Consumer:** its devShell will not be used in the Box (put the toolchain in
   `packages`, or add a root `flake.nix` with the devShell). Its `prefetch`
   hook runs at the repo root. And it should add
   `<dir>/spindrift-connector-routes.json` (or
   `**/spindrift-connector-routes.json`) to `merge.guardPaths`.

## Risks

- **Silent toolchain downgrade**: a subdirectory Consumer that relies on its
  devShell gets the baked toolchain without any error. The only sign is
  the Box log line `no devShell in flake` or no probe line at all. Runs may
  fail confusingly.
- **Unguarded Route baseline**: an agent's PR that edits
  `<dir>/spindrift-connector-routes.json` can auto-merge under default settings
  and widen a Connector's grant.
- **Container fallback mid-Run**: a missing Connector sandbox image is
  realized during the Run even with `--no-build`. On a host without a Linux
  builder that runs the working-tree root build described above. gale's
  Prepare should make sure that image is present too (a separate question).
- **Upstream drift**: upstream's daemon shows its supported layout is a root
  flake. A future spindrift change could add another `pwd`-as-flake assumption
  on the Run path. gale's Prepare should stay a smoke test that would catch it.
