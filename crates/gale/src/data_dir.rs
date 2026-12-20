//! gale's data dir, `~/.gale` by default (R-PKG-2): where the database, the
//! login token and (later) Clones and Run directories live.

use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct DataDir {
    root: PathBuf,
}

impl DataDir {
    /// Uses the data dir at `root`, creating it (and any missing parents)
    /// with mode `0700` on the first start. An existing dir is left as it is.
    pub fn prepare(root: &Path) -> io::Result<DataDir> {
        if !root.is_dir() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(root)?;
        }
        Ok(DataDir {
            root: root.to_owned(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `<data-dir>/gale.db` (R-STO-1).
    pub fn db_path(&self) -> PathBuf {
        self.root.join("gale.db")
    }

    /// `<data-dir>/secrets/`, where Value Secrets live in `0600` files
    /// (R-SEC-1). Created on demand by [`crate::secrets`].
    pub fn secrets_dir(&self) -> PathBuf {
        self.root.join("secrets")
    }

    /// `<data-dir>/repos/`, which holds the `local` Host's Clones, one per
    /// Consumer at `repos/<name>` (R-CON-1).
    pub fn repos_dir(&self) -> PathBuf {
        self.root.join("repos")
    }

    /// `<data-dir>/runs/`, which holds the `local` Host's Run directories,
    /// `runs/<run-id>` (R-STO-2).
    pub fn runs_dir(&self) -> PathBuf {
        self.root.join("runs")
    }

    /// `<data-dir>/git-askpass`, the `GIT_ASKPASS` helper that hands git the
    /// Forge credential from its environment (R-CON-5). It holds no secret.
    pub fn askpass_path(&self) -> PathBuf {
        self.root.join("git-askpass")
    }

    /// `<data-dir>/token` (R-AUTH-2).
    pub fn token_path(&self) -> PathBuf {
        self.root.join("token")
    }
}
