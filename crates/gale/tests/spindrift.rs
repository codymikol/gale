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
fn a_missing_box_image_is_known_by_its_last_stderr_line() {
    for name in ["missing-image-oci.stderr", "missing-image-bwrap.stderr"] {
        let text = fixture(name);
        let last = text.lines().last().unwrap();
        assert!(spindrift::is_missing_image(last), "{name}: {last}");
    }
    // A snapshot path that is a directory is the same miss.
    assert!(spindrift::is_missing_image(
        r#"nix store snapshot at /c/.spindrift/nix-var-snapshot/g/db.sqlite is a directory, not a file; run "launcher build" first"#
    ));
    for other in [
        "error: attribute 'spindrift' missing",
        "gh: Bad credentials (HTTP 401)",
        "image absent",
    ] {
        assert!(!spindrift::is_missing_image(other), "{other}");
    }
}

#[test]
fn the_bwrap_snapshot_lives_in_the_clone_by_generation() {
    assert_eq!(
        spindrift::snapshot_db(Path::new("/c"), "aaaa-agent-closure"),
        Path::new("/c/.spindrift/nix-var-snapshot/aaaa-agent-closure/db.sqlite")
    );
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
    // The `settings` and `artifacts` of a template-shaped Consumer flake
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

#[test]
fn an_issue_route_adds_labels_every_dispatch_issue_must_carry() {
    // `ISSUE_ROUTE` (v0.34.0+): comma-joined kind=value pairs; on GitHub only
    // `label` selectors, ANDed with the dispatch label (`tracker.RouteLabels`).
    assert!(run_input("run-input-v0.39.1.json").labels.route.is_empty());
    let mut doc: serde_json::Value = serde_json::from_str(&fixture("run-input-oci.json")).unwrap();
    doc["settings"]["ISSUE_ROUTE"] = " label=orders-api , label = team-b".into();
    let input = RunInput::parse(&doc).unwrap();
    assert_eq!(input.labels.route, vec!["orders-api", "team-b"]);
    assert!(
        input
            .labels
            .on_route(&["agent-ready", "team-b", "orders-api"])
    );
    assert!(!input.labels.on_route(&["agent-ready", "orders-api"]));
}

#[test]
fn an_issues_pr_branch_follows_the_branch_prefix() {
    // `BRANCH_PREFIX` (`git.branchPrefix`), `forge.AgentBranchName`.
    assert_eq!(
        run_input("run-input-v0.39.1.json").labels.branch(12),
        "agent/issue-12"
    );
    let mut doc: serde_json::Value = serde_json::from_str(&fixture("run-input-oci.json")).unwrap();
    doc["settings"]["BRANCH_PREFIX"] = "bot/".into();
    assert_eq!(RunInput::parse(&doc).unwrap().labels.branch(7), "bot/7");
    // Labels stored before gale read it get the default.
    let mut stored = serde_json::to_value(&RunInput::parse(&doc).unwrap().labels).unwrap();
    stored.as_object_mut().unwrap().remove("branch_prefix");
    let labels: gale::spindrift::Labels = serde_json::from_value(stored).unwrap();
    assert_eq!(labels.branch(3), "agent/issue-3");
}

#[test]
fn an_issue_route_github_cannot_filter_is_refused() {
    for route in ["milestone=v2", "label=", "orders-api"] {
        let mut doc: serde_json::Value =
            serde_json::from_str(&fixture("run-input-oci.json")).unwrap();
        doc["settings"]["ISSUE_ROUTE"] = route.into();
        let err = RunInput::parse(&doc).unwrap_err();
        assert!(err.contains("route"), "{route}: {err}");
    }
}

#[test]
fn a_dispatch_launch_pins_one_box_skips_the_build_and_confirms() {
    assert_eq!(
        spindrift::launch_args("dispatch", 12, Some(6 * GIB)),
        [
            "dispatch",
            "12",
            "--max-jobs",
            "1",
            "--max-parallel",
            "1",
            "--no-build",
            "--yes",
            "--memory-limit",
            "6g"
        ]
    );
    // G-1: a flake with no limit runs at the assumed 5g.
    let args = spindrift::launch_args("dispatch", 3, None);
    assert_eq!(&args[args.len() - 2..], ["--memory-limit", "5g"]);
    let odd = spindrift::launch_args("dispatch", 3, Some(1536 * 1024 * 1024));
    assert_eq!(odd.last().unwrap(), "1536m");
}

#[test]
fn a_driver_names_the_secrets_its_credential_may_be_in() {
    assert_eq!(
        spindrift::driver_credentials("claude"),
        ["CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_API_KEY"]
    );
    assert!(spindrift::driver_credentials("something-new").is_empty());
}

#[test]
fn the_installable_names_the_spindrift_package_for_the_system() {
    assert_eq!(
        spindrift::run_input_installable("git+file:///clone?rev=abc", "x86_64-linux"),
        "git+file:///clone?rev=abc#packages.x86_64-linux.spindrift"
    );
}

#[test]
fn the_wrapper_script_names_the_run_input_in_the_given_store() {
    let hash = "0123456789abcdfghijklmnpqrsvwxyz";
    let script = format!(
        "#!/tmp/store/{hash}-bash-5/bin/bash\n\
         exec run --input /tmp/store/{hash}-launcher-run-input.json \"$@\"\n"
    );
    assert_eq!(
        spindrift::run_input_path(&script, Path::new("/tmp/store")),
        Some(Path::new("/tmp/store").join(format!("{hash}-launcher-run-input.json")))
    );
}

#[test]
fn a_wrapper_script_naming_no_run_input_in_the_store_gives_no_path() {
    let hash = "0123456789abcdfghijklmnpqrsvwxyz";
    for script in [
        "exec run \"$@\"\n".to_string(),
        format!("/nix/store/{hash}-launcher-run-input.json"),
        "/tmp/store/0123-launcher-run-input.json".to_string(),
        format!("/tmp/store/{hash}-other.json"),
        format!("/tmp/store/{}-launcher-run-input.json", hash.to_uppercase()),
        format!("/tmp/store/{}..-launcher-run-input.json", &hash[2..]),
    ] {
        assert_eq!(
            spindrift::run_input_path(&script, Path::new("/tmp/store")),
            None,
            "{script}"
        );
    }
}
