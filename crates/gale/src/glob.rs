//! A port of spindrift's `glob` package (`cmd/launcher/internal/glob`,
//! R-RUN-2, ADR 0001, ADR 0011): doublestar globs, where `**` matches zero
//! or more path segments on top of `path.Match`'s `*`, `?`, `[...]` and
//! `\` escapes.
//!
//! The touch gate needs [`overlap`] to mean exactly what spindrift's
//! `glob.Overlap` means, or spindrift declines issues gale judged safe.
//! `tests/glob.rs` checks the port against every case of spindrift's
//! `glob_test.go` at the rev recorded in
//! `tests/fixtures/spindrift/glob-v0.39.1.json`, and the
//! `spindrift-glob` CI job fails when upstream's package moves past it.

/// Whether `path` matches `pattern`. Unlike `path.Match`, `**` matches zero
/// or more segments: `.github/**` matches any depth under `.github`, and
/// `**/CLAUDE.md` both a top-level and a nested file. A malformed pattern
/// matches nothing.
pub fn matches(pattern: &str, path: &str) -> bool {
    let pattern: Vec<&str> = pattern.split('/').collect();
    let path: Vec<&str> = path.split('/').collect();
    match_segments(&pattern, &path)
}

fn match_segments(pattern: &[&str], path: &[&str]) -> bool {
    let Some((first, rest)) = pattern.split_first() else {
        return path.is_empty();
    };
    if *first == "**" {
        return rest.is_empty() || (0..=path.len()).any(|i| match_segments(rest, &path[i..]));
    }
    let Some((name, path_rest)) = path.split_first() else {
        return false;
    };
    segment_matches(first, name) && match_segments(rest, path_rest)
}

/// `path.Match` on one segment: a malformed pattern matches nothing.
fn segment_matches(pattern: &str, name: &str) -> bool {
    let Some(pattern) = tokenize(pattern.as_bytes()) else {
        return false;
    };
    let name: Vec<Token> = name
        .chars()
        .map(|c| Token {
            star: false,
            set: vec![(c as u32, c as u32)],
        })
        .collect();
    tokens_overlap(&pattern, &name)
}

/// Whether patterns `a` and `b` could both match some common path. A
/// malformed pattern (`a/[`) counts as overlapping: a missed overlap lets
/// colliding work run together, a false one only defers it.
pub fn overlap(a: &str, b: &str) -> bool {
    overlap_bytes(a.as_bytes(), b.as_bytes())
}

/// [`overlap`] on bytes, as Go strings are: a segment that is not UTF-8 is
/// malformed.
pub fn overlap_bytes(a: &[u8], b: &[u8]) -> bool {
    segments_overlap(&segments(a), &segments(b))
}

/// A path segment pattern, tokenized once. `toks` is `None` for a
/// malformed segment; `**` is never tokenized.
struct Segment<'a> {
    pat: &'a [u8],
    toks: Option<Vec<Token>>,
}

fn segments(pattern: &[u8]) -> Vec<Segment<'_>> {
    pattern
        .split(|b| *b == b'/')
        .map(|pat| Segment {
            pat,
            toks: if pat == b"**" { None } else { tokenize(pat) },
        })
        .collect()
}

/// A bottom-up `O(len(a) * len(b))` table, two rows at a time: `cur[j]`
/// for row `i` means `a[i..]` and `b[j..]` can overlap. Patterns are
/// untrusted issue text, so no backtracking over `**` splits.
fn segments_overlap(a: &[Segment], b: &[Segment]) -> bool {
    let (n, m) = (a.len(), b.len());
    let mut cur = vec![false; m + 1];
    let mut next = vec![false; m + 1];
    for i in (0..=n).rev() {
        cur.fill(false);
        for j in (0..=m).rev() {
            cur[j] = if i == n && j == m {
                true
            } else if i < n && a[i].pat == b"**" {
                next[j] || (j < m && cur[j + 1])
            } else if j < m && b[j].pat == b"**" {
                cur[j + 1] || (i < n && next[j])
            } else if i < n && j < m {
                next[j + 1] && segment_overlap(&a[i], &b[j])
            } else {
                false
            };
        }
        std::mem::swap(&mut cur, &mut next);
    }
    next[0]
}

/// Whether some name satisfies both single-segment patterns.
fn segment_overlap(a: &Segment, b: &Segment) -> bool {
    if a.pat == b.pat {
        return true;
    }
    match (&a.toks, &b.toks) {
        (Some(ta), Some(tb)) => tokens_overlap(ta, tb),
        // Fails closed.
        _ => true,
    }
}

