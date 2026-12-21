//! Measuring **Capacity** (R-ADM-2, ADR 0003): the memory gale may hand to
//! Runs on a Host is the container runtime's total memory minus a 512 MiB
//! reserve, unless the Operator sets a figure (see [`crate::settings`]).
//!
//! A [`MemoryProbe`] measures the runtime's total memory. [`LocalProbe`] asks
//! the first runtime it finds: `podman machine inspect` (macOS) or
//! `podman info`, then `docker info`, then `nerdctl info`, then, for bwrap,
//! `/proc/meminfo` capped by the cgroup v2 `memory.max` above gale. The
//! parsers are public so captured output can pin them.
//!
//! The [`LocalHost`](crate::host::local::LocalHost) owns its probe (ADR 0008:
//! a Host knows its own Capacity); the [`Meter`] asks the Host through the
//! seam and keeps the latest measurement for the `status` snapshot and
//! re-measures every [`REMEASURE_EVERY`].

use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::host::Host;

pub const MIB: u64 = 1024 * 1024;
pub const GIB: u64 = 1024 * MIB;

/// Held back from the runtime's total memory for everything else.
pub const RESERVE: u64 = 512 * MIB;

/// How often gale measures again, so a resized podman machine shows up.
pub const REMEASURE_EVERY: Duration = Duration::from_secs(5 * 60);

/// How long one runtime command may take before gale moves on.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);

/// The container runtime a measurement came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Runtime {
    Podman,
    PodmanMachine,
    Docker,
    Nerdctl,
    Bwrap,
}

impl Runtime {
    /// How the app names it in a sentence.
    pub fn label(self) -> &'static str {
        match self {
            Runtime::Podman => "podman",
            Runtime::PodmanMachine => "podman machine",
            Runtime::Docker => "docker",
            Runtime::Nerdctl => "nerdctl",
            Runtime::Bwrap => "bwrap",
        }
    }
}

/// What a probe found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measurement {
    /// A runtime and its total memory.
    Runtime { runtime: Runtime, total_bytes: u64 },
    /// No container runtime answered: a Host condition (R-WEB-9).
    NoRuntime,
}

impl Measurement {
    /// The measured Capacity: the total minus [`RESERVE`].
    pub fn capacity_bytes(&self) -> Option<u64> {
        match self {
            Measurement::Runtime { total_bytes, .. } => Some(total_bytes.saturating_sub(RESERVE)),
            Measurement::NoRuntime => None,
        }
    }

    pub fn runtime(&self) -> Option<Runtime> {
        match self {
            Measurement::Runtime { runtime, .. } => Some(*runtime),
            Measurement::NoRuntime => None,
        }
    }
}

pub type ProbeFuture<'a> = Pin<Box<dyn Future<Output = Measurement> + Send + 'a>>;

/// Measures a Host's runtime memory. Tests substitute their own.
pub trait MemoryProbe: Send + Sync + 'static {
    fn measure(&self) -> ProbeFuture<'_>;

    /// The memory available right now, for admission's brake (R-ADM-2);
    /// `None` when the probe cannot see it, which never brakes.
    fn available(&self) -> Option<u64> {
        None
    }
}

/// A probe that always reports the same thing.
#[derive(Debug, Clone, Copy)]
pub struct FixedProbe(pub Measurement);

impl MemoryProbe for FixedProbe {
    fn measure(&self) -> ProbeFuture<'_> {
        let m = self.0;
        Box::pin(async move { m })
    }
}

