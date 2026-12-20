//! The fd-3 report (R-SUP-3, R-SPN-2): its records as spindrift `v0.39.1`
//! writes them (`internal/report/report.go`, `recordWire`), and the tailer
//! that reads `report.jsonl` from a saved offset.

use std::path::Path;

use gale::report::{MAX_LINE, Record, SettledState, Tail};

fn fixture(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/spindrift")
        .join(name);
    std::fs::read(path).unwrap()
}

#[test]
fn a_dispatch_report_reads_as_its_records_in_order() {
    let mut tail = Tail::new(0);
    let bytes = fixture("report-dispatch-v0.39.1.jsonl");
    let records = tail.feed(&bytes);
    assert_eq!(tail.offset(), bytes.len() as u64);
    let id = "r-20261220T101500.123Z-12";
    let pr = "https://github.com/acme/api/pull/40";
    assert_eq!(
        records,
        vec![
            Record::ImageBuild {
                state: "started".into()
            },
            Record::ImageBuild {
                state: "finished".into()
            },
            Record::Box {
                issue: 12,
                phase: "initial".into(),
                pass_log: Some(".spindrift/logs/issue-12.log".into()),
                record_id: Some(id.into()),
            },
            Record::Model {
                issue: 12,
                model: "claude-sonnet-5-5".into(),
            },
            Record::CiWait {
                issue: 12,
                pr_url: Some(pr.into()),
            },
            Record::Box {
                issue: 12,
                phase: "fix-pass-1".into(),
                pass_log: Some(".spindrift/logs/issue-12-fix-1.log".into()),
                record_id: Some(id.into()),
            },
            Record::CiWait {
                issue: 12,
                pr_url: Some(pr.into()),
            },
            Record::Settled {
                issue: 12,
                state: SettledState::Complete,
                note: None,
                pr_url: Some(pr.into()),
                record_id: Some(id.into()),
            },
        ]
    );
}

#[test]
fn every_settled_state_is_understood_and_a_note_is_kept() {
    for (wire, state) in [
        ("complete", SettledState::Complete),
        ("failed", SettledState::Failed),
        ("recoverable", SettledState::Recoverable),
        ("ambiguous", SettledState::Ambiguous),
    ] {
        let line = format!(r#"{{"event":"settled","issue":"3","state":"{wire}","note":"ci red"}}"#);
        assert_eq!(
            Record::parse(line.as_bytes()),
            Some(Record::Settled {
                issue: 3,
                state,
                note: Some("ci red".into()),
                pr_url: None,
                record_id: None,
            })
        );
    }
    let odd = br#"{"event":"settled","issue":"3","state":"exploded"}"#;
    assert_eq!(Record::parse(odd), None);
}

#[test]
fn a_partial_line_waits_for_its_newline() {
    let line = br#"{"event":"box","issue":"5","phase":"initial"}"#;
    let mut tail = Tail::new(0);
    let (first, rest) = line.split_at(10);
    assert!(tail.feed(first).is_empty());
    assert_eq!(tail.offset(), 0, "nothing is consumed before the newline");
    // The next read starts again at the saved offset.
    let mut again = first.to_vec();
    again.extend_from_slice(rest);
    assert!(tail.feed(&again).is_empty(), "still no newline");
    again.push(b'\n');
    let records = tail.feed(&again);
    assert_eq!(records.len(), 1);
    assert_eq!(tail.offset(), again.len() as u64);
}

#[test]
fn the_offset_resumes_after_a_restart() {
    let bytes = fixture("report-dispatch-v0.39.1.jsonl");
    let mut first = Tail::new(0);
    let cut = bytes.iter().position(|b| *b == b'\n').unwrap() + 1 + 5;
    let early = first.feed(&bytes[..cut]);
    assert_eq!(early.len(), 1);
    let saved = first.offset();
    let mut resumed = Tail::new(saved);
    let late = resumed.feed(&bytes[saved as usize..]);
    assert_eq!(early.len() + late.len(), 8, "no record lost or repeated");
}

#[test]
fn malformed_lines_and_unknown_events_are_skipped() {
    let text = concat!(
        "not json\n",
        "{\"event\":\"box\"}\n",
        "[1,2]\n",
        "{\"event\":\"box\",\"issue\":\"x\",\"phase\":\"initial\"}\n",
        "{\"event\":\"not_due\",\"chore\":\"bugs\",\"next_due\":\"tip_move\"}\n",
        "{\"event\":\"settled\",\"issue\":\"4\",\"state\":\"failed\"}\n",
    );
    let mut tail = Tail::new(0);
    let records = tail.feed(text.as_bytes());
    assert_eq!(
        records,
        vec![
            Record::Other {
                event: "not_due".into()
            },
            Record::Settled {
                issue: 4,
                state: SettledState::Failed,
                note: None,
                pr_url: None,
                record_id: None,
            }
        ]
    );
    assert_eq!(tail.offset(), text.len() as u64);
}

#[test]
fn a_line_longer_than_4096_bytes_is_skipped_whole() {
    let note = "x".repeat(MAX_LINE);
    let long = format!(r#"{{"event":"settled","issue":"1","state":"failed","note":"{note}"}}"#);
    let ok = r#"{"event":"settled","issue":"2","state":"complete"}"#;
    // Exactly 4096 bytes with its newline is still a line.
    let pad = MAX_LINE - 1 - r#"{"event":"box","issue":"9","phase":"initial","pass_log":""}"#.len();
    let edge = format!(
        r#"{{"event":"box","issue":"9","phase":"initial","pass_log":"{}"}}"#,
        "p".repeat(pad)
    );
    assert_eq!(edge.len() + 1, MAX_LINE);

    let text = format!("{long}\n{edge}\n{ok}\n");
    let mut tail = Tail::new(0);
    let records = tail.feed(text.as_bytes());
    assert_eq!(records.len(), 2, "{records:?}");
    assert!(matches!(records[0], Record::Box { issue: 9, .. }));
    assert!(matches!(records[1], Record::Settled { issue: 2, .. }));
}

#[test]
fn an_overlong_line_with_no_newline_yet_is_discarded_as_it_grows() {
    let mut tail = Tail::new(0);
    let head = vec![b'y'; MAX_LINE + 10];
    assert!(tail.feed(&head).is_empty());
    assert_eq!(
        tail.offset(),
        head.len() as u64,
        "an oversized fragment is not kept"
    );
    let rest = b"yyy\n{\"event\":\"settled\",\"issue\":\"2\",\"state\":\"complete\"}\n";
    let records = tail.feed(rest);
    assert_eq!(records.len(), 1, "the overlong line's end is not a record");
}
