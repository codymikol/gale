# Can spindrift's fd-3 report be a regular file instead of a pipe?

Ticket: [codymikol/gale#14](https://github.com/codymikol/gale/issues/14).
Source: spindrift at upstream `origin/HEAD` = `99acc6e`. All `file:line`
citations are at that commit.

## Verdict: no, not directly. Put a pipe on fd 3 and have a relay write the file.

The launcher **refuses** a regular file on `SPINDRIFT_REPORT_FD`. If it gets
one, it prints one stderr line and runs the whole Dispatch with reporting
**switched off**. It does not crash, so the failure is silent: gale would
receive no `box`, `settled`, `model`, `ci_wait` or `not_due` records.

- `cmd/launcher/internal/report/report.go:432-442`: `FromEnv` `fstat`s the fd
  and returns `nil` unless `st.Mode & S_IFMT == S_IFIFO`. Its message is
  `report: SPINDRIFT_REPORT_FD=%d is not a pipe, not reporting`.
- `report.go:271-274`: a `nil` `*Reporter` turns every emit into a no-op.
- `cmd/launcher/main.go:2265`: `report.Install(report.FromEnv(...))` runs
  first thing in `mainRun`.
- `cmd/launcher/internal/report/report_test.go:140-155`
  (`TestFromEnv_RegularFileRefused`) pins this behaviour.
- The design decision says so directly. `docs/adr/0053-child-run-records-cross-the-seam-over-a-private-report-pipe.md:21-25`:
  "The child validates by `fstat` that the descriptor really does name a pipe
  and refuses ... if it names anything else". `docs/reference.md:14715-14718`
  adds that it is meant to catch "a misconfigured fd pointing at a file or
  socket".

So the assumption in *What is gale's model of a Run* (a per-Run append-only
regular file on fd 3) **does not hold** for unmodified spindrift.

Any `S_IFIFO` passes the check, so a named FIFO (`mkfifo`) is accepted
(`docs/reference.md:14717`). A FIFO still has pipe semantics, though. With no
reader, every write fails with EPIPE and the record is lost. The FIFO alone
therefore does not get records through a gale restart.

## Recommended shape: a per-Run relay that outlives gale

Give the child a real pipe on fd 3. Its read end belongs to a tiny relay
process, detached from gale (its own session/process group), that appends what
it reads to `~/.gale/runs/<id>/report.jsonl`. gale tails that file. A gale
restart then never touches the pipe: the relay keeps reading and the child
never sees EPIPE. One way to build it is a `setsid`-launched shell per Run:

```sh
# run dir = ~/.gale/runs/<id>; everything below is relative to it
{
  nix run <Clone># -- dispatch <N> --max-jobs 1 --max-parallel 1 \
    3>&1 >>child.log 2>&1
  echo $? > exit_code.tmp
} | cat >> report.jsonl
mv exit_code.tmp exit_code
```

- `3>&1` is applied before `>>child.log`. That points fd 3 at the pipeline's
  pipe and fd 1/2 at the log. spindrift's own daemon wires it the same way:
  `ExtraFiles[0]` is the pipe, and stdout/stderr go to an `O_APPEND` Child log
  (`cmd/launcher/daemon/runner.go:684-718`, `openChildLog` at `:900-905`).
- Set `SPINDRIFT_REPORT_FD=3` in the environment. `nix run` passes fd 3
  through, because spindrift's daemon launches children with the same
  `nix run <flakeref> -- <kind> --max-jobs 1 --max-parallel 1` argv
  (`cmd/launcher/internal/daemon/command.go:111-129`).
- `cat` exits on EOF, which happens once the child and everything holding the
  write end have exited. The child marks fd 3 close-on-exec before it spawns
  anything (`report.go:443`, `main.go:2262-2265`), so no Box or grandchild can
  hold the pipe open.
- `exit_code` appears only after `cat` has drained the pipe into the file.
  When it exists, every record is in `report.jsonl` and the exit status is
  known. This matters because a restarted gale is not the child's parent and
  cannot `wait()` for its status.
- Alternative: ask spindrift upstream to also accept `S_IFREG`. That reverses
  part of ADR 0053, so it is a design change, not a bug fix. The relay needs no
  upstream change.

