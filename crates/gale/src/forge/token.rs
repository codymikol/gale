//! A **Token** held in memory: resolved once, and once more when the Forge
//! answers 401 to it. If that brings back the same token, or fails, it is
//! not used again until [`TokenHolder::reset`] or [`TokenHolder::retry`].
//!
//! Where the token comes from is the caller's: each call that may need it
//! takes the resolving future, which is only run when nothing is held.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use tokio::sync::watch;

use crate::secrets::{Failure, Secret, read_value, run_command};

/// Where a token comes from.
#[derive(Debug, Clone)]
pub enum Source {
    /// A shell Command that prints it.
    Command(String),
    /// The file holding its Value.
    Value(PathBuf),
}

impl Source {
    /// Runs the Command, with `path` as its `PATH`, or reads the file.
    pub async fn resolve(&self, timeout: Duration, path: &OsStr) -> Result<Secret, Failure> {
        match self {
            Source::Command(command) => run_command(command, timeout, path).await,
            Source::Value(file) => read_value(file),
        }
    }
}

#[derive(Default)]
struct State {
    /// Bumped on every drop, so a resolve that raced one holds nothing.
    generation: u64,
    cached: Option<Secret>,
    health: Option<Result<(), String>>,
    stopped: bool,
}

/// Holds one token.
pub struct TokenHolder {
    /// The Forge's title, for wording.
    forge: &'static str,
    state: Mutex<State>,
    changed: watch::Sender<u64>,
}

impl TokenHolder {
    pub fn new(forge: &'static str) -> TokenHolder {
        TokenHolder {
            forge,
            state: Mutex::default(),
            changed: watch::channel(0).0,
        }
    }

    /// Ticks when the health changes, or on [`TokenHolder::notify`].
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub fn notify(&self) {
        self.changed.send_modify(|n| *n += 1);
    }

    /// The held token, else the one `resolve` gives, which is then held.
    pub async fn get<E>(
        &self,
        resolve: impl Future<Output = Result<Result<Secret, Failure>, E>>,
    ) -> Result<Result<Secret, Failure>, E> {
        let generation = {
            let state = self.state.lock().unwrap();
            if let Some(token) = &state.cached {
                return Ok(Ok(token.clone()));
            }
            if state.stopped {
                return Ok(Err(self.stopped_reason(&state)));
            }
            state.generation
        };
        self.resolve_and_hold(generation, resolve).await
    }

    /// The Forge answered 401 to `token`: the one held in its place if that
    /// already happened, else it is dropped and `resolve`d once more.
    pub async fn rejected<E>(
        &self,
        token: &Secret,
        resolve: impl Future<Output = Result<Result<Secret, Failure>, E>>,
    ) -> Result<Result<Secret, Failure>, E> {
        let generation = {
            let mut state = self.state.lock().unwrap();
            match &state.cached {
                Some(held) if held != token => return Ok(Ok(held.clone())),
                _ => {}
            }
            if state.stopped {
                return Ok(Err(self.stopped_reason(&state)));
            }
            state.generation += 1;
            state.cached = None;
            state.generation
        };
        tracing::warn!(
            "{} rejected the gale credential; resolving it once more",
            self.forge
        );
        let outcome = self.resolve_and_hold(generation, resolve).await?;
        let failure = match &outcome {
            Ok(again) if again == token => self.rejection(),
            Ok(_) => return Ok(outcome),
            Err(f) => f.clone(),
        };
        self.stop(generation, &failure);
        Ok(Err(failure))
    }

    /// Forgets everything: the token's source changed.
    pub fn reset(&self) {
        let mut state = self.state.lock().unwrap();
        *state = State {
            generation: state.generation + 1,
            ..State::default()
        };
    }

    pub fn generation(&self) -> u64 {
        self.state.lock().unwrap().generation
    }

    /// Drops the token and tries again even if stopped, keeping the health
    /// until there is a new outcome. Returns the generation to
    /// [`TokenHolder::keep`] and [`TokenHolder::note`] under.
    pub fn retry(&self) -> u64 {
        let mut state = self.state.lock().unwrap();
        state.generation += 1;
        state.cached = None;
        state.stopped = false;
        state.generation
    }

