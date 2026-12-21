//! Measuring Capacity (R-ADM-2, ADR 0003): each runtime's total memory,
//! read from captured output, and the live probe on this machine.

use std::path::Path;

use gale::capacity::{self, GIB, LocalProbe, MIB, Measurement, MemoryProbe, RESERVE, Runtime};

fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/capacity")
        .join(name);
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn podman_info_reports_the_hosts_total_memory() {
    assert_eq!(
        capacity::parse_podman_info(&fixture("podman-info.json")),
        Some(134_952_677_376)
    );
}

#[test]
fn podman_machine_inspect_reports_the_running_machines_memory_in_mib() {
    assert_eq!(
        capacity::parse_podman_machine_inspect(&fixture("podman-machine-inspect.json")),
        Some(16 * GIB)
    );
}

#[test]
fn podman_machine_inspect_prefers_the_running_machine() {
    let out = r#"[
        {"Name": "old", "State": "stopped", "Resources": {"Memory": 2048}},
        {"Name": "big", "State": "running", "Resources": {"Memory": 8192}}
    ]"#;
    assert_eq!(capacity::parse_podman_machine_inspect(out), Some(8 * GIB));
}

#[test]
fn podman_machine_inspect_with_no_machine_measures_nothing() {
    assert_eq!(capacity::parse_podman_machine_inspect("[]"), None);
}

#[test]
fn docker_info_reports_mem_total() {
    assert_eq!(
        capacity::parse_docker_info(&fixture("docker-info.json")),
        Some(134_952_677_376)
    );
}

#[test]
fn nerdctl_info_reports_mem_total_like_docker() {
    assert_eq!(
        capacity::parse_docker_info(&fixture("nerdctl-info.json")),
        Some(33_328_783_360)
    );
}

#[test]
fn garbage_measures_nothing() {
    assert_eq!(capacity::parse_podman_info("not json"), None);
    assert_eq!(capacity::parse_docker_info("{}"), None);
}

#[test]
fn meminfo_reports_mem_total_in_bytes() {
    assert_eq!(
        capacity::parse_meminfo(&fixture("meminfo")),
        Some(131_789_724 * 1024)
    );
}

#[test]
fn meminfo_reports_mem_available_for_the_brake() {
    assert_eq!(
        capacity::parse_mem_available(&fixture("meminfo")),
        Some(98_417_160 * 1024)
    );
}

/// A cgroup v2 tree under `root` with `memory.max` files.
fn cgroup_tree(root: &Path, limits: &[(&str, &str)]) {
    for (dir, max) in limits {
        let d = root.join(dir.trim_start_matches('/'));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("memory.max"), format!("{max}\n")).unwrap();
    }
}

#[test]
fn the_cgroup_ceiling_is_the_lowest_memory_max_above_gale() {
    let root = tempfile::tempdir().unwrap();
    cgroup_tree(
        root.path(),
        &[
            ("user.slice", "max"),
            ("user.slice/user-1000.slice", "17179869184"),
            (
                "user.slice/user-1000.slice/user@1000.service",
                "34359738368",
            ),
            (
                "user.slice/user-1000.slice/user@1000.service/app.slice",
                "max",
            ),
        ],
    );
    let own = "0::/user.slice/user-1000.slice/user@1000.service/app.slice\n";

    assert_eq!(capacity::cgroup_ceiling(root.path(), own), Some(16 * GIB));
}

#[test]
fn no_memory_max_means_no_cgroup_ceiling() {
    let root = tempfile::tempdir().unwrap();
    cgroup_tree(root.path(), &[("user.slice", "max")]);

    assert_eq!(
        capacity::cgroup_ceiling(root.path(), "0::/user.slice\n"),
        None
    );
    assert_eq!(capacity::cgroup_ceiling(root.path(), "garbage"), None);
}

#[test]
fn bwrap_total_is_meminfo_capped_by_the_cgroup() {
    assert_eq!(
        capacity::bwrap_total(Some(64 * GIB), Some(16 * GIB)),
        Some(16 * GIB)
    );
    assert_eq!(capacity::bwrap_total(Some(64 * GIB), None), Some(64 * GIB));
    assert_eq!(capacity::bwrap_total(None, Some(16 * GIB)), None);
}

#[test]
fn capacity_is_the_runtimes_total_minus_a_512_mib_reserve() {
    assert_eq!(RESERVE, 512 * MIB);
    let m = Measurement::Runtime {
        runtime: Runtime::Podman,
        total_bytes: 32 * GIB,
    };
    assert_eq!(m.capacity_bytes(), Some(32 * GIB - 512 * MIB));
    assert_eq!(Measurement::NoRuntime.capacity_bytes(), None);
}

/// The live probe finds podman where podman is installed (the v1 acceptance
/// host). Elsewhere, such as the Nix build sandbox, it says so and passes.
#[tokio::test]
async fn the_local_probe_measures_podman_on_this_host() {
    let Ok(out) = std::process::Command::new("podman")
        .args(["info", "--format", "json"])
        .output()
    else {
        eprintln!("podman is not installed here; skipping");
        return;
    };
    if !out.status.success() {
        eprintln!("podman info failed here; skipping");
        return;
    }
    let expected = capacity::parse_podman_info(&String::from_utf8_lossy(&out.stdout)).unwrap();

    let m = LocalProbe::default().measure().await;

    let runtime = if cfg!(target_os = "macos") {
        Runtime::PodmanMachine
    } else {
        Runtime::Podman
    };
    match m {
        Measurement::Runtime {
            runtime: r,
            total_bytes,
        } => {
            assert_eq!(r, runtime);
            if r == Runtime::Podman {
                assert_eq!(total_bytes, expected);
            }
        }
        Measurement::NoRuntime => panic!("podman is installed but the probe found no runtime"),
    }
}

#[tokio::test]
async fn a_host_with_nothing_on_path_has_no_container_runtime() {
    let empty = tempfile::tempdir().unwrap();
    let probe = LocalProbe::with_path(empty.path().into());

    assert_eq!(probe.measure().await, Measurement::NoRuntime);
}
