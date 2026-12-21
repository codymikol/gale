//! What gale knows about spindrift (ADR 0011, R-SPN-1, R-SPN-2): the one
//! supported range of releases, and the unversioned details Prepare reads.
//! There is exactly one code path per detail, with no branch on version;
//! `tests/spindrift.rs` pins each one.
//!
//! - the spindrift input in a Consumer's `flake.lock`, found by
//!   `locked.owner`/`locked.repo` since its name varies;
//! - the release in `.release-please-manifest.json` at its locked rev;
//! - the run input document (`launcher-run-input.json`, reached through the
//!   `spindrift` package's wrapper script), which carries the resolved
//!   settings (memory limit, label names) and artifacts (Driver, runtime,
//!   image tag, bwrap closure paths);
//! - the `==> image '<tag>' …` lines `spindrift build` prints on OCI;
//! - the `==> no host Linux builder; building the image inside a … container`
//!   line, which means the image would come from the working tree;
//! - the Box container name and the container CLI each runtime drives, for
//!   removing a Lost Run's Box (R-REC-3).

use std::fmt;
use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use crate::poll::QueueKind;

/// A spindrift release, `vMAJOR.MINOR.PATCH`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Release(pub u64, pub u64, pub u64);

/// The oldest release gale supports. Raised by the gale release that adapts
/// to a breaking spindrift change.
pub const FLOOR: Release = Release(0, 39, 1);

/// The newest release gale was tested with. Newer ones Prepare, with an
/// "untested spindrift" warning.
pub const TESTED: Release = Release(0, 39, 1);

/// Where a release sits against gale's supported range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    BelowFloor,
    Supported,
    Untested,
}

impl Release {
    /// `0.39.1` or `v0.39.1`; anything after the patch number (a
    /// pre-release suffix) is ignored.
    pub fn parse(text: &str) -> Option<Release> {
        let text = text.trim();
        let text = text.strip_prefix('v').unwrap_or(text);
        let mut parts = text.splitn(3, '.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?;
        let digits: String = patch.chars().take_while(char::is_ascii_digit).collect();
        Some(Release(major, minor, digits.parse().ok()?))
    }

    pub fn support(self) -> Support {
        if self < FLOOR {
            Support::BelowFloor
        } else if self > TESTED {
            Support::Untested
        } else {
            Support::Supported
        }
    }
}

impl fmt::Display for Release {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v{}.{}.{}", self.0, self.1, self.2)
    }
}

/// The flakeref every child gale starts uses (R-PRE-2): the Clone pinned at
/// `rev`, with `allRefs=1` since a fetch-only Clone may hold the rev only on
/// a remote-tracking ref. `nix run` takes it with a trailing `#`.
pub fn flakeref(clone: &Path, rev: &str) -> String {
    format!("git+file://{}?rev={rev}&allRefs=1", clone.display())
}

/// The spindrift input of a Consumer's `flake.lock`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockedInput {
    /// The root input's name: `spindrift`, or e.g. `core`.
    pub name: String,
    /// The locked spindrift commit.
    pub rev: String,
}

/// Finds the root input locked to GitHub's `jordansmall/spindrift`. The
/// error is a sentence for the Operator.
pub fn locked_input(flake_lock: &str) -> Result<LockedInput, String> {
    let lock: Value = serde_json::from_str(flake_lock)
        .map_err(|_| "Its flake.lock is not valid JSON.".to_owned())?;
    let nodes = &lock["nodes"];
    let root = lock["root"].as_str().unwrap_or("root");
    let inputs = nodes[root]["inputs"].as_object();
    for (name, node) in inputs.into_iter().flatten() {
        // A follows-path (an array) is not a direct lock.
        let Some(key) = node.as_str() else { continue };
        let locked = &nodes[key]["locked"];
        let is = |field: &str, want: &str| {
            locked[field]
                .as_str()
                .is_some_and(|v| v.eq_ignore_ascii_case(want))
        };
        if is("owner", "jordansmall")
            && is("repo", "spindrift")
            && let Some(rev) = locked["rev"].as_str()
        {
            return Ok(LockedInput {
                name: name.clone(),
                rev: rev.to_owned(),
            });
        }
    }
    Err("Its flake.lock locks no spindrift input (github:jordansmall/spindrift).".into())
}

