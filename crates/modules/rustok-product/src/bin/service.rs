//! # RusToK Product Catalog Service
//!
//! FBA microservice extraction: standalone authenticated gRPC service host for the
//! RusToK Product catalog read port. This is a domain-owned deployment unit, not a
//! platform host application — see `AGENTS.md` §5 and `docs/modules/registry.md`.
//!
//! Provides out-of-process `ProductCatalogReadPort` access over TLS/loopback gRPC.

use std::{
    env, fmt,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use rustok_api::PortActor;
use rustok_core::events::{ReliabilityLevel, TransactionalEventBus};
use rustok_events_embedded::database_publisher;
use rustok_outbox_storage::idempotency;
use rustok_product::{
    CatalogService, PRODUCT_LOCALE_REPLAY_READ_CLAIM, PRODUCT_VARIANT_REPLAY_READ_CLAIM,
    PostgresProductLocaleReplay, PostgresProductVariantReplay,
    entities::{Product, ProductVariant},
    services::{CanonicalProductIndexRefreshEventFactory, ProductIndexRefreshRelayStep},
};
use rustok_product_ports::grpc::{
    ProductCatalogCommandGrpcService, ProductCatalogGrpcBearerAuthenticator,
    ProductCatalogGrpcBearerInterceptor, ProductCatalogGrpcOperation, ProductCatalogGrpcService,
    proto::product_catalog_command_service_server::ProductCatalogCommandServiceServer,
    proto::product_catalog_read_service_server::ProductCatalogReadServiceServer,
};
use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection, EntityTrait};
use tokio::net::TcpListener;
use tonic::transport::{Identity, Server, ServerTlsConfig, server::TcpIncoming};
use url::Url;
use uuid::Uuid;

mod channel_convergence;
mod flex_schema_refresh;
mod index_refresh;
mod pricing;
mod taxonomy;

const DEFAULT_BIND: &str = "127.0.0.1:7443";
const DEFAULT_DATABASE_CONNECT_TIMEOUT_MS: u64 = 5_000;
const DEFAULT_DATABASE_MAX_CONNECTIONS: u32 = 20;
const MAX_DATABASE_CONNECT_TIMEOUT_MS: u64 = 30_000;
const MAX_DATABASE_CONNECTIONS: u32 = 200;
const REQUIRED_SCHEMA_TABLES: [&str; 4] = [
    "products",
    "product_variants",
    "product_attached_localized_values",
    "product_index_refresh_causes",
];

const BIND_ENV: &str = "RUSTOK_PRODUCT_CATALOG_SERVICE_BIND";
const DATABASE_URL_ENV: &str = "RUSTOK_PRODUCT_CATALOG_DATABASE_URL";
const DATABASE_CONNECT_TIMEOUT_MS_ENV: &str = "RUSTOK_PRODUCT_CATALOG_DATABASE_CONNECT_TIMEOUT_MS";
const DATABASE_MAX_CONNECTIONS_ENV: &str = "RUSTOK_PRODUCT_CATALOG_DATABASE_MAX_CONNECTIONS";
const BEARER_TOKEN_ENV: &str = "RUSTOK_PRODUCT_CATALOG_GRPC_BEARER_TOKEN";
const ATTACHED_VALUES_READ_TOKEN_ENV: &str =
    "RUSTOK_PRODUCT_ATTACHED_VALUES_READ_GRPC_BEARER_TOKEN";
const ATTACHED_VALUES_WRITE_TOKEN_ENV: &str =
    "RUSTOK_PRODUCT_ATTACHED_VALUES_WRITE_GRPC_BEARER_TOKEN";
const LOCALE_REPLAY_TOKEN_ENV: &str = "RUSTOK_PRODUCT_LOCALE_REPLAY_GRPC_BEARER_TOKEN";
const VARIANT_REPLAY_TOKEN_ENV: &str = "RUSTOK_PRODUCT_VARIANT_REPLAY_GRPC_BEARER_TOKEN";
const TRUSTED_SERVICE_ACTOR_ENV: &str = "RUSTOK_PRODUCT_CATALOG_TRUSTED_SERVICE_ACTOR";
const COMMAND_BEARER_TOKEN_ENV: &str = "RUSTOK_PRODUCT_CATALOG_COMMAND_GRPC_BEARER_TOKEN";
const COMMAND_ACTOR_ID_ENV: &str = "RUSTOK_PRODUCT_CATALOG_COMMAND_ACTOR_ID";
const TLS_CERT_PATH_ENV: &str = "RUSTOK_PRODUCT_CATALOG_SERVICE_TLS_CERT_PATH";
const TLS_KEY_PATH_ENV: &str = "RUSTOK_PRODUCT_CATALOG_SERVICE_TLS_KEY_PATH";
const ALLOW_INSECURE_LOOPBACK_ENV: &str = "RUSTOK_PRODUCT_CATALOG_SERVICE_ALLOW_INSECURE_LOOPBACK";
const FLEX_SCHEMA_PROJECTION_ENV: &str = "RUSTOK_PRODUCT_USE_FLEX_SCHEMA_PROJECTION";

