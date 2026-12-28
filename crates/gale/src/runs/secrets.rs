//! Resolving the Secrets a Run needs (R-SEC-2, R-SEC-3, R-SEC-6).

use super::*;

impl Runs {
    /// The App's installation token for the Consumer's Runs: `None` when
    /// the Consumer has its own `GH_TOKEN`, or the credential is not an App
    /// with an installation for its owner.
    pub(super) async fn app_forge(&self, consumer: &str) -> Result<Option<AppForge>, RunsError> {
        let Some(credential) = &self.inner.credential else {
            return Ok(None);
        };
        let name = Name::parse(spindrift::FORGE_SECRET).expect("a valid name");
        match self
            .inner
            .secrets
            .entry(&Scope::Consumer(consumer.to_owned()), &name)
            .await
        {
            Ok(_) => return Ok(None),
            Err(SecretsError::NotFound) => {}
            Err(err) => return Err(err.into()),
        }
        let owned = consumer.to_owned();
        let repo = self
            .inner
            .store
            .call(move |conn| {
                conn.query_row("SELECT repo FROM consumers WHERE name = ?1", [owned], |r| {
                    r.get::<_, String>(0)
                })
                .optional()
            })
            .await?
            .unwrap_or_default();
        let owner = crate::consumers::Repo::owner_of(&repo);
        match credential.app_forge(owner).await? {
            Ok(app) => Ok(app),
            Err(failure) => Err(RunsError::SecretsUnavailable(format!(
                "the Forge credential, {failure}"
            ))),
        }
    }

    /// Resolves the Secrets a Run of `consumer` needs, without launching
    /// anything (R-SEC-3): `Err(RunsError::SecretsUnavailable)` when one
    /// fails. Values that resolve stay cached for the launch.
    /// `driver` is the Prepared revision's Driver, or `""` when there is
    /// none yet (then only `GH_TOKEN` is needed).
    pub async fn check_secrets(&self, consumer: &str, driver: &str) -> Result<(), RunsError> {
        let app = self.app_forge(consumer).await?.is_some();
        for wanted in spindrift::needed_secrets(driver) {
            if app && wanted == spindrift::FORGE_SECRET {
                continue;
            }
            let name = Name::parse(wanted).expect("a valid name");
            match self.inner.secrets.resolve_for(consumer, &name).await {
                Ok(Resolved {
                    scope,
                    value: Err(failure),
                }) => return Err(unavailable(&scope, wanted, &failure)),
                Ok(_) | Err(SecretsError::NotFound) => {}
                Err(err) => return Err(err.into()),
            }
        }
        Ok(())
    }

    /// The Run's Secret env (R-SEC-2): the Driver's credential and
    /// `GH_TOKEN` (the Forge credential, R-SEC-6), each from the Consumer's
    /// own entry, else the GitHub Forge's, else the gale-wide one, and only
    /// if one is set; the names to keep out of the environment (the knobs,
    /// every candidate gale did not resolve, and every `<NAME>_CMD`, since
    /// gale never uses spindrift's `_CMD`); and the entries resolved.
    /// With an App installation as the Forge credential, `GH_TOKEN` is its
    /// token and the Run gets its refresh file.
    pub(super) async fn resolve(
        &self,
        consumer: &str,
        prepared: &PreparedRevision,
    ) -> Result<Resolution, RunsError> {
        let mut env = Vec::new();
        let mut unset: Vec<String> = prepared.knobs.clone();
        let mut names = Vec::new();
        let app = self.app_forge(consumer).await?;
        let refresh_file = app.as_ref().map(|a| a.refresh_file.clone());
        for wanted in spindrift::needed_secrets(&prepared.driver) {
            let name = Name::parse(wanted).expect("a valid name");
            unset.push(format!("{wanted}_CMD"));
            if wanted == spindrift::FORGE_SECRET
                && let Some(app) = &app
            {
                env.push((wanted.to_owned(), app.token.clone()));
                continue;
            }
            match self.inner.secrets.resolve_for(consumer, &name).await {
                Ok(Resolved {
                    scope,
                    value: Ok(value),
                }) => {
                    env.push((wanted.to_owned(), value));
                    names.push((scope, name));
                }
                Ok(Resolved {
                    scope,
                    value: Err(failure),
                }) => return Err(unavailable(&scope, wanted, &failure)),
                Err(SecretsError::NotFound) => unset.push(wanted.to_owned()),
                Err(err) => return Err(err.into()),
            }
        }
        Ok((env, unset, names, refresh_file))
    }
}

/// Secrets unavailable (R-SEC-3), saying whose entry failed and how.
pub(super) fn unavailable(
    scope: &Scope,
    wanted: &str,
    failure: &crate::secrets::Failure,
) -> RunsError {
    let whose = match scope {
        Scope::Gale => "the gale-wide Secret".to_owned(),
        Scope::Forge(name) => format!("{} Secret", crate::secrets::forge_possessive(name)),
        Scope::Consumer(c) => format!("{c}'s own Secret"),
    };
    RunsError::SecretsUnavailable(format!("{whose} {wanted} did not resolve ({failure})"))
}

/// A Run's resolved Secret env, the names to unset, the entries resolved,
/// and the App installation token file for `--gh-token-refresh-file`.
pub(super) type Resolution = (
    Vec<(String, Secret)>,
    Vec<String>,
    Vec<(Scope, Name)>,
    Option<PathBuf>,
);
