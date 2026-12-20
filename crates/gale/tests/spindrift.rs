//! The unversioned spindrift details Prepare relies on (R-SPN-2, R-PRE-1,
//! R-PRE-5, R-PRE-6), pinned against output captured from, and documents
//! shaped like, spindrift `v0.39.1`.

use std::path::Path;

use gale::capacity::GIB;
use gale::spindrift::{self, FLOOR, LockedInput, Release, RunInput, Support, TESTED, Verdict};

fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/spindrift")
        .join(name);
    std::fs::read_to_string(path).unwrap()
}

fn run_input(name: &str) -> RunInput {
    RunInput::parse(&serde_json::from_str(&fixture(name)).unwrap()).unwrap()
}

#[test]
fn a_fresh_oci_build_names_its_image_tag() {
    assert_eq!(
        spindrift::image_tag(&fixture("build-oci-fresh.txt")).as_deref(),
        Some("spindrift:7l049c94qn1nnl8zkd9bgwi1w11dm4dd")
    );
}

#[test]
fn an_already_loaded_image_names_its_tag() {
    assert_eq!(
        spindrift::image_tag(&fixture("build-oci-loaded.txt")).as_deref(),
        Some("spindrift:7l049c94qn1nnl8zkd9bgwi1w11dm4dd")
    );
}

#[test]
fn an_image_realized_elsewhere_names_its_tag_and_warnings_do_not() {
    assert_eq!(
        spindrift::image_tag(&fixture("build-oci-elsewhere.txt")).as_deref(),
        Some("spindrift-opencode:0a1b2c3d4e5f60718293a4b5c6d7e8f9")
    );
}

#[test]
fn a_bwrap_build_prints_no_image_tag() {
    assert_eq!(spindrift::image_tag(&fixture("build-bwrap.txt")), None);
}

#[test]
fn the_in_container_build_fallback_line_is_recognised() {
    let out = fixture("build-oci-container-fallback.txt");
    let hits: Vec<&str> = out
        .lines()
        .filter(|l| spindrift::is_container_fallback(l))
        .collect();
    assert_eq!(hits.len(), 1, "{out}");
    assert!(hits[0].starts_with("==> no host Linux builder;"));
    assert!(!spindrift::is_container_fallback(
        "==> image 'spindrift:x' already loaded"
    ));
}

#[test]
fn the_spindrift_input_is_found_by_owner_and_repo_whatever_its_name() {
    assert_eq!(
        spindrift::locked_input(&fixture("flake.lock")),
        Ok(LockedInput {
            name: "core".into(),
            rev: "99acc6e390204b10a25f1dc84399e9b47623bced".into(),
        })
    );
}

#[test]
fn a_lock_without_spindrift_is_refused_with_a_reason() {
    let lock = r#"{"nodes":{"root":{"inputs":{}}},"root":"root","version":7}"#;
    let err = spindrift::locked_input(lock).unwrap_err();
    assert!(err.contains("spindrift"), "{err}");
    assert!(spindrift::locked_input("not json").is_err());
}

#[test]
fn releases_compare_against_the_floor_and_the_tested_release() {
    assert_eq!(FLOOR, Release::parse("0.39.1").unwrap());
    assert_eq!(
        Release::parse("0.39.0").unwrap().support(),
        Support::BelowFloor
    );
    assert_eq!(
        Release::parse("v0.39.1").unwrap().support(),
        Support::Supported
    );
    assert_eq!(TESTED.support(), Support::Supported);
    assert_eq!(
        Release::parse("0.40.0").unwrap().support(),
        Support::Untested
    );
    assert_eq!(
        Release::parse("1.0.0").unwrap().support(),
        Support::Untested
    );
    assert!(Release::parse("0.9.10").unwrap() < Release::parse("0.10.0").unwrap());
    assert_eq!(Release::parse("0.39.1").unwrap().to_string(), "v0.39.1");
    assert_eq!(Release::parse("main"), None);
}

#[test]
fn memory_limits_read_like_docker_sizes() {
    assert_eq!(spindrift::memory_limit("5g"), Ok(Some(5 * GIB)));
    assert_eq!(spindrift::memory_limit("512m"), Ok(Some(GIB / 2)));
    assert_eq!(spindrift::memory_limit("6G"), Ok(Some(6 * GIB)));
    assert_eq!(spindrift::memory_limit("1073741824"), Ok(Some(GIB)));
    assert_eq!(spindrift::memory_limit(""), Ok(None));
    assert!(spindrift::memory_limit("lots").is_err());
}