#[derive(Clone, Eq, PartialEq)]
struct RedactedSecret(String);

impl RedactedSecret {
    fn new(value: String) -> Self {
        Self(value)
    }

    fn expose(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for RedactedSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum ServiceTransport {
    Tls {
        cert_path: PathBuf,
        key_path: PathBuf,
    },
    InsecureLoopback,
}

impl ServiceTransport {
    fn label(&self) -> &'static str {
        match self {
            Self::Tls { .. } => "tls",
            Self::InsecureLoopback => "insecure_loopback",
        }
    }
}

#[derive(Clone, Debug)]
struct ServiceConfig {
    bind: SocketAddr,
    database_url: RedactedSecret,
    database_target: String,
    database_connect_timeout: Duration,
    database_max_connections: u32,
    bearer_token: RedactedSecret,
    trusted_service_actor: String,
    attached_values_read_authentication: Option<ProductCatalogGrpcBearerAuthenticator>,
    attached_values_write_authentication: Option<ProductCatalogGrpcBearerAuthenticator>,
    locale_replay_authentication: Option<ProductCatalogGrpcBearerAuthenticator>,
    variant_replay_authentication: Option<ProductCatalogGrpcBearerAuthenticator>,
    command_authentication: Option<ProductCatalogGrpcBearerAuthenticator>,
    use_flex_schema_projection: bool,
    transport: ServiceTransport,
}

impl ServiceConfig {
    fn from_environment() -> Result<Self> {
        let bind = optional_env(BIND_ENV)
            .unwrap_or_else(|| DEFAULT_BIND.to_string())
            .parse::<SocketAddr>()
            .with_context(|| format!("{BIND_ENV} must be an IP socket address"))?;

        let database_url =
            first_required_env(&[DATABASE_URL_ENV, "RUSTOK_DATABASE_URL", "DATABASE_URL"])?;
        let (database_url, database_target) = validate_database_url(database_url)?;

        let database_connect_timeout_ms = optional_u64(
            DATABASE_CONNECT_TIMEOUT_MS_ENV,
            DEFAULT_DATABASE_CONNECT_TIMEOUT_MS,
        )?;
        if !(1..=MAX_DATABASE_CONNECT_TIMEOUT_MS).contains(&database_connect_timeout_ms) {
            bail!(
                "{DATABASE_CONNECT_TIMEOUT_MS_ENV} must be between 1 and {MAX_DATABASE_CONNECT_TIMEOUT_MS}"
            );
        }

        let database_max_connections = optional_u32(
            DATABASE_MAX_CONNECTIONS_ENV,
            DEFAULT_DATABASE_MAX_CONNECTIONS,
        )?;
        if !(1..=MAX_DATABASE_CONNECTIONS).contains(&database_max_connections) {
            bail!(
                "{DATABASE_MAX_CONNECTIONS_ENV} must be between 1 and {MAX_DATABASE_CONNECTIONS}"
            );
        }

        let bearer_token = RedactedSecret::new(required_secret_env(BEARER_TOKEN_ENV)?);
        let trusted_service_actor =
            validate_service_actor(required_env(TRUSTED_SERVICE_ACTOR_ENV)?)?;
        let command_token = env::var(COMMAND_BEARER_TOKEN_ENV).ok();
        let command_actor = optional_env(COMMAND_ACTOR_ID_ENV);
        let attached_read_token = env::var(ATTACHED_VALUES_READ_TOKEN_ENV).ok();
        let attached_write_token = env::var(ATTACHED_VALUES_WRITE_TOKEN_ENV).ok();
        let variant_token = env::var(VARIANT_REPLAY_TOKEN_ENV).ok();
        let locale_token = env::var(LOCALE_REPLAY_TOKEN_ENV).ok();
        let other_tokens = [
            Some(bearer_token.expose()),
            command_token.as_deref(),
            attached_read_token.as_deref(),
            attached_write_token.as_deref(),
            variant_token.as_deref(),
        ];
        let variant_replay_authentication = replay_authentication(
            variant_token.as_deref(),
            VARIANT_REPLAY_TOKEN_ENV,
            &other_tokens[..4],
            PRODUCT_VARIANT_REPLAY_READ_CLAIM,
            ProductCatalogGrpcOperation::VARIANT_REPLAY,
        )?;
        let locale_replay_authentication = replay_authentication(
            locale_token.as_deref(),
            LOCALE_REPLAY_TOKEN_ENV,
            &other_tokens,
            PRODUCT_LOCALE_REPLAY_READ_CLAIM,
            ProductCatalogGrpcOperation::LOCALE_REPLAY,
        )?;
        let attached_values_read_authentication = attached_values_read_authentication(
            attached_read_token.as_deref(),
            bearer_token.expose(),
            command_token.as_deref(),
            &trusted_service_actor,
        )?;
        let command_authentication = command_authentication(
            command_token.as_deref(),
            command_actor.as_deref(),
            &bearer_token,
        )?;
        let attached_values_write_authentication = attached_values_write_authentication(
            attached_write_token.as_deref(),
            bearer_token.expose(),
            attached_read_token.as_deref(),
            command_token.as_deref().zip(command_actor.as_deref()),
        )?;
        let transport = validate_transport_security(
            bind,
            optional_path_env(TLS_CERT_PATH_ENV),
            optional_path_env(TLS_KEY_PATH_ENV),
            optional_bool(ALLOW_INSECURE_LOOPBACK_ENV, false)?,
        )?;

        Ok(Self {
            bind,
            database_url,
            database_target,
            database_connect_timeout: Duration::from_millis(database_connect_timeout_ms),
            database_max_connections,
            bearer_token,
            trusted_service_actor,
            attached_values_read_authentication,
            attached_values_write_authentication,
            variant_replay_authentication,
            locale_replay_authentication,
            command_authentication,
            use_flex_schema_projection: optional_bool(FLEX_SCHEMA_PROJECTION_ENV, false)?,
            transport,
        })
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let telemetry_config = telemetry_config();
    let has_otel = telemetry_config.otel.is_some();
    let _telemetry = rustok_telemetry::init(telemetry_config)?;

    let result = run().await;
    if has_otel {
        rustok_telemetry::otel::shutdown().await;
    }
    result
}

async fn run() -> Result<()> {
    let config = ServiceConfig::from_environment()?;
    let flex_refresh = flex_schema_refresh::FlexSchemaRefresh::from_environment(
        config.use_flex_schema_projection,
    )?;
    let index_refresh = index_refresh::IndexRefresh::from_environment()?;
    let channel_convergence = channel_convergence::ChannelConvergence::from_environment()?;
    let (taxonomy, category_parents) = taxonomy::provider_from_environment()?;
    let pricing = pricing::provider_from_environment()?;
    tracing::info!(
        bind = %config.bind,
        database_target = %config.database_target,
        transport = config.transport.label(),
        trusted_service_actor = %config.trusted_service_actor,
        "Product catalog service configuration validated"
    );

    let database = connect_database(&config).await?;
    verify_required_schema(&database).await?;
    if let Some(refresh) = &index_refresh {
        refresh.verify_schema(&database).await?;
    }
    if let Some(worker) = &channel_convergence {
        worker.verify_schema(&database).await?;
    }
    if config.use_flex_schema_projection {
        database
            .execute_unprepared(
                "SELECT tenant_id, revision, schema_json FROM product_flex_schema_projections LIMIT 0",
            )
            .await
            .map_err(|_| schema_preflight_error("product_flex_schema_projections"))?;
    }
    let commands_enabled = config.command_authentication.is_some();
    if commands_enabled {
        idempotency::verify_readable_schema(&database)
            .await
            .map_err(|_| schema_preflight_error("owner_operation_receipts"))?;
    }
    let (delivery, event_bus) = if !commands_enabled && index_refresh.is_none() {
        (None, TransactionalEventBus::read_only())
    } else {
        let (delivery, events) = database_publisher(&database).await?;
        if delivery == ReliabilityLevel::Streaming
            && let Some(refresh) = &index_refresh
        {
            refresh.verify_iggy_causal_history(&database).await?;
        }
        (Some(delivery), events)
    };
    let index_refresh = index_refresh.map(|refresh| {
        let factory = CanonicalProductIndexRefreshEventFactory;
        let step = if delivery == Some(ReliabilityLevel::Outbox) {
            ProductIndexRefreshRelayStep::for_outbox_drain(
                database.clone(),
                factory,
                event_bus.clone(),
            )
        } else {
            ProductIndexRefreshRelayStep::with_event_bus(
                database.clone(),
                factory,
                event_bus.clone(),
            )
        };
        (refresh, step)
    });
    tracing::info!(
        required_tables = ?REQUIRED_SCHEMA_TABLES,
        commands_enabled,
        ?delivery,
        "Product catalog database schema preflight passed"
    );

    let refresh_db = database.clone();
    let index_db = database.clone();
    let channel_db = database.clone();
    let attribute_filter_provider = Arc::new(rustok_product::ProductCatalogSchemaService::new(
        database.clone(),
        event_bus.clone(),
    ));
    let provider = CatalogService::new(database, event_bus);
    let provider = match pricing {
        Some(pricing) => provider.with_storefront_card_price_port(Arc::new(pricing)),
        None => provider,
    };
    let provider = match taxonomy {
        Some(taxonomy) => provider.with_taxonomy_term_names_port(Arc::new(taxonomy)),
        None => provider,
    };
    let provider = match category_parents {
        Some(parents) => provider.with_category_parents_port(Arc::new(parents)),
        None => provider,
    };
    let provider = Arc::new(if config.use_flex_schema_projection {
        provider.with_projected_flex_schema()
    } else {
        provider
    });
    let command_provider = provider.clone();
    let mut service = ProductCatalogGrpcService::new(provider.clone())
        .with_variant_identity_read_port(provider.clone())
        .with_storefront_http_read_port(provider.clone())
        .with_storefront_tag_read_port(provider.clone())
        .with_storefront_category_read_port(provider.clone())
        .with_storefront_attribute_filter_read_port(attribute_filter_provider);
    let mut interceptor = ProductCatalogGrpcBearerInterceptor::from_bearer_token(
        config.bearer_token.expose(),
        PortActor::service(config.trusted_service_actor.clone()),
    )
    .map_err(|error| anyhow!("Product catalog service authentication is invalid: {error}"))?;
    if let Some(authentication) = config.attached_values_read_authentication {
        service = service.with_attached_values_read_port(provider);
        interceptor = interceptor.with_additional_authenticator(authentication);
    }
    if let Some(authentication) = config.variant_replay_authentication {
        let replay = PostgresProductVariantReplay::new(index_db.clone());
        replay
            .verify_readable_schema()
            .await
            .map_err(|_| schema_preflight_error("Product variant replay projection"))?;
        service = service.with_variant_replay_port(Arc::new(replay));
        interceptor = interceptor.with_additional_authenticator(authentication);
    }
    if let Some(authentication) = config.locale_replay_authentication {
        let channel = channel_convergence.as_ref().ok_or_else(|| {
            anyhow!("{LOCALE_REPLAY_TOKEN_ENV} requires the Product Channel identity provider")
        })?;
        let replay =
            PostgresProductLocaleReplay::separate(index_db.clone(), channel.identity_port());
        replay
            .verify_readable_schema()
            .await
            .map_err(|_| schema_preflight_error("Product locale replay projection"))?;
        service = service.with_locale_replay_port(Arc::new(replay));
        interceptor = interceptor.with_additional_authenticator(authentication);
    }
    let service = ProductCatalogReadServiceServer::with_interceptor(service, interceptor);
    let command_service = config.command_authentication.map(|authentication| {
        let mut service = ProductCatalogCommandGrpcService::new(command_provider.clone());
        let mut interceptor = ProductCatalogGrpcBearerInterceptor::new(authentication);
        if let Some(authentication) = config.attached_values_write_authentication {
            service = service.with_attached_values_write_port(command_provider);
            interceptor = interceptor.with_additional_authenticator(authentication);
        }
        ProductCatalogCommandServiceServer::with_interceptor(service, interceptor)
    });

    let mut server = Server::builder();
    if let ServiceTransport::Tls {
        cert_path,
        key_path,
    } = &config.transport
    {
        let identity = load_tls_identity(cert_path, key_path).await?;
        server = server
            .tls_config(ServerTlsConfig::new().identity(identity))
            .context("Product catalog service TLS configuration failed")?;
    }

    let listener = TcpListener::bind(config.bind)
        .await
        .context("Product catalog gRPC listener bind failed")?;
    let bound_addr = listener
        .local_addr()
        .context("Product catalog gRPC listener address unavailable")?;
    tracing::info!(
        bind = %bound_addr,
        transport = config.transport.label(),
        commands_enabled = command_service.is_some(),
        "Product catalog gRPC service listening"
    );
    let serving = server
        .add_service(service)
        .add_optional_service(command_service)
        // A pre-bound listener bypasses the builder's default TCP_NODELAY.
        .serve_with_incoming_shutdown(
            TcpIncoming::from(listener).with_nodelay(Some(true)),
            shutdown_signal(),
        );
    let result = tokio::select! {
        result = serving => result,
        never = async {
            match flex_refresh {
                Some(refresh) => refresh.run(refresh_db).await,
                None => std::future::pending().await,
            }
        } => match never {},
        never = async {
            match index_refresh {
                Some((refresh, step)) => refresh.run(step).await,
                None => std::future::pending().await,
            }
        } => match never {},
        never = async {
            match channel_convergence {
                Some(worker) => worker.run(channel_db).await,
                None => std::future::pending().await,
            }
        } => match never {},
    };
    result.context("Product catalog gRPC service failed")
}

async fn connect_database(config: &ServiceConfig) -> Result<DatabaseConnection> {
    let mut options = ConnectOptions::new(config.database_url.expose().to_string());
    options.sqlx_logging(false);
    options.connect_timeout(config.database_connect_timeout);
    options.min_connections(1);
    options.max_connections(config.database_max_connections);

    Database::connect(options)
        .await
        .map_err(|_| anyhow!("Product catalog PostgreSQL connection failed"))
}

async fn verify_required_schema(database: &DatabaseConnection) -> Result<()> {
    Product::find()
        .one(database)
        .await
        .map_err(|_| schema_preflight_error("products"))?;
    ProductVariant::find()
        .one(database)
        .await
        .map_err(|_| schema_preflight_error("product_variants"))?;
    database
        .execute_unprepared(
            "SELECT id, tenant_id, product_id, field_key, locale, value, created_at, updated_at
         FROM product_attached_localized_values LIMIT 0",
        )
        .await
        .map_err(|_| schema_preflight_error("product_attached_localized_values"))?;
    database
        .execute_unprepared(
            "SELECT root_event_id, tenant_id, product_id, variant_id, actor_id
         FROM product_index_refresh_causes LIMIT 0",
        )
        .await
        .map_err(|_| schema_preflight_error("product_index_refresh_causes"))?;

    Ok(())
}

fn schema_preflight_error(table: &'static str) -> anyhow::Error {
    anyhow!(
        "Product catalog schema preflight failed for `{table}`; run platform migrations before starting the service"
    )
}

async fn load_tls_identity(cert_path: &Path, key_path: &Path) -> Result<Identity> {
    let certificate = tokio::fs::read(cert_path).await.with_context(|| {
        format!(
            "failed to read Product catalog TLS certificate at {}",
            cert_path.display()
        )
    })?;
    let private_key = tokio::fs::read(key_path).await.with_context(|| {
        format!(
            "failed to read Product catalog TLS private key at {}",
            key_path.display()
        )
    })?;
    Ok(Identity::from_pem(certificate, private_key))
}

fn validate_database_url(value: String) -> Result<(RedactedSecret, String)> {
    if value.is_empty() || value != value.trim() {
        bail!("Product catalog database URL must be non-empty and have no surrounding whitespace");
    }
    let parsed = Url::parse(&value).context("Product catalog database URL is invalid")?;
    if !matches!(parsed.scheme(), "postgres" | "postgresql") {
        bail!("Product catalog service requires a PostgreSQL database URL");
    }
    if parsed.fragment().is_some() {
        bail!("Product catalog database URL must not contain a fragment");
    }
    let host = parsed
        .host_str()
        .filter(|host| !host.is_empty())
        .context("Product catalog PostgreSQL URL must contain a host")?;
    let database = parsed.path().trim_matches('/');
    if database.is_empty() {
        bail!("Product catalog PostgreSQL URL must contain a database name");
    }
    let target = format!("{}:{}/{}", host, parsed.port().unwrap_or(5432), database);
    Ok((RedactedSecret::new(value), target))
}

fn validate_service_actor(value: String) -> Result<String> {
    if value.is_empty()
        || value.len() > 128
        || value != value.trim()
        || !value.bytes().all(|byte| byte.is_ascii_graphic())
    {
        bail!("{TRUSTED_SERVICE_ACTOR_ENV} must be 1..=128 visible non-whitespace ASCII bytes");
    }
    Ok(value)
}

fn replay_authentication(
    token: Option<&str>,
    setting: &str,
    other_tokens: &[Option<&str>],
    claim: &str,
    operations: [ProductCatalogGrpcOperation; 2],
) -> Result<Option<ProductCatalogGrpcBearerAuthenticator>> {
    token
        .map(|token| {
            if other_tokens.contains(&Some(token)) {
                bail!("{setting} must differ from the other Product credentials");
            }
            Ok(ProductCatalogGrpcBearerAuthenticator::new(
                token,
                PortActor::service("product-index"),
            )
            .map_err(|error| anyhow!("{setting} is invalid: {error}"))?
            .with_claim(claim)
            .with_allowed_operations(operations))
        })
        .transpose()
}

fn attached_values_read_authentication(
    token: Option<&str>,
    read_token: &str,
    command_token: Option<&str>,
    service_actor: &str,
) -> Result<Option<ProductCatalogGrpcBearerAuthenticator>> {
    let Some(token) = token else {
        return Ok(None);
    };
    if token == read_token || Some(token) == command_token {
        bail!(
            "{ATTACHED_VALUES_READ_TOKEN_ENV} must differ from the catalog read and command credentials"
        );
    }
    let authentication =
        ProductCatalogGrpcBearerAuthenticator::new(token, PortActor::service(service_actor))
            .map_err(|error| {
                anyhow!("Product attached values read authentication is invalid: {error}")
            })?
            .with_allowed_operations([ProductCatalogGrpcOperation::ReadAttachedValues]);
    Ok(Some(authentication))
}

fn command_authentication(
    token: Option<&str>,
    actor_id: Option<&str>,
    read_token: &RedactedSecret,
) -> Result<Option<ProductCatalogGrpcBearerAuthenticator>> {
    let (token, actor_id) = match (token, actor_id) {
        (None, None) => return Ok(None),
        (Some(token), Some(actor_id)) => (token, actor_id),
        _ => bail!(
            "{COMMAND_BEARER_TOKEN_ENV} and {COMMAND_ACTOR_ID_ENV} must be configured together"
        ),
    };
    if token == read_token.expose() {
        bail!("{COMMAND_BEARER_TOKEN_ENV} must differ from {BEARER_TOKEN_ENV}");
    }
    let actor_id = parse_command_actor(actor_id)?;
    let authentication =
        ProductCatalogGrpcBearerAuthenticator::new(token, PortActor::service(actor_id.to_string()))
            .map_err(|error| anyhow!("Product catalog command authentication is invalid: {error}"))?
            .with_allowed_operations(ProductCatalogGrpcOperation::COMMAND);
    Ok(Some(authentication))
}

fn attached_values_write_authentication(
    token: Option<&str>,
    read_token: &str,
    attached_read_token: Option<&str>,
    command: Option<(&str, &str)>,
) -> Result<Option<ProductCatalogGrpcBearerAuthenticator>> {
    let Some(token) = token else {
        return Ok(None);
    };
    let (command_token, actor_id) = command.ok_or_else(|| {
        anyhow!("{ATTACHED_VALUES_WRITE_TOKEN_ENV} requires the Product catalog command service")
    })?;
    if token == read_token || Some(token) == attached_read_token || token == command_token {
        bail!("{ATTACHED_VALUES_WRITE_TOKEN_ENV} must differ from the other Product credentials");
    }
    let actor_id = parse_command_actor(actor_id)?;
    let authentication =
        ProductCatalogGrpcBearerAuthenticator::new(token, PortActor::service(actor_id.to_string()))
            .map_err(|error| {
                anyhow!("Product attached values write authentication is invalid: {error}")
            })?
            .with_allowed_operations([
                ProductCatalogGrpcOperation::UpdateAttachedValues,
                ProductCatalogGrpcOperation::DeleteAttachedValues,
            ]);
    Ok(Some(authentication))
}

fn parse_command_actor(actor_id: &str) -> Result<Uuid> {
    Uuid::parse_str(actor_id)
        .ok()
        .filter(|id| !id.is_nil())
        .ok_or_else(|| anyhow!("{COMMAND_ACTOR_ID_ENV} must be a non-nil UUID"))
}

fn validate_transport_security(
    bind: SocketAddr,
    cert_path: Option<PathBuf>,
    key_path: Option<PathBuf>,
    allow_insecure_loopback: bool,
) -> Result<ServiceTransport> {
    match (cert_path, key_path) {
        (Some(cert_path), Some(key_path)) => Ok(ServiceTransport::Tls {
            cert_path,
            key_path,
        }),
        (Some(_), None) | (None, Some(_)) => {
            bail!("{TLS_CERT_PATH_ENV} and {TLS_KEY_PATH_ENV} must be configured together")
        }
        (None, None) if allow_insecure_loopback && bind.ip().is_loopback() => {
            Ok(ServiceTransport::InsecureLoopback)
        }
        (None, None) if allow_insecure_loopback => {
            bail!("{ALLOW_INSECURE_LOOPBACK_ENV} is valid only for a loopback bind address")
        }
        (None, None) => bail!(
            "Product catalog service TLS is required unless explicit loopback plaintext is enabled"
        ),
    }
}

fn required_env(name: &str) -> Result<String> {
    optional_env(name).ok_or_else(|| anyhow!("{name} must be configured"))
}

fn required_secret_env(name: &str) -> Result<String> {
    env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("{name} must be configured"))
}

fn first_required_env(names: &[&str]) -> Result<String> {
    names
        .iter()
        .find_map(|name| optional_env(name))
        .ok_or_else(|| anyhow!("{} must be configured", names.join(" or ")))
}

fn optional_env(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn optional_path_env(name: &str) -> Option<PathBuf> {
    optional_env(name).map(PathBuf::from)
}

fn optional_u64(name: &str, default: u64) -> Result<u64> {
    optional_env(name).map_or(Ok(default), |value| {
        value
            .parse::<u64>()
            .with_context(|| format!("{name} must be an unsigned integer"))
    })
}

fn optional_u32(name: &str, default: u32) -> Result<u32> {
    optional_env(name).map_or(Ok(default), |value| {
        value
            .parse::<u32>()
            .with_context(|| format!("{name} must be an unsigned integer"))
    })
}

fn optional_bool(name: &str, default: bool) -> Result<bool> {
    let Some(value) = optional_env(name) else {
        return Ok(default);
    };
    match value.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => bail!("{name} must be a boolean"),
    }
}

fn telemetry_config() -> rustok_telemetry::TelemetryConfig {
    let log_format = match env::var("RUSTOK_LOG_FORMAT").as_deref() {
        Ok("json") => rustok_telemetry::LogFormat::Json,
        _ => rustok_telemetry::LogFormat::Pretty,
    };
    let metrics = env::var("RUSTOK_METRICS")
        .map(|value| value != "0" && !value.eq_ignore_ascii_case("false"))
        .unwrap_or(false);
    let otel = env::var("OTEL_ENABLED")
        .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
        .then(rustok_telemetry::otel::OtelConfig::from_env);

    rustok_telemetry::TelemetryConfig {
        service_name: "rustok-product-catalog-service".to_string(),
        log_format,
        metrics,
        otel,
    }
}

#[cfg(unix)]
async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};

    let terminate = async {
        match signal(SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::warn!(error = %error, "failed to register Product catalog SIGTERM handler");
                std::future::pending::<()>().await;
            }
        }
    };
    tokio::select! {
        result = tokio::signal::ctrl_c() => {
            if let Err(error) = result {
                tracing::warn!(error = %error, "failed to receive Product catalog Ctrl-C signal");
            }
        }
        _ = terminate => {}
    }
    tracing::info!("Product catalog gRPC service shutdown requested");
}