    pub fn cached(&self) -> Option<Secret> {
        self.state.lock().unwrap().cached.clone()
    }

    /// Holds a token the caller resolved, unless it was dropped since
    /// `generation`.
    pub fn keep(&self, generation: u64, token: Secret) -> bool {
        let mut state = self.state.lock().unwrap();
        let current = state.generation == generation;
        if current {
            state.cached = Some(token);
        }
        current
    }

    /// Records how the caller's own use of the credential went.
    pub fn note(&self, generation: u64, health: Result<(), String>) {
        let mut state = self.state.lock().unwrap();
        if state.generation == generation {
            state.health = Some(health);
        }
    }

    /// Why it is not being used, once stopped.
    pub fn stopped(&self) -> Option<Failure> {
        let state = self.state.lock().unwrap();
        state.stopped.then(|| self.stopped_reason(&state))
    }

    /// How the token last did; `None` if not checked since it was dropped by
    /// [`TokenHolder::reset`].
    pub fn health(&self) -> Option<Result<(), String>> {
        self.state.lock().unwrap().health.clone()
    }

    /// Stops using the token until a reset or retry, with `failure` as why.
    pub fn stop(&self, generation: u64, failure: &Failure) {
        {
            let mut state = self.state.lock().unwrap();
            if state.generation == generation {
                state.cached = None;
                state.stopped = true;
                state.health = Some(Err(failure.reason().to_owned()));
            }
        }
        tracing::warn!(reason = %failure, "gale stopped using its credential");
        self.notify();
    }

    fn rejection(&self) -> Failure {
        Failure::new(format!("{} rejected the token (401)", self.forge))
    }

    fn stopped_reason(&self, state: &State) -> Failure {
        match &state.health {
            Some(Err(r)) => Failure::new(r.clone()),
            _ => self.rejection(),
        }
    }