/// A string as a Nix string literal.
fn nix_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '$' => out.push_str("\\$"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The `nix eval --json --expr` that reads the release from the locked
/// spindrift input's `.release-please-manifest.json`: one eval-only read.
pub fn release_expr(flakeref: &str, input: &str) -> String {
    format!(
        "let i = (builtins.getFlake {}).inputs.${{{}}}; \
         src = (i.sourceInfo or i).outPath; \
         in (builtins.fromJSON (builtins.readFile \"${{src}}/.release-please-manifest.json\")).\".\"",
        nix_string(flakeref),
        nix_string(input),
    )
}

/// The `nix eval --json --expr` that reads the run input document's
/// `settings` and `artifacts` for `system`.
///
/// The document is a `writeText` whose store path the CLI wrapper script
/// passes as `--input`. `packages.<system>.spindrift` is a `symlinkJoin`
/// whose first path is that wrapper. The expression reads the wrapper's
/// `.drv` (which names the document's path and derivation), then reads the
/// document with only its own derivation in its context, so the eval
/// realises nothing but that one text file. Checked against a `v0.39.1`
/// Consumer.
pub fn run_input_expr(flakeref: &str, system: &str) -> String {
    format!(
        r#"let
  f = builtins.getFlake {flake};
  pkg = f.packages.${{{system}}}.spindrift;
  bin = builtins.head pkg.paths;
  binDrv = builtins.head (builtins.attrNames (builtins.getContext bin));
  drvText = builtins.readFile (builtins.appendContext binDrv {{ ${{binDrv}} = {{ path = true; }}; }});
  pick = re: builtins.head (builtins.head (builtins.filter builtins.isList (builtins.split re drvText)));
  out = pick "(/nix/store/[a-z0-9]{{32}}-launcher-run-input\\.json)[^.]";
  drv = pick "(/nix/store/[a-z0-9]{{32}}-launcher-run-input\\.json\\.drv)";
  path = builtins.appendContext out {{ ${{drv}} = {{ outputs = [ "out" ]; }}; }};
  doc = builtins.fromJSON (builtins.unsafeDiscardStringContext (builtins.readFile path));
in
{{ inherit (doc) settings artifacts; }}"#,
        flake = nix_string(flakeref),
        system = nix_string(system),
    )
}

/// The Nix system gale runs on, such as `x86_64-linux`.
pub fn system() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    format!("{}-{os}", std::env::consts::ARCH)
}

/// The Box image tag from `spindrift build`'s output on OCI: the last
/// `==> image '<tag>' …` line. bwrap prints none.
pub fn image_tag(output: &str) -> Option<String> {
    output
        .lines()
        .filter_map(|line| {
            let rest = line.trim_end().strip_prefix("==> image '")?;
            let (tag, _) = rest.split_once('\'')?;
            (!tag.is_empty()).then(|| tag.to_owned())
        })
        .next_back()
}

/// Whether `line` is spindrift falling back to building the image inside a
/// container, from the Clone's working tree rather than the pinned rev.
pub fn is_container_fallback(line: &str) -> bool {
    line.trim_start()
        .starts_with("==> no host Linux builder; building the image inside a ")
}

/// Whether `line`, a `--no-build` Run's last stderr line, is spindrift
/// finding its Box image missing before it claimed anything (R-SUP-5).
/// spindrift has no exit code for it, so the text is the contract:
/// OCI's ``image absent; run `spindrift build` `` and bwrap's
/// `nix store snapshot not found at <path>; run "launcher build" first`
/// (or `... at <path> is a directory, not a file; ...`).
pub fn is_missing_image(line: &str) -> bool {
    let line = line.trim();
    line.contains("image absent; run `spindrift build`")
        || (line.contains("nix store snapshot ")
            && line.ends_with("; run \"launcher build\" first"))
}

/// Whether `line`, the last stderr line of a Run that exited before its
/// Box, is `nix run` failing on the Consumer's flake itself: the flake is
/// broken, or it provides no spindrift to run (R-RUN-4). These are nix's
/// own evaluation errors; a fetch that failed, or spindrift refusing its
/// config, is not one (it is a decline, and only three in a row count).
pub fn is_broken_flake(line: &str) -> bool {
    let l = line.trim().to_ascii_lowercase();
    [
        "does not provide attribute",
        "does not contain a 'flake.nix'",
        "is not a flake",
        "syntax error",
        "undefined variable",
        "infinite recursion",
        "evaluation aborted",
        "cannot coerce",
        "while evaluating",
    ]
    .iter()
    .any(|p| l.contains(p))
        || (l.contains("attribute '") && l.contains("missing"))
}

