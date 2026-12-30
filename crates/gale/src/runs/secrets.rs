//! Resolving the Secrets a Run needs (R-SEC-2, R-SEC-3, R-SEC-6).

use super::*;

impl Runs {
    /// What the Consumer's Forge gives its Runs. It may mint a token, so
    /// never call it under [`Runs::hold_launches`].
    async fn run_forge(&self, consumer: &str) -> Result<RunForge, RunsError> {
        self.inner
            .forges
            .run_forge(&self.inner.store, consumer)
            .await
            .map_err(|err| match err {
                ForgeError::Store(err) => err.into(),
                other => RunsError::Forge(other),
            })
    }

    /// Resolves the Secrets a Run of `consumer` needs, without launching
    /// anything (R-SEC-3): `Err(RunsError::SecretsUnavailable)` when one
    /// fails. Values that resolve stay cached for the launch.
    /// `driver` is the Prepared revision's Driver, or `""` when there is
    /// none yet (then only `GH_TOKEN` is needed).
    pub async fn check_secrets(&self, consumer: &str, driver: &str) -> Result<(), RunsError> {
        let forge = self.run_forge(consumer).await?;
        for wanted in spindrift::needed_secrets(driver) {
            if wanted == spindrift::FORGE_SECRET {
                forge_value(&forge)?;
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
    /// The Forge credential goes in the Forge's own token name, along with
    /// the spindrift flags the Forge adds (an App installation's refresh
    /// file).
    ///
    /// It may run a Secret's Command or mint a token, so never call it under
    /// [`Runs::hold_launches`].
    pub(crate) async fn resolve(
        &self,
        consumer: &str,
        prepared: &PreparedRevision,
    ) -> Result<Resolution, RunsError> {
        let mut env = Vec::new();
        let mut unset: Vec<String> = prepared.knobs.clone();
        let mut names = Vec::new();
        // Taken first, so an entry added while resolving is seen too.
        let mut nearest = Vec::new();
        for wanted in spindrift::needed_secrets(&prepared.driver) {
            let name = Name::parse(wanted).expect("a valid name");
            let scope = self.inner.secrets.nearest(consumer, &name).await?;
            nearest.push((name, scope));
        }
        let forge = self.run_forge(consumer).await?;
        for wanted in spindrift::needed_secrets(&prepared.driver) {
            if wanted == spindrift::FORGE_SECRET {
                unset.push(format!("{}_CMD", forge.secret));
                match forge_value(&forge)? {
                    Some((value, entry)) => {
                        env.push((forge.secret.to_owned(), value));
                        names.extend(entry);
                    }
                    None => unset.push(forge.secret.to_owned()),
                }
                continue;
            }
            let name = Name::parse(wanted).expect("a valid name");
            unset.push(format!("{wanted}_CMD"));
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
        Ok(Resolution {
            consumer: consumer.to_owned(),
            env,
            unset,
            entries: names,
            flags: forge.flags,
            nearest,
        })
    }

    /// Whether every entry behind `resolution` is still cached with the value
    /// it holds, and each needed name still comes from the scope it did: false
    /// once an entry was dropped or replaced, or a nearer one (for an unset
    /// name, any) was added.
    ///
    /// A minted token has no entry: removing or replacing the App it came from
    /// goes unnoticed, and the Run being launched still gets the old token.
    ///
    /// It reads the store but runs no Command, so it may be called under
    /// [`Runs::hold_launches`].
    pub(crate) async fn is_current(&self, resolution: &Resolution) -> Result<bool, RunsError> {
        let cached = resolution.entries.iter().all(|(scope, name)| {
            self.inner
                .secrets
                .cached(scope, name)
                .is_some_and(|cached| {
                    let env = &resolution.env;
                    env.iter().any(|(k, v)| k == name.as_str() && *v == cached)
                })
        });
        if !cached {
            return Ok(false);
        }
        for (name, was) in &resolution.nearest {
            if self
                .inner
                .secrets
                .nearest(&resolution.consumer, name)
                .await?
                != *was
            {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// The Forge credential to pass and, when it is a Secret entry's, which one.
#[allow(clippy::type_complexity)]
fn forge_value(forge: &RunForge) -> Result<Option<(Secret, Option<(Scope, Name)>)>, RunsError> {
    match &forge.credential {
        RunCredential::Unset => Ok(None),
        RunCredential::Minted(Ok(token)) => Ok(Some((token.clone(), None))),
        RunCredential::Minted(Err(failure)) => Err(RunsError::SecretsUnavailable(format!(
            "the Forge credential, {failure}"
        ))),
        RunCredential::Entry(Resolved {
            scope,
            value: Ok(value),
        }) => {
            let name = Name::parse(forge.secret).expect("a valid name");
            Ok(Some((value.clone(), Some((scope.clone(), name)))))
        }
        RunCredential::Entry(Resolved {
            scope,
            value: Err(failure),
        }) => Err(unavailable(scope, forge.secret, failure)),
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

/// What [`Runs::resolve`] found for one Run.
#[derive(Clone)]
pub(crate) struct Resolution {
    consumer: String,
    pub(super) env: Vec<(String, Secret)>,
    pub(super) unset: Vec<String>,
    pub(super) entries: Vec<(Scope, Name)>,
    /// The Forge's spindrift flags.
    pub(super) flags: Vec<String>,
    /// Where each needed name came from, if anywhere.
    nearest: Vec<(Name, Option<Scope>)>,
}
