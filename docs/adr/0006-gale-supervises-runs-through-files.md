# gale supervises Runs through files, not as their parent

A Run's processes must outlive gale, so gale is never the parent that waits on them. Each Run is started with `setsid` under a small shell wrapper. The wrapper sends spindrift's stdout and stderr to files, copies the fd-3 report pipe into `report.jsonl` (spindrift needs fd 3 to be a FIFO), and writes spindrift's exit status to `exit_code` when it exits. All of these live in the Run's own directory, `~/.gale/runs/<run-id>/`. gale saves the spindrift pid and its start time (from `/proc/<pid>/stat` on Linux, `sysctl kern.proc` on macOS) with the Run.

gale finds out that a Run has exited the same way whether it launched the Run a second ago or before a restart:

- `exit_code` exists: the child has exited, and gale reads the rest of the report to settle the Run.
- There is no `exit_code`, and the pid is gone or its start time no longer matches: the Run is **Lost**.

gale sends signals, such as the double SIGTERM for Cancel, only after the pid and start time still match. On startup it adopts every Run that has not ended and resumes tailing each `report.jsonl` from the offset it saved.

## Considered Options

- **Keep the child as gale's own process and `waitpid` on it, falling back to files after a restart.** Rejected: that gives two ways to detect exit, and the one used only after a restart would rarely be exercised, so its bugs would surface exactly when recovery matters.
- **Run each Run under a systemd transient unit (`systemd-run --user`).** Rejected for v1: it ties gale to systemd user sessions, which macOS hosts running podman machine don't have.

## Consequences

- Restarting or upgrading gale never interrupts a Run.
- The shell wrapper is part of gale's contract with the host. It must keep spindrift's own exit status, not the relay's, and write `exit_code` atomically.
- A pid with a matching start time is trusted to be the same process, so a host reboot makes every Run that hasn't ended **Lost**.
