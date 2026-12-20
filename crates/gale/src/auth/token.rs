use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;

use rand::RngCore;
use sha2::{Digest, Sha256};

use crate::data_dir::DataDir;

/// The login token in `<data-dir>/token` (ADR 0009). There is no rotate
/// command: deleting the file and restarting mints a new one.
#[derive(Clone)]
pub struct Token {
    secret: String,
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(..)")
    }
}

impl Token {
    /// Reads the token file, or writes a fresh random token with mode `0600`
    /// when there is none.
    pub fn load_or_create(dir: &DataDir) -> io::Result<Token> {
        let path = dir.token_path();
        match std::fs::read_to_string(&path) {
            Ok(s) if !s.trim().is_empty() => {
                return Ok(Token {
                    secret: s.trim().to_owned(),
                });
            }
            Ok(_) => std::fs::remove_file(&path)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let mut bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut bytes);
        let secret = hex::encode(bytes);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        writeln!(file, "{secret}")?;
        Ok(Token { secret })
    }

    /// The token itself, as it appears in the login URL.
    pub fn secret(&self) -> &str {
        &self.secret
    }

    /// What the session cookie holds: a hash of the token, never the token.
    pub fn cookie_value(&self) -> String {
        hex::encode(Sha256::digest(self.secret.as_bytes()))
    }

    /// Whether `candidate` is this token, compared in constant time.
    pub fn matches(&self, candidate: &str) -> bool {
        constant_time_eq(self.secret.as_bytes(), candidate.as_bytes())
    }

    /// Whether `candidate` is this token's cookie value, in constant time.
    pub fn matches_cookie(&self, candidate: &str) -> bool {
        constant_time_eq(self.cookie_value().as_bytes(), candidate.as_bytes())
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
