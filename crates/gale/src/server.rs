//! The listener: loopback only (R-AUTH-1, ADR 0009). Remote access goes
//! through an SSH tunnel or a same-host reverse proxy.

use std::io;
use std::net::SocketAddr;

use axum::Router;
use tokio::net::TcpListener;

/// Binds `addr`, refusing anything but a loopback address.
pub async fn bind_loopback(addr: SocketAddr) -> io::Result<TcpListener> {
    if !addr.ip().is_loopback() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "gale binds to a loopback address only, not {}; reach it through an SSH tunnel or a reverse proxy on this host",
                addr.ip()
            ),
        ));
    }
    TcpListener::bind(addr).await
}

/// Serves `app` until `shutdown` resolves.
pub async fn serve_until(
    listener: TcpListener,
    app: Router,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown)
        .await
}

/// Serves `app` forever.
pub async fn serve(listener: TcpListener, app: Router) -> io::Result<()> {
    axum::serve(listener, app).await
}