/// The nix-in-box snapshot spindrift's bwrap runner checks before a
/// `--no-build` Run (R-SUP-6): `<Clone>/.spindrift/nix-var-snapshot/
/// <generation>/db.sqlite`.
pub fn snapshot_db(clone: &Path, generation: &str) -> std::path::PathBuf {
    clone
        .join(".spindrift")
        .join("nix-var-snapshot")
        .join(generation)
        .join("db.sqlite")
}

/// The CLI that answers for an OCI runtime, for probing it; `None` for
/// bwrap and runtimes gale does not know.
pub fn runtime_cli(runtime: &str) -> Option<&'static str> {
    match runtime {
        "podman" => Some("podman"),
        "docker" | "rancher" => Some("docker"),
        "nerdctl" => Some("nerdctl"),
        _ => None,
    }
}

/// A docker-style size (`5g`, `512m`, `1073741824`) in bytes. Empty means
/// unset.
pub fn memory_limit(text: &str) -> Result<Option<u64>, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    let bad = || format!("Its memory limit {text:?} is not a size gale understands.");
    let lower = t.to_ascii_lowercase();
    let lower = lower
        .strip_suffix('b')
        .filter(|s| !s.is_empty())
        .unwrap_or(&lower);
    let (digits, unit) = match lower
        .char_indices()
        .find(|(_, c)| !c.is_ascii_digit() && *c != '.')
    {
        Some((i, _)) => lower.split_at(i),
        None => (lower, ""),
    };
    let factor: u64 = match unit {
        "" => 1,
        "k" => 1 << 10,
        "m" => 1 << 20,
        "g" => 1 << 30,
        "t" => 1 << 40,
        _ => return Err(bad()),
    };
    let n: f64 = digits.parse().map_err(|_| bad())?;
    if !n.is_finite() || n <= 0.0 {
        return Err(bad());
    }
    Ok(Some((n * factor as f64) as u64))
}

/// A research verdict and the label it settles on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Verdict {
    pub verdict: String,
    pub label: String,
}

/// The label names a Consumer's spindrift uses (R-CON-8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Labels {
    pub dispatch: String,
    pub in_progress: String,
    pub complete: String,
    pub failed: String,
    /// `issues.research.verdicts`, in order.
    pub verdicts: Vec<Verdict>,
    /// The research queue's label. Not a setting: spindrift fixes it.
    #[serde(default = "research_label")]
    pub research: String,
    /// The recover trigger label the Operator applies to adopt an issue's
    /// open PR. Not a setting; `agent-recover` before v0.38.2, below gale's
    /// floor.
    #[serde(default = "recover_trigger_label")]
    pub recover_trigger: String,
    /// The route labels (`ISSUE_ROUTE`'s `label=` selectors): a dispatch
    /// issue is on this Consumer's route only when it carries every one,
    /// besides [`Labels::dispatch`]. gale must keep off-route issues out of
    /// its picks: it launches with `--yes`, which would dispatch them anyway.
    #[serde(default)]
    pub route: Vec<String>,
    /// `BRANCH_PREFIX`: an issue's PR is from `<prefix><N>`
    /// (`forge.AgentBranchName`). Its changed files join the issue's
    /// touch-set (R-RUN-2).
    #[serde(default = "branch_prefix")]
    pub branch_prefix: String,
}

impl Labels {
    /// The labels that put an issue in its Queue under `kind`: what a
    /// Startup failure's swap takes off (ADR 0002). A recover is asked for
    /// by the trigger label or by `agent-failed`.
    pub fn queue_labels(&self, kind: QueueKind) -> Vec<String> {
        match kind {
            QueueKind::Dispatch => vec![self.dispatch.clone()],
            QueueKind::Research => vec![self.research.clone()],
            QueueKind::Recover => vec![self.recover_trigger.clone(), self.failed.clone()],
        }
    }

