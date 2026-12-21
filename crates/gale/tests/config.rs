//! Bootstrap flags and their `GALE_*` env equivalents (R-PKG-2).
//!
//! One test only: it sets process env, which other tests in the same binary
//! would race with.
#![allow(unsafe_code)] // std::env::set_var; safe here as the only test in its binary.

use clap::Parser;
use gale::config::{Config, DEFAULT_PORT};

#[test]
fn flags_then_env_then_defaults() {
    for k in ["GALE_DATA_DIR", "GALE_PORT", "GALE_LOG_LEVEL", "HOME"] {
        unsafe { std::env::remove_var(k) };
    }
    unsafe { std::env::set_var("HOME", "/home/op") };

    let defaults = Config::try_parse_from(["gale"]).unwrap();
    assert_eq!(defaults.port, DEFAULT_PORT);
    assert_eq!(defaults.log_level, "info");
    assert_eq!(
        defaults.data_dir().unwrap(),
        std::path::Path::new("/home/op/.gale")
    );

    unsafe {
        std::env::set_var("GALE_DATA_DIR", "/srv/gale");
        std::env::set_var("GALE_PORT", "8001");
        std::env::set_var("GALE_LOG_LEVEL", "debug");
    }
    let from_env = Config::try_parse_from(["gale"]).unwrap();
    assert_eq!(
        from_env.data_dir().unwrap(),
        std::path::Path::new("/srv/gale")
    );
    assert_eq!(from_env.port, 8001);
    assert_eq!(from_env.log_level, "debug");

    let from_flags = Config::try_parse_from([
        "gale",
        "--data-dir",
        "/tmp/g",
        "--port",
        "9000",
        "--log-level",
        "warn",
    ])
    .unwrap();
    assert_eq!(
        from_flags.data_dir().unwrap(),
        std::path::Path::new("/tmp/g")
    );
    assert_eq!(from_flags.port, 9000);
    assert_eq!(from_flags.log_level, "warn");

    assert!(Config::try_parse_from(["gale", "--config", "x"]).is_err());
}