/// gale's own `PATH` followed by the usual Nix, Homebrew and system
/// locations: a user service starts with a minimal `PATH`, and the tools
/// gale runs (runtimes, a Secret's Command such as `gh auth token`) live in
/// those places.
pub fn service_path() -> OsString {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let user = std::env::var("USER").ok();
    let mut usual: Vec<PathBuf> = vec!["/run/wrappers/bin".into()];
    if let Some(home) = &home {
        usual.push(home.join(".nix-profile/bin"));
    }
    if let Some(user) = &user {
        usual.push(format!("/etc/profiles/per-user/{user}/bin").into());
    }
    usual.extend(
        [
            "/run/current-system/sw/bin",
            "/nix/var/nix/profiles/default/bin",
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/usr/bin",
            "/bin",
        ]
        .map(PathBuf::from),
    );
    for dir in usual {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

/// The probe for the `local` Host.
#[derive(Debug, Clone, Default)]
pub struct LocalProbe {
    /// The `PATH` to find runtimes on; `None` uses gale's own.
    path: Option<OsString>,
}

impl LocalProbe {
    /// A probe that looks for runtimes only on `path`.
    pub fn with_path(path: OsString) -> LocalProbe {
        LocalProbe { path: Some(path) }
    }

    /// Where to look for runtimes: the given `PATH`, or gale's own followed
    /// by the usual Nix, Homebrew and system locations, since a user service
    /// starts with a minimal `PATH`.
    fn search_path(&self) -> OsString {
        if let Some(path) = &self.path {
            return path.clone();
        }
        service_path()
    }

    fn find(&self, name: &str) -> Option<PathBuf> {
        std::env::split_paths(&self.search_path())
            .map(|dir| dir.join(name))
            .find(|p| is_executable(p))
    }

    async fn run(&self, name: &str, args: &[&str]) -> Option<String> {
        let bin = self.find(name)?;
        let mut cmd = tokio::process::Command::new(&bin);
        cmd.args(args)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        cmd.env("PATH", self.search_path());
        let out = match tokio::time::timeout(COMMAND_TIMEOUT, cmd.output()).await {
            Ok(Ok(out)) => out,
            Ok(Err(err)) => {
                tracing::debug!(%err, runtime = name, "could not run the runtime");
                return None;
            }
            Err(_) => {
                tracing::warn!(runtime = name, "the runtime did not answer in time");
                return None;
            }
        };
        if !out.status.success() {
            tracing::debug!(runtime = name, status = %out.status, "the runtime failed");
            return None;
        }
        String::from_utf8(out.stdout).ok()
    }

    async fn measure_local(&self) -> Measurement {
        let found = |runtime, total: Option<u64>| {
            total.map(|total_bytes| Measurement::Runtime {
                runtime,
                total_bytes,
            })
        };
        if cfg!(target_os = "macos")
            && let Some(m) = found(
                Runtime::PodmanMachine,
                self.run("podman", &["machine", "inspect"])
                    .await
                    .and_then(|o| parse_podman_machine_inspect(&o)),
            )
        {
            return m;
        }
        if !cfg!(target_os = "macos")
            && let Some(m) = found(
                Runtime::Podman,
                self.run("podman", &["info", "--format", "json"])
                    .await
                    .and_then(|o| parse_podman_info(&o)),
            )
        {
            return m;
        }
        if let Some(m) = found(
            Runtime::Docker,
            self.run("docker", &["info", "--format", "{{json .}}"])
                .await
                .and_then(|o| parse_docker_info(&o)),
        ) {
            return m;
        }
        if let Some(m) = found(
            Runtime::Nerdctl,
            self.run("nerdctl", &["info", "--format", "{{json .}}"])
                .await
                .and_then(|o| parse_docker_info(&o)),
        ) {
            return m;
        }
        if cfg!(target_os = "linux") && self.find("bwrap").is_some() {
            let meminfo = std::fs::read_to_string("/proc/meminfo")
                .ok()
                .and_then(|m| parse_meminfo(&m));
            let ceiling = std::fs::read_to_string("/proc/self/cgroup")
                .ok()
                .and_then(|own| cgroup_ceiling(Path::new("/sys/fs/cgroup"), &own));
            if let Some(m) = found(Runtime::Bwrap, bwrap_total(meminfo, ceiling)) {
                return m;
            }
        }
        Measurement::NoRuntime
    }
}

impl MemoryProbe for LocalProbe {
    fn measure(&self) -> ProbeFuture<'_> {
        Box::pin(self.measure_local())
    }

    /// `MemAvailable` from `/proc/meminfo`, where there is one (Linux).
    fn available(&self) -> Option<u64> {
        parse_mem_available(&std::fs::read_to_string("/proc/meminfo").ok()?)
    }
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// `podman info --format json`: `host.memTotal`, in bytes.
pub fn parse_podman_info(out: &str) -> Option<u64> {
    let v: Value = serde_json::from_str(out).ok()?;
    v["host"]["memTotal"].as_u64().filter(|&n| n > 0)
}

/// `podman machine inspect`: a JSON array of machines whose
/// `Resources.Memory` is in MiB. The running machine wins, else the first.
pub fn parse_podman_machine_inspect(out: &str) -> Option<u64> {
    let v: Value = serde_json::from_str(out).ok()?;
    let machines = v.as_array()?;
    let machine = machines
        .iter()
        .find(|m| m["State"].as_str() == Some("running"))
        .or_else(|| machines.first())?;
    machine["Resources"]["Memory"]
        .as_u64()
        .filter(|&n| n > 0)
        .map(|mib| mib * MIB)
}

/// `docker info` or `nerdctl info` as JSON: `MemTotal`, in bytes.
pub fn parse_docker_info(out: &str) -> Option<u64> {
    let v: Value = serde_json::from_str(out.trim()).ok()?;
    v["MemTotal"].as_u64().filter(|&n| n > 0)
}

/// `/proc/meminfo`: `MemTotal`, which the kernel gives in kB (KiB).
pub fn parse_meminfo(text: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let rest = line.strip_prefix("MemTotal:")?;
        let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
        Some(kb * 1024)
    })
}