#[cfg(not(unix))]
async fn shutdown_signal() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::warn!(error = %error, "failed to receive Product catalog shutdown signal");
    }
    tracing::info!("Product catalog gRPC service shutdown requested");
}

#[cfg(test)]
mod tests {
    use super::{
        REQUIRED_SCHEMA_TABLES, RedactedSecret, ServiceTransport,
        attached_values_read_authentication, attached_values_write_authentication,
        command_authentication, validate_database_url, validate_service_actor,
        validate_transport_security,
    };
    use std::{net::SocketAddr, path::PathBuf};

    #[test]
    fn secrets_are_redacted_from_debug_output() {
        let secret = RedactedSecret::new("catalog-secret".to_string());
        assert_eq!(format!("{secret:?}"), "[REDACTED]");
        assert!(!format!("{secret:?}").contains("catalog-secret"));
    }

    #[test]
    fn database_must_be_postgresql_and_debug_target_excludes_credentials() {
        let (secret, target) = validate_database_url(
            "postgres://catalog_user:catalog_password@db.internal:5433/rustok".to_string(),
        )
        .expect("valid PostgreSQL URL should be accepted");
        assert_eq!(target, "db.internal:5433/rustok");
        assert!(!target.contains("catalog_user"));
        assert!(!target.contains("catalog_password"));
        assert_eq!(format!("{secret:?}"), "[REDACTED]");
        assert!(validate_database_url("sqlite::memory:".to_string()).is_err());
    }

