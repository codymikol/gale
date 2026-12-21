//! Touch-sets and the touch gate's overlap check (R-RUN-2, ADR 0001).
//!
//! An issue's touch-set is the path globs its body declares under a
//! `## Touches` section, read with spindrift's own grammar
//! (`forge.ParseTouchPaths`, `cmd/launcher/internal/forge/touches.go`),
//! plus its open PR's changed files. Two touch-sets overlap when some glob
//! of one could match a path some glob of the other matches
//! ([`crate::glob::overlap`]).

use crate::glob;

/// The globs `body`'s `## Touches` section declares, in order, without
/// duplicates:
///
/// - the header is `#…` then `touches` and an optional colon, any case, on
///   the trimmed line; any unindented ATX heading ends the section;
/// - its `-`/`*` bullets are the globs;
/// - fenced code and inline code spans are ignored (a bullet that is only
///   a code span declares nothing).
pub fn parse(body: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut in_section = false;
    let mut in_fence = false;
    for raw in body.split('\n') {
        let line = raw.trim_end_matches('\r');
        if is_fence(line) {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let line = strip_inline_code(line);
        if is_touches_header(line.trim()) {
            in_section = true;
            continue;
        }
        if is_any_heading(&line) {
            in_section = false;
        }
        if in_section
            && let Some(glob) = bullet(&line)
            && !glob.is_empty()
            && !out.iter().any(|g| g == glob)
        {
            out.push(glob.to_owned());
        }
    }
    out
}

/// The first glob of `a` that overlaps one of `b`'s.
pub fn first_overlap<'a>(a: &'a [String], b: &[String]) -> Option<&'a str> {
    a.iter()
        .find(|pa| b.iter().any(|pb| glob::overlap(pa, pb)))
        .map(String::as_str)
}

/// `^(```+|~~~+)`.
fn is_fence(line: &str) -> bool {
    line.starts_with("```") || line.starts_with("~~~")
}

/// Removes `` `…` `` spans.
fn strip_inline_code(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        match after.find('`') {
            Some(end) => {
                out.push_str(&rest[..start]);
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out
}

/// `(?i)^#+\s*touches\s*:?\s*$`.
fn is_touches_header(line: &str) -> bool {
    let rest = line.trim_start_matches('#');
    if rest.len() == line.len() {
        return false;
    }
    let rest = rest.trim_start_matches(is_space);
    let Some(word) = rest.get(..7).filter(|w| w.eq_ignore_ascii_case("touches")) else {
        return false;
    };
    let rest = rest[word.len()..].trim_start_matches(is_space);
    let rest = rest.strip_prefix(':').unwrap_or(rest);
    rest.trim_start_matches(is_space).is_empty()
}

/// RE2's `\s`.
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0c' | '\r')
}

/// `^#{1,6}(?:[ \t]|$)`, untrimmed.
fn is_any_heading(line: &str) -> bool {
    let hashes = line.len() - line.trim_start_matches('#').len();
    (1..=6).contains(&hashes) && matches!(line.as_bytes().get(hashes), None | Some(b' ' | b'\t'))
}

/// A `^[ \t]*[-*][ \t]*` bullet's content, trimmed.
fn bullet(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches([' ', '\t']);
    let rest = rest.strip_prefix(['-', '*'])?;
    Some(rest.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_bullets_of_a_touches_section() {
        let body = "Intro\n\n## Touches\n- src/api/**\n* lib/env-schema.nix  \n  - docs/*.md\nnot a bullet\n\n## Notes\n- not/a/touch\n";
        assert_eq!(
            parse(body),
            ["src/api/**", "lib/env-schema.nix", "docs/*.md"]
        );
    }

    #[test]
    fn follows_spindrifts_grammar_for_headers_fences_and_code() {
        // Any level and case, an optional colon; an indented header opens a
        // section but an indented heading does not close one.
        let body = "### TOUCHES:\n- a/**\n  ## Elsewhere\n- b\n```\n- fenced\n```\n- `quoted` c\n- `gone`\n- a/**\n#7 is related\n- d\n####### seven\n- e\n# Next\n- f";
        assert_eq!(parse(body), ["a/**", "b", "c", "d", "e"]);
        assert!(parse("Touches src/api\n- x").is_empty());
        assert!(parse("## Touches files\n- x").is_empty());
        assert_eq!(parse("## Touches\r\n- x\r\n"), ["x"]);
    }
}
