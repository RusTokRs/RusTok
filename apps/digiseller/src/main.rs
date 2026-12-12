use anyhow::Context;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new("rustok_digiseller=info"))
        .init();
    let (bind, router) = rustok_digiseller_connector::standalone::from_env()?;
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .context("Cannot bind Digiseller adapter")?;
    tracing::info!(%bind, "Digiseller adapter listening");
    axum::serve(listener, router).await?;
    Ok(())
}
