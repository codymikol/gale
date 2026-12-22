//! The `local` Host: the machine gale itself runs on. Its Clones live under
//! `<data-dir>/repos/<consumer>`.
//!
//! git authenticates per call (R-CON-5): gale points `GIT_ASKPASS` at a
//! small script that answers git's prompts from the child's environment, and
//! puts the Forge credential in that environment only. Nothing is written to
//! `.git/config`, the remote URL or a credential helper.

use std::ffi::OsString;
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;

use super::{
    BoxSpec, Built, CloneSpec, Cloned, FetchSpec, Host, HostFailure, HostFuture, ImageSpec,
    Inspected, LOCAL, LaunchSpec, Observed, PrepareFailure, PrepareSpec, RunOutput, RunProcess,
    Signal, SignalFailure, Traces,
};
use crate::capacity::{Measurement, MemoryProbe};
use crate::revision::short;
use crate::run_log::LogSource;
use crate::spindrift;

mod image;
mod run;
mod traces;

pub use run::process_start;

/// How long one `nix eval` or `nix build` of Prepare's reads may take.
const EVAL_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// The variable the askpass script reads the token from.
const TOKEN_VAR: &str = "GALE_FORGE_TOKEN";

/// Answers git's username prompt with GitHub's token user and any other
/// prompt (the password) with the token in the environment.
const ASKPASS: &str = "#!/bin/sh\n\
case \"$1\" in\n\
  Username*) printf '%s\\n' x-access-token ;;\n\
  *) printf '%s\\n' \"$GALE_FORGE_TOKEN\" ;;\n\
esac\n";

pub struct LocalHost {
    repos: PathBuf,
    /// Where Run directories live (R-STO-2).
    runs: PathBuf,
    askpass: PathBuf,
    /// The `PATH` git runs with.
    path: OsString,
    /// Measures this machine's memory for its Capacity (R-ADM-1).
    memory: Arc<dyn MemoryProbe>,
}

impl LocalHost {
    /// A Host keeping Clones under `repos` and Run directories under
    /// `runs`, writing its askpass helper to `askpass` (no secret goes in
    /// it), running git, nix and Runs with `path`, and measuring its
    /// Capacity with `memory`.
    pub fn new(
        repos: PathBuf,
        runs: PathBuf,
        askpass: PathBuf,
        path: OsString,
        memory: Arc<dyn MemoryProbe>,
    ) -> io::Result<LocalHost> {
        std::fs::create_dir_all(&repos)?;
        std::fs::create_dir_all(&runs)?;
        // Flakerefs need an absolute path.
        let repos = std::path::absolute(&repos)?;
        let runs = std::path::absolute(&runs)?;
        write_askpass(&askpass)?;
        Ok(LocalHost {
            repos,
            runs,
            askpass,
            path,
            memory,
        })
    }

    pub(super) fn clone_dir(&self, consumer: &str) -> PathBuf {
        self.repos.join(consumer)
    }

    fn git(&self, dir: &Path, token: Option<&crate::secrets::Secret>) -> Command {
        let mut cmd = Command::new("git");
        cmd.current_dir(dir)
            .env("PATH", &self.path)
            .env("GIT_ASKPASS", &self.askpass)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env_remove(TOKEN_VAR)
            // No credential helper may hand git anything, or store ours.
            .args(["-c", "credential.helper="])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(token) = token {
            cmd.env(TOKEN_VAR, token.expose());
        }
        cmd
    }