## What gale's tailer must do

These hold with the relay design. Most would also apply to a direct-file
design if upstream ever allowed one.

1. **Handle partial lines.** Process only `\n`-terminated lines, keep the
   trailing fragment, and resume reading from a saved byte offset after a
   restart. `cat` copies in arbitrary chunks. The writer may also loop over
   several `write(2)` calls for one record (`report.go:347-361`). spindrift's
   own reader keeps a `partial` buffer across reads (`runner.go:764-771`,
   `:951-958`).
2. **Bound line length at `report.MaxLine` = 4096 bytes including `\n`**
   (`report.go:19-24`). The writer clips `Note` to fit (`report.go:364-415`).
   The daemon discards an over-long line up to its newline (`runner.go:943-950`).
3. **Skip malformed lines and keep going.** A failed write is swallowed. A
   *partial* failed write leaves a fragment with no newline, and the reader
   glues it onto the next record, so both records are lost
   (`report.go:330-333`). The daemon reports a bad line once, skips it and
   continues (`runner.go:917-928`, `:961-969`). Also ignore unknown events.
4. **Do not treat EOF as child exit.** On a regular file, EOF only means
   "nothing new yet". Use another signal to learn that the Run is over: the
   `exit_code` file above, `pidfd_open`/`kill(pid, 0)` on the wrapper (watch
   for pid reuse), or the end of the wrapper's session. For a pipe, EOF does
   mean exit: spindrift's `Wait` reads to EOF and then reaps
   (`runner.go:739-743`, `:810-827`). gale must not copy that assumption.
   After it sees `exit_code`, gale reads the file to EOF one last time.
5. **Writes and atomicity.** There is one writer per pipe, and `r.mu`
   serialises its emits (`report.go:342-346`). The relay is the file's only
   writer, so `O_APPEND` (`>>`) is enough. The tailer never needs to handle
   records from two writers mixed together inside one line. Records can exceed
   `PIPE_BUF` because `MaxLine` is 4096. Single-writer serialisation keeps them
   from interleaving, not the atomicity of one `write`.
6. **File lifetime.** gale creates `report.jsonl` and owns it. Delete or
   rotate it only after `exit_code` exists and the final read is done. The
   relay holds the file open through `>>`, so a file unlinked early keeps
   receiving writes that no one can see. Do not truncate it while the Run is
   live.

## Risks and what changes if a write fails

- **Silent no-report.** A misconfigured fd 3 (a file, a socket, or closed)
  does not fail the Run. The only trace is one stderr line in `child.log`
  (`report.go:429-441`). gale should treat a Run that produces no `box`
  record as suspicious, or grep `child.log` for `not reporting`.
- **EPIPE does not kill the child.** `emit` uses raw `syscall.Write` on fd 3
  and returns on any error (`report.go:348-354`). Go's runtime turns SIGPIPE
  into a process kill only for writes to fd 1 or 2. On any other fd the write
  just fails with EPIPE (Go `os/signal` package documentation, "SIGPIPE"). If
  the relay dies, the child keeps running and its later records are lost. The
  Run's outcome is not affected. Only gale's view of it is.
- **stdout/stderr must not be pipes to gale.** A pipe there would kill the
  child with SIGPIPE once gale is gone, because fds 1 and 2 are the
  exception above. Send them to a file, as spindrift does
  (`runner.go:684-707`).
- **Relay is the single point of loss.** Keep it trivial (`cat`) and in the
  wrapper's session, not in gale's process tree, so a restart, crash or
  `SIGINT` aimed at gale's group does not reach it. spindrift gives each child
  its own process group for the same reason (`runner.go:678-683`).
- **Pipe back-pressure.** If the relay stalls, the 64 KiB pipe fills and the
  child's emit blocks while it holds `r.mu`. Its writes are blocking: the
  loop retries only on `EINTR`, `report.go:348-351`. A `cat` into a local
  file will not realistically stall.
- **Unrelated env marker.** spindrift's daemon also sets
  `SPINDRIFT_DAEMON_POOL_CHILD=1`, which makes the child skip the late-merge
  sweep (`command.go:20-29`, `:128-129`). gale should decide deliberately
  whether to set it. This does not affect fd 3.
