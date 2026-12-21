use std::net::{Ipv4Addr, SocketAddr};

use clap::Parser;
use gale::app::App;
use gale::config::Config;
use gale::server;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = Config::parse();
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_new(&config.log_level)?)
        .init();

    let listener =
        server::bind_loopback(SocketAddr::from((Ipv4Addr::LOCALHOST, config.port))).await?;
    let app = App::boot(&config).await?;
    tracing::info!(data_dir = %app.data_dir().root().display(), port = app.port(), "gale is up");
    // Printed on every start (R-AUTH-2), to stdout so the journal shows it.
    println!("Log in to gale: {}", app.login_url());

    server::serve_until(listener, app.router(), shutdown_signal()).await?;
    tracing::info!("gale stopped; Runs carry on");
    Ok(())
}

async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("install SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}