    async fn run(&self, mut cmd: Command, what: &str) -> Result<String, HostFailure> {
        let out = cmd
            .output()
            .await
            .map_err(|e| HostFailure(format!("could not run git: {e}")))?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned());
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        let last = stderr
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("no output");
        let last: String = last.chars().take(300).collect();
        Err(HostFailure(format!("{what} failed: {last}")))
    }

    async fn clone_and_check(&self, spec: &CloneSpec, dir: &Path) -> Result<Cloned, HostFailure> {
        let mut clone = self.git(&self.repos, spec.token.as_ref());
        clone
            .args(["clone", "--quiet", "--no-recurse-submodules", "--"])
            .arg(&spec.url)
            .arg(dir);
        self.run(clone, "git clone").await?;

        let mut head = self.git(dir, None);
        head.args(["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]);
        let head = self.run(head, "Finding the default branch").await?;
        let default_branch = head.strip_prefix("origin/").unwrap_or(&head).to_owned();

        let mut tip = self.git(dir, None);
        tip.args(["rev-parse", "--verify", "--end-of-options"])
            .arg(format!("refs/remotes/origin/{default_branch}^{{commit}}"));
        let tip = self.run(tip, "Reading the default branch tip").await?;

        let mut kind = self.git(dir, None);
        kind.args(["cat-file", "-t", "--end-of-options"])
            .arg(format!("{tip}:flake.nix"));
        if self.run(kind, "").await.as_deref() != Ok("blob") {
            return Err(HostFailure(format!(
                "{default_branch} has no flake.nix at its root, so it is not a spindrift Consumer."
            )));
        }
        let mut flake = self.git(dir, None);
        flake
            .args(["cat-file", "blob", "--end-of-options"])
            .arg(format!("{tip}:flake.nix"));
        let flake = self.run(flake, "Reading flake.nix").await?;
        if !flake.contains("spindrift") {
            return Err(HostFailure(format!(
                "The root flake.nix on {default_branch} does not use spindrift, so it has no Consumer outputs."
            )));
        }
        Ok(Cloned {
            default_branch,
            tip,
        })
    }

    /// `nix` with flakes on, run from the Clone root in its own process
    /// group.
    fn nix(&self, dir: &Path) -> Command {
        let mut cmd = Command::new("nix");
        cmd.current_dir(dir)
            .env("PATH", &self.path)
            .args(["--extra-experimental-features", "nix-command flakes"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true);
        cmd
    }

    /// Runs `nix <args>` and returns what it prints on stdout.
    async fn nix_output(
        &self,
        dir: &Path,
        args: &[&str],
        what: &str,
    ) -> Result<Vec<u8>, PrepareFailure> {
        let mut cmd = self.nix(dir);
        cmd.args(args);
        let child = cmd
            .spawn()
            .map_err(|e| PrepareFailure::transient(format!("could not run nix: {e}")))?;
        let group = Group(child.id());
        let out = match tokio::time::timeout(EVAL_TIMEOUT, child.wait_with_output()).await {
            Ok(Ok(out)) => out,
            Ok(Err(e)) => {
                return Err(PrepareFailure::transient(format!("could not run nix: {e}")));
            }
            Err(_) => return Err(PrepareFailure::transient(format!("{what} timed out."))),
        };
        group.disarm();
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(PrepareFailure::transient(format!(
                "{what} failed: {}",
                last_error(&stderr)
            )));
        }
        Ok(out.stdout)
    }

    /// Runs `nix eval --json --expr <expr>` and parses what it prints.
    async fn nix_eval(
        &self,
        dir: &Path,
        expr: &str,
        what: &str,
    ) -> Result<serde_json::Value, PrepareFailure> {
        let out = self
            .nix_output(dir, &["eval", "--json", "--expr", expr], what)
            .await?;
        serde_json::from_slice(&out).map_err(|_| {
            PrepareFailure::transient(format!("{what} printed something that is not JSON."))
        })
    }

    async fn evaluate_now(&self, spec: &PrepareSpec) -> Result<serde_json::Value, PrepareFailure> {
        const WHAT: &str = "Evaluating the Consumer flake";
        let failed = |why: String| PrepareFailure::transient(format!("{WHAT} failed: {why}"));
        let dir = self.clone_dir(&spec.consumer);
        let installable = spindrift::run_input_installable(
            &spindrift::flakeref(&dir, &spec.sha),
            &spindrift::system(),
        );
        let out = self
            .nix_output(
                &dir,
                &["build", "--no-link", "--print-out-paths", &installable],
                WHAT,
            )
            .await?;
        let out = PathBuf::from(String::from_utf8_lossy(&out).trim());
        let script = std::fs::read_to_string(out.join("bin/spindrift"))
            .map_err(|e| failed(format!("could not read the spindrift wrapper: {e}")))?;
        let path = out
            .parent()
            .and_then(|store| spindrift::run_input_path(&script, store))
            .ok_or_else(|| failed("the spindrift wrapper names no run input document.".into()))?;
        let doc = std::fs::read(&path)
            .map_err(|e| failed(format!("could not read the run input document: {e}")))?;
        serde_json::from_slice(&doc)
            .map_err(|e| failed(format!("the run input document is not JSON: {e}")))
    }

    async fn inspect_now(&self, spec: &PrepareSpec) -> Result<Inspected, PrepareFailure> {
        let dir = self.clone_dir(&spec.consumer);
        let short = short(&spec.sha);
        let entries = std::fs::read_dir(&dir)
            .map_err(|e| PrepareFailure::transient(format!("could not read the Clone: {e}")))?;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("harness.") && name.ends_with(".env") {
                return Err(PrepareFailure::of_revision(format!(
                    "The Clone root has {name}, which spindrift would read into every Run. \
                     gale passes Secrets itself, so remove it from the repo."
                )));
            }
        }
        let mut kind = self.git(&dir, None);
        kind.args(["cat-file", "-t", "--end-of-options"])
            .arg(format!("{}:flake.nix", spec.sha));
        if self.run(kind, "").await.as_deref() != Ok("blob") {
            return Err(PrepareFailure::of_revision(format!(
                "{short} has no flake.nix at its root."
            )));
        }
        let mut lock = self.git(&dir, None);
        lock.args(["cat-file", "blob", "--end-of-options"])
            .arg(format!("{}:flake.lock", spec.sha));
        let lock = self.run(lock, "").await.map_err(|_| {
            PrepareFailure::of_revision(format!("{short} has no flake.lock at its root."))
        })?;
        let input = spindrift::locked_input(&lock).map_err(PrepareFailure::of_revision)?;
        let flakeref = spindrift::flakeref(&dir, &spec.sha);
        let release = self
            .nix_eval(
                &dir,
                &spindrift::release_expr(&flakeref, &input.name),
                "Reading the spindrift release",
            )
            .await?;
        let release = release
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| PrepareFailure::transient("The spindrift release is not a string."))?;
        Ok(Inspected {
            release,
            spindrift_rev: input.rev,
        })
    }

    async fn build_now(
        &self,
        spec: &PrepareSpec,
        knobs: &[String],
    ) -> Result<Built, PrepareFailure> {
        let dir = self.clone_dir(&spec.consumer);
        let mut cmd = self.nix(&dir);
        cmd.arg("run")
            .arg(format!("{}#", spindrift::flakeref(&dir, &spec.sha)))
            .args(["--", "build"]);
        for knob in knobs {
            cmd.env_remove(knob);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| PrepareFailure::transient(format!("could not run nix: {e}")))?;
        let group = Group(child.id());
        let (tx, mut lines) = tokio::sync::mpsc::unbounded_channel();
        forward_lines(child.stdout.take().expect("piped"), tx.clone());
        forward_lines(child.stderr.take().expect("piped"), tx);
        let mut built = Built::default();
        let mut last = String::new();
        while let Some(line) = lines.recv().await {
            if spindrift::is_container_fallback(&line) {
                drop(group);
                // The group kill goes through a shell and can fail unseen;
                // without this, `wait` would block on a surviving `nix`.
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Err(PrepareFailure::transient(
                    "spindrift fell back to building the image inside a container, from the \
                     Clone's working tree instead of this revision: the Host has no Linux builder.",
                ));
            }
            if let Some(tag) = spindrift::image_tag(&line) {
                built.image_tag = Some(tag);
            }
            if !line.trim().is_empty() {
                last = line;
            }
        }
        let status = child
            .wait()
            .await
            .map_err(|e| PrepareFailure::transient(format!("could not run nix: {e}")))?;
        group.disarm();
        if !status.success() {
            let last: String = last.trim().chars().take(300).collect();
            return Err(PrepareFailure::transient(format!(
                "spindrift build failed: {}",
                if last.is_empty() { "no output" } else { &last }
            )));
        }
        Ok(built)
    }
}

