//! The `Forge` contract suite (R-TST-3): what every adapter does, written
//! once against [`Fixture`], which seeds the forge behind an adapter.
//! `contract!` runs all of it for one adapter.

mod support;

use std::sync::Arc;
use std::time::Duration;

use gale::actor::Actor;
use gale::credential::{Credential, Health as CredentialHealth, NewCredential};
use gale::events::Events;
use gale::forge::github::GitHubForge;
use gale::forge::memory::{MemoryForge, Relabel, SeedIssue};
use gale::forge::{
    Forge, ForgeError, Health, NativeBlockers, Observed, Reach, RunCredential, StateAsk, TouchAsk,
    Touched, Watch,
};
use gale::github::GitHub;
use gale::secrets::{Name, NewSecret, Scope, Secret, Secrets};
use gale::store::Store;
use support::github::{APP_KEY_PEM, FakeGitHub, FakeIssue, TOKEN};

trait Fixture {
    type Forge: Forge;

    fn forge(&self) -> &Self::Forge;

    /// Makes `owner/name` visible, with no issues yet.
    fn repo(&self, repo: &str);

    fn tip(&self, repo: &str, oid: &str);

    /// Takes `repo` out of the gale credential's sight.
    fn hide(&self, repo: &str);

    /// Adds the issue to `repo`, replacing any with its number.
    fn issue(&self, repo: &str, issue: SeedIssue);

    /// Makes the forge fail every request, the credential still good.
    fn fail(&self);

    /// Makes the forge refuse the gale credential, and its next resolve.
    fn reject_credential(&self);

    /// Opens a PR in `repo` from `branch` that changes `files`.
    fn pull(&self, repo: &str, branch: &str, files: &[&str]);

    fn labels_of(&self, repo: &str, issue: u64) -> Vec<String>;

    /// The labels `repo` has had created in it.
    fn repo_labels(&self, repo: &str) -> Vec<String>;
}

struct Memory(MemoryForge);

impl Memory {
    async fn start() -> Memory {
        Memory(MemoryForge::new("memory"))
    }
}

impl Fixture for Memory {
    type Forge = MemoryForge;

    fn forge(&self) -> &MemoryForge {
        &self.0
    }

    fn repo(&self, repo: &str) {
        self.0.add_repo(repo);
    }

    fn tip(&self, repo: &str, oid: &str) {
        self.0.set_tip(repo, oid);
    }

    fn hide(&self, repo: &str) {
        self.0.set_reach(repo, Some(Reach::Unreachable));
    }

    fn issue(&self, repo: &str, issue: SeedIssue) {
        self.0.put_issue(repo, issue);
    }

    fn fail(&self) {
        self.0.set_health(Health::Failing("it is broken".into()));
    }

    fn reject_credential(&self) {
        self.0.set_health(Health::Stopped("rejected (401)".into()));
    }

    fn pull(&self, repo: &str, branch: &str, files: &[&str]) {
        self.0.open_pull(repo, branch, files);
    }

    fn labels_of(&self, repo: &str, issue: u64) -> Vec<String> {
        self.0.labels_of(repo, issue)
    }

    fn repo_labels(&self, repo: &str) -> Vec<String> {
        self.0.repo_labels(repo)
    }
}

struct Github {
    gh: FakeGitHub,
    forge: GitHubForge,
    credential: Credential,
    secrets: Secrets,
    store: Store,
    _dir: tempfile::TempDir,
}

impl Github {
    async fn start() -> Github {
        let gh = FakeGitHub::start().await;
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("gale.db")).await.unwrap();
        let secrets_dir = dir.path().join("secrets");
        let client = GitHub::new(gh.url.clone());
        let credential = Credential::new(
            store.clone(),
            secrets_dir.clone(),
            client.clone(),
            std::env::var_os("PATH").unwrap_or_default(),
        );
        let value = NewSecret::Value(Secret::new(TOKEN));
        credential
            .set(NewCredential::Token(value), Actor::Operator)
            .await
            .unwrap();
        let secrets = Secrets::new(store.clone(), Events::new(), secrets_dir);
        let forge = GitHubForge::new(client, credential.clone(), secrets.clone());
        Github {
            gh,
            forge,
            credential,
            secrets,
            store,
            _dir: dir,
        }
    }
}

