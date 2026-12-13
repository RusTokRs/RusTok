//! Pre-switch diagnostic HTTP mode. Never enter the application bootstrap:
//! it can perform durable writes and start work before the regular router binds.

use std::{net::Ipv4Addr, num::NonZeroU16, time::Duration};

use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use sea_orm::{Database, DatabaseConnection};
use serde::Serialize;

use crate::{
    error::{Error, Result},
    services::stop_handle::HttpShutdown,
};

use super::{
    RustokSettings, apply_auth_environment_overrides, apply_database_environment_overrides,
    check_production_environment, database_connect_options, load_config, prepare_jwt_bootstrap,
    read_optional_env, resolve_database_uri, transport, validate_database_deployment,
    validate_database_runtime_policy, validate_oauth_metadata_issuer, wait_for_shutdown_signal,
};

const CHECK_TIMEOUT: Duration = Duration::from_secs(3);

/// Bind only a supervisor-selected IPv4 loopback port. There is deliberately no
/// live promotion operation on this endpoint and it is not /health/ready.
pub async fn run_candidate(port: NonZeroU16) -> Result<()> {
    let mut signal = Box::pin(wait_for_shutdown_signal());
    let (listener, router) = tokio::select! {
        biased;
        stopped = &mut signal => return stopped,
        started = async {
            let db = connect_candidate_database().await?;
            let listener = super::bind_http_listener((Ipv4Addr::LOCALHOST, port.get())).await?;
            Ok::<_, Error>((listener, diagnostic_router(db)))
        } => started?,
    };
    let shutdown = HttpShutdown::new();
    let serve = transport::serve(
        listener,
        router,
        shutdown.clone(),
        transport::TransportPolicy::candidate(),
    );
    tokio::pin!(serve);
    tokio::select! {
        biased;
        stopped = &mut signal => {
            shutdown.begin().await;
            stopped.and(serve.await)
        },
        result = &mut serve => result,
    }
}

async fn connect_candidate_database() -> Result<DatabaseConnection> {
    let mut config = load_config().await?;
    apply_auth_environment_overrides(&mut config)?;
    apply_database_environment_overrides(&mut config.database)?;
    if config.database.auto_migrate {
        return Err(Error::BadRequest(
            "native candidate requires auto-migrate to be disabled".into(),
        ));
    }
    let database_url = read_optional_env("DATABASE_URL")?;
    let uri = resolve_database_uri(database_url.as_deref(), &config.database.uri);
    if !uri.starts_with("postgres://") && !uri.starts_with("postgresql://") {
        return Err(Error::BadRequest(
            "native candidate requires PostgreSQL".into(),
        ));
    }
    let production = crate::common::is_production_security_mode();
    validate_database_deployment(&uri, production)?;
    validate_database_runtime_policy(&config.database, production)?;
    check_production_environment(&config.auth.jwt.mac_root, &uri, production)?;

    let settings = RustokSettings::from_settings(&Some(config.settings.clone()))
        .map_err(|error| Error::BadRequest(format!("Invalid rustok settings: {error}")))?;
    // Validates the keyring and issuer, but does not contact or grant authority.
    let jwt = prepare_jwt_bootstrap(&config, production).await?;
    validate_oauth_metadata_issuer(
        &jwt.auth_config,
        crate::routes::oauth_surface_enabled(settings.runtime.host_mode, &settings),
    )?;

    let mut options = database_connect_options(&config.database, &uri)?;
    options
        .min_connections(0)
        .max_connections(1)
        .sqlx_logging(false);
    tokio::time::timeout(CHECK_TIMEOUT, Database::connect(options))
        .await
        .map_err(|_| Error::Message("native candidate database connection timed out".into()))?
        .map_err(|_| Error::Message("native candidate could not connect to PostgreSQL".into()))
}

fn diagnostic_router(db: DatabaseConnection) -> Router {
    Router::new()
        .route("/health/candidate", get(check_candidate))
        .with_state(db)
}

#[derive(Serialize)]
struct CandidateDiagnostic {
    // Different schema and status namespace from the serving readiness response.
    preflight: &'static str,
}

async fn check_candidate(
    State(db): State<DatabaseConnection>,
) -> (StatusCode, Json<CandidateDiagnostic>) {
    let journal = rustok_migrations::verify_installed_journal_read_only(&db);
    if matches!(
        tokio::time::timeout(CHECK_TIMEOUT, journal).await,
        Ok(Ok(()))
    ) {
        (
            StatusCode::OK,
            Json(CandidateDiagnostic {
                preflight: "passed",
            }),
        )
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(CandidateDiagnostic {
                preflight: "unavailable",
            }),
        )
    }
}
