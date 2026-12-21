//! gale's GitHub client: the one place that talks to GitHub's API.
//!
//! It checks a token (the gale credential's Test) over REST, and polls
//! (R-POL-1 to R-POL-3) over GraphQL with three queries: `Poll` (per batch
//! of Consumers, their label lists and default branch tips), `Refs`
//! (issues' states and native blockers, aliased per 100), `Reach`
//! (whether an Unreachable Consumer can be seen again) and `Touches`
//! (issues' bodies and their open PRs' changed files, for the touch gate).
//! The App's installation calls grow here.

use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};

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
    /// costs no requests from the rate limit).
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

/// A GitHub App installation, as `GET /app/installations` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installation {
    pub id: u64,
    /// The account it is installed on: the owner of the repos it serves.
    pub owner: String,
}

/// A minted installation token and when it expires (Unix seconds).
#[derive(Debug, Clone)]
pub struct Minted {
    pub token: Secret,
    pub expires_at: Option<i64>,
}

/// How many installations one `GET /app/installations` page lists.
const INSTALLATIONS_PAGE: usize = 100;

impl GitHub {
    fn app_rest(
        &self,
        method: reqwest::Method,
        path: &str,
        bearer: &str,
    ) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.api))
            .bearer_auth(bearer)
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
    }

    /// Sends a REST request; its JSON answer, in words gale wrote on failure.
    async fn rest_json(&self, req: reqwest::RequestBuilder) -> Result<Value, QueryError> {
        let res = match req.send().await {
            Ok(res) => res,
            Err(e) if e.is_timeout() => {
                return Err(QueryError::Failed("GitHub did not answer".into()));
            }
            Err(_) => return Err(QueryError::Failed("could not reach GitHub".into())),
        };
        match res.status() {
            StatusCode::UNAUTHORIZED => Err(QueryError::Rejected),
            s if !s.is_success() => Err(QueryError::Failed(format!(
                "GitHub answered {}",
                s.as_u16()
            ))),
            _ => res
                .json()
                .await
                .map_err(|_| QueryError::Failed("GitHub's answer was not JSON".into())),
        }
    }

    /// The App's slug (`GET /app`), so the app can say Runs push as
    /// `<slug>[bot]`.
    pub async fn app_slug(&self, jwt: &str) -> Result<String, QueryError> {
        let doc = self
            .rest_json(self.app_rest(reqwest::Method::GET, "/app", jwt))
            .await?;
        doc["slug"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| QueryError::Failed("GitHub did not name the App".into()))
    }

    /// The App's installations (`GET /app/installations`, every page).
    pub async fn installations(&self, jwt: &str) -> Result<Vec<Installation>, QueryError> {
        let mut out = Vec::new();
        for page in 1..=50 {
            let path = format!("/app/installations?per_page={INSTALLATIONS_PAGE}&page={page}");
            let doc = self
                .rest_json(self.app_rest(reqwest::Method::GET, &path, jwt))
                .await?;
            let list = doc.as_array().cloned().unwrap_or_default();
            let n = list.len();
            out.extend(list.iter().filter_map(|i| {
                Some(Installation {
                    id: i["id"].as_u64()?,
                    owner: i["account"]["login"].as_str()?.to_owned(),
                })
            }));
            if n < INSTALLATIONS_PAGE {
                break;
            }
        }
        Ok(out)
    }

    /// Mints a 1-hour token for the installation `id`
    /// (`POST /app/installations/{id}/access_tokens`).
    pub async fn mint(&self, jwt: &str, id: u64) -> Result<Minted, QueryError> {
        let path = format!("/app/installations/{id}/access_tokens");
        let doc = self
            .rest_json(self.app_rest(reqwest::Method::POST, &path, jwt))
            .await?;
        let token = doc["token"]
            .as_str()
            .filter(|t| !t.is_empty())
            .ok_or_else(|| QueryError::Failed("GitHub sent no token".into()))?;
        Ok(Minted {
            token: Secret::new(token),
            expires_at: doc["expires_at"].as_str().and_then(parse_rfc3339),
        })
    }

    /// The REST requests `token` has left this hour (`GET /rate_limit`,
    /// which costs none), or `None` when GitHub did not say.
    pub async fn requests_left(&self, token: &Secret) -> Option<u64> {
        let doc = self
            .rest_json(self.app_rest(reqwest::Method::GET, "/rate_limit", token.expose()))
            .await
            .ok()?;
        doc["resources"]["core"]["remaining"]
            .as_u64()
            .or_else(|| doc["rate"]["remaining"].as_u64())
    }
}