impl Fixture for Github {
    type Forge = GitHubForge;

    fn forge(&self) -> &GitHubForge {
        &self.forge
    }

    fn repo(&self, repo: &str) {
        self.gh.repo(repo);
    }

    fn tip(&self, repo: &str, oid: &str) {
        self.gh.set_oid(repo, oid);
    }

    fn hide(&self, repo: &str) {
        self.gh.set_hidden(repo, true);
    }

    fn issue(&self, repo: &str, issue: SeedIssue) {
        let mut fake = FakeIssue::new(issue.number, &issue.title).body(&issue.body);
        fake.labels = issue.labels;
        fake.open = !issue.closed;
        fake.blocked_by = issue.blocked_by;
        self.gh.issue(repo, fake);
    }

    fn fail(&self) {
        self.gh.fail_all(true);
    }

    fn reject_credential(&self) {
        self.gh.fail_all(false);
        self.gh.reject(TOKEN);
    }

    fn pull(&self, repo: &str, branch: &str, files: &[&str]) {
        self.gh.pull(repo, branch, files);
    }

    fn labels_of(&self, repo: &str, issue: u64) -> Vec<String> {
        self.gh.labels_of(repo, issue)
    }

    fn repo_labels(&self, repo: &str) -> Vec<String> {
        self.gh.repo_labels(repo)
    }
}

fn watch(repo: &str, labels: &[&str]) -> Watch {
    Watch {
        consumer: repo.replace('/', "-"),
        repo: repo.into(),
        labels: labels.iter().map(|l| l.to_string()).collect(),
        gated: labels.iter().map(|l| l.to_string()).collect(),
        unreachable: false,
        recheck: false,
    }
}

fn seen(reach: &Reach) -> &Observed {
    match reach {
        Reach::Seen(observed) => observed,
        other => panic!("not seen: {other:?}"),
    }
}

async fn observes_default_branch_tips(f: &impl Fixture) {
    f.repo("acme/web");
    f.tip("acme/web", "aaa");
    f.repo("acme/api");
    f.tip("acme/api", "bbb");
    f.repo("acme/empty");

    let got = f
        .forge()
        .observe(&[
            watch("acme/api", &[]),
            watch("acme/web", &[]),
            watch("acme/empty", &[]),
        ])
        .await;

    let tips: Vec<_> = got
        .consumers
        .iter()
        .map(|r| seen(r).tip.as_deref())
        .collect();
    assert_eq!(tips, [Some("bbb"), Some("aaa"), None]);
}

async fn observes_an_unseen_repo_as_unreachable(f: &impl Fixture) {
    f.repo("acme/web");
    f.tip("acme/web", "aaa");
    f.hide("acme/api");
    let back = Watch {
        unreachable: true,
        recheck: true,
        ..watch("acme/web", &[])
    };

    let got = f
        .forge()
        .observe(&[watch("acme/api", &[]), back, watch("acme/gone", &[])])
        .await;

    assert_eq!(got.consumers[0], Reach::Unreachable);
    assert_eq!(seen(&got.consumers[1]).tip.as_deref(), Some("aaa"));
    assert_eq!(got.consumers[2], Reach::Unreachable);
}

async fn leaves_an_unreachable_repo_unread_until_a_recheck(f: &impl Fixture) {
    f.repo("acme/web");
    let not_due = Watch {
        unreachable: true,
        ..watch("acme/web", &[])
    };

    let got = f.forge().observe(&[not_due]).await;

    assert_eq!(got.consumers, [Reach::Unreachable]);
}

async fn observes_open_issues_with_any_watched_label(f: &impl Fixture) {
    f.repo("acme/web");
    f.issue(
        "acme/web",
        SeedIssue::new(1, "Both")
            .label("go")
            .label("look")
            .body("Do it."),
    );
    f.issue("acme/web", SeedIssue::new(2, "Look").label("look"));
    f.issue("acme/web", SeedIssue::new(3, "Other").label("chore"));
    f.issue("acme/web", SeedIssue::new(4, "Done").label("go").closed());

    let got = f
        .forge()
        .observe(&[watch("acme/web", &["go", "look"])])
        .await;
    let mut issues = seen(&got.consumers[0]).issues.clone();
    issues.sort_by_key(|i| i.number);
    let numbers: Vec<u64> = issues.iter().map(|i| i.number).collect();
    assert_eq!(numbers, [1, 2]);
    assert_eq!(issues[0].title, "Both");
    assert_eq!(issues[0].body, "Do it.");
    assert_eq!(issues[0].labels, ["go", "look"]);
    assert!(!issues[0].updated_at.is_empty());

    let got = f.forge().observe(&[watch("acme/web", &[])]).await;
    assert!(seen(&got.consumers[0]).issues.is_empty());
}