#[test]
fn an_oci_run_input_gives_the_footprint_driver_and_labels() {
    let input = run_input("run-input-oci.json");
    assert_eq!(input.memory_limit, Some(6 * GIB));
    assert_eq!(input.driver, "claude");
    assert_eq!(input.runtime, "podman");
    assert!(!input.nix_in_box, "nixInBox only means something on bwrap");
    assert_eq!(
        input.image_tag.as_deref(),
        Some("spindrift:7l049c94qn1nnl8zkd9bgwi1w11dm4dd")
    );
    assert_eq!(input.generation(), None);
    assert!(input.closure_paths.is_empty());
    assert_eq!(input.labels.dispatch, "agent-ready");
    assert_eq!(input.labels.in_progress, "agent-in-progress");
    assert_eq!(input.labels.complete, "agent-complete");
    assert_eq!(input.labels.failed, "agent-failed");
    assert_eq!(
        input.labels.verdicts,
        vec![
            Verdict {
                verdict: "go".into(),
                label: "research-go".into()
            },
            Verdict {
                verdict: "stop".into(),
                label: "research-stop".into()
            },
        ]
    );
    assert!(input.knobs.contains(&"MEMORY_LIMIT".to_owned()));
    assert!(input.knobs.contains(&"LABEL".to_owned()));
}

#[test]
fn a_bwrap_run_input_without_nix_in_box_records_its_closure_paths() {
    let input = run_input("run-input-bwrap.json");
    assert_eq!(input.memory_limit, None, "an empty limit is unset");
    assert_eq!(input.driver, "opencode");
    assert_eq!(input.runtime, "bwrap");
    assert!(!input.nix_in_box);
    assert_eq!(
        input.generation().as_deref(),
        Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-agent-closure")
    );
    assert_eq!(
        input.closure_paths,
        vec![
            "/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-agent-closure/files",
            "/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-agent-closure/env",
            "/nix/store/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb-passwd",
            "/nix/store/cccccccccccccccccccccccccccccccc-group",
            "/nix/store/dddddddddddddddddddddddddddddddd-seccomp.bpf",
        ]
    );
    let defaults: Vec<&str> = input
        .labels
        .verdicts
        .iter()
        .map(|v| v.label.as_str())
        .collect();
    assert_eq!(
        defaults,
        [
            "agent-research-recommend",
            "agent-research-reject",
            "agent-research-unclear"
        ]
    );
}

#[test]
fn a_bwrap_run_input_with_nix_in_box_records_no_closure_paths() {
    let mut doc: serde_json::Value =
        serde_json::from_str(&fixture("run-input-bwrap.json")).unwrap();
    doc["artifacts"]["NIX_CONFIG_FILE"] = "/nix/store/ffff-nix.conf".into();
    let input = RunInput::parse(&doc).unwrap();
    assert!(input.nix_in_box);
    assert!(input.closure_paths.is_empty());
}

#[test]
fn a_run_input_with_a_bad_memory_limit_or_verdicts_is_refused() {
    let mut doc: serde_json::Value = serde_json::from_str(&fixture("run-input-oci.json")).unwrap();
    doc["settings"]["MEMORY_LIMIT"] = "lots".into();
    assert!(RunInput::parse(&doc).unwrap_err().contains("lots"));
    let mut doc: serde_json::Value = serde_json::from_str(&fixture("run-input-oci.json")).unwrap();
    doc["settings"]["RESEARCH_VERDICTS"] = "[oops".into();
    assert!(RunInput::parse(&doc).is_err());
    assert!(RunInput::parse(&serde_json::json!({"nope": 1})).is_err());
}

#[test]
fn the_flakeref_pins_the_clone_at_a_rev_with_all_refs() {
    assert_eq!(
        spindrift::flakeref(Path::new("/home/op/.gale/repos/api"), "abc123"),
        "git+file:///home/op/.gale/repos/api?rev=abc123&allRefs=1"
    );
}

#[test]
fn the_run_input_a_real_v0_39_1_consumer_evaluates_to_parses() {
    // Captured with `run_input_expr` from a template-shaped Consumer flake
    // on spindrift v0.39.1 (x86_64-linux, OCI on podman).
    let input = run_input("run-input-v0.39.1.json");
    assert_eq!(input.memory_limit, Some(5 * GIB));
    assert_eq!(input.driver, "claude");
    assert_eq!(input.runtime, "podman");
    assert_eq!(input.labels.dispatch, "ready-for-agent");
    assert_eq!(input.labels.verdicts.len(), 3);
    // Not settings: spindrift fixes the research label and, since v0.38.2
    // (renamed from `agent-recover`), the recover trigger (R-SPN-2).
    assert_eq!(input.labels.research, "agent-research");
    assert_eq!(input.labels.recover_trigger, "agent-recover-trigger");
    assert_eq!(
        input.image_tag.as_deref(),
        Some("spindrift:p01mzky6kr6h39swmvjz3qz305jdw6a3")
    );
}
