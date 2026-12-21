//! A Consumer's revision on a Host: what Prepare works on and a Run is
//! pinned to (ADR 0004, ADR 0008). It is keyed by (Consumer, Host, sha).

/// The `revisions` row of one revision, as a SQL condition on
/// `?1 = consumer`, `?2 = host`, `?3 = sha`.
pub const KEY: &str = "consumer = ?1 AND host = ?2 AND sha = ?3";

/// A revision's sha as gale shows it: its first 12 characters.
pub fn short(sha: &str) -> &str {
    &sha[..sha.len().min(12)]
}

#[cfg(test)]
mod tests {
    use super::short;

    #[test]
    fn a_sha_shows_as_its_first_twelve_characters() {
        assert_eq!(
            short("0123456789abcdef0123456789abcdef01234567"),
            "0123456789ab"
        );
        assert_eq!(short("abc"), "abc");
    }
}
