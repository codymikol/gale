# One supported spindrift range with a rising floor

Each Consumer locks its own spindrift, and gale reads many things spindrift leaves outside its versioned contract: the fd-3 report, the `.spindrift/` layout, the Box name, bwrap snapshots, missing-image text and `glob.Overlap`. Before 1.0, any spindrift minor release can break one of them.

gale supports one range of spindrift releases, from a **floor** to the newest release it was **tested** with. For each spindrift detail gale relies on, it handles exactly one behaviour, with no branches on version. When spindrift changes one of them, the gale release that adapts to the change raises the floor to match. Until spindrift reaches 1.0, gale makes these breaking changes freely. The first floor is `v0.39.1`, the latest release when this was written.

gale reads the version once per revision, during **Prepare**:

1. Find the spindrift input in the Consumer's `flake.lock` by `locked.owner`/`locked.repo`, since its input name varies.
2. Read `.release-please-manifest.json` at that locked rev with one eval-only read.

gale compares that release with the range and keeps the rev for display.

- **Below the floor:** Prepare fails with a reason ("spindrift X is older than the minimum Y"). Add Consumer fails as a result, and a later tip falls back to the last **Prepared revision** with the usual flag (ADR 0004).
- **Newer than tested:** Prepare succeeds, and the web app marks the revision "untested spindrift".

## Considered Options

- **Branch on version**, keeping old and new behaviour side by side for each changed detail. Rejected: the spindrift community is a handful of people who can update quickly, while every branch multiplies the paths gale has to test across a contract that changes almost every week.
- **A hard ceiling** that refuses to Prepare untested releases. Rejected: most Consumers lock a `main` commit and move forward on their own, so every spindrift release would stop them all until gale caught up.
- **Read the version with `nix run … -- --version`.** Rejected: it needs the launcher built, and the `rev` it prints is the Consumer's commit, not spindrift's. The manifest gives the same release number from an eval-only read.

## Consequences

- Between releases, the manifest still shows the previous release. A commit made after release `X` reads as `X`, so the floor check errs on the cautious side, and anything newer than tested counts only once it is released.
- Raising the floor in a gale upgrade invalidates older revisions. On start, gale checks the existing Prepared revisions again, and any below the new floor stop counting as Prepared. A Consumer left with none launches nothing until its spindrift is updated.
- The `--gh-token-refresh-file` flag (ADR 0010) has existed since `v0.6.1`, so any floor includes it, and no Consumer needs a token fallback.
- The Rust port of `glob.Overlap` (ADR 0001) is tested against a fixture of test cases from spindrift's `cmd/launcher/internal/glob/glob_test.go` at a recorded rev. A CI job compares upstream's `internal/glob` with that rev and fails when it changes, which means porting the change and raising the floor.
- No upstream request blocks v1. These are listed in the PRD as improvements:
  - a dedicated exit code for a missing image;
  - `recover` honouring `--no-build`;
  - `spindrift build` realizing the Connector sandbox image;
  - a `spindrift.limits` output;
  - promoting the fd-3 report and `research`/`recover` into the versioned contract;
  - a flake output that carries the version.