/// A JWT that authenticates as the App `app_id` (RS256, valid ten minutes
/// from a minute ago, as GitHub asks), signed with its private key `pem`
/// (PKCS#1 `RSA PRIVATE KEY`, as GitHub hands it out, or PKCS#8). `now` is
/// Unix seconds. The error is in words gale wrote: never the key.
pub fn app_jwt(app_id: u64, pem: &str, now: i64) -> Result<String, String> {
    use base64::Engine;
    use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
    let not_a_key = || "the private key is not an RSA key in PEM form".to_owned();
    let body: String = pem
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("-----"))
        .collect();
    let der = base64::engine::general_purpose::STANDARD
        .decode(body)
        .map_err(|_| not_a_key())?;
    let pair = RsaKeyPair::from_der(&der)
        .or_else(|_| RsaKeyPair::from_pkcs8(&der))
        .map_err(|_| not_a_key())?;
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let header = b64.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claims = b64.encode(
        json!({ "iat": now - 60, "exp": now + 9 * 60, "iss": app_id.to_string() }).to_string(),
    );
    let signed = format!("{header}.{claims}");
    let mut sig = vec![0; pair.public().modulus_len()];
    pair.sign(
        &RSA_PKCS1_SHA256,
        &ring::rand::SystemRandom::new(),
        signed.as_bytes(),
        &mut sig,
    )
    .map_err(|_| "gale could not sign with the private key".to_owned())?;
    Ok(format!("{signed}.{}", b64.encode(sig)))
}

/// Parses RFC 3339 UTC (`2026-12-27T10:23:47Z`) into Unix seconds.
pub fn parse_rfc3339(text: &str) -> Option<i64> {
    let text = text.trim().strip_suffix('Z')?;
    let (date, time) = text.split_once('T')?;
    let time = time.split('.').next()?;
    parse_expiration(&format!("{date} {time} UTC"))
}

/// The most Consumers one `Poll` query asks about (R-POL-1).
pub const POLL_BATCH: usize = 50;

/// The most issues one `Refs` query asks about (R-POL-3).
pub const REFS_BATCH: usize = 100;

/// The most issues one `Touches` query asks about.
pub const TOUCHES_BATCH: usize = 50;

/// How many of an open PR's changed files gale reads for its touch-set.
pub const PR_FILES_FIRST: usize = 100;

/// How many issues of each label list one poll reads.
pub const LIST_FIRST: usize = 50;

/// How many native blockers gale reads to name them.
pub const BLOCKERS_FIRST: usize = 10;

/// Why a GraphQL query got no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryError {
    /// GitHub answered 401: the token is bad, revoked or expired.
    Rejected,
    /// Something else went wrong, in words gale wrote.
    Failed(String),
}

/// The labels of a Consumer's three Queue lists (R-POL-2), and of the two
/// lists spindrift leaves issues on that gale may act on: failed (R-REC-1)
/// and in progress (Stranded, R-REC-4). An issue is in a list when it
/// carries any of its labels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lists {
    pub dispatch: Vec<String>,
    pub research: Vec<String>,
    pub recover: Vec<String>,
    pub failed: Vec<String>,
    pub in_progress: Vec<String>,
}