    #[test]
    fn required_schema_tables_belong_to_product() {
        assert_eq!(
            REQUIRED_SCHEMA_TABLES,
            [
                "products",
                "product_variants",
                "product_attached_localized_values",
                "product_index_refresh_causes",
            ]
        );
    }

    #[test]
    fn plaintext_requires_explicit_loopback_bind() {
        let loopback: SocketAddr = "127.0.0.1:7443".parse().unwrap();
        assert_eq!(
            validate_transport_security(loopback, None, None, true).unwrap(),
            ServiceTransport::InsecureLoopback
        );

        let public: SocketAddr = "0.0.0.0:7443".parse().unwrap();
        assert!(validate_transport_security(public, None, None, true).is_err());
        assert!(validate_transport_security(loopback, None, None, false).is_err());
    }

    #[test]
    fn tls_requires_certificate_and_key_as_a_pair() {
        let bind: SocketAddr = "0.0.0.0:7443".parse().unwrap();
        let cert = PathBuf::from("server.crt");
        let key = PathBuf::from("server.key");
        assert_eq!(
            validate_transport_security(bind, Some(cert.clone()), Some(key.clone()), false)
                .unwrap(),
            ServiceTransport::Tls {
                cert_path: cert,
                key_path: key,
            }
        );
        assert!(
            validate_transport_security(bind, Some(PathBuf::from("server.crt")), None, false,)
                .is_err()
        );
    }

