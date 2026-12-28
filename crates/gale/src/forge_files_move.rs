//! Moves the GitHub Forge's Value files to `secrets/forges/github/`
//! (ADR 0016), which SQL migrations cannot do.
//!
//! Delete this once no supported upgrade path starts below schema 16.

use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;

use crate::secrets::GITHUB_FORGE;
use crate::spindrift::FORGE_SECRET;

pub(crate) fn run(secrets_dir: &Path) -> io::Result<()> {
    let forge = secrets_dir.join("forges").join(GITHUB_FORGE);
    move_once(
        &secrets_dir.join("gale").join(FORGE_SECRET),
        &forge.join(FORGE_SECRET),
    )?;
    move_once(&secrets_dir.join("credential"), &forge.join("credential"))
}

/// One atomic rename, so an interrupted start leaves `old` or `new` whole and
/// the next start finishes.
fn move_once(old: &Path, new: &Path) -> io::Result<()> {
    if !old.try_exists()? {
        return Ok(());
    }
    if new.try_exists()? {
        tracing::warn!(
            old = %old.display(),
            new = %new.display(),
            "left a stale file where it was: the Forge already has one"
        );
        return Ok(());
    }
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(new.parent().expect("a moved file has a directory"))?;
    std::fs::rename(old, new)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::app::{App, Options};
    use crate::config::Config;
    use crate::secrets::{Name, Scope};

    fn put(root: &Path, file: &str, content: &str) {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    fn read(root: &Path, file: &str) -> Option<String> {
        std::fs::read_to_string(root.join(file)).ok()
    }

    /// Nothing in the background, so a boot asks GitHub nothing.
    fn quiet() -> Options {
        Options {
            poll_every: None,
            admit: false,
            prune_every: None,
            remint: false,
            ..Options::default()
        }
    }

    fn logged(work: impl FnOnce()) -> String {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log");
        let file = std::fs::File::create(&path).unwrap();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(std::sync::Arc::new(file))
            .finish();
        tracing::subscriber::with_default(subscriber, work);
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn moves_the_gale_wide_gh_token_to_the_forge() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(root, "gale/GH_TOKEN", "ghp_old");

        run(root).unwrap();

        assert_eq!(read(root, "forges/github/GH_TOKEN").unwrap(), "ghp_old");
        assert_eq!(read(root, "gale/GH_TOKEN"), None);
        for parent in ["forges", "forges/github"] {
            let mode = root.join(parent).metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "{parent}");
        }
    }

    #[test]
    fn moves_the_credential_directory_to_the_forge() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(root, "gale/GH_TOKEN", "ghp_old");
        put(root, "credential/token", "ghp_credential");
        put(root, "credential/app-key", "key");

        run(root).unwrap();

        let token = read(root, "forges/github/credential/token");
        assert_eq!(token.unwrap(), "ghp_credential");
        let key = read(root, "forges/github/credential/app-key");
        assert_eq!(key.unwrap(), "key");
        assert!(!root.join("credential").exists());
    }

    #[test]
    fn a_data_dir_with_nothing_to_move_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("secrets");

        run(&root).unwrap();

        assert!(!root.exists());
    }

    #[test]
    fn an_existing_new_path_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(root, "gale/GH_TOKEN", "ghp_old");
        put(root, "credential/token", "old_credential");
        put(root, "forges/github/GH_TOKEN", "ghp_new");
        put(root, "forges/github/credential/token", "new_credential");

        let log = logged(|| run(root).unwrap());

        for (old, new) in [
            ("gale/GH_TOKEN", "forges/github/GH_TOKEN"),
            ("credential", "forges/github/credential"),
        ] {
            let old = format!("old={} ", root.join(old).display());
            let line = log.lines().find(|l| l.contains(&old)).expect("a warning");
            assert!(line.contains("WARN"), "{line}");
            assert!(line.contains(&format!("new={}", root.join(new).display())));
        }
        assert_eq!(read(root, "forges/github/GH_TOKEN").unwrap(), "ghp_new");
        let token = read(root, "forges/github/credential/token");
        assert_eq!(token.unwrap(), "new_credential");
        assert_eq!(read(root, "gale/GH_TOKEN").unwrap(), "ghp_old");
        assert_eq!(read(root, "credential/token").unwrap(), "old_credential");
    }

    #[test]
    fn an_interrupted_move_resumes_and_a_later_run_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        put(root, "forges/github/GH_TOKEN", "ghp_old");
        put(root, "credential/token", "ghp_credential");

        for _ in 0..2 {
            // An `old` that is simply absent is not worth a warning.
            assert!(!logged(|| run(root).unwrap()).contains("gale/GH_TOKEN"));

            assert_eq!(read(root, "forges/github/GH_TOKEN").unwrap(), "ghp_old");
            let token = read(root, "forges/github/credential/token");
            assert_eq!(token.unwrap(), "ghp_credential");
        }
    }

    #[tokio::test]
    async fn booting_gale_moves_the_files() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join(".gale");
        let config = Config {
            data_dir: Some(data_dir.clone()),
            port: 0,
            log_level: "info".into(),
        };

        // A first start replaces the Forge's GH_TOKEN, so plant the old file in a
        // data dir that has already had one, as an upgraded install has.
        let boot = || App::boot_with_options(&config, quiet());
        boot().await.unwrap();
        put(&data_dir, "secrets/gale/GH_TOKEN", "ghp_old");

        let _app = boot().await.unwrap();

        let moved = read(&data_dir, "secrets/forges/github/GH_TOKEN");
        assert_eq!(moved.unwrap(), "ghp_old");
    }

    #[tokio::test]
    async fn an_upgraded_installs_values_still_resolve() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join(".gale");
        put(&data_dir, "secrets/gale/GH_TOKEN", "ghp_value");
        put(&data_dir, "secrets/credential/token", "ghp_credential");
        let db = rusqlite::Connection::open(data_dir.join("gale.db")).unwrap();
        db.execute_batch(include_str!("../tests/fixtures/upgrade/v15.sql"))
            .unwrap();
        // Values in place of the fixture's Commands, and no Consumers, so the
        // boot runs nothing and reaches no repo.
        db.execute_batch(
            r#"
            DELETE FROM secrets WHERE scope <> 'gale' OR name <> 'GH_TOKEN';
            UPDATE secrets SET command = NULL, value_set_at = '2026-04-03T10:00:00.000Z';
            UPDATE settings
               SET value = '{"kind":"token","value_set_at":"2026-04-03T10:00:00.000Z"}'
             WHERE key = 'credential';
            DELETE FROM consumers;
            DELETE FROM clones;
            DELETE FROM revisions;
            DELETE FROM label_swaps;
            "#,
        )
        .unwrap();
        drop(db);
        let config = Config {
            data_dir: Some(data_dir),
            port: 0,
            log_level: "info".into(),
        };

        let app = App::boot_with_options(&config, quiet()).await.unwrap();

        let state = app.state();
        let name = Name::parse(FORGE_SECRET).unwrap();
        let secret = state.secrets.resolve(&Scope::github(), &name).await;
        assert_eq!(
            secret.unwrap().expect("the Secret resolves").expose(),
            "ghp_value"
        );
        let token = state.credential.token_for("acme").await.unwrap();
        assert_eq!(
            token.expect("the credential resolves").expose(),
            "ghp_credential"
        );
    }

    #[tokio::test]
    async fn a_failed_move_stops_the_boot_naming_the_step_and_path() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join(".gale");
        put(&data_dir, "secrets/gale/GH_TOKEN", "ghp_old");
        put(&data_dir, "secrets/forges", "a file where a directory goes");
        let config = Config {
            data_dir: Some(data_dir.clone()),
            port: 0,
            log_level: "info".into(),
        };

        let booted = App::boot(&config).await;

        let why = format!("{:#}", booted.err().expect("boot fails"));
        let secrets_dir = data_dir.join("secrets").display().to_string();
        assert!(why.contains("moving the GitHub Forge's files"), "{why}");
        assert!(why.contains(&secrets_dir), "{why}");
    }
}