    async fn resolve_and_hold<E>(
        &self,
        generation: u64,
        resolve: impl Future<Output = Result<Result<Secret, Failure>, E>>,
    ) -> Result<Result<Secret, Failure>, E> {
        let outcome = resolve.await?;
        let changed = {
            let mut state = self.state.lock().unwrap();
            if state.generation != generation {
                return Ok(outcome);
            }
            state.cached = outcome.as_ref().ok().cloned();
            let health = outcome
                .as_ref()
                .map(|_| ())
                .map_err(|f| f.reason().to_owned());
            let changed = state.health.as_ref() != Some(&health);
            state.health = Some(health);
            changed
        };
        if let Err(f) = &outcome {
            tracing::warn!(reason = %f, "the gale credential failed to resolve");
        }
        if changed {
            self.notify();
        }
        Ok(outcome)
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// A source that hands out `tokens` in turn, counting how often it is run.
    #[derive(Default)]
    struct Fake {
        runs: AtomicUsize,
        tokens: Vec<Result<&'static str, &'static str>>,
    }

    impl Fake {
        fn new(tokens: &[Result<&'static str, &'static str>]) -> Fake {
            Fake {
                tokens: tokens.to_vec(),
                ..Fake::default()
            }
        }

        async fn resolve(&self) -> Result<Result<Secret, Failure>, Infallible> {
            let run = self.runs.fetch_add(1, Ordering::SeqCst);
            Ok(self.tokens[run].map(Secret::new).map_err(Failure::new))
        }

        fn runs(&self) -> usize {
            self.runs.load(Ordering::SeqCst)
        }
    }

    #[tokio::test]
    async fn a_token_is_resolved_once_and_held() {
        let (holder, source) = (TokenHolder::new("GitHub"), Fake::new(&[Ok("one")]));
        for _ in 0..2 {
            let token = holder.get(source.resolve()).await.unwrap();
            assert_eq!(token, Ok(Secret::new("one")));
        }
        assert_eq!(source.runs(), 1);
    }

    #[tokio::test]
    async fn a_rejected_token_is_resolved_once_more() {
        let (holder, source) = (
            TokenHolder::new("GitHub"),
            Fake::new(&[Ok("one"), Ok("two")]),
        );
        let one = holder.get(source.resolve()).await.unwrap().unwrap();
        let again = holder.rejected(&one, source.resolve()).await.unwrap();
        assert_eq!(again, Ok(Secret::new("two")));
        // A caller still holding the old one gets the new one.
        let late = holder.rejected(&one, source.resolve()).await.unwrap();
        assert_eq!(late, Ok(Secret::new("two")));
        assert_eq!(source.runs(), 2);
    }

    #[tokio::test]
    async fn the_same_token_again_stops_the_holder() {
        let source = Fake::new(&[Ok("one"), Ok("one")]);
        let holder = TokenHolder::new("Forgejo");
        let one = holder.get(source.resolve()).await.unwrap().unwrap();
        let why = Failure::new("Forgejo rejected the token (401)");
        let again = holder.rejected(&one, source.resolve()).await.unwrap();
        assert_eq!(again, Err(why.clone()));
        assert_eq!(holder.health(), Some(Err(why.reason().to_owned())));
        assert_eq!(
            holder.get(source.resolve()).await.unwrap(),
            Err(why.clone())
        );
        let again = holder.rejected(&one, source.resolve()).await.unwrap();
        assert_eq!(again, Err(why));
        assert_eq!(source.runs(), 2);
    }

    #[tokio::test]
    async fn a_resolve_that_raced_a_reset_is_not_held() {
        let (holder, source) = (TokenHolder::new("GitHub"), Fake::new(&[Ok("new")]));
        let raced = async {
            holder.reset();
            Ok::<_, Infallible>(Ok(Secret::new("old")))
        };
        assert_eq!(holder.get(raced).await.unwrap(), Ok(Secret::new("old")));
        assert_eq!(holder.health(), None);
        let token = holder.get(source.resolve()).await.unwrap();
        assert_eq!(token, Ok(Secret::new("new")));
    }

    #[tokio::test]
    async fn retry_unstops_and_holds_only_what_the_caller_keeps() {
        let holder = TokenHolder::new("GitHub");
        holder.stop(0, &Failure::new("no"));
        let stale = holder.retry();
        let generation = holder.retry();
        assert_eq!(holder.stopped(), None);
        assert!(!holder.keep(stale, Secret::new("stale")));
        holder.note(stale, Ok(()));
        assert_eq!(holder.cached(), None);
        assert_eq!(holder.health(), Some(Err("no".to_owned())));
        assert!(holder.keep(generation, Secret::new("kept")));
        holder.note(generation, Ok(()));
        assert_eq!(holder.cached(), Some(Secret::new("kept")));
        assert_eq!(holder.health(), Some(Ok(())));
        assert_eq!(holder.generation(), generation);
    }

    #[tokio::test]
    async fn a_change_of_health_or_a_stop_ticks() {
        let holder = TokenHolder::new("GitHub");
        let source = Fake::new(&[Ok("one"), Ok("two"), Ok("two")]);
        let mut changes = holder.changes();
        let one = holder.get(source.resolve()).await.unwrap().unwrap();
        assert!(changes.has_changed().unwrap());
        changes.mark_unchanged();
        let two = holder
            .rejected(&one, source.resolve())
            .await
            .unwrap()
            .unwrap();
        assert!(!changes.has_changed().unwrap(), "still healthy");
        let _ = holder.rejected(&two, source.resolve()).await.unwrap();
        assert!(changes.has_changed().unwrap());
    }

    #[tokio::test]
    async fn a_source_is_a_command_or_a_value_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("token");
        std::fs::write(&file, "from-a-value").unwrap();
        let path = std::env::var_os("PATH").unwrap_or_default();
        for (source, expected) in [
            (
                Source::Command("printf %s from-a-command".into()),
                "from-a-command",
            ),
            (Source::Value(file), "from-a-value"),
        ] {
            let token = source.resolve(Duration::from_secs(5), &path).await;
            assert_eq!(token, Ok(Secret::new(expected)));
        }
    }
}