/// One repo to poll.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PollTarget {
    /// `owner/name`.
    pub repo: String,
    /// The lists to read; `None` reads only the default branch (a Consumer
    /// with no Prepared revision has no labels yet).
    pub lists: Option<Lists>,
}

/// An open issue as a poll reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolledIssue {
    pub number: u64,
    pub title: String,
    pub updated_at: String,
    pub body: String,
    /// Open native blockers.
    pub blocked_by: u64,
    /// Native blockers, open and closed.
    pub total_blocked_by: u64,
    /// Its label names (the first 50), for the issue route.
    pub labels: Vec<String>,
}

/// A repo the credential can see, as polled.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PolledRepo {
    /// The default branch's name and tip, when it has one.
    pub default_branch: Option<(String, String)>,
    pub dispatch: Vec<PolledIssue>,
    pub research: Vec<PolledIssue>,
    pub recover: Vec<PolledIssue>,
    pub failed: Vec<PolledIssue>,
    pub in_progress: Vec<PolledIssue>,
}

/// What a poll learned about one repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Polled {
    Repo(PolledRepo),
    /// The credential cannot see it (R-POL-5).
    Unreachable,
    /// GitHub answered for the others but not this one, in words gale wrote.
    Failed(String),
}

/// An issue somewhere: `owner/name` and its number.
pub type IssueRef = (String, u64);

/// A native blocker: where it is and whether it is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeBlocker {
    pub repo: String,
    pub number: u64,
    pub open: bool,
}

/// What a `Refs` query learned.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Resolved {
    /// Per asked state: `Some(open)`, or `None` when gale cannot see it.
    pub states: Vec<Option<bool>>,
    /// Per asked issue: its native blockers, or `None` when unseen.
    pub blockers: Vec<Option<Vec<NativeBlocker>>>,
}

/// An issue whose touch-set gale needs (R-RUN-2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TouchAsk {
    /// `owner/name`.
    pub repo: String,
    pub number: u64,
    /// The head branch its open PR would be from.
    pub branch: String,
}

/// What a `Touches` query learned of one issue.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Touched {
    /// Its body; `None` when gale cannot see the issue.
    pub body: Option<String>,
    /// The changed files of its open PR from the asked branch, if any.
    pub pr_files: Vec<String>,
}

const ISSUE_FIELDS: &str = "totalCount nodes { number title updatedAt body labels(first: 50) { nodes { name } } issueDependenciesSummary { blockedBy totalBlockedBy } }";

fn split_repo(repo: &str) -> (&str, &str) {
    repo.split_once('/').unwrap_or((repo, ""))
}

/// The `Poll` query and its variables for one batch.
fn poll_query(targets: &[PollTarget]) -> (String, serde_json::Map<String, Value>) {
    let mut params = Vec::new();
    let mut body = String::new();
    let mut vars = serde_json::Map::new();
    for (i, t) in targets.iter().enumerate() {
        let (owner, name) = split_repo(&t.repo);
        params.push(format!("$o{i}: String!, $n{i}: String!"));
        vars.insert(format!("o{i}"), owner.into());
        vars.insert(format!("n{i}"), name.into());
        body.push_str(&format!(
            " c{i}: repository(owner: $o{i}, name: $n{i}) {{ defaultBranchRef {{ name target {{ oid }} }}"
        ));
        if let Some(lists) = &t.lists {
            for (field, var, labels) in [
                ("dispatch", "d", &lists.dispatch),
                ("research", "r", &lists.research),
                ("recover", "t", &lists.recover),
                ("failed", "f", &lists.failed),
                ("in_progress", "w", &lists.in_progress),
            ] {
                params.push(format!("${var}{i}: [String!]"));
                vars.insert(format!("{var}{i}"), json!(labels));
                body.push_str(&format!(
                    " {field}: issues(states: OPEN, labels: ${var}{i}, first: {LIST_FIRST}, \
                     orderBy: {{field: UPDATED_AT, direction: DESC}}) {{ {ISSUE_FIELDS} }}"
                ));
            }
        }
        body.push_str(" }");
    }
    (
        format!("query Poll({}) {{{body} }}", params.join(", ")),
        vars,
    )
}

