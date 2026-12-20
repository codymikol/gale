//! The data dir and the login token (R-PKG-2, R-AUTH-2).

use std::os::unix::fs::PermissionsExt;

use gale::auth::Token;
use gale::data_dir::DataDir;

fn mode(path: &std::path::Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn the_first_start_creates_the_data_dir_0700() {
    let parent = tempfile::tempdir().unwrap();
    let path = parent.path().join("nested").join(".gale");

    let dir = DataDir::prepare(&path).unwrap();

    assert_eq!(mode(&path), 0o700);
    assert_eq!(dir.db_path(), path.join("gale.db"));
}

#[test]
fn an_existing_data_dir_is_used_as_it_is() {
    let parent = tempfile::tempdir().unwrap();
    let path = parent.path().join(".gale");
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("keep"), "x").unwrap();

    DataDir::prepare(&path).unwrap();

    assert!(path.join("keep").exists());
}

#[test]
fn the_first_start_writes_a_0600_token_and_later_starts_reuse_it() {
    let parent = tempfile::tempdir().unwrap();
    let dir = DataDir::prepare(&parent.path().join(".gale")).unwrap();

    let first = Token::load_or_create(&dir).unwrap();
    let again = Token::load_or_create(&dir).unwrap();

    assert_eq!(mode(&dir.token_path()), 0o600);
    assert_eq!(first.secret(), again.secret());
    assert!(first.secret().len() >= 32, "token too short to be a secret");
}

#[test]
fn deleting_the_token_file_rotates_the_token() {
    let parent = tempfile::tempdir().unwrap();
    let dir = DataDir::prepare(&parent.path().join(".gale")).unwrap();
    let first = Token::load_or_create(&dir).unwrap();

    std::fs::remove_file(dir.token_path()).unwrap();
    let rotated = Token::load_or_create(&dir).unwrap();

    assert_ne!(first.secret(), rotated.secret());
}
