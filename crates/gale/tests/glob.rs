//! The port of spindrift's `glob.Match` and `glob.Overlap` (R-RUN-2,
//! ADR 0011) against every case of spindrift's `glob_test.go` at the rev
//! recorded in `tests/fixtures/spindrift/glob-v0.39.1.json`.

use std::path::Path;
use std::time::{Duration, Instant};

use gale::glob;
use serde_json::Value;

fn fixture() -> Value {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/spindrift/glob-v0.39.1.json");
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

/// A fixture string: text, or a list of text, repeats and hex bytes.
fn bytes(v: &Value) -> Vec<u8> {
    match v {
        Value::String(s) => s.as_bytes().to_vec(),
        Value::Array(parts) => parts.iter().flat_map(bytes).collect(),
        Value::Object(o) if o.contains_key("hex") => hex(o["hex"].as_str().unwrap()),
        Value::Object(o) => o["repeat"]
            .as_str()
            .unwrap()
            .repeat(o["times"].as_u64().unwrap() as usize)
            .into_bytes(),
        other => panic!("not a fixture string: {other}"),
    }
}

fn text(v: &Value) -> String {
    String::from_utf8(bytes(v)).unwrap()
}

#[test]
fn the_fixture_is_spindrift_v0_39_1() {
    let f = fixture();
    assert_eq!(f["release"], "v0.39.1");
    assert_eq!(f["rev"], "2129f38baf67a5b719c7c2454290c1f58b91bce2");
    assert_eq!(f["path"], "cmd/launcher/internal/glob");
}

#[test]
fn match_passes_the_fixture() {
    let f = fixture();
    let cases = f["match"].as_array().unwrap();
    assert!(!cases.is_empty());
    for c in cases {
        let (pattern, path) = (text(&c["pattern"]), text(&c["path"]));
        assert_eq!(
            glob::matches(&pattern, &path),
            c["want"].as_bool().unwrap(),
            "{}: Match({pattern:?}, {path:?})",
            c["test"]
        );
    }
}

#[test]
fn overlap_passes_the_fixture() {
    let f = fixture();
    let cases = f["overlap"].as_array().unwrap();
    assert!(!cases.is_empty());
    for c in cases {
        let (a, b) = (bytes(&c["a"]), bytes(&c["b"]));
        let want = c["want"].as_bool().unwrap();
        let limit = c["within_secs"].as_u64().map(Duration::from_secs);
        let mut orders = vec![(&a, &b)];
        if c["both"].as_bool().unwrap() {
            orders.push((&b, &a));
        }
        for (x, y) in orders {
            let started = Instant::now();
            let got = glob::overlap_bytes(x, y);
            let took = started.elapsed();
            assert_eq!(
                got,
                want,
                "{}: Overlap({:.60?}, {:.60?})",
                c["test"],
                String::from_utf8_lossy(x),
                String::from_utf8_lossy(y)
            );
            if let Some(limit) = limit {
                assert!(took < limit, "{}: took {took:?}", c["test"]);
            }
        }
    }
}

#[test]
fn match_and_overlap_agree_on_the_fixture() {
    let f = fixture();
    for c in f["consistency"].as_array().unwrap() {
        let (pattern, path) = (text(&c["pattern"]), text(&c["path"]));
        let m = glob::matches(&pattern, &path);
        assert_eq!(m, glob::overlap(&pattern, &path), "{pattern} vs {path}");
        assert_eq!(m, glob::overlap(&path, &pattern), "{path} vs {pattern}");
    }
}
