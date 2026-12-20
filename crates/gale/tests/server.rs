//! Serving over a real socket: loopback only (R-AUTH-1), end to end.

use std::net::SocketAddr;

use gale::app::App;
use gale::config::Config;
use gale::server;

#[tokio::test]
async fn binding_to_a_non_loopback_address_is_refused() {
    for addr in ["0.0.0.0:0", "[::]:0", "192.0.2.1:0"] {
        let addr: SocketAddr = addr.parse().unwrap();
        let err = server::bind_loopback(addr).await.err().unwrap();
        assert!(err.to_string().contains("loopback"), "{addr}: {err}");
    }
}

#[tokio::test]
async fn gale_serves_the_login_url_over_loopback() {
    let listener = server::bind_loopback("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        data_dir: Some(dir.path().join(".gale")),
        port,
        log_level: "info".into(),
    };
    // Nothing listens on port 9: the first start's credential check stays local.
    let options = gale::app::Options {
        github_api: "http://127.0.0.1:9".into(),
        ..Default::default()
    };
    let app = App::boot_with_options(&config, options).await.unwrap();
    let login = app.login_url();
    tokio::spawn(server::serve(listener, app.router()));

    let reply = raw_get(
        port,
        login.trim_start_matches(&format!("http://127.0.0.1:{port}")),
    )
    .await;

    assert!(reply.starts_with("HTTP/1.1 303"), "{reply}");
    assert!(reply.contains("gale_session="), "{reply}");
}

async fn raw_get(port: u16, path: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).await.unwrap();
    out
}
