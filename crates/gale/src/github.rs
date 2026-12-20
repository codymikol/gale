//! gale's GitHub REST client: the one place that talks to GitHub's API.
//!
//! So far it only checks a token (the gale credential's Test). Polling and
//! the App's installation calls grow here.

use std::time::Duration;

use reqwest::StatusCode;

use crate::secrets::Secret;

/// GitHub's API, unless gale is told otherwise (tests point it at a fake).
pub const API: &str = "https://api.github.com";

/// How long one request to GitHub may take.
pub const TIMEOUT: Duration = Duration::from_secs(20);

/// The header GitHub sends with requests made with an expiring token.
pub const EXPIRATION_HEADER: &str = "github-authentication-token-expiration";

/// What GitHub said about a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// It works. `expires_at` is when, as Unix seconds, if GitHub said.
    Accepted { expires_at: Option<i64> },
    /// GitHub answered 401: the token is bad, revoked or expired.
    Rejected,
    /// Something else went wrong, in words gale wrote.
    Failed(String),
}

/// A client for GitHub's REST API. Cheap to clone.
#[derive(Clone)]
pub struct GitHub {
    http: reqwest::Client,
    api: String,
}

impl GitHub {
    /// A client for the API at `api` (normally [`API`]).
    pub fn new(api: impl Into<String>) -> GitHub {
        let http = reqwest::Client::builder()
            .user_agent(concat!("gale/", env!("CARGO_PKG_VERSION")))
            .timeout(TIMEOUT)
            .build()
            .expect("a reqwest client builds");
        GitHub {
            http,
            api: api.into().trim_end_matches('/').to_owned(),
        }
    }

    /// Asks GitHub whether `token` works, with `GET /rate_limit` (which
    /// costs no requests from the budget).
    pub async fn check(&self, token: &Secret) -> Check {
        let res = self
            .http
            .get(format!("{}/rate_limit", self.api))
            .bearer_auth(token.expose())
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
            .send()
            .await;
        let res = match res {
            Ok(res) => res,
            Err(e) if e.is_timeout() => return Check::Failed("GitHub did not answer".into()),
            Err(_) => return Check::Failed("could not reach GitHub".into()),
        };
        match res.status() {
            StatusCode::UNAUTHORIZED => Check::Rejected,
            s if s.is_success() => Check::Accepted {
                expires_at: res
                    .headers()
                    .get(EXPIRATION_HEADER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_expiration),
            },
            s => Check::Failed(format!("GitHub answered {}", s.as_u16())),
        }
    }
}

/// Parses GitHub's token expiration header, `2026-12-27 10:23:47 UTC` (or
/// with a `+0000`-style offset), into Unix seconds.
pub fn parse_expiration(text: &str) -> Option<i64> {
    let mut parts = text.split_whitespace();
    let date = parts.next()?;
    let time = parts.next()?;
    let offset = match parts.next() {
        None | Some("UTC") | Some("GMT") | Some("Z") => 0,
        Some(o) => {
            let (sign, digits) = match o.as_bytes().first()? {
                b'+' => (1, &o[1..]),
                b'-' => (-1, &o[1..]),
                _ => return None,
            };
            let digits = digits.replace(':', "");
            if digits.len() != 4 {
                return None;
            }
            let h: i64 = digits[..2].parse().ok()?;
            let m: i64 = digits[2..].parse().ok()?;
            sign * (h * 3600 + m * 60)
        }
    };
    let mut d = date.split('-').map(|p| p.parse::<i64>());
    let (y, mo, da) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let mut t = time.split(':').map(|p| p.parse::<i64>());
    let (h, mi, s) = (t.next()?.ok()?, t.next()?.ok()?, t.next()?.ok()?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&da) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    Some(days_from_civil(y, mo, da) * 86400 + h * 3600 + mi * 60 + s - offset)
}

/// Unix seconds as GitHub writes them in the expiration header.
pub fn format_expiration(unix: i64) -> String {
    let (y, mo, d, h, mi, s) = civil(unix);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02} UTC")
}

/// Unix seconds as RFC 3339 UTC: `2026-12-27T10:23:47Z`.
pub fn rfc3339(unix: i64) -> String {
    let (y, mo, d, h, mi, s) = civil(unix);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

fn civil(unix: i64) -> (i64, i64, i64, i64, i64, i64) {
    let days = unix.div_euclid(86400);
    let secs = unix.rem_euclid(86400);
    let (y, mo, d) = civil_from_days(days);
    (y, mo, d, secs / 3600, secs % 3600 / 60, secs % 60)
}

// Howard Hinnant's date algorithms.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_githubs_expiration_header() {
        // 2023-04-06 10:23:47 UTC, from GitHub's docs.
        assert_eq!(
            parse_expiration("2023-04-06 10:23:47 UTC"),
            Some(1680776627)
        );
        assert_eq!(
            parse_expiration("2023-04-06 12:23:47 +0200"),
            Some(1680776627)
        );
        assert_eq!(parse_expiration("1970-01-01 00:00:00 UTC"), Some(0));
        assert_eq!(parse_expiration("soon"), None);
        assert_eq!(parse_expiration("2023-13-06 10:23:47 UTC"), None);
    }

    #[test]
    fn formats_unix_seconds() {
        assert_eq!(format_expiration(1680776627), "2023-04-06 10:23:47 UTC");
        assert_eq!(rfc3339(1680776627), "2023-04-06T10:23:47Z");
        assert_eq!(rfc3339(951782400), "2000-02-29T00:00:00Z");
    }
}