async fn observes_labels_whatever_their_case(f: &impl Fixture) {
    f.repo("acme/web");
    f.issue(
        "acme/web",
        SeedIssue::new(1, "One").label("Go").label("Chore"),
    );

    let got = f.forge().observe(&[watch("acme/web", &["go"])]).await;

    let issues = &seen(&got.consumers[0]).issues;
    assert_eq!(issues.len(), 1);
    // As watched, so what is above the seam finds the label it asked for.
    assert_eq!(issues[0].labels, ["go", "Chore"]);
}

async fn observes_native_blockers_open_and_closed(f: &impl Fixture) {
    f.repo("acme/web");
    f.repo("acme/api");
    f.issue("acme/web", SeedIssue::new(2, "Open"));
    f.issue("acme/web", SeedIssue::new(3, "Closed").closed());
    f.issue("acme/api", SeedIssue::new(9, "Elsewhere"));
    f.issue(
        "acme/web",
        SeedIssue::new(1, "Waits")
            .label("go")
            .blocked_by("acme/web", 2)
            .blocked_by("acme/web", 3)
            .blocked_by("acme/api", 9),
    );
    f.issue("acme/web", SeedIssue::new(4, "Free").label("go"));

    let got = f.forge().observe(&[watch("acme/web", &["go"])]).await;
    let mut issues = seen(&got.consumers[0]).issues.clone();
    issues.sort_by_key(|i| i.number);

    let waits = &issues[0].blockers;
    assert_eq!((waits.open, waits.total), (2, 3));
    let mut named: Vec<_> = waits
        .named
        .iter()
        .map(|b| (b.repo.as_str(), b.number, b.open))
        .collect();
    named.sort();
    assert_eq!(
        named,
        [
            ("acme/api", 9, true),
            ("acme/web", 2, true),
            ("acme/web", 3, false),
        ]
    );
    assert_eq!(issues[1].blockers, NativeBlockers::default());
}

/// The whole suite for one adapter. The cases are listed here, so no adapter
/// can run only some.
macro_rules! contract {
    ($adapter:ident, $fixture:ty) => {
        contract!(
            $adapter,
            $fixture,
            [
                observes_default_branch_tips,
                observes_an_unseen_repo_as_unreachable,
                leaves_an_unreachable_repo_unread_until_a_recheck,
                observes_open_issues_with_any_watched_label,
                observes_labels_whatever_their_case,
                observes_native_blockers_open_and_closed,
                observes_one_health_for_the_forge,
                states_say_which_named_issues_are_open,
                touches_read_bodies_and_open_pull_request_files,
                relabel_moves_an_issues_labels,
                test_reports_whether_the_gale_credential_works,
                holds_no_token_before_it_is_used,
            ]
        );
    };
    ($adapter:ident, $fixture:ty, [$($case:ident),* $(,)?]) => {
        mod $adapter {
            $(
                #[tokio::test]
                async fn $case() {
                    super::$case(&<$fixture>::start().await).await;
                }
            )*
        }
    };
}

contract!(memory, super::Memory);
contract!(github, super::Github);

async fn holds_no_token_before_it_is_used(f: &impl Fixture) {
    assert!(f.forge().held_token().is_none());
}

async fn observes_one_health_for_the_forge(f: &impl Fixture) {
    f.repo("acme/web");
    let watches = [watch("acme/web", &["go"])];
    let got = f.forge().observe(&watches).await;
    assert_eq!(got.health, Health::Ok);

    f.fail();
    let got = f.forge().observe(&watches).await;
    assert!(matches!(got.health, Health::Failing(_)), "{:?}", got.health);
    assert!(matches!(got.consumers[0], Reach::Failed(_)));

    f.reject_credential();
    let got = f.forge().observe(&watches).await;
    assert!(matches!(got.health, Health::Stopped(_)), "{:?}", got.health);
    assert!(matches!(got.consumers[0], Reach::Failed(_)));
}

