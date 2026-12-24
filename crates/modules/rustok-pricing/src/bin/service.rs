use std::{env, net::SocketAddr, sync::Arc, time::Duration};

use anyhow::{Context, Result, anyhow, bail};
use rustok_core::events::TransactionalEventBus;
use rustok_pricing::PricingProductReadBindings;
use rustok_pricing::{PricingService, entities::price};
use rustok_pricing_ports::grpc::StorefrontCardPriceGrpcService;
use rustok_product_ports::grpc::GrpcProductCatalogReadProvider;
use sea_orm::{ConnectOptions, Database, EntityTrait, QuerySelect};
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::transport::{Certificate, ClientTlsConfig, Endpoint, Identity, Server, ServerTlsConfig};
use url::{Host, Url};
use uuid::Uuid;

#[tokio::main]
async fn main() -> Result<()> {
    let bind: SocketAddr = env::var("RUSTOK_PRICING_SERVICE_BIND")
        .unwrap_or_else(|_| "127.0.0.1:7447".into())
        .parse()
        .context("invalid Pricing bind address")?;
    let mut server = Server::builder();
    match (
        env::var_os("RUSTOK_PRICING_SERVICE_TLS_CERT_PATH"),
        env::var_os("RUSTOK_PRICING_SERVICE_TLS_KEY_PATH"),
    ) {
        (Some(cert), Some(key)) => {
            let cert = tokio::fs::read(cert)
                .await
                .context("could not load Pricing TLS certificate")?;
            let key = tokio::fs::read(key)
                .await
                .context("could not load Pricing TLS key")?;
            server = server
                .tls_config(ServerTlsConfig::new().identity(Identity::from_pem(cert, key)))
                .context("invalid Pricing TLS configuration")?;
        }
        (None, None)
            if bind.ip().is_loopback()
                && enabled("RUSTOK_PRICING_SERVICE_ALLOW_INSECURE_LOOPBACK")? => {}
        _ => bail!("Pricing gRPC requires TLS or explicitly enabled IP loopback plaintext"),
    }
    let database_url = required("RUSTOK_PRICING_DATABASE_URL")?;
    if !Url::parse(&database_url).is_ok_and(|url| matches!(url.scheme(), "postgres" | "postgresql"))
    {
        bail!("Pricing requires PostgreSQL for this service profile");
    }
    let token = required("RUSTOK_PRICING_STOREFRONT_GRPC_BEARER_TOKEN")?;
    let tenants = required("RUSTOK_PRICING_STOREFRONT_GRPC_TENANTS")?
        .split(',')
        .take(129)
        .map(|id| Uuid::parse_str(id.trim()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| anyhow!("invalid Pricing tenant allowlist"))?;
    let product = product_provider()?;
    let mut options = ConnectOptions::new(database_url);
    options
        .connect_timeout(Duration::from_secs(5))
        .max_connections(12)
        .sqlx_logging(false);
    let db = Database::connect(options)
        .await
        .map_err(|_| anyhow!("Pricing database connection failed"))?;
    price::Entity::find()
        .limit(0)
        .all(&db)
        .await
        .map_err(|_| anyhow!("Pricing table unreadable; apply the owner migrations"))?;
    let runtime = PricingProductReadBindings::external(product.clone())
        .with_variant_identity_read_port(product);
    let owner = PricingService::new_with_product_catalog_read_runtime(
        db.clone(),
        TransactionalEventBus::read_only(),
        runtime,
    )
    // This process serves read-only card prices. Only the selected active Channel
    // identity is needed, not a reference reader or a write/lock participant.
    .with_channel_selection(Some(
        rustok_channel_embedded::in_process_active_selection_port(db),
    ));
    let grpc = StorefrontCardPriceGrpcService::new(Arc::new(owner), &token, tenants)?.into_server();
    let listener = TcpListener::bind(bind)
        .await
        .context("could not bind Pricing gRPC listener")?;
    server
        .add_service(grpc)
        .serve_with_incoming_shutdown(TcpListenerStream::new(listener), shutdown())
        .await
        .context("Pricing gRPC service failed")
}

fn product_provider() -> Result<Arc<GrpcProductCatalogReadProvider>> {
    let raw = required("RUSTOK_PRICING_PRODUCT_GRPC_ENDPOINT")?;
    let invalid = || anyhow!("invalid Pricing-to-Product gRPC endpoint");
    let url = Url::parse(&raw).map_err(|_| invalid())?;
    if url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(invalid());
    }
    let endpoint = Endpoint::from_shared(url.to_string())
        .map_err(|_| invalid())?
        .connect_timeout(Duration::from_secs(5));
    let local = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    let ca = env::var_os("RUSTOK_PRICING_PRODUCT_GRPC_CA_CERT_PATH");
    let endpoint = match url.scheme() {
        "https" => {
            let mut tls = ClientTlsConfig::new().with_webpki_roots();
            if let Some(ca) = ca {
                tls = tls.ca_certificate(Certificate::from_pem(
                    std::fs::read(ca).context("could not load Product gRPC CA certificate")?,
                ));
            }
            endpoint.tls_config(tls).map_err(|_| invalid())?
        }
        "http"
            if local
                && ca.is_none()
                && enabled("RUSTOK_PRICING_PRODUCT_GRPC_ALLOW_INSECURE_LOOPBACK")? =>
        {
            endpoint
        }
        _ => return Err(invalid()),
    };
    // A lazy transport avoids a startup cycle. Product's SKU identity RPC is independent of Pricing.
    Ok(Arc::new(
        GrpcProductCatalogReadProvider::from_channel(endpoint.connect_lazy())
            .with_bearer_token(required("RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN")?)?,
    ))
}

fn required(name: &str) -> Result<String> {
    env::var(name).with_context(|| format!("{name} is required"))
}
fn enabled(name: &str) -> Result<bool> {
    match env::var(name).as_deref() {
        Ok("true") => Ok(true),
        Ok("false") | Err(env::VarError::NotPresent) => Ok(false),
        _ => bail!("{name} must be true or false"),
    }
}
async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut terminate) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {
            _ = terminate.recv() => (),
            _ = tokio::signal::ctrl_c() => (),
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}