    #[test]
    fn trusted_service_actor_is_server_configured_and_bounded() {
        assert_eq!(
            validate_service_actor("rustok-server".to_string()).unwrap(),
            "rustok-server"
        );
        assert!(validate_service_actor(" caller".to_string()).is_err());
        assert!(validate_service_actor("caller service".to_string()).is_err());
    }

    #[test]
    fn attached_values_read_requires_a_distinct_credential_when_enabled() {
        let configure = |token| {
            attached_values_read_authentication(
                token,
                "read-secret",
                Some("write-secret"),
                "gateway",
            )
        };
        assert!(configure(None).unwrap().is_none());
        assert!(configure(Some("read-secret")).is_err());
        assert!(configure(Some("write-secret")).is_err());
        assert!(configure(Some("attached-secret")).unwrap().is_some());
    }

    #[test]
    fn commands_require_a_distinct_secret_and_a_valid_service_actor() {
        let read_token = RedactedSecret::new("read-secret".to_string());
        let actor = "d8861f32-4895-4b34-89f9-d4ca86238491";
        assert!(
            command_authentication(None, None, &read_token)
                .unwrap()
                .is_none()
        );
        assert!(
            command_authentication(Some("write-secret"), Some(actor), &read_token)
                .unwrap()
                .is_some()
        );
        for (token, id, reason) in [
            (Some("write-secret"), None, "configured together"),
            (None, Some(actor), "configured together"),
            (Some("read-secret"), Some(actor), "must differ"),
            (Some("write-secret"), Some("rustok-server"), "non-nil UUID"),
            (
                Some("write-secret"),
                Some("00000000-0000-0000-0000-000000000000"),
                "non-nil UUID",
            ),
        ] {
            assert!(
                command_authentication(token, id, &read_token)
                    .unwrap_err()
                    .to_string()
                    .contains(reason)
            );
        }
    }

    #[test]
    fn attached_values_write_credential_requires_separate_secret_and_enabled_commands() {
        let actor = "d8861f32-4895-4b34-89f9-d4ca86238491";
        let configure = |token, command| {
            attached_values_write_authentication(
                token,
                "read-secret",
                Some("attached-read-secret"),
                command,
            )
        };
        let command = Some(("command-secret", actor));
        assert!(configure(None, None).unwrap().is_none());
        assert!(configure(Some("attached-write-secret"), None).is_err());
        for token in ["read-secret", "attached-read-secret", "command-secret"] {
            assert!(configure(Some(token), command).is_err());
        }
        assert!(
            configure(Some("attached-write-secret"), command)
                .unwrap()
                .is_some()
        );
    }
}