    /// The eligible label Retry puts an issue of `kind` back on (R-RUN-6):
    /// research goes back to research, anything else to dispatch.
    pub fn eligible_label(&self, kind: QueueKind) -> &str {
        match kind {
            QueueKind::Research => &self.research,
            QueueKind::Dispatch | QueueKind::Recover => &self.dispatch,
        }
    }

    /// The branch spindrift pushes issue `issue`'s work to.
    pub fn branch(&self, issue: u64) -> String {
        format!("{}{issue}", self.branch_prefix)
    }
}

/// spindrift's default `BRANCH_PREFIX`.
fn branch_prefix() -> String {
    "agent/issue-".into()
}

impl Labels {
    /// Whether an issue carrying `labels` is on the route.
    pub fn on_route<S: AsRef<str>>(&self, labels: &[S]) -> bool {
        self.route
            .iter()
            .all(|r| labels.iter().any(|l| l.as_ref() == r))
    }
}

/// `ISSUE_ROUTE`'s label selectors (ADR 0075 in spindrift, `lib/issue-route.nix`
/// and `tracker.RouteLabels`): comma-joined `kind=value` pairs. On GitHub
/// only `label` is a kind, and spindrift itself refuses any other, so gale
/// refuses it too. The error is a sentence.
pub fn route_labels(route: &str) -> Result<Vec<String>, String> {
    if route.trim().is_empty() {
        return Ok(Vec::new());
    }
    route
        .split(',')
        .map(|pair| {
            let (kind, value) = pair
                .split_once('=')
                .map(|(k, v)| (k.trim(), v.trim()))
                .filter(|(k, v)| !k.is_empty() && !v.is_empty())
                .ok_or_else(|| {
                    format!("Its issue route {route:?} has {:?}, which is not kind=value.", pair.trim())
                })?;
            if kind != "label" {
                return Err(format!(
                    "Its issue route selects by {kind:?}; on GitHub a route can only select by label."
                ));
            }
            Ok(value.to_owned())
        })
        .collect()
}

/// The arguments after `nix run <flakeref># --` that launch one Run
/// (R-SUP-1): one Box, no image build (Prepare built it), `--yes` since no
/// terminal confirms, and the memory limit per R-ADM-1 (5g when the flake
/// leaves it unset, G-1).
pub fn launch_args(kind: &str, issue: u64, memory_limit: Option<u64>) -> Vec<String> {
    let limit = memory_limit.map_or_else(|| "5g".to_owned(), size_flag);
    [
        kind,
        &issue.to_string(),
        "--max-jobs",
        "1",
        "--max-parallel",
        "1",
        "--no-build",
        "--yes",
        "--memory-limit",
        &limit,
    ]
    .map(str::to_owned)
    .to_vec()
}

/// `--gh-token-refresh-file <file>` for an App-backed Run (R-SUP-1,
/// R-SEC-6): spindrift's launcher re-reads the file before every Connector
/// request and git operation. A flag, never an env var: spindrift exits 6
/// on the exported knob.
pub fn refresh_file_args(file: &std::path::Path) -> [String; 2] {
    [
        "--gh-token-refresh-file".to_owned(),
        file.to_string_lossy().into_owned(),
    ]
}

/// A byte count as a docker-style size: `6g`, `1536m`, or plain bytes.
fn size_flag(bytes: u64) -> String {
    const MIB: u64 = 1 << 20;
    const GIB: u64 = 1 << 30;
    if bytes.is_multiple_of(GIB) {
        format!("{}g", bytes / GIB)
    } else if bytes.is_multiple_of(MIB) {
        format!("{}m", bytes / MIB)
    } else {
        bytes.to_string()
    }
}

/// The name of the Box container a launcher started in `cwd` (already
/// symlink-resolved) runs issue `issue` in:
/// `agent-<first 12 hex of sha256(cwd)>-issue-<N>` (spindrift `v0.36.0`+,
/// `cmd/launcher/internal/dispatch/terminate.go`; pinned in
/// `tests/adoption.rs`).
pub fn box_name(cwd: &Path, issue: u64) -> String {
    use sha2::{Digest, Sha256};
    let hash = hex::encode(Sha256::digest(cwd.as_os_str().as_encoded_bytes()));
    format!("agent-{}-issue-{issue}", &hash[..12])
}