fn ask_state(repo: &str, number: u64) -> StateAsk {
    StateAsk {
        by: "acme/web".into(),
        issue: (repo.into(), number),
    }
}

async fn states_say_which_named_issues_are_open(f: &impl Fixture) {
    f.repo("acme/web");
    f.repo("acme/api");
    f.issue("acme/web", SeedIssue::new(1, "Open"));
    f.issue("acme/api", SeedIssue::new(2, "Closed").closed());
    f.hide("acme/secret");
    let asks = [
        ask_state("acme/web", 1),
        ask_state("acme/api", 2),
        ask_state("acme/web", 99),
        ask_state("acme/secret", 1),
    ];

    let got = f.forge().states(&asks).await.unwrap();
    assert_eq!(got, [Some(true), Some(false), None, None]);

    f.fail();
    let got = f.forge().states(&asks).await;
    assert!(matches!(got, Err(ForgeError::Failed(_))), "{got:?}");

    f.reject_credential();
    let got = f.forge().states(&asks).await;
    assert!(matches!(got, Err(ForgeError::Stopped(_))), "{got:?}");
}

async fn touches_read_bodies_and_open_pull_request_files(f: &impl Fixture) {
    f.repo("acme/web");
    f.issue("acme/web", SeedIssue::new(1, "One").body("Body."));
    f.issue("acme/web", SeedIssue::new(2, "Two").closed());
    f.pull("acme/web", "agent/issue-1", &["src/a.rs", "src/b.rs"]);
    f.hide("acme/secret");
    let ask = |repo: &str, number| TouchAsk {
        repo: repo.into(),
        number,
        branch: format!("agent/issue-{number}"),
    };
    let asks = [
        ask("acme/web", 1),
        ask("acme/web", 2),
        ask("acme/secret", 1),
    ];

    let got = f.forge().touches(&asks).await.unwrap();
    assert_eq!(
        got,
        [
            Some(Touched {
                body: Some("Body.".into()),
                pr_files: vec!["src/a.rs".into(), "src/b.rs".into()],
            }),
            Some(Touched {
                body: Some(String::new()),
                pr_files: Vec::new(),
            }),
            None,
        ]
    );

    f.fail();
    let got = f.forge().touches(&asks).await;
    assert!(matches!(got, Err(ForgeError::Failed(_))), "{got:?}");
}

async fn relabel_moves_an_issues_labels(f: &impl Fixture) {
    f.repo("acme/web");
    f.issue(
        "acme/web",
        SeedIssue::new(1, "One").label("keep").label("old"),
    );
    let remove = ["old".to_owned(), "never had".to_owned()];

    f.forge()
        .relabel("acme/web", 1, "eligible", &remove, false)
        .await
        .unwrap();
    assert_eq!(f.labels_of("acme/web", 1), ["keep", "eligible"]);

    // `create` makes a label the repo lacks, and is fine with one it has.
    for _ in 0..2 {
        f.forge()
            .relabel("acme/web", 1, "agent-startup-failed", &[], true)
            .await
            .unwrap();
    }
    assert!(
        f.repo_labels("acme/web")
            .contains(&"agent-startup-failed".to_owned())
    );
    assert_eq!(
        f.labels_of("acme/web", 1),
        ["keep", "eligible", "agent-startup-failed"]
    );

    f.fail();
    let got = f.forge().relabel("acme/web", 1, "x", &[], false).await;
    assert!(matches!(got, Err(ForgeError::Failed(_))), "{got:?}");
    assert_eq!(f.labels_of("acme/web", 1).len(), 3);
}

async fn test_reports_whether_the_gale_credential_works(f: &impl Fixture) {
    let mut changes = f.forge().changes();
    let view = f.forge().test(Actor::Operator).await.unwrap();
    assert_eq!(view.status, CredentialHealth::Ok);
    assert!(changes.has_changed().unwrap());
    changes.mark_unchanged();

    f.reject_credential();
    let view = f.forge().test(Actor::Operator).await.unwrap();
    assert_eq!(view.status, CredentialHealth::Failed);
    assert!(view.reason.is_some());
    assert!(changes.has_changed().unwrap());
    assert_eq!(f.forge().view().await.unwrap(), view);
}

