//! Probing a Prepared revision's Box image and the runtime on the `local`
//! Host (R-SUP-5, R-SUP-6, ADR 0004).

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use super::LocalHost;
use crate::host::{HostFailure, ImageSpec};
use crate::spindrift;

/// How long one runtime call of a probe may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(60);

impl LocalHost {
    pub(super) async fn probe_image_now(&self, spec: &ImageSpec) -> Result<(), HostFailure> {
        if spec.runtime == "bwrap" {
            if spec.nix_in_box {
                let Some(generation) = &spec.generation else {
                    return Ok(());
                };
                let db = spindrift::snapshot_db(&self.clone_dir(&spec.consumer), generation);
                return if db.is_file() {
                    Ok(())
                } else {
                    Err(HostFailure(format!(
                        "the nix-in-box snapshot of generation {generation} is gone"
                    )))
                };
            }
            return match spec
                .closure_paths
                .iter()
                .find(|p| std::fs::symlink_metadata(Path::new(p)).is_err())
            {
                None => Ok(()),
                Some(p) => Err(HostFailure(format!("the store path {p} is gone"))),
            };
        }
        let (Some(cli), Some(tag)) = (spindrift::runtime_cli(&spec.runtime), &spec.image_tag)
        else {
            return Ok(());
        };
        match self.runtime(cli, &["image", "inspect", tag]).await {
            Ok(()) => Ok(()),
            Err(_) => Err(HostFailure(format!("the Box image {tag} is gone"))),
        }
    }

    pub(super) async fn probe_runtime_now(&self, runtime: &str) -> Result<(), HostFailure> {
        let Some(cli) = spindrift::runtime_cli(runtime) else {
            return Ok(());
        };
        self.runtime(cli, &["info"]).await
    }

    /// Runs `<cli> <args>`, failing with its last stderr line.
    async fn runtime(&self, cli: &str, args: &[&str]) -> Result<(), HostFailure> {
        let mut cmd = Command::new(cli);
        cmd.args(args)
            .env("PATH", &self.path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let out = match tokio::time::timeout(PROBE_TIMEOUT, cmd.output()).await {
            Ok(Ok(out)) => out,
            Ok(Err(e)) => return Err(HostFailure(format!("could not run {cli}: {e}"))),
            Err(_) => return Err(HostFailure(format!("`{cli} {}` timed out", args[0]))),
        };
        if out.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        let last: String = stderr
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("no output")
            .chars()
            .take(300)
            .collect();
        Err(HostFailure(format!("`{cli} {}` failed: {last}", args[0])))
    }
}