/// Sends each line `from` prints to `to`, until it closes.
fn forward_lines(
    from: impl AsyncRead + Unpin + Send + 'static,
    to: tokio::sync::mpsc::UnboundedSender<String>,
) {
    tokio::spawn(async move {
        let mut lines = BufReader::new(from).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if to.send(line).is_err() {
                break;
            }
        }
    });
}

/// The first 12 hex of a commit.
/// The line of a failed `nix` run's stderr that says what went wrong: the
/// last `error:` line, else the last line, cut to 300 characters.
fn last_error(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let line = lines
        .iter()
        .rev()
        .find(|l| l.starts_with("error:"))
        .or(lines.last())
        .copied()
        .unwrap_or("no output");
    line.chars().take(300).collect()
}

/// Kills a child's whole process group when dropped, unless disarmed once
/// the child has exited: `nix` starts evaluators and builders of its own.
struct Group(Option<u32>);

impl Group {
    fn disarm(mut self) {
        self.0 = None;
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pgid) = self.0.take() {
            // The shell's own `kill`: a service's PATH may have no kill binary.
            // No `--`: dash rejects it, and the failure goes unseen.
            let _ = std::process::Command::new("/bin/sh")
                .args(["-c", &format!("kill -KILL -{pgid} 2>/dev/null")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

impl Host for LocalHost {
    fn name(&self) -> &'static str {
        LOCAL
    }

    fn measure_memory(&self) -> HostFuture<'_, Measurement> {
        self.memory.measure()
    }

    fn available_memory(&self) -> Option<u64> {
        self.memory.available()
    }

    fn clone_consumer(&self, spec: CloneSpec) -> HostFuture<'_, Result<Cloned, HostFailure>> {
        Box::pin(async move {
            let dir = self.clone_dir(&spec.consumer);
            remove_dir(&dir).map_err(|e| HostFailure(format!("could not clear the Clone: {e}")))?;
            let outcome = self.clone_and_check(&spec, &dir).await;
            if outcome.is_err()
                && let Err(err) = remove_dir(&dir)
            {
                tracing::error!(%err, consumer = %spec.consumer, "could not remove a failed Clone");
            }
            outcome
        })
    }

    fn fetch(&self, spec: FetchSpec) -> HostFuture<'_, Result<String, HostFailure>> {
        Box::pin(async move {
            let dir = self.clone_dir(&spec.consumer);
            let mut fetch = self.git(&dir, spec.token.as_ref());
            fetch.args([
                "fetch",
                "--quiet",
                "--no-recurse-submodules",
                "--prune",
                "origin",
            ]);
            self.run(fetch, "git fetch").await?;
            let mut tip = self.git(&dir, None);
            tip.args(["rev-parse", "--verify", "--end-of-options"])
                .arg(format!("refs/remotes/origin/{}^{{commit}}", spec.branch));
            self.run(tip, "Reading the default branch tip").await
        })
    }