#[tokio::test(start_paused = true)]
async fn the_memory_forge_is_scripted_and_inspected_through_any_clone() {
    let handle = MemoryForge::new("memory");
    let forge: Arc<dyn Forge> = Arc::new(handle.clone());
    handle.add_repo("acme/web");
    handle.put_issue("acme/web", SeedIssue::new(1, "One"));
    handle.set_reach("acme/api", Some(Reach::NoInstallation));
    handle.set_delay(Duration::from_secs(30));

    let asked = tokio::time::Instant::now();
    let got = forge.observe(&[watch("acme/api", &[])]).await;
    assert_eq!(got.consumers, [Reach::NoInstallation]);
    assert_eq!(asked.elapsed(), Duration::from_secs(30));

    forge
        .relabel("acme/web", 1, "go", &[], false)
        .await
        .unwrap();
    assert_eq!(
        handle.relabels(),
        [Relabel {
            repo: "acme/web".into(),
            issue: 1,
            add: "go".into(),
            remove: Vec::new(),
            create: false,
        }]
    );

    forge.relist().await;
    assert_eq!(handle.relists(), 1);
}

#[tokio::test]
async fn a_forge_says_how_to_name_link_pace_and_run_for_it() {
    let handle = MemoryForge::new("lab");
    let forge: &dyn Forge = &handle;
    assert_eq!((forge.name(), forge.title()), ("lab", "Memory"));
    assert_eq!(
        forge.issue_url("acme/web", 7),
        "https://lab.invalid/acme/web/issues/7"
    );
    assert_eq!(forge.next_interval(), Duration::from_secs(60));

    let run = forge.run_forge("web", "acme/web").await.unwrap();
    assert_eq!(run.secret, "GH_TOKEN");
    assert!(matches!(run.credential, RunCredential::Unset));
    assert_eq!(run.clone_url, "https://lab.invalid/acme/web.git");
    assert_eq!(run.askpass_user, "x-access-token");
    assert_eq!((run.refresh_file, run.flags), (None, Vec::new()));

    handle.set_run_credential(RunCredential::Minted(Ok(Secret::new("t0k"))));
    let run = forge.run_forge("web", "acme/web").await.unwrap();
    assert!(matches!(run.credential, RunCredential::Minted(Ok(t)) if t.expose() == "t0k"));
}

fn ops(gh: &FakeGitHub) -> Vec<String> {
    let ops = gh.queries().into_iter().map(|q| q.op).collect();
    gh.clear_queries();
    ops
}

#[tokio::test]
async fn github_resolves_native_and_body_blockers_in_one_refs_query() {
    let f = Github::start().await;
    f.gh.repo("acme/web");
    f.gh.issue("acme/web", FakeIssue::new(10, "Blocker"));
    f.gh.issue(
        "acme/web",
        FakeIssue::new(1, "Linked")
            .label("go")
            .blocked_by("acme/web", 10),
    );
    let body = FakeIssue::new(2, "Written").label("go");
    f.gh.issue("acme/web", body.body("Blocked by #10"));
    let asks = [ask_state("acme/web", 10)];

    f.forge.observe(&[watch("acme/web", &["go"])]).await;
    assert_eq!(f.forge.states(&asks).await.unwrap(), [Some(true)]);
    assert_eq!(ops(&f.gh), ["Poll", "Refs"]);

    // The next observation asks again.
    f.gh.issue("acme/web", FakeIssue::new(10, "Blocker").closed());
    f.forge.observe(&[watch("acme/web", &["go"])]).await;
    assert_eq!(f.forge.states(&asks).await.unwrap(), [Some(false)]);
    assert_eq!(ops(&f.gh), ["Poll", "Refs"]);
}