/// The product automaton of two token lists, with the same rolling rows:
/// `O(len(a) * len(b))` however many `*` they hold.
fn tokens_overlap(ta: &[Token], tb: &[Token]) -> bool {
    let (n, m) = (ta.len(), tb.len());
    let mut cur = vec![false; m + 1];
    let mut next = vec![false; m + 1];
    for i in (0..=n).rev() {
        cur.fill(false);
        for j in (0..=m).rev() {
            let star_a = i < n && ta[i].star;
            let star_b = j < m && tb[j].star;
            cur[j] = if (i == n && j == m) || (star_a && next[j]) || (star_b && cur[j + 1]) {
                true
            } else if i < n
                && j < m
                && !(star_a && star_b)
                && sets_intersect(&ta[i].set, &tb[j].set)
            {
                // Consume one shared rune; a star stays put to eat more.
                let nj = if star_b { j } else { j + 1 };
                if star_a { cur[nj] } else { next[nj] }
            } else {
                false
            };
        }
        std::mem::swap(&mut cur, &mut next);
    }
    next[0]
}

/// An inclusive span of runes.
type Range = (u32, u32);

/// `*`, or one rune from `set` (sorted, disjoint and merged).
struct Token {
    star: bool,
    set: Vec<Range>,
}

const MAX_RUNE: u32 = 0x10FFFF;

/// What `?` and each rune of a `*` match. A segment never holds `/`.
fn any_rune() -> Vec<Range> {
    vec![(0, MAX_RUNE)]
}

/// A segment pattern's tokens in `path.Match` syntax; `None` when it is
/// malformed, which includes not being UTF-8.
fn tokenize(pat: &[u8]) -> Option<Vec<Token>> {
    let rs: Vec<char> = std::str::from_utf8(pat).ok()?.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < rs.len() {
        match rs[i] {
            '*' => {
                toks.push(Token {
                    star: true,
                    set: any_rune(),
                });
                i += 1;
            }
            '?' => {
                toks.push(Token {
                    star: false,
                    set: any_rune(),
                });
                i += 1;
            }
            '[' => {
                let (set, after) = parse_class(&rs, i + 1)?;
                toks.push(Token { star: false, set });
                i = after;
            }
            '\\' => {
                let c = *rs.get(i + 1)? as u32;
                toks.push(Token {
                    star: false,
                    set: vec![(c, c)],
                });
                i += 2;
            }
            c => {
                toks.push(Token {
                    star: false,
                    set: vec![(c as u32, c as u32)],
                });
                i += 1;
            }
        }
    }
    Some(toks)
}

/// A class whose `[` precedes `rs[i]`: its rune set and the index past `]`.
fn parse_class(rs: &[char], mut i: usize) -> Option<(Vec<Range>, usize)> {
    let negate = rs.get(i) == Some(&'^');
    if negate {
        i += 1;
    }
    let mut set = Vec::new();
    // A leading `]` or `-` is malformed in path.Match, so every entry reads
    // a bound before checking for the closing bracket.
    let mut n = 0;
    loop {
        let c = *rs.get(i)?;
        if c == ']' && n > 0 {
            i += 1;
            break;
        }
        let (lo, after) = class_rune(rs, i)?;
        let mut hi = lo;
        i = after;
        if rs.get(i) == Some(&'-') {
            (hi, i) = class_rune(rs, i + 1)?;
        }
        if lo <= hi {
            set.push((lo, hi));
        }
        n += 1;
    }
    let set = merge(set);
    Some((if negate { complement(&set) } else { set }, i))
}

/// One possibly `\`-escaped class bound at `rs[i]`.
fn class_rune(rs: &[char], mut i: usize) -> Option<(u32, usize)> {
    let c = *rs.get(i)?;
    if c == '-' || c == ']' {
        return None;
    }
    if c == '\\' {
        i += 1;
    }
    Some((*rs.get(i)? as u32, i + 1))
}

fn merge(mut rs: Vec<Range>) -> Vec<Range> {
    rs.sort_by_key(|r| r.0);
    let mut out: Vec<Range> = Vec::new();
    for r in rs {
        match out.last_mut() {
            Some(last) if r.0 <= last.1 + 1 => last.1 = last.1.max(r.1),
            _ => out.push(r),
        }
    }
    out
}

fn complement(rs: &[Range]) -> Vec<Range> {
    let mut out = Vec::new();
    let mut next = 0;
    for &(lo, hi) in rs {
        if lo > next {
            out.push((next, lo - 1));
        }
        next = hi + 1;
    }
    if next <= MAX_RUNE {
        out.push((next, MAX_RUNE));
    }
    out
}

/// Whether two merged sets share a rune, in one pass over both.
fn sets_intersect(a: &[Range], b: &[Range]) -> bool {
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].1 < b[j].0 {
            i += 1;
        } else if b[j].1 < a[i].0 {
            j += 1;
        } else {
            return true;
        }
    }
    false
}
