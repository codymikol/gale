# Runs launch only on a Prepared revision, and a broken tip falls back to the last one

gale never builds a Box image inside a Run. When the poll sees a Consumer's default branch move, gale fetches the Clone (fetch only: no reset, pull or clean) and **Prepares** the new tip: it reads the Footprint with `nix eval` and builds the image with `spindrift build`. Every Run is pinned to `git+file://<clone>?rev=<sha>&dir=<flake path>#` on the newest Prepared revision and launched with `--no-build`.

If Prepare fails on a new tip, gale keeps launching on the newest Prepared revision it has and flags the Consumer in the web app as having a failed tip. A Consumer with no Prepared revision launches nothing.

## Considered Options

- **Let each Run build its own image at startup** (what spindrift does today). Rejected: a broken flake then shows up as Startup failures on real issues, and a slow image build sits inside a Run's time and Footprint.
- **Reset the Clone's working tree to the tip before each Run.** Rejected: Nix reads the pinned `rev` from git objects, not from the working tree, and Runs that share a Clone are pinned to different commits.
- **Stop launching while the tip is broken**, with an Operator override to use the last Prepared revision. Rejected: the issue that fixes the flake is often a dispatch issue itself, and the Operator would have to step in every time.

## Consequences

- While the tip is broken, Runs use an older harness (spindrift version, image, toolchain) than the code on the branch they work on. If the broken commit changed dependencies, those Runs can fail in confusing ways. The flag in the web app is how the Operator spots this.
- Only one Prepare runs at a time on the host. It holds a configurable reservation (default 2 GiB) against Capacity. A newer tip replaces a Prepare that is still queued or evaluating. Once `spindrift build` has started, it runs to the end, and the newer tip waits behind it ([#18](https://github.com/codymikol/gale/issues/18)).
- Prepare evaluates the Footprint first, then builds. A successful build makes the revision Prepared at once. Nothing after the build can fail it: if gale can't parse the image tag or generation, it logs a warning.
- **bwrap reclaims generations.** A successful build of one generation deletes the snapshot and GC roots of every other generation in the Clone's `.spindrift/`. Under the ordering above, only a build that produces a new Prepared revision can reclaim, so the fallback in this ADR is never orphaned by a broken tip. A generation is the agent closure, which doesn't include the repo source, so revisions that differ only in app code share one. gale keeps one Clone per Consumer: no worktree per revision, and no bwrap opt-out from the fallback.
- **gale probes before every bwrap launch.** With `nixInBox` on, it checks `.spindrift/nix-var-snapshot/<generation>/`. With it off, gale stats the closure paths Prepare recorded from the run input document, because spindrift has no check before the claim and a collected closure would otherwise surface as `agent-failed` on a claimed issue. A miss makes gale Prepare that revision again before launching. Losing a generation to `nix-collect-garbage` between two Passes of a live Run is spindrift's own risk, and gale doesn't guard against it.
- A failed Prepare is retried up to 3 times with backoff, then the revision is marked failed. Only a newer tip or the Operator's **Retry prepare** starts it again. This is separate from Unhealthy.
- A `--no-build` Run that finds its image missing (for example after `podman image prune`) makes gale Prepare that revision again and relaunch. It is not a Startup failure.
- Adding a Consumer clones it in full and Prepares it in the background. Until that finishes, the Consumer is not ready.
- The guarantee covers the **Box** image only. spindrift still builds two things inside a Run, and gale accepts both ([#17](https://github.com/codymikol/gale/issues/17)):
  - **The Connector sandbox image** (on bwrap, the `connector-host` store path) is realized lazily the first time a Run loads a Connector, even under `--no-build`, because `spindrift build` does not cover it. It holds one static binary and its tag is content-addressed, so it is built about once per spindrift version per host and shared by every Consumer on that version. gale does not build it itself, since that would duplicate spindrift's image loading.
  - **`recover` ignores `--no-build`** and builds a missing Box image itself. Prepare records the Box image tag (from the `==> image '<tag>'` line) on OCI, or the generation on bwrap. Before launching a recover Run, gale probes for it (`image inspect <tag>`, or `.spindrift/nix-var-snapshot/<generation>/`). If it is absent, gale Prepares that revision again and then launches. If the image vanishes between the probe and the launch, the recover Run builds it, and gale accepts that.
  - Both exceptions go away if spindrift makes `recover` honour `--no-build` and makes `spindrift build` realize the sandbox image. gale will ask for both upstream, together with a dedicated exit code for a missing image.