#[tokio::test]
async fn github_links_issues_and_hands_a_run_the_forge_token_entry_that_applies() {
    let f = Github::start().await;
    let forge: &dyn Forge = &f.forge;
    forge.test(Actor::Operator).await.unwrap();
    assert_eq!(forge.held_token().unwrap().expose(), TOKEN);
    assert_eq!((forge.name(), forge.title()), ("github", "GitHub"));
    assert_eq!(
        forge.issue_url("acme/web", 7),
        "https://github.com/acme/web/issues/7"
    );
    assert_eq!(forge.next_interval(), Duration::from_secs(60));

    let run = forge.run_forge("web", "acme/web").await.unwrap();
    assert_eq!(
        (run.secret, run.askpass_user),
        ("GH_TOKEN", "x-access-token")
    );
    assert_eq!(run.clone_url, "https://github.com/acme/web.git");
    assert_eq!((run.refresh_file, run.flags), (None, Vec::new()));
    assert!(matches!(run.credential, RunCredential::Unset));

    set_secret(&f, Scope::github(), "forge-wide").await;
    assert_eq!(entry(forge).await, (Scope::github(), "forge-wide".into()));
    let own = Scope::Consumer("web".into());
    set_secret(&f, own.clone(), "own").await;
    assert_eq!(entry(forge).await, (own, "own".into()));
}

async fn set_secret(f: &Github, scope: Scope, value: &str) {
    let name = Name::parse("GH_TOKEN").unwrap();
    let value = NewSecret::Value(Secret::new(value));
    let set = f.secrets.set(&scope, &name, value, Actor::Operator);
    set.await.unwrap();
}

async fn entry(forge: &dyn Forge) -> (Scope, String) {
    let run = forge.run_forge("web", "acme/web").await.unwrap();
    match run.credential {
        RunCredential::Entry(found) => (found.scope, found.value.unwrap().expose().to_owned()),
        other => panic!("not an entry: {other:?}"),
    }
}

#[tokio::test]
async fn github_only_asks_whether_an_unreachable_repo_is_back_before_reading_it() {
    let f = Github::start().await;
    f.gh.repo("acme/web");
    f.gh.set_hidden("acme/api", true);
    let unreachable = |repo| Watch {
        unreachable: true,
        recheck: true,
        ..watch(repo, &[])
    };

    let watches = [unreachable("acme/api"), unreachable("acme/web")];
    let got = f.forge.observe(&watches).await;

    assert_eq!(got.consumers[0], Reach::Unreachable);
    seen(&got.consumers[1]);
    let asked: Vec<_> =
        f.gh.queries()
            .iter()
            .map(|q| (q.op.clone(), q.repos()))
            .collect();
    assert_eq!(
        asked,
        [
            ("Reach".into(), vec!["acme/api".into(), "acme/web".into()]),
            ("Poll".into(), vec!["acme/web".into()]),
        ]
    );
}