/// `/proc/meminfo`: `MemAvailable`, in bytes.
pub fn parse_mem_available(text: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let rest = line.strip_prefix("MemAvailable:")?;
        let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
        Some(kb * 1024)
    })
}

/// The lowest cgroup v2 `memory.max` from gale's own cgroup up to the root.
/// `own` is `/proc/self/cgroup`; `root` is where cgroup2 is mounted.
pub fn cgroup_ceiling(root: &Path, own: &str) -> Option<u64> {
    let path = own.lines().find_map(|l| l.strip_prefix("0::"))?.trim();
    let mut dir = root.to_path_buf();
    let mut lowest: Option<u64> = None;
    let mut consider = |dir: &Path| {
        if let Ok(max) = std::fs::read_to_string(dir.join("memory.max"))
            && let Ok(n) = max.trim().parse::<u64>()
        {
            lowest = Some(lowest.map_or(n, |l| l.min(n)));
        }
    };
    consider(&dir);
    for part in path.split('/').filter(|p| !p.is_empty()) {
        dir.push(part);
        consider(&dir);
    }
    lowest
}

/// bwrap has no daemon or VM: the Host's memory, capped by gale's cgroup.
pub fn bwrap_total(meminfo: Option<u64>, cgroup_ceiling: Option<u64>) -> Option<u64> {
    let total = meminfo?;
    Some(cgroup_ceiling.map_or(total, |c| c.min(total)))
}

/// Holds the `local` Host's latest Capacity measurement, which only the
/// Host takes (ADR 0008). Cheap to clone.
#[derive(Clone)]
pub struct Meter {
    host: Arc<dyn Host>,
    latest: Arc<RwLock<Measurement>>,
}

impl Meter {
    /// Asks `host` to measure once and keeps the result.
    pub async fn start(host: Arc<dyn Host>) -> Meter {
        let first = host.measure_memory().await;
        tracing::info!(?first, host = host.name(), "measured the Host's memory");
        Meter {
            host,
            latest: Arc::new(RwLock::new(first)),
        }
    }

    /// The latest measurement.
    pub fn latest(&self) -> Measurement {
        *self.latest.read().unwrap_or_else(|e| e.into_inner())
    }

    /// The memory available on the Host right now, if it can tell.
    pub fn available(&self) -> Option<u64> {
        self.host.available_memory()
    }

    /// Asks the Host to measure again; returns whether anything changed.
    pub async fn remeasure(&self) -> bool {
        let now = self.host.measure_memory().await;
        let mut latest = self.latest.write().unwrap_or_else(|e| e.into_inner());
        let changed = *latest != now;
        if changed {
            tracing::info!(?now, "the Host's memory changed");
        }
        *latest = now;
        changed
    }
}