fn parse_issues(v: &Value) -> Vec<PolledIssue> {
    v["nodes"]
        .as_array()
        .map(|nodes| {
            nodes
                .iter()
                .filter_map(|n| {
                    Some(PolledIssue {
                        number: n["number"].as_u64()?,
                        title: n["title"].as_str().unwrap_or_default().to_owned(),
                        updated_at: n["updatedAt"].as_str().unwrap_or_default().to_owned(),
                        body: n["body"].as_str().unwrap_or_default().to_owned(),
                        blocked_by: n["issueDependenciesSummary"]["blockedBy"]
                            .as_u64()
                            .unwrap_or(0),
                        total_blocked_by: n["issueDependenciesSummary"]["totalBlockedBy"]
                            .as_u64()
                            .unwrap_or(0),
                        labels: n["labels"]["nodes"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|l| l["name"].as_str().map(str::to_owned))
                            .collect(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The GraphQL errors' types for each top-level alias.
fn error_types(errors: &Value) -> std::collections::HashMap<String, String> {
    errors
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let alias = e["path"].as_array()?.first()?.as_str()?.to_owned();
            let kind = e["type"].as_str().unwrap_or("ERROR").to_owned();
            Some((alias, kind))
        })
        .collect()
}

/// A null alias: unreachable when GitHub says it cannot find it or may not
/// show it.
fn unseen(alias: &str, types: &std::collections::HashMap<String, String>) -> Polled {
    match types.get(alias).map(String::as_str) {
        Some("NOT_FOUND" | "FORBIDDEN") => Polled::Unreachable,
        Some(other) => Polled::Failed(format!("GitHub answered {other}")),
        None => Polled::Failed("GitHub did not answer for it".into()),
    }
}

/// Colour and description of `agent-startup-failed` when gale creates it.
const STARTUP_FAILED_COLOR: &str = "b60205";
const STARTUP_FAILED_DESCRIPTION: &str =
    "gale could not start a Run for this issue; fix the cause, then Retry";

impl GitHub {
    /// Sends one REST request; its status, or why it got none.
    async fn rest(
        &self,
        token: &Secret,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<StatusCode, String> {
        let mut req = self
            .http
            .request(method, format!("{}{path}", self.api))
            .bearer_auth(token.expose())
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28");
        if let Some(body) = body {
            req = req.json(&body);
        }
        match req.send().await {
            Ok(res) => Ok(res.status()),
            Err(e) if e.is_timeout() => Err("GitHub did not answer".into()),
            Err(_) => Err("could not reach GitHub".into()),
        }
    }

    /// Swaps `agent-startup-failed` onto issue `number` of `repo`
    /// (`owner/name`) after a Startup failure (ADR 0002), the only label
    /// gale ever writes: it creates the label if `repo` lacks it, adds it,
    /// then takes `remove` off (labels the issue does not carry are fine).
    /// The error is a sentence gale wrote.
    pub async fn swap_startup_failed(
        &self,
        token: &Secret,
        repo: &str,
        number: u64,
        remove: &[String],
    ) -> Result<(), String> {
        let label = crate::spindrift::STARTUP_FAILED_LABEL;
        let created = self
            .rest(
                token,
                reqwest::Method::POST,
                &format!("/repos/{repo}/labels"),
                Some(json!({
                    "name": label,
                    "color": STARTUP_FAILED_COLOR,
                    "description": STARTUP_FAILED_DESCRIPTION,
                })),
            )
            .await?;
        // 422: it exists already.
        if !created.is_success() && created != StatusCode::UNPROCESSABLE_ENTITY {
            return Err(format!(
                "GitHub answered {} creating the label",
                created.as_u16()
            ));
        }
        let added = self
            .rest(
                token,
                reqwest::Method::POST,
                &format!("/repos/{repo}/issues/{number}/labels"),
                Some(json!({ "labels": [label] })),
            )
            .await?;
        if !added.is_success() {
            return Err(format!(
                "GitHub answered {} adding the label",
                added.as_u16()
            ));
        }
        for old in remove {
            let removed = self
                .rest(
                    token,
                    reqwest::Method::DELETE,
                    &format!("/repos/{repo}/issues/{number}/labels/{}", encode_path(old)),
                    None,
                )
                .await?;
            if !removed.is_success() && removed != StatusCode::NOT_FOUND {
                return Err(format!(
                    "GitHub answered {} removing {old}",
                    removed.as_u16()
                ));
            }
        }
        Ok(())
    }

    /// Retry (R-RUN-6): puts issue `number` of `repo` back on the Queue's
    /// eligible label `add`, then takes `remove` off (labels the issue does
    /// not carry are fine). The Operator's control, not gale's own label
    /// (ADR 0002). The error is a sentence gale wrote.
    pub async fn relabel(
        &self,
        token: &Secret,
        repo: &str,
        number: u64,
        add: &str,
        remove: &[String],
    ) -> Result<(), String> {
        let added = self
            .rest(
                token,
                reqwest::Method::POST,
                &format!("/repos/{repo}/issues/{number}/labels"),
                Some(json!({ "labels": [add] })),
            )
            .await?;
        if !added.is_success() {
            return Err(format!("GitHub answered {} adding {add}", added.as_u16()));
        }
        for old in remove {
            let removed = self
                .rest(
                    token,
                    reqwest::Method::DELETE,
                    &format!("/repos/{repo}/issues/{number}/labels/{}", encode_path(old)),
                    None,
                )
                .await?;
            if !removed.is_success() && removed != StatusCode::NOT_FOUND {
                return Err(format!(
                    "GitHub answered {} removing {old}",
                    removed.as_u16()
                ));
            }
        }
        Ok(())
    }

    /// Sends one GraphQL query; the answer's `data` and `errors`.
    async fn graphql(
        &self,
        token: &Secret,
        query: String,
        variables: serde_json::Map<String, Value>,
    ) -> Result<(Value, Value), QueryError> {
        let res = self
            .http
            .post(format!("{}/graphql", self.api))
            .bearer_auth(token.expose())
            .json(&json!({ "query": query, "variables": variables }))
            .send()
            .await;
        let res = match res {
            Ok(res) => res,
            Err(e) if e.is_timeout() => {
                return Err(QueryError::Failed("GitHub did not answer".into()));
            }
            Err(_) => return Err(QueryError::Failed("could not reach GitHub".into())),
        };
        match res.status() {
            StatusCode::UNAUTHORIZED => return Err(QueryError::Rejected),
            s if !s.is_success() => {
                return Err(QueryError::Failed(format!(
                    "GitHub answered {}",
                    s.as_u16()
                )));
            }
            _ => {}
        }
        let mut doc: Value = res
            .json()
            .await
            .map_err(|_| QueryError::Failed("GitHub's answer was not JSON".into()))?;
        let data = doc["data"].take();
        let errors = doc["errors"].take();
        if !data.is_object() {
            let why = errors[0]["message"]
                .as_str()
                .map(|m| m.chars().take(200).collect::<String>())
                .unwrap_or_else(|| "no data".into());
            return Err(QueryError::Failed(format!("GitHub's answer had {why}")));
        }
        Ok((data, errors))
    }

    /// Polls `targets` (R-POL-1, R-POL-2): one `Poll` query per
    /// [`POLL_BATCH`] or fewer, one after another. The answer is in the
    /// same order as `targets`.
    pub async fn poll(
        &self,
        token: &Secret,
        targets: &[PollTarget],
    ) -> Result<Vec<Polled>, QueryError> {
        let mut out = Vec::with_capacity(targets.len());
        for batch in targets.chunks(POLL_BATCH) {
            let (query, vars) = poll_query(batch);
            let (data, errors) = self.graphql(token, query, vars).await?;
            let types = error_types(&errors);
            for (i, t) in batch.iter().enumerate() {
                let alias = format!("c{i}");
                let repo = &data[&alias];
                if repo.is_null() {
                    out.push(unseen(&alias, &types));
                    continue;
                }
                let branch = &repo["defaultBranchRef"];
                let default_branch =
                    match (branch["name"].as_str(), branch["target"]["oid"].as_str()) {
                        (Some(name), Some(oid)) => Some((name.to_owned(), oid.to_owned())),
                        _ => None,
                    };
                let list = |field: &str| {
                    if t.lists.is_some() {
                        parse_issues(&repo[field])
                    } else {
                        Vec::new()
                    }
                };
                out.push(Polled::Repo(PolledRepo {
                    default_branch,
                    dispatch: list("dispatch"),
                    research: list("research"),
                    recover: list("recover"),
                    failed: list("failed"),
                    in_progress: list("in_progress"),
                }));
            }
        }
        Ok(out)
    }

    /// Resolves issues' states (body-declared blockers) and native blockers
    /// (to name them) with aliased `Refs` queries, [`REFS_BATCH`] issues
    /// per query (R-POL-3).
    pub async fn resolve(
        &self,
        token: &Secret,
        states: &[IssueRef],
        blockers: &[IssueRef],
    ) -> Result<Resolved, QueryError> {
        let asks: Vec<(bool, &IssueRef)> = states
            .iter()
            .map(|r| (true, r))
            .chain(blockers.iter().map(|r| (false, r)))
            .collect();
        let mut out = Resolved::default();
        for batch in asks.chunks(REFS_BATCH) {
            let mut params = Vec::new();
            let mut body = String::new();
            let mut vars = serde_json::Map::new();
            let (mut x, mut b) = (0, 0);
            let mut aliases = Vec::new();
            for (is_state, (repo, number)) in batch {
                let (owner, name) = split_repo(repo);
                let (p, j) = if *is_state {
                    ("x", &mut x)
                } else {
                    ("b", &mut b)
                };
                let fields = if *is_state {
                    "state".to_owned()
                } else {
                    format!(
                        "blockedBy(first: {BLOCKERS_FIRST}) {{ nodes {{ number state repository {{ nameWithOwner }} }} }}"
                    )
                };
                params.push(format!(
                    "${p}o{j}: String!, ${p}n{j}: String!, ${p}k{j}: Int!"
                ));
                vars.insert(format!("{p}o{j}"), owner.into());
                vars.insert(format!("{p}n{j}"), name.into());
                vars.insert(format!("{p}k{j}"), (*number).into());
                body.push_str(&format!(
                    " {p}{j}: repository(owner: ${p}o{j}, name: ${p}n{j}) {{ issue(number: ${p}k{j}) {{ {fields} }} }}"
                ));
                aliases.push((*is_state, format!("{p}{j}")));
                *j += 1;
            }
            let query = format!("query Refs({}) {{{body} }}", params.join(", "));
            let (data, _) = self.graphql(token, query, vars).await?;
            for (is_state, alias) in aliases {
                let issue = &data[&alias]["issue"];
                if is_state {
                    out.states
                        .push(issue["state"].as_str().map(|s| s == "OPEN"));
                } else {
                    out.blockers
                        .push(issue["blockedBy"]["nodes"].as_array().map(|nodes| {
                            nodes
                                .iter()
                                .filter_map(|n| {
                                    Some(NativeBlocker {
                                        repo: n["repository"]["nameWithOwner"].as_str()?.to_owned(),
                                        number: n["number"].as_u64()?,
                                        open: n["state"].as_str() == Some("OPEN"),
                                    })
                                })
                                .collect()
                        }));
                }
            }
        }
        Ok(out)
    }

    /// Each issue's body and its open PR's changed files (R-RUN-2), with
    /// aliased `Touches` queries of [`TOUCHES_BATCH`] issues each. The
    /// answer is in the same order as `asks`; `None` for a repo gale
    /// cannot see.
    pub async fn touches(
        &self,
        token: &Secret,
        asks: &[TouchAsk],
    ) -> Result<Vec<Option<Touched>>, QueryError> {
        let mut out = Vec::with_capacity(asks.len());
        for batch in asks.chunks(TOUCHES_BATCH) {
            let mut params = Vec::new();
            let mut body = String::new();
            let mut vars = serde_json::Map::new();
            for (j, ask) in batch.iter().enumerate() {
                let (owner, name) = split_repo(&ask.repo);
                params.push(format!(
                    "$o{j}: String!, $n{j}: String!, $k{j}: Int!, $h{j}: String!"
                ));
                vars.insert(format!("o{j}"), owner.into());
                vars.insert(format!("n{j}"), name.into());
                vars.insert(format!("k{j}"), ask.number.into());
                vars.insert(format!("h{j}"), ask.branch.clone().into());
                body.push_str(&format!(
                    " t{j}: repository(owner: $o{j}, name: $n{j}) {{ issue(number: $k{j}) {{ body }} \
                     pullRequests(headRefName: $h{j}, states: OPEN, first: 1) {{ nodes {{ \
                     files(first: {PR_FILES_FIRST}) {{ nodes {{ path }} }} }} }} }}"
                ));
            }
            let query = format!("query Touches({}) {{{body} }}", params.join(", "));
            let (data, _) = self.graphql(token, query, vars).await?;
            for j in 0..batch.len() {
                let repo = &data[&format!("t{j}")];
                if repo.is_null() {
                    out.push(None);
                    continue;
                }
                out.push(Some(Touched {
                    body: repo["issue"]["body"].as_str().map(str::to_owned),
                    pr_files: repo["pullRequests"]["nodes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .flat_map(|pr| pr["files"]["nodes"].as_array().into_iter().flatten())
                        .filter_map(|f| f["path"].as_str().map(str::to_owned))
                        .collect(),
                }));
            }
        }
        Ok(out)
    }

    /// Whether the credential can see each repo (`owner/name`), with
    /// `Reach` queries of [`POLL_BATCH`] repos each: how an Unreachable
    /// Consumer clears without being polled.
    pub async fn reachable(
        &self,
        token: &Secret,
        repos: &[String],
    ) -> Result<Vec<Option<bool>>, QueryError> {
        let mut out = Vec::new();
        for batch in repos.chunks(POLL_BATCH) {
            let mut params = Vec::new();
            let mut body = String::new();
            let mut vars = serde_json::Map::new();
            for (i, repo) in batch.iter().enumerate() {
                let (owner, name) = split_repo(repo);
                params.push(format!("$o{i}: String!, $n{i}: String!"));
                vars.insert(format!("o{i}"), owner.into());
                vars.insert(format!("n{i}"), name.into());
                body.push_str(&format!(
                    " c{i}: repository(owner: $o{i}, name: $n{i}) {{ id }}"
                ));
            }
            let query = format!("query Reach({}) {{{body} }}", params.join(", "));
            let (data, errors) = self.graphql(token, query, vars).await?;
            let types = error_types(&errors);
            for i in 0..batch.len() {
                let alias = format!("c{i}");
                out.push(if !data[&alias].is_null() {
                    Some(true)
                } else {
                    match unseen(&alias, &types) {
                        Polled::Unreachable => Some(false),
                        _ => None,
                    }
                });
            }
        }
        Ok(out)
    }
}

/// Percent-encodes `text` as one URL path segment (a label name may hold
/// spaces, `/` or `:`).
fn encode_path(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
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