/// The container CLI spindrift drives for a run input's `RUNTIME`
/// (`lib/mkHarness.nix`: `rancher` is Rancher Desktop's `nerdctl`); `None`
/// for bwrap, which has no container, or anything unknown.
pub fn container_cli(runtime: &str) -> Option<&'static str> {
    match runtime {
        "podman" => Some("podman"),
        "docker" => Some("docker"),
        "rancher" => Some("nerdctl"),
        _ => None,
    }
}

/// The Secrets a Driver's credential may be in, any of which the Run gets
/// (R-SEC-2). Unknown Drivers get none from gale.
pub fn driver_credentials(driver: &str) -> &'static [&'static str] {
    match driver {
        // `CLAUDE_CODE_OAUTH_TOKEN`: "set this or ANTHROPIC_API_KEY"
        // (`lib/env-schema.nix`).
        "claude" => &["CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY"],
        _ => &[],
    }
}

/// spindrift's forge token: the Forge credential when it is a Secret
/// (R-SEC-6).
pub const FORGE_SECRET: &str = "GH_TOKEN";

/// Every Secret name a Run of a Consumer with `driver` uses (R-SEC-2):
/// `GH_TOKEN`, then the Driver's credentials.
pub fn needed_secrets(driver: &str) -> impl Iterator<Item = &'static str> {
    std::iter::once(FORGE_SECRET).chain(driver_credentials(driver).iter().copied())
}

/// spindrift's research label (`forge/verdict.go`, `Dispatchable`).
pub const RESEARCH_LABEL: &str = "agent-research";

/// spindrift's recover trigger label (`dispatchkind/kinds_gen.go`,
/// `TriggerLabel`).
pub const RECOVER_TRIGGER_LABEL: &str = "agent-recover-trigger";

/// The one label gale writes, on a Startup failure (ADR 0002). It is
/// gale's, not spindrift's, so it is not a setting.
pub const STARTUP_FAILED_LABEL: &str = "agent-startup-failed";

fn research_label() -> String {
    RESEARCH_LABEL.into()
}

fn recover_trigger_label() -> String {
    RECOVER_TRIGGER_LABEL.into()
}

/// spindrift's built-in research verdicts, used when the setting is empty.
const DEFAULT_VERDICTS: [(&str, &str); 3] = [
    ("recommend", "agent-research-recommend"),
    ("reject", "agent-research-reject"),
    ("unclear", "agent-research-unclear"),
];

/// What Prepare reads from the run input document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunInput {
    /// The Box memory limit; `None` when the flake leaves it unset.
    pub memory_limit: Option<u64>,
    pub driver: String,
    /// `podman`, `docker`, `nerdctl`, `bwrap`…
    pub runtime: String,
    /// bwrap's in-Box Nix (`infra.nix.inBox`); always false on OCI.
    pub nix_in_box: bool,
    pub labels: Labels,
    /// `IMAGE_TAG`: the OCI tag, or on bwrap the agent-closure path.
    pub image_tag: Option<String>,
    /// On bwrap without in-Box Nix, the store paths a Box mounts, which
    /// gale checks before launching (ADR 0004). Empty otherwise.
    pub closure_paths: Vec<String>,
    /// Every knob name, kept out of children's environments (a knob set as
    /// an env var makes spindrift exit 6).
    pub knobs: Vec<String>,
}

/// The bwrap artifacts that are store paths a Box mounts.
const CLOSURE_ARTIFACTS: [&str; 5] = [
    "AGENT_FILES",
    "AGENT_ENV",
    "PASSWD_FILE",
    "GROUP_FILE",
    "SYSCALL_FILTER",
];

