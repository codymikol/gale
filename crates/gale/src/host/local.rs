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

use tokio::process::Command;

use super::{CloneSpec, Cloned, Host, HostFailure, HostFuture, LOCAL};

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
    askpass: PathBuf,
    /// The `PATH` git runs with.
    path: OsString,
}

impl LocalHost {
    /// A Host keeping Clones under `repos`, writing its askpass helper to
    /// `askpass` (no secret goes in it), and running git with `path`.
    pub fn new(repos: PathBuf, askpass: PathBuf, path: OsString) -> io::Result<LocalHost> {
        std::fs::create_dir_all(&repos)?;
        write_askpass(&askpass)?;
        Ok(LocalHost {
            repos,
            askpass,
            path,
        })
    }

    fn clone_dir(&self, consumer: &str) -> PathBuf {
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
}

impl Host for LocalHost {
    fn name(&self) -> &'static str {
        LOCAL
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

    fn remove_clone<'a>(&'a self, consumer: &'a str) -> HostFuture<'a, io::Result<()>> {
        Box::pin(async move { remove_dir(&self.clone_dir(consumer)) })
    }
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
