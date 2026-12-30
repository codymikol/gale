//! A fake GitHub API on a loopback port, and a fake `gh` for Commands.
//!
//! The fake answers `GET /rate_limit`: 200 for a token it accepts (with an
//! expiration header when one is set), 401 for any other. It also answers
//! gale's three GraphQL queries (`POST /graphql`), told apart by operation
//! name and read through their variables, from repos and issues a test
//! sets up:
//!
//! - `Poll`: per repo `i`, `o{i}`/`n{i}` and, when gale knows its labels,
//!   `d{i}`/`r{i}`/`t{i}` (dispatch, research, recover trigger), answered
//!   as `c{i} { defaultBranchRef, dispatch, research, recover }`;
//! - `Refs`: `x{j}` (`xo/xn/xk`: an issue's state) and `b{j}` (`bo/bn/bk`:
//!   an issue's native blockers);
//! - `Reach`: `c{i} { id }`;
//! - `Touches`: `t{j}` (`o/n/k/h`: an issue's body and the changed files of
//!   the open PR from branch `h`).
//!
//! A repo the fake does not know, or has hidden, is `null` with a
//! `NOT_FOUND` error, as GitHub answers a repo a token cannot see.
//!
//! The only REST writes gale makes are label swaps (ADR 0002), and the fake
//! answers them as GitHub does: `POST /repos/{o}/{r}/labels` (201, or 422
//! when the label exists), `POST /repos/{o}/{r}/issues/{n}/labels` (adds,
//! creating unknown labels) and `DELETE /repos/{o}/{r}/issues/{n}/labels/{l}`
//! (404 when the issue does not carry it).

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::{Path as UrlPath, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::IntoResponse;
use axum::routing::{delete, get, post};
use serde_json::{Value, json};

/// The token the fake `gh` prints and the fake GitHub accepts by default.
pub const TOKEN: &str = "gho_fake-test-token";

/// An issue on the fake GitHub.
#[derive(Debug, Clone)]
pub struct FakeIssue {
    pub number: u64,
    pub title: String,
    pub labels: Vec<String>,
    pub body: String,
    pub open: bool,
    pub updated_at: String,
    /// Native "blocked by" links: `(owner/name, number)`.
    pub blocked_by: Vec<(String, u64)>,
}

impl FakeIssue {
    pub fn new(number: u64, title: &str) -> FakeIssue {
        FakeIssue {
            number,
            title: title.into(),
            labels: Vec::new(),
            body: String::new(),
            open: true,
            updated_at: "2026-12-20T10:00:00Z".into(),
            blocked_by: Vec::new(),
        }
    }

    pub fn label(mut self, label: &str) -> FakeIssue {
        self.labels.push(label.into());
        self
    }

    pub fn body(mut self, body: &str) -> FakeIssue {
        self.body = body.into();
        self
    }

    pub fn closed(mut self) -> FakeIssue {
        self.open = false;
        self
    }

    pub fn blocked_by(mut self, repo: &str, number: u64) -> FakeIssue {
        self.blocked_by.push((repo.into(), number));
        self
    }
}

#[derive(Debug, Clone, Default)]
struct FakeRepo {
    hidden: bool,
    oid: Option<String>,
    issues: Vec<FakeIssue>,
    /// Open PRs: head branch and changed files.
    pulls: Vec<(String, Vec<String>)>,
    /// The repo's labels, as created through the API.
    labels: Vec<String>,
}

/// One GraphQL query the fake answered: its operation name and variables.
#[derive(Debug, Clone)]
pub struct Query {
    pub op: String,
    pub variables: Value,
}

impl Query {
    /// The repos (`owner/name`) a `Poll` or `Reach` query asked about.
    pub fn repos(&self) -> Vec<String> {
        (0..)
            .map_while(|i| {
                let o = self.variables.get(format!("o{i}"))?.as_str()?;
                let n = self.variables.get(format!("n{i}"))?.as_str()?;
                Some(format!("{o}/{n}"))
            })
            .collect()
    }
}

/// The GitHub App the fake knows, when a test set one up.
struct FakeApp {
    id: u64,
    slug: String,
    /// The fixture key's public half (PKCS#1 `RSAPublicKey` DER).
    public_key: Vec<u8>,
    /// Installations: id -> owner.
    installations: Vec<(u64, String)>,
    /// Whether minting fails (500).
    failing: bool,
    minted: u64,
}

#[derive(Default)]
struct Inner {
    accepted: HashSet<String>,
    /// Installation tokens see only their owner's repos.
    scoped: HashMap<String, String>,
    app: Option<FakeApp>,
    expiration: Option<String>,
    /// Every token sent, in order.
    seen: Vec<String>,
    repos: HashMap<String, FakeRepo>,
    queries: Vec<Query>,
    /// Every REST write, as `METHOD path`.
    writes: Vec<String>,
    /// Whether REST writes fail (502), as when GitHub is down.
    failing_writes: bool,
    /// Whether `Refs` queries fail (502).
    failing_refs: bool,
    failing_polls: bool,
    /// Whether every request fails (502).
    failing_all: bool,
}

#[derive(Clone)]
pub struct FakeGitHub {
    pub url: String,
    inner: Arc<Mutex<Inner>>,
}

impl FakeGitHub {
    pub async fn start() -> FakeGitHub {
        let inner = Arc::new(Mutex::new(Inner::default()));
        inner.lock().unwrap().accepted.insert(TOKEN.to_owned());
        let app = Router::new()
            .route("/rate_limit", get(rate_limit))
            .route("/graphql", post(graphql))
            .route("/app", get(get_app))
            .route("/app/installations", get(installations))
            .route("/app/installations/{id}/access_tokens", post(access_tokens))
            .route("/repos/{owner}/{name}/labels", post(create_label))
            .route(
                "/repos/{owner}/{name}/issues/{number}/labels",
                post(add_labels),
            )
            .route(
                "/repos/{owner}/{name}/issues/{number}/labels/{label}",
                delete(remove_label),
            )
            .layer(from_fn_with_state(inner.clone(), outage))
            .with_state(inner.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        FakeGitHub { url, inner }
    }

    pub fn accept(&self, token: &str) {
        self.inner.lock().unwrap().accepted.insert(token.to_owned());
    }

    pub fn reject(&self, token: &str) {
        self.inner.lock().unwrap().accepted.remove(token);
    }

    /// Sends `github-authentication-token-expiration: <text>` from now on.
    pub fn expiration(&self, text: &str) {
        self.inner.lock().unwrap().expiration = Some(text.to_owned());
    }

    /// The tokens sent so far.
    pub fn seen(&self) -> Vec<String> {
        self.inner.lock().unwrap().seen.clone()
    }

    /// Makes `owner/name` visible, with no issues yet.
    pub fn repo(&self, repo: &str) {
        self.inner
            .lock()
            .unwrap()
            .repos
            .entry(repo.to_owned())
            .or_default();
    }

    /// The default branch's tip GitHub reports for `repo`.
    pub fn set_oid(&self, repo: &str, oid: &str) {
        let mut inner = self.inner.lock().unwrap();
        inner.repos.entry(repo.to_owned()).or_default().oid = Some(oid.to_owned());
    }

    /// Adds `issue` to `repo`, replacing any with its number.
    pub fn issue(&self, repo: &str, issue: FakeIssue) {
        let mut inner = self.inner.lock().unwrap();
        let r = inner.repos.entry(repo.to_owned()).or_default();
        r.issues.retain(|i| i.number != issue.number);
        r.issues.push(issue);
    }

    /// Opens a PR in `repo` from `branch` that changes `files`, replacing
    /// any from that branch.
    pub fn pull(&self, repo: &str, branch: &str, files: &[&str]) {
        let mut inner = self.inner.lock().unwrap();
        let r = inner.repos.entry(repo.to_owned()).or_default();
        r.pulls.retain(|(b, _)| b != branch);
        r.pulls.push((
            branch.to_owned(),
            files.iter().map(|f| f.to_string()).collect(),
        ));
    }

    /// Whether the credential can see `repo`.
    pub fn set_hidden(&self, repo: &str, hidden: bool) {
        let mut inner = self.inner.lock().unwrap();
        inner.repos.entry(repo.to_owned()).or_default().hidden = hidden;
    }

    /// Every GraphQL query answered so far.
    pub fn queries(&self) -> Vec<Query> {
        self.inner.lock().unwrap().queries.clone()
    }

    /// The labels `issue` of `repo` carries now.
    pub fn labels_of(&self, repo: &str, issue: u64) -> Vec<String> {
        let inner = self.inner.lock().unwrap();
        inner
            .repos
            .get(repo)
            .and_then(|r| r.issues.iter().find(|i| i.number == issue))
            .map(|i| i.labels.clone())
            .unwrap_or_default()
    }

    /// The labels `repo` has (created through the API).
    pub fn repo_labels(&self, repo: &str) -> Vec<String> {
        let inner = self.inner.lock().unwrap();
        inner
            .repos
            .get(repo)
            .map(|r| r.labels.clone())
            .unwrap_or_default()
    }

    /// Every REST write so far, as `METHOD path`.
    pub fn writes(&self) -> Vec<String> {
        self.inner.lock().unwrap().writes.clone()
    }

    /// Forgets the queries answered so far.
    pub fn clear_queries(&self) {
        self.inner.lock().unwrap().queries.clear();
    }

    /// Sets up a GitHub App `id` (named `slug`) whose key is
    /// [`APP_KEY_PEM`], with no installations yet.
    pub fn app(&self, id: u64, slug: &str) {
        use ring::signature::KeyPair;
        let der = pem_der(APP_KEY_PEM);
        let pair = ring::signature::RsaKeyPair::from_der(&der).unwrap();
        self.inner.lock().unwrap().app = Some(FakeApp {
            id,
            slug: slug.into(),
            public_key: pair.public_key().as_ref().to_vec(),
            installations: Vec::new(),
            failing: false,
            minted: 0,
        });
    }

    /// Installs the App for `owner`; returns the installation id.
    pub fn install(&self, owner: &str) -> u64 {
        let mut inner = self.inner.lock().unwrap();
        let app = inner.app.as_mut().expect("an App");
        let id = 1000 + app.installations.len() as u64 + 1;
        app.installations.push((id, owner.into()));
        id
    }

    /// Makes every REST write fail with 502 (or work again).
    pub fn fail_writes(&self, failing: bool) {
        self.inner.lock().unwrap().failing_writes = failing;
    }

    /// Makes every `Refs` query fail with 502 (or work again).
    pub fn fail_refs(&self, failing: bool) {
        self.inner.lock().unwrap().failing_refs = failing;
    }

    /// Makes every `Poll` query fail with 502 (or work again).
    pub fn fail_polls(&self, failing: bool) {
        self.inner.lock().unwrap().failing_polls = failing;
    }

    /// Makes every request fail with 502 (or work again).
    pub fn fail_all(&self, failing: bool) {
        self.inner.lock().unwrap().failing_all = failing;
    }

    /// Makes minting installation tokens fail (or work again).
    pub fn fail_mints(&self, failing: bool) {
        self.inner
            .lock()
            .unwrap()
            .app
            .as_mut()
            .expect("an App")
            .failing = failing;
    }

    /// How many installation tokens the fake has minted.
    pub fn minted(&self) -> u64 {
        self.inner
            .lock()
            .unwrap()
            .app
            .as_ref()
            .map_or(0, |a| a.minted)
    }
}

async fn outage(
    State(inner): State<Arc<Mutex<Inner>>>,
    request: Request,
    next: Next,
) -> axum::response::Response {
    if inner.lock().unwrap().failing_all {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    next.run(request).await
}

/// The fixture GitHub App private key (PKCS#1 PEM, as GitHub hands it out).
pub const APP_KEY_PEM: &str = include_str!("../fixtures/github/app-key.pem");

fn pem_der(pem: &str) -> Vec<u8> {
    use base64::Engine;
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    base64::engine::general_purpose::STANDARD
        .decode(body)
        .unwrap()
}

/// Checks an App JWT: RS256 by the App's key, `iss` = its id, unexpired.
fn verify_jwt(app: &FakeApp, jwt: &str) -> bool {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let mut parts = jwt.split('.');
    let (Some(h), Some(p), Some(s), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let Ok(sig) = b64.decode(s) else {
        return false;
    };
    let key = ring::signature::UnparsedPublicKey::new(
        &ring::signature::RSA_PKCS1_2048_8192_SHA256,
        &app.public_key,
    );
    if key.verify(format!("{h}.{p}").as_bytes(), &sig).is_err() {
        return false;
    }
    let decode = |part: &str| -> Value {
        b64.decode(part)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    };
    let (header, claims) = (decode(h), decode(p));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let iss_ok = claims["iss"].as_str() == Some(app.id.to_string().as_str())
        || claims["iss"].as_u64() == Some(app.id);
    header["alg"] == "RS256"
        && iss_ok
        && claims["exp"]
            .as_i64()
            .is_some_and(|e| e > now && e - now <= 600)
        && claims["iat"].as_i64().is_some_and(|i| i <= now)
}

/// The App, when the request carries a JWT it accepts.
fn app_auth<'a>(inner: &'a mut Inner, headers: &HeaderMap) -> Option<&'a mut FakeApp> {
    let jwt = bearer(headers);
    inner.seen.push(jwt.clone());
    let app = inner.app.as_mut()?;
    verify_jwt(app, &jwt).then_some(app)
}

fn unauthorized() -> axum::response::Response {
    (
        StatusCode::UNAUTHORIZED,
        r#"{"message":"A JSON web token could not be decoded"}"#,
    )
        .into_response()
}

async fn get_app(
    State(inner): State<Arc<Mutex<Inner>>>,
    headers: HeaderMap,
) -> axum::response::Response {
    let mut inner = inner.lock().unwrap();
    let Some(app) = app_auth(&mut inner, &headers) else {
        return unauthorized();
    };
    (
        StatusCode::OK,
        json!({"id": app.id, "slug": app.slug}).to_string(),
    )
        .into_response()
}

async fn installations(
    State(inner): State<Arc<Mutex<Inner>>>,
    headers: HeaderMap,
) -> axum::response::Response {
    let mut inner = inner.lock().unwrap();
    let Some(app) = app_auth(&mut inner, &headers) else {
        return unauthorized();
    };
    let list: Vec<Value> = app
        .installations
        .iter()
        .map(|(id, owner)| json!({"id": id, "account": {"login": owner}}))
        .collect();
    (StatusCode::OK, Value::Array(list).to_string()).into_response()
}

async fn access_tokens(
    State(inner): State<Arc<Mutex<Inner>>>,
    axum::extract::Path(id): axum::extract::Path<u64>,
    headers: HeaderMap,
) -> axum::response::Response {
    let mut guard = inner.lock().unwrap();
    let inner = &mut *guard;
    let Some(app) = app_auth(inner, &headers) else {
        return unauthorized();
    };
    if app.failing {
        return (StatusCode::INTERNAL_SERVER_ERROR, "{}").into_response();
    }
    let Some((_, owner)) = app.installations.iter().find(|(i, _)| *i == id).cloned() else {
        return (StatusCode::NOT_FOUND, r#"{"message":"Not Found"}"#).into_response();
    };
    app.minted += 1;
    let token = format!("ghs_fake-{id}-{}", app.minted);
    inner.accepted.insert(token.clone());
    inner.scoped.insert(token.clone(), owner);
    (
        StatusCode::CREATED,
        json!({"token": token, "expires_at": "2099-01-01T00:00:00Z"}).to_string(),
    )
        .into_response()
}

fn bearer(headers: &HeaderMap) -> String {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default()
        .to_owned()
}

async fn rate_limit(
    State(inner): State<Arc<Mutex<Inner>>>,
    headers: HeaderMap,
) -> axum::response::Response {
    let token = bearer(&headers);
    let mut inner = inner.lock().unwrap();
    inner.seen.push(token.clone());
    if !inner.accepted.contains(&token) {
        return (StatusCode::UNAUTHORIZED, r#"{"message":"Bad credentials"}"#).into_response();
    }
    let mut res = (
        StatusCode::OK,
        r#"{"resources":{"core":{"limit":5000,"remaining":4990},"graphql":{"limit":5000,"remaining":4900}}}"#,
    )
        .into_response();
    if let Some(e) = &inner.expiration {
        res.headers_mut()
            .insert("github-authentication-token-expiration", e.parse().unwrap());
    }
    res
}

async fn graphql(
    State(inner): State<Arc<Mutex<Inner>>>,
    headers: HeaderMap,
    body: String,
) -> axum::response::Response {
    let token = bearer(&headers);
    let mut inner = inner.lock().unwrap();
    inner.seen.push(token.clone());
    if !inner.accepted.contains(&token) {
        return (StatusCode::UNAUTHORIZED, r#"{"message":"Bad credentials"}"#).into_response();
    }
    let req: Value = serde_json::from_str(&body).unwrap();
    let query = req["query"].as_str().unwrap_or_default();
    let op = query
        .trim_start()
        .strip_prefix("query ")
        .and_then(|q| q.split(|c: char| !c.is_alphanumeric()).next())
        .unwrap_or_default()
        .to_owned();
    let vars = req["variables"].clone();
    inner.queries.push(Query {
        op: op.clone(),
        variables: vars.clone(),
    });
    if (inner.failing_refs && op == "Refs") || (inner.failing_polls && op == "Poll") {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    let mut data = serde_json::Map::new();
    let mut errors = Vec::new();
    let s = |k: String| vars.get(&k).and_then(Value::as_str).map(str::to_owned);
    let scope = inner.scoped.get(&token).cloned();
    let visible = |repo: &str| {
        let in_scope = scope
            .as_deref()
            .is_none_or(|owner| repo.split('/').next() == Some(owner));
        inner.repos.get(repo).filter(|r| !r.hidden && in_scope)
    };
    let not_found = |alias: &str, repo: &str| {
        json!({"type": "NOT_FOUND", "path": [alias],
               "message": format!("Could not resolve to a Repository with the name '{repo}'.")})
    };
    match op.as_str() {
        "Poll" | "Reach" => {
            for i in 0.. {
                let (Some(o), Some(n)) = (s(format!("o{i}")), s(format!("n{i}"))) else {
                    break;
                };
                let name = format!("{o}/{n}");
                let alias = format!("c{i}");
                let Some(repo) = visible(&name) else {
                    data.insert(alias.clone(), Value::Null);
                    errors.push(not_found(&alias, &name));
                    continue;
                };
                if op == "Reach" {
                    data.insert(alias, json!({"id": format!("R_{name}")}));
                    continue;
                }
                let mut out = serde_json::Map::new();
                out.insert(
                    "defaultBranchRef".into(),
                    match &repo.oid {
                        Some(oid) => json!({"name": "main", "target": {"oid": oid}}),
                        None => Value::Null,
                    },
                );
                for (field, var) in [
                    ("dispatch", "d"),
                    ("research", "r"),
                    ("recover", "t"),
                    ("failed", "f"),
                    ("in_progress", "w"),
                ] {
                    let Some(labels) = vars.get(format!("{var}{i}")).and_then(Value::as_array)
                    else {
                        continue;
                    };
                    let labels: Vec<&str> = labels.iter().filter_map(Value::as_str).collect();
                    let mut issues: Vec<&FakeIssue> = repo
                        .issues
                        .iter()
                        .filter(|is| {
                            // GitHub matches a label whatever its case.
                            is.open
                                && is
                                    .labels
                                    .iter()
                                    .any(|l| labels.iter().any(|q| l.eq_ignore_ascii_case(q)))
                        })
                        .collect();
                    issues.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
                    let nodes: Vec<Value> = issues
                        .iter()
                        .take(50)
                        .map(|is| {
                            let open = is
                                .blocked_by
                                .iter()
                                .filter(|(r, k)| is_open(&inner.repos, r, *k))
                                .count();
                            json!({
                                "number": is.number,
                                "title": is.title,
                                "updatedAt": is.updated_at,
                                "body": is.body,
                                "labels": {"nodes": is.labels.iter()
                                    .map(|l| json!({"name": l})).collect::<Vec<_>>()},
                                "issueDependenciesSummary": {
                                    "blockedBy": open,
                                    "totalBlockedBy": is.blocked_by.len(),
                                },
                            })
                        })
                        .collect();
                    out.insert(
                        field.into(),
                        json!({"totalCount": issues.len(), "nodes": nodes}),
                    );
                }
                data.insert(alias, Value::Object(out));
            }
        }
        "Refs" => {
            for (prefix, kind) in [("x", "state"), ("b", "blockers")] {
                for j in 0.. {
                    let (Some(o), Some(n)) =
                        (s(format!("{prefix}o{j}")), s(format!("{prefix}n{j}")))
                    else {
                        break;
                    };
                    let k = vars[format!("{prefix}k{j}")].as_u64().unwrap();
                    let name = format!("{o}/{n}");
                    let alias = format!("{prefix}{j}");
                    let Some(repo) = visible(&name) else {
                        data.insert(alias.clone(), Value::Null);
                        errors.push(not_found(&alias, &name));
                        continue;
                    };
                    let issue = repo.issues.iter().find(|i| i.number == k);
                    let value = match (issue, kind) {
                        (None, _) => json!({"issue": null}),
                        (Some(i), "state") => {
                            json!({"issue": {"state": if i.open { "OPEN" } else { "CLOSED" }}})
                        }
                        (Some(i), _) => {
                            let nodes: Vec<Value> = i
                                .blocked_by
                                .iter()
                                .map(|(r, k)| {
                                    json!({
                                        "number": k,
                                        "state": if is_open(&inner.repos, r, *k) { "OPEN" } else { "CLOSED" },
                                        "repository": {"nameWithOwner": r},
                                    })
                                })
                                .collect();
                            json!({"issue": {"blockedBy": {"nodes": nodes}}})
                        }
                    };
                    data.insert(alias, value);
                }
            }
        }
        "Touches" => {
            for j in 0.. {
                let (Some(o), Some(n)) = (s(format!("o{j}")), s(format!("n{j}"))) else {
                    break;
                };
                let k = vars[format!("k{j}")].as_u64().unwrap();
                let head = s(format!("h{j}")).unwrap();
                let name = format!("{o}/{n}");
                let alias = format!("t{j}");
                let Some(repo) = visible(&name) else {
                    data.insert(alias.clone(), Value::Null);
                    errors.push(not_found(&alias, &name));
                    continue;
                };
                let issue = repo
                    .issues
                    .iter()
                    .find(|i| i.number == k)
                    .map(|i| json!({"body": i.body}))
                    .unwrap_or(Value::Null);
                let pulls: Vec<Value> = repo
                    .pulls
                    .iter()
                    .filter(|(b, _)| *b == head)
                    .map(|(_, files)| {
                        json!({"files": {"nodes": files.iter()
                            .map(|f| json!({"path": f})).collect::<Vec<_>>()}})
                    })
                    .collect();
                data.insert(
                    alias,
                    json!({"issue": issue, "pullRequests": {"nodes": pulls}}),
                );
            }
        }
        _ => {
            return (
                StatusCode::OK,
                json!({"errors": [{"message": "unknown query"}]}).to_string(),
            )
                .into_response();
        }
    }
    let mut res = json!({ "data": data });
    if !errors.is_empty() {
        res["errors"] = Value::Array(errors);
    }
    (StatusCode::OK, res.to_string()).into_response()
}

/// Takes a REST write: the token must be accepted and the repo visible.
fn write(
    inner: &mut Inner,
    headers: &HeaderMap,
    what: String,
    repo: &str,
) -> Result<(), axum::response::Response> {
    let token = bearer(headers);
    inner.seen.push(token.clone());
    if !inner.accepted.contains(&token) {
        return Err((StatusCode::UNAUTHORIZED, r#"{"message":"Bad credentials"}"#).into_response());
    }
    inner.writes.push(what);
    if inner.failing_writes {
        return Err((StatusCode::BAD_GATEWAY, r#"{"message":"Server Error"}"#).into_response());
    }
    if inner.repos.get(repo).is_none_or(|r| r.hidden) {
        return Err((StatusCode::NOT_FOUND, r#"{"message":"Not Found"}"#).into_response());
    }
    Ok(())
}

async fn create_label(
    State(inner): State<Arc<Mutex<Inner>>>,
    UrlPath((owner, name)): UrlPath<(String, String)>,
    headers: HeaderMap,
    body: String,
) -> axum::response::Response {
    let repo = format!("{owner}/{name}");
    let mut inner = inner.lock().unwrap();
    let req: Value = serde_json::from_str(&body).unwrap_or_default();
    let label = req["name"].as_str().unwrap_or_default().to_owned();
    if let Err(res) = write(
        &mut inner,
        &headers,
        format!("POST /repos/{repo}/labels {label}"),
        &repo,
    ) {
        return res;
    }
    let r = inner.repos.get_mut(&repo).unwrap();
    if r.labels.contains(&label) {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            r#"{"message":"Validation Failed","errors":[{"resource":"Label","code":"already_exists","field":"name"}]}"#,
        )
            .into_response();
    }
    r.labels.push(label.clone());
    (StatusCode::CREATED, json!({ "name": label }).to_string()).into_response()
}

async fn add_labels(
    State(inner): State<Arc<Mutex<Inner>>>,
    UrlPath((owner, name, number)): UrlPath<(String, String, u64)>,
    headers: HeaderMap,
    body: String,
) -> axum::response::Response {
    let repo = format!("{owner}/{name}");
    let mut inner = inner.lock().unwrap();
    let req: Value = serde_json::from_str(&body).unwrap_or_default();
    let labels: Vec<String> = req["labels"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if let Err(res) = write(
        &mut inner,
        &headers,
        format!(
            "POST /repos/{repo}/issues/{number}/labels {}",
            labels.join(",")
        ),
        &repo,
    ) {
        return res;
    }
    let r = inner.repos.get_mut(&repo).unwrap();
    for l in &labels {
        if !r.labels.contains(l) {
            r.labels.push(l.clone());
        }
    }
    let Some(issue) = r.issues.iter_mut().find(|i| i.number == number) else {
        return (StatusCode::NOT_FOUND, r#"{"message":"Not Found"}"#).into_response();
    };
    for l in labels {
        if !issue.labels.contains(&l) {
            issue.labels.push(l);
        }
    }
    let out: Vec<Value> = issue.labels.iter().map(|l| json!({ "name": l })).collect();
    (StatusCode::OK, Value::Array(out).to_string()).into_response()
}

async fn remove_label(
    State(inner): State<Arc<Mutex<Inner>>>,
    UrlPath((owner, name, number, label)): UrlPath<(String, String, u64, String)>,
    headers: HeaderMap,
) -> axum::response::Response {
    let repo = format!("{owner}/{name}");
    let mut inner = inner.lock().unwrap();
    if let Err(res) = write(
        &mut inner,
        &headers,
        format!("DELETE /repos/{repo}/issues/{number}/labels/{label}"),
        &repo,
    ) {
        return res;
    }
    let r = inner.repos.get_mut(&repo).unwrap();
    let Some(issue) = r
        .issues
        .iter_mut()
        .find(|i| i.number == number && i.labels.contains(&label))
    else {
        return (
            StatusCode::NOT_FOUND,
            r#"{"message":"Label does not exist"}"#,
        )
            .into_response();
    };
    issue.labels.retain(|l| *l != label);
    (StatusCode::OK, "[]").into_response()
}

fn is_open(repos: &HashMap<String, FakeRepo>, repo: &str, number: u64) -> bool {
    repos
        .get(repo)
        .and_then(|r| r.issues.iter().find(|i| i.number == number))
        .is_none_or(|i| i.open)
}

/// A directory holding a fake `gh` whose `gh auth token` prints the
/// contents of `<dir>/gh-token`, or exits 1 when there is no such file.
pub fn fake_gh(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let gh = dir.join("gh");
    std::fs::write(
        &gh,
        "#!/bin/sh\n\
         [ \"$1 $2\" = \"auth token\" ] || exit 2\n\
         f=\"$(dirname \"$0\")/gh-token\"\n\
         [ -f \"$f\" ] || exit 1\n\
         cat \"$f\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    set_gh_token(dir, Some(TOKEN));
    dir.to_owned()
}

/// What the fake `gh auth token` in `dir` prints; `None` makes it fail.
pub fn set_gh_token(dir: &Path, token: Option<&str>) {
    let f = dir.join("gh-token");
    match token {
        Some(t) => std::fs::write(f, format!("{t}\n")).unwrap(),
        None => {
            let _ = std::fs::remove_file(f);
        }
    }
}
