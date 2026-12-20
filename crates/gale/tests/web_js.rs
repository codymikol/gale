//! Runs the web app's JavaScript tests (`crates/gale/web-tests/*.test.mjs`)
//! under Node's built-in test runner. Node comes with the dev shell and the
//! flake's check; set `GALE_NODE` to use another binary.

use std::path::Path;
use std::process::Command;

#[test]
fn the_web_apps_javascript_tests_pass() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("web-tests");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(".test.mjs"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no tests in {}", dir.display());

    let node = std::env::var("GALE_NODE").unwrap_or_else(|_| "node".into());
    let out = Command::new(&node)
        .arg("--test")
        .args(&files)
        .output()
        .unwrap_or_else(|e| panic!("could not run {node} (use `nix develop`): {e}"));

    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
