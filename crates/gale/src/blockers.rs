//! Blockers an issue's body declares (R-POL-3), read with spindrift's own
//! grammar, `forge.ParseBlockerRefs` (`cmd/launcher/internal/forge/blockers.go`):
//!
//! - inline `depends on #N` / `blocked by #N` (any case, optional colon),
//!   taking the contiguous list after the keyword (`#N`, `,`, `/`, spaces,
//!   `and`) and stopping at the first prose word;
//! - a `## Blocked by` section's `-`/`*` bullets, which may also name
//!   `owner/repo#N` or an issue URL on the Forge's own base URL (cross-repo
//!   refs, spindrift v0.36.2);
//! - fenced code (```` ``` ```` / `~~~`) and inline code spans are ignored.
//!
//! spindrift reads these only when an issue has no native dependency links.

use crate::consumers;

/// One declared blocker.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Ref {
    /// `#N` in the issue's own repo.
    Local(u64),
    /// `owner/repo#N` or `<base URL>/owner/repo/issues/N`.
    Foreign { repo: String, number: u64 },
}

impl Ref {
    /// How the app names it: `#12`, or `acme/web#6`.
    pub fn label(&self) -> String {
        match self {
            Ref::Local(n) => format!("#{n}"),
            Ref::Foreign { repo, number } => format!("{repo}#{number}"),
        }
    }
}

/// Every blocker a GitHub issue's `body` declares, in order of first mention.
pub fn parse_refs(body: &str) -> Vec<Ref> {
    parse_refs_under(body, consumers::GITHUB)
}

/// [`parse_refs`] for the Forge at `base_url`, the only one whose issue URLs
/// are references.
pub fn parse_refs_under(body: &str, base_url: &str) -> Vec<Ref> {
    let url = format!("{}/", base_url.trim_end_matches('/'));
    let mut refs: Vec<Ref> = Vec::new();
    let mut add = |r: Ref| {
        if !refs.contains(&r) {
            refs.push(r);
        }
    };
    let mut in_section = false;
    let mut in_fence = false;
    for raw in body.replace("\r\n", "\n").split('\n') {
        let line = raw.trim_end_matches('\r');
        if line.starts_with("```") || line.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let line = strip_inline_code(line);
        if is_blocked_by_header(&line) {
            in_section = true;
            continue;
        }
        if line.starts_with('#') {
            in_section = false;
        }
        if in_section && is_bullet(&line) {
            for r in bullet_refs(&line, &url) {
                add(r);
            }
        }
        for n in inline_refs(&line) {
            add(Ref::Local(n));
        }
    }
    refs
}

/// Blanks out `` `…` `` spans.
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

/// `^#+\s*blocked by\s*:?\s*$`, any case, on the trimmed line.
fn is_blocked_by_header(line: &str) -> bool {
    let t = line.trim();
    let hashes = t.len() - t.trim_start_matches('#').len();
    if hashes == 0 {
        return false;
    }
    let rest = t[hashes..].trim_start().to_ascii_lowercase();
    let Some(rest) = rest.strip_prefix("blocked by") else {
        return false;
    };
    let rest = rest.trim_start();
    let rest = rest.strip_prefix(':').unwrap_or(rest);
    rest.trim().is_empty()
}

/// `^[ \t]*[-*]`.
fn is_bullet(line: &str) -> bool {
    matches!(
        line.trim_start_matches([' ', '\t']).as_bytes().first(),
        Some(b'-' | b'*')
    )
}

fn digits(s: &str) -> Option<(u64, usize)> {
    let len = s.bytes().take_while(u8::is_ascii_digit).count();
    (len > 0).then(|| s[..len].parse().ok().map(|n| (n, len)))?
}

fn is_repo_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')
}

/// The refs in a section bullet: issue URLs, `owner/repo#N` and `#N`.
fn bullet_refs(line: &str, url: &str) -> Vec<Ref> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < line.len() {
        let rest = &line[i..];
        if let Some(path) = rest.strip_prefix(url) {
            let mut parts = path.splitn(4, '/');
            if let (Some(owner), Some(name), Some("issues"), Some(tail)) =
                (parts.next(), parts.next(), parts.next(), parts.next())
                && let Some((number, len)) = digits(tail)
            {
                out.push(Ref::Foreign {
                    repo: format!("{owner}/{name}"),
                    number,
                });
                i += url.len() + owner.len() + name.len() + "/issues/".len() + len + 1;
                continue;
            }
            i += url.len();
            continue;
        }
        if let Some(after) = rest.strip_prefix('#')
            && let Some((number, len)) = digits(after)
        {
            // `owner/repo#N` when a repo name sits right before the `#`.
            let before = &line[..i];
            let word_start = before
                .rfind(|c: char| !(is_repo_char(c) || c == '/'))
                .map_or(0, |p| p + 1);
            let word = &before[word_start..];
            match word.split_once('/') {
                Some((o, n)) if !o.is_empty() && !n.is_empty() && !n.contains('/') => {
                    out.push(Ref::Foreign {
                        repo: word.to_owned(),
                        number,
                    })
                }
                _ => out.push(Ref::Local(number)),
            }
            i += 1 + len;
            continue;
        }
        i += rest.chars().next().map_or(1, char::len_utf8);
    }
    out
}

/// The `#N` lists after each `depends on` / `blocked by` in `line`.
fn inline_refs(line: &str) -> Vec<u64> {
    let lower = line.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut at = 0;
    loop {
        let next = ["depends on", "blocked by"]
            .iter()
            .filter_map(|k| lower[at..].find(k).map(|p| (at + p, k.len())))
            .min();
        let Some((pos, len)) = next else {
            return out;
        };
        let mut i = pos + len;
        // `\s*:?\s*`
        i += ws(&line[i..]);
        if line[i..].starts_with(':') {
            i += 1;
        }
        i += ws(&line[i..]);
        at = i;
        // `(?:#[0-9]+|[,/]|\s+|\band\b)+`
        loop {
            let rest = &line[i..];
            if let Some(after) = rest.strip_prefix('#')
                && let Some((n, d)) = digits(after)
            {
                out.push(n);
                i += 1 + d;
            } else if rest.starts_with([',', '/']) {
                i += 1;
            } else if ws(rest) > 0 {
                i += ws(rest);
            } else if rest.starts_with("and")
                && !line[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_')
                && !rest[3..].starts_with(|c: char| c.is_alphanumeric() || c == '_')
            {
                i += 3;
            } else {
                break;
            }
        }
    }
}

fn ws(s: &str) -> usize {
    s.bytes().take_while(u8::is_ascii_whitespace).count()
}
