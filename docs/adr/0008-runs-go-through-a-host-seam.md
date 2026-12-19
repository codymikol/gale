# Runs go through a Host seam

gale is split into a scheduler and one or more **Hosts**. The scheduler polls GitHub, picks issues, runs admission and owns the Run state machine and SQLite. A Host is where Runs actually happen. It holds the Clones, Prepares revisions, knows its own Capacity, and launches, observes and signals Runs. That covers the `setsid` wrapper, the Run directory, `exit_code`, pid plus start time (ADR 0006), and the report and log tails.

The scheduler asks a Host whether a Consumer's Prepared revision exists there and whether a Footprint fits its free Capacity. It then launches with a fully resolved spec: revision, Kind, issue and the resolved Secret environment. A Host never resolves Secrets, never touches SQLite and never talks to GitHub's API. Reports and logs reach the scheduler and the web app only through the Host interface, never as file paths.

v1 has exactly one Host, `local`, implemented in-process behind a Rust trait. There is no network protocol and no Host picker in the web app.

## Considered Options

- **No seam: the scheduler calls the process and file code directly.** Rejected: it is simpler now, but multi-host later would mean prising Capacity, Clones and Run supervision out of every subsystem that grew around them.
- **Cut the seam at "launch a process" only, with Clones, Prepare and Capacity staying gale-wide.** Rejected: images, Clones and memory all belong to a machine, so a remote executor would need all three anyway.
- **Let the Host resolve Secrets itself.** Rejected: it would spread Secret handling across machines and duplicate ADR 0005's cache. Handing over resolved values keeps one place that resolves them.

## Consequences

- Clones, Prepared revisions and Capacity are keyed by (Consumer, Host), and every Run records its Host, which is always `local` in v1. Multi-host later needs no migration that splits this state.
- Admission (ADR 0003) asks Hosts, not a single gale-wide Capacity. With one Host, nothing changes.
- A future remote Host receives resolved Secret values over whatever transport it uses, so that transport must be authenticated and encrypted.
- **Stranded** means nothing on *any* Host is working the issue.
