#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
use anyhow::Result;
use rgb_musik_hub::{api, config::ConfigStore, runtime::AppState};
use std::net::SocketAddr;

#[tokio::main]
async fn main() -> Result<()> {
    let store = ConfigStore::system()?;
    let log_dir = store.path().parent().unwrap().join("logs");
    std::fs::create_dir_all(&log_dir)?;
    let file = tracing_appender::rolling::daily(log_dir, "rgb-musik-hub.log");
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive("rgb_musik_hub=info".parse()?),
        )
        .with_writer(file)
        .init();
    let state = AppState::new(store.load()?, store);
    let address = SocketAddr::from(([127, 0, 0, 1], 8787));
    let listener = match tokio::net::TcpListener::bind(address).await {
        Ok(listener) => listener,
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            let existing = reqwest::get("http://127.0.0.1:8787/api/v1/runtime/status").await;
            if existing.is_ok_and(|response| response.status().is_success()) {
                let _ = open::that("http://127.0.0.1:8787");
                return Ok(());
            }
            anyhow::bail!("Port 8787 wird bereits von einer anderen Anwendung verwendet");
        }
        Err(error) => return Err(error.into()),
    };
    if !std::env::args().any(|a| a == "--background") {
        let _ = open::that("http://127.0.0.1:8787");
    }
    tracing::info!("RGBMusikHub läuft auf http://127.0.0.1:8787");
    axum::serve(listener, api::router(state)).await?;
    Ok(())
}
