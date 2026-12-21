//! Launching and observing Runs on the `local` Host (R-SUP-1, R-SUP-2,
//! R-SUP-4, ADR 0006).
//!
//! A Run directory, `<data-dir>/runs/<run-id>/`, is a versioned contract
//! (R-STO-2): a newer gale must adopt Runs an older one started. Layout v1:
//!
//! - `stdout.log`, `stderr.log`: spindrift's own output;
//! - `report.jsonl`: the fd-3 report, relayed by the wrapper's `cat`;
//! - `pid`: spindrift's pid, written before it starts;
//! - `exit_code`: spindrift's exit status, written by atomic rename once the
//!   relay has drained the report pipe;
//! - `pass/`: hardlinks of the Run's Pass logs, under their names in the
//!   Clone's `.spindrift/logs/` (R-SUP-7).
//!
//! gale is never the parent that waits on a Run: the wrapper runs in its
//! own session (`setsid`), and gale learns of the exit only from
//! `exit_code`, the same way before and after a restart.

use std::io::{self, Read as _, Seek as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use super::super::{
    BoxSpec, LaunchSpec, OBSERVE_LIMIT, Observed, RunOutput, RunProcess, Signal, SignalFailure,
};
use super::{LocalHost, TOKEN_VAR};
use crate::host::HostFailure;
use crate::run_log::LogSource;
use crate::spindrift;

/// The shell wrapper (R-SUP-2). `$1` is the Run directory and the rest is
/// spindrift's command line. fd 3 is the brace group's stdout, a real pipe
/// into `cat`; stdout and stderr go to files. The inner shell writes its own
/// pid and then `exec`s, so `pid` is spindrift's. `$?` is spindrift's own
/// status, and `exit_code` appears only after `cat` has drained the pipe.
const WRAPPER: &str = r#"run=$1
shift
{
  /bin/sh -c 'echo $$ > "$0/pid.tmp" && mv "$0/pid.tmp" "$0/pid" && exec "$@"' "$run" "$@" 3>&1 >>"$run/stdout.log" 2>>"$run/stderr.log"
  echo $? > "$run/exit_code.tmp"
} | cat >> "$run/report.jsonl"
mv "$run/exit_code.tmp" "$run/exit_code"
"#;

/// How long gale waits for a launched Run to write its pid.
const PID_TIMEOUT: Duration = Duration::from_secs(30);

impl LocalHost {
    fn run_dir(&self, run: &str) -> PathBuf {
        self.runs.join(run)
    }

    /// Deletes a Run's directory. `run` must look like a Run id, so it
    /// names a directory under `runs/` and nothing else.
    pub(super) fn remove_run_dir_now(&self, run: &str) -> io::Result<()> {
        if run.is_empty() || !run.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a Run id"));
        }
        match std::fs::remove_dir_all(self.run_dir(run)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    pub(super) async fn launch_now(&self, spec: LaunchSpec) -> Result<RunProcess, HostFailure> {
        let fail = |what: &str, e: io::Error| HostFailure(format!("{what}: {e}"));
        let dir = self.run_dir(&spec.run);
        create_private_dir(&dir).map_err(|e| fail("could not make the Run directory", e))?;
        // A relaunch after a missing image (R-SUP-5) reuses the directory:
        // the first attempt's exit must not read as the second's. Its
        // output stays in the logs, and its report was empty.
        for file in ["exit_code", "pid"] {
            match std::fs::remove_file(dir.join(file)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    return Err(fail("could not clear the Run directory", e));
                }
                _ => {}
            }
        }
        for file in ["report.jsonl", "stdout.log", "stderr.log"] {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join(file))
                .map_err(|e| fail("could not make the Run directory", e))?;
        }
        let clone = self.clone_dir(&spec.consumer);
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(WRAPPER)
            .arg("gale-run")
            .arg(&dir)
            .args(["nix", "--extra-experimental-features", "nix-command flakes"])
            .arg("run")
            .arg(format!("{}#", spindrift::flakeref(&clone, &spec.sha)))
            .arg("--")
            .args(&spec.args)
            .current_dir(&clone)
            .env("PATH", &self.path)
            .env_remove(TOKEN_VAR)
            .env("SPINDRIFT_REPORT_FD", "3")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for name in &spec.unset {
            cmd.env_remove(name);
        }
        for (name, value) in &spec.env {
            cmd.env(name, value.expose());
        }
        detach(&mut cmd);
        let mut child = cmd
            .spawn()
            .map_err(|e| fail("could not start the Run's wrapper", e))?;
        let wrapper_pid = child
            .id()
            .ok_or_else(|| HostFailure("the Run's wrapper exited at once".into()))?;
        let wrapper_start = process_start(wrapper_pid);
        // Reap the wrapper while gale lives; its status means nothing, as
        // the exit is read from `exit_code` (ADR 0006).
        tokio::spawn(async move {
            let _ = child.wait().await;
        });
        let pid = wait_for_pid(&dir).await;
        Ok(RunProcess {
            run: spec.run,
            pid,
            pid_start: pid.and_then(process_start),
            wrapper_pid,
            wrapper_start,
        })
    }

    pub(super) fn observe_now(&self, run: &RunProcess, offset: u64) -> io::Result<Observed> {
        let dir = self.run_dir(&run.run);
        let mut exit_code = read_exit_code(&dir)?;
        let mut gone = false;
        if exit_code.is_none() && !alive(run.wrapper_pid, run.wrapper_start.as_deref()) {
            // It may have finished between the two looks.
            exit_code = read_exit_code(&dir)?;
            gone = exit_code.is_none();
        }
        let report = read_from(&dir.join("report.jsonl"), offset)?;
        Ok(Observed {
            report,
            exit_code,
            gone,
        })
    }

    /// Signals spindrift's pid once it is still the process gale started
    /// (R-SUP-4). The shell's own `kill`: a service's PATH may have no kill
    /// binary.
    pub(super) async fn signal_now(
        &self,
        run: RunProcess,
        signal: Signal,
    ) -> Result<(), SignalFailure> {
        let Some(pid) = run.pid else {
            return Err(SignalFailure::Mismatch);
        };
        if !alive(pid, run.pid_start.as_deref()) {
            return Err(SignalFailure::Mismatch);
        }
        let name = match signal {
            Signal::Term => "TERM",
            Signal::Kill => "KILL",
        };
        let out = Command::new("/bin/sh")
            .args([
                "-c",
                "kill -s \"$1\" \"$2\"",
                "gale-signal",
                name,
                &pid.to_string(),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .await
            .map_err(|e| SignalFailure::Failed(format!("could not run kill: {e}")))?;
        if out.status.success() {
            return Ok(());
        }
        // It may have exited between the check and the kill.
        if !alive(pid, run.pid_start.as_deref()) {
            return Err(SignalFailure::Mismatch);
        }
        Err(SignalFailure::Failed(format!(
            "kill -s {name} {pid} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }

    /// `<cli> rm -f agent-<hash>-issue-<N>`, the Box spindrift would have
    /// started from the Clone (R-REC-3). spindrift names the Box after its
    /// cwd with symlinks resolved, and Runs start at the Clone root.
    pub(super) async fn remove_box_now(&self, spec: BoxSpec) -> Result<(), HostFailure> {
        let Some(cli) = spindrift::container_cli(&spec.runtime) else {
            return Ok(());
        };
        let clone = self.clone_dir(&spec.consumer);
        let cwd = std::fs::canonicalize(&clone).unwrap_or(clone);
        let name = spindrift::box_name(&cwd, spec.issue);
        let out = match Command::new(cli)
            .args(["rm", "-f", &name])
            .env("PATH", &self.path)
            .env_remove(TOKEN_VAR)
            .stdin(Stdio::null())
            .output()
            .await
        {
            Ok(out) => out,
            // No CLI, no container.
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(HostFailure(format!("could not run {cli}: {e}"))),
        };
        let said = String::from_utf8_lossy(&out.stderr);
        if out.status.success() || said.to_lowercase().contains("no such container") {
            return Ok(());
        }
        let line = said
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("");
        Err(HostFailure(format!(
            "{cli} rm -f {name} failed: {}",
            line.chars().take(300).collect::<String>()
        )))
    }

    pub(super) fn run_output_now(&self, run: &str) -> RunOutput {
        let dir = self.run_dir(run);
        RunOutput {
            stdout: last_line(&dir.join("stdout.log")),
            stderr: last_line(&dir.join("stderr.log")),
        }
    }

    pub(super) fn log_sources_now(&self, run: &str) -> io::Result<Vec<(LogSource, u64)>> {
        let dir = self.run_dir(run);
        let mut out = Vec::new();
        for source in [LogSource::Stdout, LogSource::Stderr, LogSource::Report] {
            if let Ok(meta) = std::fs::metadata(dir.join(source.path())) {
                out.push((source, meta.len()));
            }
        }
        let entries = match std::fs::read_dir(dir.join("pass")) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(e),
        };
        let mut passes = Vec::new();
        for entry in entries {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if crate::run_log::pass_phase(&name).is_some() {
                passes.push((LogSource::Pass(name), entry.metadata()?.len()));
            }
        }
        passes.sort();
        out.extend(passes);
        Ok(out)
    }

    pub(super) fn read_log_now(
        &self,
        run: &str,
        source: &LogSource,
        offset: u64,
        limit: usize,
    ) -> io::Result<Vec<u8>> {
        read_limited(&self.run_dir(run).join(source.path()), offset, limit)
    }

    pub(super) fn link_pass_log_now(
        &self,
        run: &str,
        consumer: &str,
        file: &str,
    ) -> io::Result<bool> {
        if crate::run_log::pass_phase(file).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a Pass log's name",
            ));
        }
        let source = self
            .clone_dir(consumer)
            .join(".spindrift")
            .join("logs")
            .join(file);
        if !source.exists() {
            return Ok(false);
        }
        let pass = self.run_dir(run).join("pass");
        create_private_dir(&pass)?;
        match std::fs::hard_link(&source, pass.join(file)) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub(super) async fn dispatch_reason_now(
        &self,
        consumer: &str,
        record_id: &str,
    ) -> Option<String> {
        let db = self
            .clone_dir(consumer)
            .join(".spindrift")
            .join("dispatch-records.db");
        let record_id = record_id.to_owned();
        tokio::task::spawn_blocking(move || dispatch_reason(&db, &record_id))
            .await
            .ok()
            .flatten()
    }
}

/// `records.reason` of spindrift's Dispatch Record store (v0.39.1:
/// `internal/dispatchrecord/store.go`), read-only.
fn dispatch_reason(db: &Path, record_id: &str) -> Option<String> {
    if !db.exists() {
        return None;
    }
    let conn = rusqlite::Connection::open_with_flags(
        db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(Duration::from_secs(2));
    let reason: String = conn
        .query_row(
            "SELECT reason FROM records WHERE record_id = ?1",
            [record_id],
            |r| r.get(0),
        )
        .ok()?;
    let reason = reason.trim();
    (!reason.is_empty()).then(|| reason.chars().take(300).collect())
}

/// Starts the wrapper in a session of its own, so nothing aimed at gale (a
/// terminal's hangup or interrupt, a stop of gale's process group) reaches
/// the Run (R-SUP-2, NF-3).
#[allow(unsafe_code)]
fn detach(cmd: &mut Command) {
    // SAFETY: the closure runs in the forked child before exec and only
    // calls setsid(2), which is async-signal-safe.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

fn create_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

async fn wait_for_pid(dir: &Path) -> Option<u32> {
    let deadline = tokio::time::Instant::now() + PID_TIMEOUT;
    loop {
        if let Ok(text) = std::fs::read_to_string(dir.join("pid"))
            && let Ok(pid) = text.trim().parse()
        {
            return Some(pid);
        }
        if dir.join("exit_code").exists() || tokio::time::Instant::now() >= deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn read_exit_code(dir: &Path) -> io::Result<Option<i32>> {
    match std::fs::read_to_string(dir.join("exit_code")) {
        Ok(text) => Ok(Some(text.trim().parse().unwrap_or(-1))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn read_from(path: &Path, offset: u64) -> io::Result<Vec<u8>> {
    read_limited(path, offset, OBSERVE_LIMIT)
}

fn read_limited(path: &Path, offset: u64, limit: usize) -> io::Result<Vec<u8>> {
    let mut file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    file.seek(io::SeekFrom::Start(offset))?;
    let mut out = Vec::new();
    file.take(limit as u64).read_to_end(&mut out)?;
    Ok(out)
}

/// The last non-empty line of a file, cut to 300 characters.
fn last_line(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(io::SeekFrom::Start(len.saturating_sub(64 * 1024)))
        .ok()?;
    let mut tail = Vec::new();
    file.read_to_end(&mut tail).ok()?;
    let text = String::from_utf8_lossy(&tail);
    text.lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(300).collect())
}

/// Whether `pid` is still the process that started at `start`.
fn alive(pid: u32, start: Option<&str>) -> bool {
    start.is_some_and(|s| process_start(pid).as_deref() == Some(s))
}

/// When process `pid` started, as an opaque string that differs for a
/// reused pid or after a reboot; `None` when there is no such live process.
/// Linux: the boot id and `/proc/<pid>/stat`'s start time; elsewhere `ps`.
pub fn process_start(pid: u32) -> Option<String> {
    if cfg!(target_os = "linux") {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let (_, rest) = stat.rsplit_once(')')?;
        let fields: Vec<&str> = rest.split_whitespace().collect();
        // fields[0] is field 3 (state); the start time is field 22.
        if fields.first() == Some(&"Z") {
            return None;
        }
        let start = fields.get(19)?;
        let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap_or_default();
        Some(format!("{}:{start}", boot.trim()))
    } else {
        let out = std::process::Command::new("/bin/ps")
            .args(["-o", "stat=,lstart=", "-p", &pid.to_string()])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if !out.status.success() || text.is_empty() || text.starts_with('Z') {
            return None;
        }
        let (_, start) = text.split_once(char::is_whitespace)?;
        Some(start.trim().to_owned())
    }
}
