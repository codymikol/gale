//! Bootstrap flags (R-PKG-2). Everything else is configured in the database.

use std::path::PathBuf;

use clap::Parser;

/// gale's default port on loopback.
pub const DEFAULT_PORT: u16 = 7314;

#[derive(Debug, Clone, Parser)]
#[command(name = "gale", version, about)]
pub struct Config {
    /// Where gale keeps its database, token, Clones and Runs [default: ~/.gale]
    #[arg(long, env = "GALE_DATA_DIR")]
    pub data_dir: Option<PathBuf>,

    /// The loopback port to serve the web app and API on
    #[arg(long, env = "GALE_PORT", default_value_t = DEFAULT_PORT)]
    pub port: u16,

    /// A tracing filter: error, warn, info, debug, trace, or per-module directives
    #[arg(long, env = "GALE_LOG_LEVEL", default_value = "info")]
    pub log_level: String,
}

impl Config {
    /// The data dir to use: `--data-dir`, else `~/.gale`.
    pub fn data_dir(&self) -> anyhow::Result<PathBuf> {
        match &self.data_dir {
            Some(dir) => Ok(dir.clone()),
            None => std::env::home_dir()
                .map(|home| home.join(".gale"))
                .ok_or_else(|| anyhow::anyhow!("cannot find a home directory; pass --data-dir")),
        }
    }
}
