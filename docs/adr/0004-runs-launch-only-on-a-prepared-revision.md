# Runs launch only on a Prepared revision, and a broken tip falls back to the last one

gale never builds a Box image inside a Run. When the poll sees a Consumer's default branch move, gale fetches the Clone (fetch only: no reset, pull or clean) and **Prepares** the new tip: it reads the Footprint with `nix eval` and builds the image with `spindrift build`. Every Run is pinned to `git+file://<clone>?rev=<sha>&dir=<flake path>#` on the newest Prepared revision and launched with `--no-build`.

If Prepare fails on a new tip, gale keeps launching on the newest Prepared revision it has and flags the Consumer in the web app as having a failed tip. A Consumer with no Prepared revision launches nothing.

## Considered Options

- **Let each Run build its own image at startup** (what spindrift does today). Rejected: a broken flake then shows up as Startup failures on real issues, and a slow image build sits inside a Run's time and Footprint.
- **Reset the Clone's working tree to the tip before each Run.** Rejected: Nix reads the pinned `rev` from git objects, not from the working tree, and Runs that share a Clone are pinned to different commits.
- **Stop launching while the tip is broken**, with an Operator override to use the last Prepared revision. Rejected: the issue that fixes the flake is often a dispatch issue itself, and the Operator would have to step in every time.

## Consequences

- While the tip is broken, Runs use an older harness (spindrift version, image, toolchain) than the code on the branch they work on. If the broken commit changed dependencies, those Runs can fail in confusing ways. The flag in the web app is how the Operator spots this.
- Only one Prepare runs at a time on the host. It holds a configurable reservation (default 2 GiB) against Capacity. A newer tip cancels the Prepare in progress and replaces it.
- A failed Prepare is retried up to 3 times with backoff, then the revision is marked failed. Only a newer tip or the Operator's **Retry prepare** starts it again. This is separate from Unhealthy.
- A `--no-build` Run that finds its image missing (for example after `podman image prune`) makes gale Prepare that revision again and relaunch. It is not a Startup failure.
- Adding a Consumer clones it in full and Prepares it in the background. Until that finishes, the Consumer is not ready.
