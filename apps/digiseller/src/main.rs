use std::sync::Arc;

use anyhow::Context;
use url::Url;

mod client;
mod config;
mod supplier;

#[cfg(test)]
mod tests;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new("rustok_digiseller=info"))
        .init();
    let config = Arc::new(config::Config::from_env()?);
    let bind = config.bind;
    let upstream =
        client::Upstream::new(config.clone(), Url::parse("https://api.digiseller.com/")?)?;
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .context("Cannot bind Digiseller adapter")?;
    tracing::info!(%bind, "Digiseller adapter listening");
    axum::serve(listener, supplier::router(config, upstream)).await?;
    Ok(())
}