    fn remove_clone<'a>(&'a self, consumer: &'a str) -> HostFuture<'a, io::Result<()>> {
        Box::pin(async move { remove_dir(&self.clone_dir(consumer)) })
    }

    fn inspect(&self, spec: PrepareSpec) -> HostFuture<'_, Result<Inspected, PrepareFailure>> {
        Box::pin(async move { self.inspect_now(&spec).await })
    }

    fn evaluate(
        &self,
        spec: PrepareSpec,
    ) -> HostFuture<'_, Result<serde_json::Value, PrepareFailure>> {
        Box::pin(async move { self.evaluate_now(&spec).await })
    }

    fn build(
        &self,
        spec: PrepareSpec,
        knobs: Vec<String>,
    ) -> HostFuture<'_, Result<Built, PrepareFailure>> {
        Box::pin(async move { self.build_now(&spec, &knobs).await })
    }

    fn check_linux_builder(&self) -> HostFuture<'_, Result<(), HostFailure>> {
        Box::pin(async move {
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let mut cmd = self.nix(&self.repos);
            cmd.args(["build", "--no-link", "--expr"])
                .arg(linux_builder_expr(&linux_system(), nonce));
            let child = cmd
                .spawn()
                .map_err(|e| HostFailure(format!("could not run nix: {e}")))?;
            let group = Group(child.id());
            let out =
                match tokio::time::timeout(BUILDER_CHECK_TIMEOUT, child.wait_with_output()).await {
                    Ok(Ok(out)) => out,
                    Ok(Err(e)) => return Err(HostFailure(format!("could not run nix: {e}"))),
                    Err(_) => {
                        return Err(HostFailure(
                            "Building a trivial Linux derivation timed out.".into(),
                        ));
                    }
                };
            group.disarm();
            if out.status.success() {
                Ok(())
            } else {
                Err(HostFailure(format!(
                    "Building a trivial Linux derivation failed: {}",
                    last_error(&String::from_utf8_lossy(&out.stderr))
                )))
            }
        })
    }

    fn launch(&self, spec: LaunchSpec) -> HostFuture<'_, Result<RunProcess, HostFailure>> {
        Box::pin(self.launch_now(spec))
    }

    fn probe_image(&self, spec: ImageSpec) -> HostFuture<'_, Result<(), HostFailure>> {
        Box::pin(async move { self.probe_image_now(&spec).await })
    }

    fn probe_runtime<'a>(&'a self, runtime: &'a str) -> HostFuture<'a, Result<(), HostFailure>> {
        Box::pin(self.probe_runtime_now(runtime))
    }

    fn observe(&self, run: RunProcess, offset: u64) -> HostFuture<'_, io::Result<Observed>> {
        Box::pin(async move { self.observe_now(&run, offset) })
    }

    fn signal(&self, run: RunProcess, signal: Signal) -> HostFuture<'_, Result<(), SignalFailure>> {
        Box::pin(self.signal_now(run, signal))
    }

    fn remove_box(&self, spec: BoxSpec) -> HostFuture<'_, Result<(), HostFailure>> {
        Box::pin(self.remove_box_now(spec))
    }

    fn remove_run_dir<'a>(&'a self, run: &'a str) -> HostFuture<'a, io::Result<()>> {
        Box::pin(async move { self.remove_run_dir_now(run) })
    }

    fn run_output<'a>(&'a self, run: &'a str) -> HostFuture<'a, RunOutput> {
        Box::pin(async move { self.run_output_now(run) })
    }

    fn dispatch_reason<'a>(
        &'a self,
        consumer: &'a str,
        record_id: &'a str,
    ) -> HostFuture<'a, Option<String>> {
        Box::pin(self.dispatch_reason_now(consumer, record_id))
    }

    fn traces<'a>(&'a self, consumer: &'a str, issues: Vec<u64>) -> HostFuture<'a, Vec<Traces>> {
        let dir = self.clone_dir(consumer).join(".spindrift");
        Box::pin(async move {
            tokio::task::spawn_blocking(move || traces::read(&dir, &issues))
                .await
                .unwrap_or_default()
        })
    }

    fn log_sources<'a>(
        &'a self,
        run: &'a str,
    ) -> HostFuture<'a, io::Result<Vec<(LogSource, u64)>>> {
        Box::pin(async move { self.log_sources_now(run) })
    }

    fn read_log<'a>(
        &'a self,
        run: &'a str,
        source: &'a LogSource,
        offset: u64,
        limit: usize,
    ) -> HostFuture<'a, io::Result<Vec<u8>>> {
        Box::pin(async move { self.read_log_now(run, source, offset, limit) })
    }

    fn link_pass_log<'a>(
        &'a self,
        run: &'a str,
        consumer: &'a str,
        file: &'a str,
    ) -> HostFuture<'a, io::Result<bool>> {
        Box::pin(async move { self.link_pass_log_now(run, consumer, file) })
    }
}

/// How long the Linux builder check may take before it counts as a miss.
const BUILDER_CHECK_TIMEOUT: Duration = Duration::from_secs(3 * 60);

/// The Linux system of this machine's architecture: `x86_64-linux` on an
/// x86_64 Linux or Mac, `aarch64-linux` on an Apple silicon Mac.
fn linux_system() -> String {
    format!("{}-linux", std::env::consts::ARCH)
}

/// A derivation for `system` that only writes its output, made new by
/// `nonce` so the store never already holds it.
fn linux_builder_expr(system: &str, nonce: u128) -> String {
    format!(
        "derivation {{ name = \"gale-linux-builder-check\"; system = \"{system}\"; \
         builder = \"/bin/sh\"; args = [ \"-c\" \"echo ok > $out\" ]; nonce = \"{nonce}\"; }}"
    )
}

fn remove_dir(dir: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// Writes the askpass script (mode `0700`) by atomic rename.
fn write_askpass(path: &Path) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(&tmp)?;
    file.write_all(ASKPASS.as_bytes())?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)
}