impl RunInput {
    /// Reads `{settings, artifacts}`. The error is a sentence.
    pub fn parse(doc: &Value) -> Result<RunInput, String> {
        let settings = doc["settings"]
            .as_object()
            .ok_or("Its run input document has no settings.")?;
        let artifacts = doc["artifacts"]
            .as_object()
            .ok_or("Its run input document has no artifacts.")?;
        let setting = |key: &str| settings.get(key).and_then(Value::as_str);
        let artifact = |key: &str| {
            artifacts
                .get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        };
        let label = |key: &str, default: &str| setting(key).unwrap_or(default).to_owned();
        let verdicts = match setting("RESEARCH_VERDICTS").map(str::trim) {
            None | Some("") => DEFAULT_VERDICTS
                .iter()
                .map(|(v, l)| Verdict {
                    verdict: (*v).into(),
                    label: (*l).into(),
                })
                .collect(),
            Some(json) => serde_json::from_str::<Vec<Verdict>>(json)
                .map_err(|_| "Its research verdicts are not a list gale understands.".to_owned())?,
        };
        let runtime = artifact("RUNTIME").unwrap_or_default().to_owned();
        let bwrap = runtime == "bwrap";
        let nix_in_box = bwrap && artifact("NIX_CONFIG_FILE").is_some();
        let closure_paths = if bwrap && !nix_in_box {
            CLOSURE_ARTIFACTS
                .iter()
                .filter_map(|k| artifact(k).map(str::to_owned))
                .collect()
        } else {
            Vec::new()
        };
        Ok(RunInput {
            memory_limit: memory_limit(setting("MEMORY_LIMIT").unwrap_or_default())?,
            driver: artifact("DRIVER").unwrap_or_default().to_owned(),
            runtime,
            nix_in_box,
            labels: Labels {
                dispatch: label("LABEL", "ready-for-agent"),
                in_progress: label("IN_PROGRESS_LABEL", "agent-in-progress"),
                complete: label("COMPLETE_LABEL", "agent-complete"),
                failed: label("FAILED_LABEL", "agent-failed"),
                verdicts,
                research: research_label(),
                recover_trigger: recover_trigger_label(),
                route: route_labels(setting("ISSUE_ROUTE").unwrap_or_default())?,
                branch_prefix: setting("BRANCH_PREFIX")
                    .filter(|p| !p.is_empty())
                    .map_or_else(branch_prefix, str::to_owned),
            },
            image_tag: artifact("IMAGE_TAG").map(str::to_owned),
            closure_paths,
            knobs: settings.keys().cloned().collect(),
        })
    }

    /// The bwrap generation: the agent-closure path's basename, as
    /// spindrift's `SafePathComponent(IMAGE_TAG)`. `None` on OCI.
    pub fn generation(&self) -> Option<String> {
        if self.runtime != "bwrap" {
            return None;
        }
        generation_of(self.image_tag.as_deref()?)
    }
}

/// `SafePathComponent`: the basename, unless it is unsafe as a path part.
pub fn generation_of(tag: &str) -> Option<String> {
    let base = Path::new(tag).file_name()?.to_str()?;
    (!base.is_empty() && base != "." && base != "..").then(|| base.to_owned())
}

/// spindrift's Dispatch priority tier, from its versioned
/// `agent-priority-{critical,high,low}` labels (since `v0.10.0`); an issue
/// with none is `normal`. Admission orders by it within a Kind (R-ADM-3).
/// Ordered most urgent first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Critical,
    High,
    #[default]
    Normal,
    Low,
}