#[tokio::test]
async fn github_groups_an_apps_repos_by_installation_and_mints_again_on_a_401() {
    let f = Github::start().await;
    f.gh.app(7, "gale-app");
    let acme = f.gh.install("acme");
    f.gh.install("globex");
    let key = Some(NewSecret::Value(Secret::new(APP_KEY_PEM)));
    f.credential
        .set(NewCredential::App { app_id: 7, key }, Actor::Operator)
        .await
        .unwrap();
    for repo in ["acme/web", "globex/api", "acme/cli"] {
        f.gh.repo(repo);
    }
    let watches = [
        watch("acme/web", &[]),
        watch("globex/api", &[]),
        watch("initech/x", &[]),
        watch("acme/cli", &[]),
    ];

    let got = f.forge.observe(&watches).await;
    assert_eq!(got.health, Health::Ok);
    assert_eq!(got.consumers[2], Reach::NoInstallation);
    for i in [0, 1, 3] {
        seen(&got.consumers[i]);
    }
    let asked: Vec<_> = f.gh.queries().iter().map(|q| q.repos()).collect();
    assert_eq!(asked, [vec!["acme/web", "acme/cli"], vec!["globex/api"]]);

    let run = f.forge.run_forge("web", "acme/web").await.unwrap();
    let RunCredential::Minted(Ok(token)) = run.credential else {
        panic!("not minted: {:?}", run.credential);
    };
    let file = run.refresh_file.unwrap();
    assert!(file.ends_with(format!("tokens/{acme}")), "{file:?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), token.expose());
    assert_eq!(
        run.flags,
        ["--gh-token-refresh-file", file.to_str().unwrap()]
    );

    f.gh.reject(token.expose());
    let got = f.forge.observe(&watches).await;
    assert_eq!(got.health, Health::Ok);
    seen(&got.consumers[0]);
    assert_ne!(std::fs::read_to_string(&file).unwrap(), token.expose());

    let elsewhere = [StateAsk {
        by: "initech/x".into(),
        issue: ("acme/web".into(), 1),
    }];
    assert_eq!(f.forge.states(&elsewhere).await.unwrap(), [None]);
    let written = f.forge.relabel("initech/x", 1, "go", &[], false).await;
    assert!(
        matches!(&written, Err(ForgeError::Stopped(why)) if why.contains("no installation")),
        "{written:?}"
    );

    set_secret(&f, Scope::Consumer("web".into()), "own").await;
    let run = f.forge.run_forge("web", "acme/web").await.unwrap();
    assert!(matches!(run.credential, RunCredential::Entry(_)));
    assert_eq!((run.refresh_file, run.flags), (None, Vec::new()));
}

#[tokio::test]
async fn github_takes_the_git_url_and_interval_it_is_built_with() {
    let f = Github::start().await;
    let forge = f
        .forge
        .clone()
        .with_git_url("file:///srv/git/")
        .with_interval(Duration::from_secs(5));
    assert_eq!(forge.next_interval(), Duration::from_secs(5));
    let run = forge.run_forge("web", "acme/web").await.unwrap();
    assert_eq!(run.clone_url, "file:///srv/git/acme/web.git");
}

#[tokio::test]
async fn github_learns_nothing_when_its_credential_cannot_be_read() {
    let f = Github::start().await;
    f.gh.repo("acme/web");
    let gone = |c: &mut rusqlite::Connection| c.execute_batch("ALTER TABLE forges RENAME TO gone");
    f.store.call(gone).await.unwrap();

    let got = f.forge.observe(&[watch("acme/web", &[])]).await;

    assert_eq!(got.health, Health::Unknown);
    assert!(matches!(got.consumers[0], Reach::Failed(_)));
    assert!(ops(&f.gh).is_empty());
}

#[tokio::test]
async fn github_says_it_saw_a_repo_it_then_could_not_read() {
    let f = Github::start().await;
    f.gh.repo("acme/web");
    f.gh.fail_polls(true);
    let back = Watch {
        unreachable: true,
        recheck: true,
        ..watch("acme/web", &[])
    };

    let got = f.forge.observe(&[back]).await;

    assert!(
        matches!(got.consumers[0], Reach::Reappeared(_)),
        "{:?}",
        got.consumers[0]
    );
}

#[tokio::test]
async fn github_answers_states_it_already_read_after_the_credential_stops() {
    let f = Github::start().await;
    f.gh.app(42, "gale-bot");
    f.gh.install("acme");
    f.gh.install("other");
    let key = NewSecret::Value(Secret::new(APP_KEY_PEM));
    let app = NewCredential::App {
        app_id: 42,
        key: Some(key),
    };
    f.credential.set(app, Actor::Operator).await.unwrap();
    f.repo("acme/web");
    f.repo("other/api");
    f.issue(
        "acme/web",
        SeedIssue::new(1, "Waits").label("go").body("Blocked by #2"),
    );
    f.issue("acme/web", SeedIssue::new(2, "Open"));
    let watches = [watch("acme/web", &["go"]), watch("other/api", &["go"])];
    f.forge.observe(&watches).await;
    f.gh.fail_mints(true);
    f.gh.reject("ghs_fake-1002-2");

    let got = f.forge.observe(&watches).await;

    assert!(matches!(got.health, Health::Stopped(_)), "{:?}", got.health);
    seen(&got.consumers[0]);
    let ask = |number| StateAsk {
        by: "acme/web".into(),
        issue: ("acme/web".into(), number),
    };
    assert_eq!(f.forge.states(&[ask(2)]).await.unwrap(), [Some(true)]);
    let got = f.forge.states(&[ask(2), ask(1)]).await;
    assert!(matches!(got, Err(ForgeError::Stopped(_))), "{got:?}");
}
