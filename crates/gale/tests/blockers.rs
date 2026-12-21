//! Body-declared blockers (R-POL-3): gale reads them with spindrift's own
//! grammar (`forge.ParseBlockerRefs`), so it never picks an issue spindrift
//! would evict for an unmet blocker.

use gale::blockers::{Ref, parse_refs};

fn local(ns: &[u64]) -> Vec<Ref> {
    ns.iter().map(|&n| Ref::Local(n)).collect()
}

#[test]
fn inline_depends_on_and_blocked_by_lists() {
    assert_eq!(parse_refs("This depends on #12."), local(&[12]));
    assert_eq!(
        parse_refs("Blocked by: #3, #4 and #5 for now"),
        local(&[3, 4, 5])
    );
    assert_eq!(parse_refs("DEPENDS ON #7"), local(&[7]));
    // The list ends at the first prose word.
    assert_eq!(parse_refs("blocked by #1 because of #2"), local(&[1]));
    assert_eq!(parse_refs("blocked by #1/#2"), local(&[1, 2]));
    assert_eq!(parse_refs("Mentions #9 only."), local(&[]));
}

#[test]
fn a_blocked_by_section_of_bullets() {
    let body = "Intro\n\n## Blocked by\n\n- #4\n* #5 (the API)\n- acme/web#6\n- https://github.com/acme/ops/issues/7\nnot a bullet #8\n\n## Touches\n- #9\n";
    assert_eq!(
        parse_refs(body),
        vec![
            Ref::Local(4),
            Ref::Local(5),
            Ref::Foreign {
                repo: "acme/web".into(),
                number: 6
            },
            Ref::Foreign {
                repo: "acme/ops".into(),
                number: 7
            },
        ]
    );
}

#[test]
fn code_is_ignored_and_refs_are_not_repeated() {
    let body = "```\ndepends on #1\n```\nSee `blocked by #2`.\r\ndepends on #3, #3\n~~~\n## Blocked by\n- #4\n~~~\n";
    assert_eq!(parse_refs(body), local(&[3]));
}