impl Tier {
    /// The most urgent tier among `labels`.
    pub fn of(labels: &[String]) -> Tier {
        labels
            .iter()
            .filter_map(|l| match l.as_str() {
                "agent-priority-critical" => Some(Tier::Critical),
                "agent-priority-high" => Some(Tier::High),
                "agent-priority-low" => Some(Tier::Low),
                _ => None,
            })
            .min()
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tier_tests {
    use super::Tier;

    #[test]
    fn the_most_urgent_priority_label_wins_and_none_is_normal() {
        let l = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(Tier::of(&l(&[])), Tier::Normal);
        assert_eq!(Tier::of(&l(&["bug", "agent-priority-low"])), Tier::Low);
        assert_eq!(
            Tier::of(&l(&["agent-priority-low", "agent-priority-critical"])),
            Tier::Critical
        );
        assert!(Tier::Critical < Tier::High && Tier::High < Tier::Normal);
        assert!(Tier::Normal < Tier::Low);
    }
}

/// The failure reasons spindrift did not mean as final (R-REC-1): the work
/// may have survived, and `recover <N>` may land it. `*-check-error`
/// reasons are unexpected too, and `box-failed` is when an outbox bundle
/// exists.
pub const UNEXPECTED_FAILURES: &[&str] = &[
    "relay-failed",
    "fix-relay-failed",
    "landing-failed",
    "mergeable-unknown",
    "rebase-push-retries-exhausted",
];

/// spindrift's failed reason classes that are final (`dispatchrecord`
/// v0.39.1): the explicit failures.
const EXPLICIT_FAILURES: &[&str] = &[
    "mark-ready-failed",
    "gate-terminal",
    "ci-red",
    "fix-exhausted",
    "budget-exhausted",
    "fix-failed",
    "fix-no-op",
    "draft-pr-failed",
    "blocked",
    "no-outcome",
    "merge-unverified",
    "no-pr",
    "research-failed",
    "chore-failed",
    "ledger-finish-failed",
    "stopped",
    "unreviewed",
    "marker-rejected",
];

fn unexpected(token: &str, bundle: bool) -> bool {
    UNEXPECTED_FAILURES.contains(&token)
        || (token.ends_with("-check-error") && token.len() > "-check-error".len())
        || (token == "box-failed" && bundle)
}

/// Whether an issue spindrift labelled failed is one gale recovers on its
/// own (R-REC-1), from its newest failed Dispatch Record. The reason class
/// decides; with no class gale knows, the settle status the note leads with
/// (`relay-failed: …`) or names (`status=…`) does. An explicit failure is
/// final whatever its note says.
pub fn recoverable_failure(reason: &str, note: &str, bundle: bool) -> bool {
    if unexpected(reason, bundle) {
        return true;
    }
    if reason == "box-failed" || EXPLICIT_FAILURES.contains(&reason) {
        return false;
    }
    let lead = note.split([':', ' ', ';', ',']).next().unwrap_or_default();
    unexpected(lead, bundle)
        || note
            .split_whitespace()
            .filter_map(|w| w.strip_prefix("status="))
            .any(|s| unexpected(s, bundle))
}

#[cfg(test)]
mod broken_flake_tests {
    use super::is_broken_flake;

    #[test]
    fn nix_evaluation_errors_are_a_broken_flake() {
        assert!(is_broken_flake(
            "error: flake 'git+file:///x' does not provide attribute 'apps.x86_64-linux.default'"
        ));
        assert!(is_broken_flake(
            "       error: attribute 'spindrift' missing"
        ));
        assert!(is_broken_flake("error: syntax error, unexpected '}'"));
        assert!(is_broken_flake("error: undefined variable 'pkgs'"));
        assert!(is_broken_flake(
            "error: path '/x' does not contain a 'flake.nix', searching up"
        ));
    }

    #[test]
    fn fetch_and_config_errors_are_not() {
        assert!(!is_broken_flake(
            "error: unable to download 'https://cache.nixos.org/x.narinfo': Couldn't resolve host name"
        ));
        assert!(!is_broken_flake("config-invalid: MAX_PARALLEL is set"));
        assert!(!is_broken_flake(""));
    }
}

#[cfg(test)]
mod failure_tests {
    use super::recoverable_failure;

    #[test]
    fn unexpected_reasons_are_recovered_and_explicit_ones_are_final() {
        assert!(recoverable_failure("relay-failed", "", false));
        assert!(recoverable_failure("landing-failed", "x", false));
        assert!(recoverable_failure("merge-guard-check-error", "", false));
        assert!(!recoverable_failure("-check-error", "", false));
        assert!(!recoverable_failure("ci-red", "relay-failed: no", false));
        assert!(!recoverable_failure("fix-exhausted", "", true));
        assert!(!recoverable_failure("", "", false));
    }

    #[test]
    fn box_failed_is_unexpected_only_with_an_outbox_bundle() {
        assert!(recoverable_failure("box-failed", "", true));
        assert!(!recoverable_failure(
            "box-failed",
            "mergeable-unknown",
            false
        ));
    }

    #[test]
    fn with_no_known_reason_the_notes_settle_status_decides() {
        assert!(recoverable_failure(
            "",
            "fix-relay-failed: commits lost",
            false
        ));
        assert!(recoverable_failure("", "mergeable-unknown", false));
        assert!(recoverable_failure(
            "",
            "landing  status=rebase-push-retries-exhausted attempts=3",
            false
        ));
        assert!(recoverable_failure(
            "",
            "status=needs-update-check-error",
            false
        ));
        assert!(!recoverable_failure("", "the tests failed", false));
    }
}
