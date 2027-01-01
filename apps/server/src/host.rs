//! Pure Axum executable host composition.

mod candidate;
mod transport;
mod update_boot;
pub use update_boot::{run_managed_recovery, run_managed_update};

pub use candidate::run_candidate;

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use rustok_api::sha256_digest;
use rustok_runtime::{ManagedCoreStartupFailure, ManagedCoreStartupStage as StartupStage};
use tokio::io::AsyncReadExt;

use sea_orm::{ConnectOptions, Database};
use sea_orm_migration::MigratorTrait;
use serde::Deserialize;

use crate::{
    common::settings::RustokSettings,
    error::{Error, Result},
    middleware::security_headers::hsts_enabled,
    routes::ServerRouter,
    services::{
        app_lifecycle::shutdown_runtime_workers,
        server_bootstrap::{
            bootstrap_application_router, check_production_environment, initialize_server_context,
            known_placeholder_fragment,
        },
        server_runtime_context::{ServerAuthRuntime, ServerRuntimeContext},
    },
};

const DEFAULT_JWT_ISSUER: &str = "rustok";
const DEFAULT_JWT_AUDIENCE: &str = "rustok-admin";
const JWT_KEYRING_FILE_ENV: &str = "RUSTOK_JWT_KEYRING_FILE";
const JWT_RELOAD_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HostConfig {
    server: ServerConfig,
    database: DatabaseConfig,
    auth: AuthConfig,
    #[serde(default)]
    settings: serde_json::Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServerConfig {
    binding: String,
    port: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DatabaseConfig {
    uri: String,
    #[serde(default)]
    auto_migrate: bool,
    #[serde(default)]
    enable_logging: bool,
    #[serde(default)]
    connect_timeout: u64,
    #[serde(default)]
    idle_timeout: u64,
    #[serde(default)]
    min_connections: u32,
    #[serde(default)]
    max_connections: u32,
}

impl std::fmt::Debug for DatabaseConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DatabaseConfig")
            .field("uri_configured", &!self.uri.trim().is_empty())
            .field("auto_migrate", &self.auto_migrate)
            .field("enable_logging", &self.enable_logging)
            .field("connect_timeout", &self.connect_timeout)
            .field("idle_timeout", &self.idle_timeout)
            .field("min_connections", &self.min_connections)
            .field("max_connections", &self.max_connections)
            .finish()
    }
}

impl std::fmt::Debug for HostConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostConfig")
            .field("server", &self.server)
            .field("database", &self.database)
            .field("auth", &self.auth)
            .field("settings_configured", &!self.settings.is_null())
            .finish()
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthConfig {
    jwt: JwtConfig,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JwtConfig {
    #[serde(rename = "secret")]
    mac_root: String,
    expiration: u64,
}

impl std::fmt::Debug for JwtConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("JwtConfig")
            .field("mac_root", &"<redacted>")
            .field("expiration", &self.expiration)
            .finish()
    }
}

/// Validates the same complete JWT bootstrap used by the executable host.
///
/// This command is intentionally database-free so development migrations can
/// fail closed before changing application schema.
pub async fn validate_jwt_keyring_bootstrap() -> Result<()> {
    let mut config = load_config().await?;
    apply_auth_environment_overrides(&mut config)?;
    let production = crate::common::is_production_security_mode();
    let rustok_settings = RustokSettings::from_settings(&Some(config.settings.clone()))
        .map_err(|error| Error::BadRequest(format!("Invalid rustok settings: {error}")))?;
    let prepared = prepare_jwt_bootstrap(&config, production).await?;
    validate_oauth_metadata_issuer(
        &prepared.auth_config,
        crate::routes::oauth_surface_enabled(rustok_settings.runtime.host_mode, &rustok_settings),
    )?;
    Ok(())
}

/// Starts the HTTP-only Axum host.
pub async fn run() -> Result<()> {
    run_with_shutdown(false, None, None, wait_for_shutdown_signal()).await
}

/// Starts the same host with an additional shutdown signal from its parent.
/// This does not grant worker or traffic admission.
pub async fn run_managed() -> Result<()> {
    run_managed_observed(None).await
}

/// Run the same managed host, but expose only the last entered startup phase
/// on failure. The caller can report a bounded exit code without raw logs.
pub async fn run_managed_classified() -> Result<(), ManagedCoreStartupFailure> {
    let progress = Mutex::new(StartupStage::Configuration);
    run_managed_observed(Some(&progress))
        .await
        .map_err(|_| ManagedCoreStartupFailure {
            stage: *progress
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        })
}

fn mark_managed_startup(progress: Option<&Mutex<StartupStage>>, stage: StartupStage) {
    if let Some(progress) = progress {
        *progress
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = stage;
    }
}

async fn run_managed_observed(progress: Option<&Mutex<StartupStage>>) -> Result<()> {
    let signed = std::env::var_os("RUSTOK_CORE_INSTALL_PREPARATION_FILE").is_some();
    let (permit, admission) = tokio::sync::watch::channel(CoreAdmission::Waiting);
    run_with_shutdown_observed(true, signed.then_some(admission), None, progress, async {
        tokio::select! {
            biased;
            result = wait_for_managed_shutdown(signed.then_some(permit)) => result,
            result = wait_for_shutdown_signal() => result,
        }
    })
    .await
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CoreAdmission {
    Waiting,
    Workers,
    Traffic,
    SuccessorTraffic(tokio::time::Instant),
    Closed,
}

fn read_core_admission(
    mut input: impl std::io::Read,
    permit: &tokio::sync::watch::Sender<CoreAdmission>,
) -> std::io::Result<()> {
    let result = (|| {
        use rustok_runtime::{MANAGED_CORE_ADMIT_TRAFFIC, MANAGED_CORE_ADMIT_WORKERS};
        loop {
            let mut byte = [0];
            match input.read_exact(&mut byte) {
                Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
                Err(error) => return Err(error),
                Ok(()) => {}
            }
            let next = match (*permit.borrow(), byte[0]) {
                (CoreAdmission::Waiting, MANAGED_CORE_ADMIT_WORKERS) => CoreAdmission::Workers,
                (CoreAdmission::Workers, MANAGED_CORE_ADMIT_TRAFFIC) => CoreAdmission::Traffic,
                _ => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "invalid managed Core admission transition",
                    ));
                }
            };
            permit.send_replace(next);
        }
    })();
    // Close business routes immediately on EOF or a protocol error, without
    // waiting for the ordinary server/worker drain.
    permit.send_replace(CoreAdmission::Closed);
    result
}

async fn core_traffic_gate(
    axum::extract::State(admission): axum::extract::State<
        tokio::sync::watch::Receiver<CoreAdmission>,
    >,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let status = *admission.borrow();
    let diagnostic = request.method() == axum::http::Method::GET
        && matches!(request.uri().path(), "/health/ready" | "/health/live");
    let allowed = match status {
        CoreAdmission::Traffic => true,
        CoreAdmission::SuccessorTraffic(deadline) => {
            diagnostic || tokio::time::Instant::now() < deadline
        }
        CoreAdmission::Workers => diagnostic,
        CoreAdmission::Waiting | CoreAdmission::Closed => false,
    };
    if allowed {
        next.run(request).await
    } else {
        axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response()
    }
}

async fn wait_for_managed_shutdown(
    admission: Option<tokio::sync::watch::Sender<CoreAdmission>>,
) -> Result<()> {
    let (done, wait) = tokio::sync::oneshot::channel();
    // A blocked console/pipe read must not hold up Tokio runtime teardown on
    // an OS signal or fatal startup error. This thread owns no runtime state.
    std::thread::Builder::new()
        .name("rustok-managed-stdin".into())
        .spawn(move || {
            let input = std::io::stdin().lock();
            let result = if let Some(permit) = admission {
                read_core_admission(input, &permit)
            } else {
                read_managed_shutdown(input)
            };
            if done.send(result).is_err() {
                tracing::debug!("Managed host completion receiver closed");
            }
        })?;
    wait.await
        .map_err(|_| Error::Message("Managed shutdown watcher exited".into()))??;
    Ok(())
}

fn read_managed_shutdown(mut input: impl std::io::Read) -> std::io::Result<()> {
    match input.read_exact(&mut [0]) {
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(()),
        Err(error) => Err(error),
        Ok(()) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Managed shutdown pipe accepts EOF only",
        )),
    }
}

async fn load_managed_core_preparation(
    managed: bool,
) -> Result<Option<rustok_installer_persistence::CoreInstallPreparation>> {
    use rustok_installer_persistence::CoreInstallPreparation;
    use std::io::Read;

    let path = read_optional_env("RUSTOK_CORE_INSTALL_PREPARATION_FILE")?;
    let key = read_optional_env("RUSTOK_CORE_INSTALL_SUPERVISOR_PUBLIC_KEY")?;
    let release = read_optional_env("RUSTOK_CORE_INSTALL_RELEASE_ID")?;
    match (path, key, release) {
        (None, None, None) => Ok(None), // generic managed shutdown, not installer authority
        (Some(path), Some(key), Some(release)) if managed => {
            let release = uuid::Uuid::parse_str(&release)
                .map_err(|_| Error::BadRequest("managed Core requires an owner release ID".into()))?;
            let node = read_optional_env("RUSTOK_ARTIFACT_NODE_ID")?
                .and_then(|raw| uuid::Uuid::parse_str(&raw).ok())
                .ok_or_else(|| Error::BadRequest("managed Core requires an owner node ID".into()))?;
            tokio::task::spawn_blocking(move || {
                const MAX_PREPARATION_BYTES: u64 = 64 * 1024;
                let path = std::path::Path::new(&path);
                let unreadable = || Error::BadRequest("managed Core preparation must be a bounded, absolute regular file".into());
                if !path.is_absolute()
                    || !std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
                {
                    return Err(unreadable());
                }
                let mut bytes = Vec::new();
                std::fs::File::open(path).map_err(|_| unreadable())?
                    .take(MAX_PREPARATION_BYTES + 1)
                    .read_to_end(&mut bytes).map_err(|_| unreadable())?;
                if bytes.len() as u64 > MAX_PREPARATION_BYTES {
                    return Err(unreadable());
                }
                let preparation: CoreInstallPreparation = serde_json::from_slice(&bytes)
                    .map_err(|_| Error::BadRequest("invalid managed Core preparation document".into()))?;
                preparation.verify_trusted_signature(&key)
                    .map_err(|error| Error::BadRequest(error.to_string()))?;
                let layout = rustok_runtime::resolve_instance_layout_from_environment()
                    .map_err(|_| Error::BadRequest("cannot resolve the prepared Core instance".into()))?;
                let executable = std::env::current_exe()
                    .map_err(|_| Error::BadRequest("cannot identify the managed Core executable".into()))?;
                if preparation.payload.placement != *layout.placement()
                    || preparation.payload.node_id != node
                    || preparation.payload.distribution_release_id != release
                    || rustok_runtime::verify_native_artifact_digest(&executable, &preparation.payload.artifact_digest).is_err()
                {
                    return Err(Error::BadRequest("managed Core placement, assignment or executable differs from the signed preparation".into()));
                }
                Ok(Some(preparation))
            })
            .await
            .map_err(|_| Error::BadRequest("managed Core preparation verification did not complete".into()))?
        }
        _ => Err(Error::BadRequest(
            "managed Core preparation requires its dedicated launch and complete supervisor evidence".into(),
        )),
    }
}

async fn run_with_shutdown(
    managed: bool,
    core_admission: Option<tokio::sync::watch::Receiver<CoreAdmission>>,
    successor: Option<update_boot::AdmittedWorkerStartup>,
    shutdown_signal: impl std::future::Future<Output = Result<()>>,
) -> Result<()> {
    run_with_shutdown_observed(managed, core_admission, successor, None, shutdown_signal).await
}

async fn run_with_shutdown_observed(
    managed: bool,
    mut core_admission: Option<tokio::sync::watch::Receiver<CoreAdmission>>,
    successor: Option<update_boot::AdmittedWorkerStartup>,
    progress: Option<&Mutex<StartupStage>>,
    shutdown_signal: impl std::future::Future<Output = Result<()>>,
) -> Result<()> {
    if successor.is_none() && update_boot::has_update_configuration() {
        return Err(Error::BadRequest(
            "successor update evidence requires the dedicated managed-update command".into(),
        ));
    }
    // Poll this future before the first asynchronous startup operation so
    // SIGTERM/CTRL-C is handled during config loading, DB connection, and
    // migrations—not only after the HTTP listener is ready.
    let mut shutdown_signal = Box::pin(shutdown_signal);
    let config = tokio::select! {
        biased;
        signal = &mut shutdown_signal => {
            signal?;
            tracing::info!("Shutdown signal received before server startup");
            return Ok(());
        }
        result = load_config() => result?,
    };

    mark_managed_startup(progress, StartupStage::EndpointConfiguration);
    let mut config = config;
    // Reject invalid endpoint configuration before any persistent startup work.
    let (binding, port) = resolve_server_endpoint(&config.server)?;
    let transport_policy = transport::TransportPolicy::from_env()?;
    apply_auth_environment_overrides(&mut config)?;
    apply_database_environment_overrides(&mut config.database)?;
    let database_url = read_optional_env("DATABASE_URL")?;
    let database_uri = resolve_database_uri(database_url.as_deref(), &config.database.uri);
    if let Some(startup) = &successor
        && (binding != "127.0.0.1"
            || config.database.auto_migrate
            || core_admission.is_none()
            || database_uri != startup.database_uri)
    {
        return Err(Error::BadRequest(
            "managed successor requires diagnostics on loopback, the admitted database and no migrations".into(),
        ));
    }
    let production = crate::common::is_production_security_mode();
    validate_database_deployment(&database_uri, production)?;
    validate_database_runtime_policy(&config.database, production)?;
    mark_managed_startup(progress, StartupStage::SignedPreparation);
    let prepared_core = if successor.is_some() {
        None
    } else {
        tokio::select! {
            biased;
            signal = &mut shutdown_signal => return signal,
            result = load_managed_core_preparation(managed) => result?,
        }
    };
    if let Some(preparation) = &prepared_core {
        if binding != "127.0.0.1" {
            return Err(Error::BadRequest(
                "managed Core first install must bind IPv4 loopback before traffic admission"
                    .into(),
            ));
        }
        if config.database.auto_migrate {
            return Err(Error::BadRequest(
                "managed Core first install must not run migrations".into(),
            ));
        }
        preparation
            .payload
            .target
            .require_endpoint(&database_uri)
            .map_err(|error| Error::BadRequest(error.to_string()))?;
    }
    mark_managed_startup(progress, StartupStage::SecurityBootstrap);
    let mut database_options = database_connect_options(&config.database, &database_uri)?;
    if successor.is_some() {
        // PostgreSQL still searches implicit pg_catalog first. public remains
        // the current application schema; temporary objects cannot shadow it.
        database_options.set_schema_search_path("public,pg_temp");
    }
    check_production_environment(&config.auth.jwt.mac_root, &database_uri, production)?;
    validate_https_deployment(production, hsts_enabled())?;

    // Validate all settings-derived policy before connecting to the database or
    // applying migrations, so a bad issuer/secret cannot mutate persistent state.
    let rustok_settings = RustokSettings::from_settings(&Some(config.settings.clone()))
        .map_err(|error| Error::BadRequest(format!("Invalid rustok settings: {error}")))?;
    let prepared = tokio::select! {
        biased;
        signal = &mut shutdown_signal => return signal,
        result = prepare_jwt_bootstrap(&config, production) => result?,
    };
    let PreparedJwtBootstrap {
        generation,
        auth_config,
        keyring_path,
        digest,
    } = prepared;
    let dev_jwt_activation = if successor.is_some() {
        None
    } else {
        crate::services::dev_jwt_activation::DevJwtActivationConfig::from_env(
            &keyring_path,
            port,
            production,
        )?
    };
    validate_oauth_metadata_issuer(
        &auth_config,
        crate::routes::oauth_surface_enabled(rustok_settings.runtime.host_mode, &rustok_settings),
    )?;

    // Refuse invalid independent authority before app DB migrations and
    // honor early shutdown while opening the authority.
    mark_managed_startup(progress, StartupStage::IndependentAuthority);
    let authority = rustok_auth::JwtAuthorityConfig::from_env().map_err(crate::auth::auth_err)?;
    let independent_fence = match authority {
        Some(authority) => Some(tokio::select! {
            biased;
            signal = &mut shutdown_signal => return signal,
            result = authority.open_for(&auth_config) => result.map_err(crate::auth::auth_err)?,
        }),
        None if !production => None,
        None => {
            return Err(Error::Message(
                "Independent JWT authority and rollback witness are required in production".into(),
            ));
        }
    };

    mark_managed_startup(progress, StartupStage::DatabaseBinding);
    let db = tokio::select! {
        biased;
        signal = &mut shutdown_signal => {
            signal?;
            tracing::info!("Shutdown signal received before database connection");
            return Ok(());
        }
        result = Database::connect(database_options) => result.map_err(Error::Database)?,
    };
    if let Some(preparation) = &prepared_core {
        let actual = tokio::select! {
            biased;
            signal = &mut shutdown_signal => return signal,
            result = rustok_installer_persistence::CoreInstallTarget::inspect(&db) => {
                result.map_err(|error| Error::BadRequest(error.to_string()))?
            }
        };
        if actual != preparation.payload.target {
            return Err(Error::BadRequest(
                "managed Core connected to a different PostgreSQL database than the signed preparation".into(),
            ));
        }
        if chrono::Utc::now() >= preparation.payload.expires_at {
            return Err(Error::BadRequest(
                "managed Core preparation expired before startup".into(),
            ));
        }
    }
    if let Some(startup) = &successor {
        let actual = tokio::select! {
            biased;
            signal = &mut shutdown_signal => return signal,
            result = rustok_installer_persistence::CoreInstallTarget::inspect(&db) => {
                result.map_err(|error| Error::BadRequest(error.to_string()))?
            }
        };
        if actual != startup.target || chrono::Utc::now() >= startup.launch_expires_at {
            return Err(Error::BadRequest(
                "managed successor target changed or signed launch expired before application startup".into(),
            ));
        }
    }
    mark_managed_startup(progress, StartupStage::WorkerAdmission);
    if let Some(admission) = &mut core_admission {
        let admitted = tokio::select! {
            biased;
            signal = &mut shutdown_signal => return signal,
            result = admission.wait_for(|value| *value != CoreAdmission::Waiting) => {
                result.is_ok_and(|state| matches!(*state, CoreAdmission::Workers | CoreAdmission::Traffic | CoreAdmission::SuccessorTraffic(_)))
            }
        };
        if !admitted {
            // EOF and malformed input both close the watch gate. Preserve
            // the actual pipe outcome, even if the watch wakes first.
            return shutdown_signal.await;
        }
    }
    // Do not cancel a migration halfway through. If shutdown arrives during
    // migration, let the current migration finish and then exit before starting
    // workers or opening the HTTP listener.
    mark_managed_startup(progress, StartupStage::SchemaReadiness);
    let shutdown_during_migration = {
        let migration = migrate_database_if_enabled(&db, config.database.auto_migrate);
        tokio::pin!(migration);
        tokio::select! {
            biased;
            result = &mut migration => {
                result?;
                false
            }
            signal = &mut shutdown_signal => {
                tracing::info!("Shutdown requested during database migration; waiting for migration to finish");
                let migrated = migration.await;
                if signal.is_err() && migrated.is_err() {
                    tracing::error!(
                        failure_code = "host_migration_failed_after_signal_failure",
                        "Database migration also failed after shutdown signal handling failed"
                    );
                }
                signal?;
                migrated?;
                true
            }
        }
    };
    if shutdown_during_migration {
        return Ok(());
    }

    // Channel identity consumers no longer enforce retired module bindings.
    // The owner must prove the cutover even on externally migrated deployments.
    tokio::select! {
        biased;
        signal = &mut shutdown_signal => return signal,
        result = rustok_channel::migrations::require_module_binding_retirement(&db) => {
            result.map_err(Error::Database)?;
        }
    }

    // Reserve a separate clock writer pool before serving any Auth traffic.
    // It never borrows from the domain pool while a transaction holds locks.
    tokio::select! {
        biased;
        signal = &mut shutdown_signal => return signal,
        result = rustok_auth::application_clock::configure_late_observation_store(&db, &database_uri) => {
            result.map_err(Error::Database)?;
        }
    }

    // Production never takes JWT authority from the restorable application DB.
    mark_managed_startup(progress, StartupStage::JwtLease);
    let fence =
        independent_fence.unwrap_or_else(|| rustok_auth::JwtGenerationFence::new(db.clone()));
    loop {
        let admission = tokio::select! {
            biased;
            signal = &mut shutdown_signal => return signal,
            result = fence.admit(generation, &auth_config) => result.map_err(crate::auth::auth_err)?,
        };
        if admission == rustok_auth::JwtAdmission::Admitted {
            break;
        }
        tokio::select! {
            biased;
            signal = &mut shutdown_signal => return signal,
            _ = tokio::time::sleep(JWT_RELOAD_INTERVAL) => {}
        }
    }
    let (auth_config, publisher) = auth_config
        .into_cluster_jwt(generation)
        .map_err(crate::auth::auth_err)?;
    let supervisor = JwtRuntimeSupervisor {
        source: JwtFileSource {
            path: keyring_path,
            digest,
        },
        publisher,
        fence,
    };
    // No request can use this publisher yet. Cancellation drops the supervisor,
    // revoking local authority; a committed grant retains its durable horizon.
    let granted = tokio::select! {
        biased;
        signal = &mut shutdown_signal => return signal,
        result = supervisor.fence.renew(&supervisor.publisher) => {
            result.map_err(crate::auth::auth_err)?
        }
    };
    if !granted {
        return Err(Error::Message("JWT cluster lease denied at startup".into()));
    }
    tracing::info!(generation, "JWT keyring runtime initialized");

    mark_managed_startup(progress, StartupStage::RuntimeContext);
    let runtime_ctx = ServerRuntimeContext::new(db, rustok_settings);
    // Bind the original validated host document before any consumer can
    // construct an HTTP surface using a different snapshot.
    runtime_ctx.bind_router_settings_snapshot(config.settings.clone())?;
    let view = supervisor
        .publisher
        .lease_readiness()
        .map_err(crate::auth::auth_err)?;
    let metrics = supervisor
        .fence
        .operational_metrics(&supervisor.publisher)
        .map_err(crate::auth::auth_err)?;
    if let Some(activation) = dev_jwt_activation {
        runtime_ctx.shared_insert(activation.into_control(view.clone(), metrics.clone()));
    }
    runtime_ctx.shared_insert(view);
    runtime_ctx.shared_insert(metrics);

    let result = with_runtime_shutdown(&runtime_ctx, async {
        let mut supervisor = Box::pin(supervisor.run(production));
        let startup = async {
            mark_managed_startup(progress, StartupStage::RuntimeOwners);
            initialize_server_context(&runtime_ctx, &config.auth.jwt.mac_root, &database_uri)
                .await?;

            mark_managed_startup(progress, StartupStage::ApplicationRouter);
            let router = application_router(
                runtime_ctx.settings().runtime.host_mode,
                runtime_ctx.settings(),
            )
            .with_state(ServerAuthRuntime::new(
                runtime_ctx.clone(),
                auth_config.clone(),
            ));
            let router = bootstrap_application_router(
                router,
                runtime_ctx.clone(),
                auth_config,
                config.settings,
                runtime_ctx.settings().clone(),
            )
            .await?;

            let router = if let Some(admission) = core_admission.clone() {
                router.layer(axum::middleware::from_fn_with_state(
                    admission,
                    core_traffic_gate,
                ))
            } else {
                router
            };
            mark_managed_startup(progress, StartupStage::Listener);
            let listener = bind_http_listener((binding.as_str(), port)).await?;
            let address = listener.local_addr()?;
            tracing::info!(%address, "RusTok Axum host listening");
            Ok::<_, Error>((listener, router))
        };

        let (listener, router) = tokio::select! {
            biased;
            signal = &mut shutdown_signal => {
                signal?;
                tracing::info!("Shutdown signal received during server bootstrap");
                return Ok(());
            }
            result = startup => result?,
            result = &mut supervisor => return result,
        };

        mark_managed_startup(progress, StartupStage::Serving);
        let http_shutdown = crate::services::stop_handle::HttpShutdown::ensure(&runtime_ctx);
        let serve = transport::serve(listener, router, http_shutdown.clone(), transport_policy);
        serve_with_supervisor(&http_shutdown, serve, shutdown_signal, &mut supervisor).await
    })
    .await;
    if result.is_ok() {
        tracing::info!("RusTok Axum host shut down cleanly");
    }
    result
}

async fn bind_http_listener(
    address: impl tokio::net::ToSocketAddrs,
) -> std::io::Result<tokio::net::TcpListener> {
    #[cfg(windows)]
    return rustok_runtime::bind_exclusive_listener(address).await;
    #[cfg(not(windows))]
    tokio::net::TcpListener::bind(address).await
}

/// Keep ownership of the transport drain even if JWT supervision terminates.
/// The transport owns and bounds its connection tasks.
async fn serve_with_supervisor(
    http_shutdown: &crate::services::stop_handle::HttpShutdown,
    serve: impl std::future::Future<Output = Result<()>>,
    shutdown_signal: impl std::future::Future<Output = Result<()>>,
    supervisor: impl std::future::Future<Output = Result<()>>,
) -> Result<()> {
    tokio::pin!(serve, shutdown_signal, supervisor);
    let (primary, supervisor_finished) = tokio::select! {
        biased;
        result = &mut supervisor => (result, true),
        result = &mut shutdown_signal => (result, false),
        result = &mut serve => return result,
    };
    http_shutdown.begin().await;
    let drained = if supervisor_finished {
        serve.await
    } else {
        // Keep renewing JWT authority while accepted requests drain. If
        // supervision fails, the transport still owns its bounded drain.
        tokio::select! {
            biased;
            result = &mut supervisor => {
                let drained = serve.await;
                if result.is_err() && drained.is_err() {
                    tracing::warn!(
                        failure_code = "host_http_drain_failed",
                        "HTTP drain failed after JWT supervision terminated"
                    );
                }
                result.and(drained)
            }
            result = &mut serve => result,
        }
    };
    if primary.is_err() && drained.is_err() {
        tracing::warn!(
            failure_code = "host_shutdown_secondary_failure",
            "HTTP drain or JWT supervision also failed after the initial shutdown failure"
        );
    }
    primary.and(drained)
}

// Once initialization can spawn work, every ordinary result path must drain
// tracked workers without replacing the original bootstrap, bind, or serve error.
async fn with_runtime_shutdown<T>(
    ctx: &ServerRuntimeContext,
    run: impl std::future::Future<Output = Result<T>>,
) -> Result<T> {
    let mut shutdown_on_drop = RuntimeShutdownOnDrop::new(ctx.clone());
    let result = run.await;
    let drained = shutdown_runtime_workers(ctx).await;
    shutdown_on_drop.disarm();
    if result.is_err() && drained.is_err() {
        tracing::error!(
            failure_code = "runtime_shutdown_secondary_failure",
            "Runtime shutdown also failed after the host terminated with an error"
        );
    }
    match result {
        Ok(value) => drained.map(|()| value),
        Err(error) => Err(error),
    }
}

/// Closes admission if the host lifecycle future is cancelled or unwinds,
/// then schedules the asynchronous worker drain.
struct RuntimeShutdownOnDrop {
    ctx: ServerRuntimeContext,
    http_shutdown: crate::services::stop_handle::HttpShutdown,
    worker_stop: crate::services::stop_handle::StopHandle,
    armed: bool,
}

impl RuntimeShutdownOnDrop {
    fn new(ctx: ServerRuntimeContext) -> Self {
        Self {
            http_shutdown: crate::services::stop_handle::HttpShutdown::ensure(&ctx),
            worker_stop: crate::services::stop_handle::StopHandle::ensure(&ctx),
            ctx,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for RuntimeShutdownOnDrop {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        // The asynchronous drain may not be polled immediately or at all.
        // Fence new work now, even when there is no live Tokio executor.
        self.http_shutdown.request_stop();
        self.worker_stop.request_stop();
        let ctx = self.ctx.clone();
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn(async move {
                    tracing::warn!(
                        "Host lifecycle was cancelled or unwound; scheduling runtime worker shutdown"
                    );
                    if shutdown_runtime_workers(&ctx).await.is_err() {
                        tracing::error!(
                            failure_code = "runtime_shutdown_incomplete",
                            "Runtime drain after lifecycle cancellation did not complete cleanly"
                        );
                    }
                });
            }
            Err(_error) => tracing::error!(
                failure_code = "host_shutdown_without_runtime",
                "Host lifecycle was cancelled outside a Tokio runtime; runtime worker shutdown could not be scheduled"
            ),
        }
    }
}

async fn migrate_database_if_enabled(
    db: &sea_orm::DatabaseConnection,
    auto_migrate: bool,
) -> Result<()> {
    let scoped = rustok_migrations::standard_plan_is_scoped();
    if !auto_migrate {
        if scoped {
            rustok_migrations::verify_installed_journal_read_only(db).await?;
        } else {
            rustok_migrations::validate_installed_host_journal_binding(db).await?;
        }
        return Ok(());
    }

    rustok_migrations::validate_standard_host_journal_binding(db).await?;
    rustok_migrations::Migrator::up(db, None).await?;
    let pending = rustok_migrations::Migrator::get_pending_migrations(db).await?;
    if !pending.is_empty() {
        return Err(Error::Message(format!(
            "database migration completed with {} migration(s) still pending",
            pending.len()
        )));
    }
    if scoped {
        rustok_migrations::verify_installed_journal_read_only(db).await?;
    }
    tracing::info!("All database migrations are applied");
    Ok(())
}

fn validate_https_deployment(production: bool, https_declared: bool) -> Result<()> {
    if production && !https_declared {
        return Err(Error::BadRequest(
            "RUSTOK_HTTPS must be set to true for production deployments so HSTS is emitted"
                .to_string(),
        ));
    }

    Ok(())
}

fn validate_oauth_metadata_issuer(
    config: &crate::auth::AuthConfig,
    oauth_surface_enabled: bool,
) -> Result<()> {
    if !oauth_surface_enabled {
        return Ok(());
    }

    crate::controllers::oauth_metadata::parse_metadata_issuer(config.issuer())
        .map_err(|error| Error::BadRequest(error.to_string()))?;

    Ok(())
}

fn validate_auth_deployment(config: &crate::auth::AuthConfig, production: bool) -> Result<()> {
    if !production {
        return Ok(());
    }

    let parsed_issuer = url::Url::parse(config.issuer()).ok();
    let issuer_is_valid_https_url = parsed_issuer.as_ref().is_some_and(|issuer| {
        issuer.scheme() == "https"
            && issuer.host_str().is_some_and(|host| !host.is_empty())
            && issuer.username().is_empty()
            && issuer.password().is_none()
    });
    if config.issuer() == DEFAULT_JWT_ISSUER
        || !issuer_is_valid_https_url
        || config.issuer().trim().len() <= 8
        || config.issuer().chars().any(char::is_whitespace)
    {
        return Err(Error::BadRequest(
            "Production JWT issuer must be an explicit HTTPS identifier, contain a valid host, contain no whitespace, and must not use the `rustok` default"
                .to_string(),
        ));
    }

    if config.audience() == DEFAULT_JWT_AUDIENCE
        || config.audience().len() < 8
        || config.audience().chars().any(char::is_whitespace)
    {
        return Err(Error::BadRequest(
            "Production JWT audience must be explicit, contain at least 8 characters, contain no whitespace, and must not use the `rustok-admin` default"
                .to_string(),
        ));
    }

    if config.access_expiration() == 0 {
        return Err(Error::BadRequest(
            "Production JWT access_expiration must be greater than zero".to_string(),
        ));
    }

    if config.refresh_expiration() == 0 {
        return Err(Error::BadRequest(
            "Production JWT refresh_expiration must be greater than zero".to_string(),
        ));
    }

    if config.min_password_length() < 8 {
        return Err(Error::BadRequest(
            "Production min_password_length must be at least 8 characters".to_string(),
        ));
    }

    config
        .validate_production_mac_root()
        .map_err(crate::auth::auth_err)?;
    rustok_auth::validate_auth_config(config).map_err(crate::auth::auth_err)?;

    Ok(())
}

#[derive(Default)]
struct DatabaseSecurityEnvironment {
    username: Option<String>,
    password: Option<String>,
    hostaddr: Option<String>,
}

fn validate_database_deployment(database_uri: &str, production: bool) -> Result<()> {
    if !production {
        return Ok(());
    }

    // SQLx initializes its connection options from libpq-compatible environment
    // values before applying the connection URL. Validate the same sources.
    validate_production_database_uri(
        database_uri,
        &DatabaseSecurityEnvironment {
            username: read_optional_env("PGUSER")?,
            password: read_optional_env("PGPASSWORD")?,
            hostaddr: read_optional_env("PGHOSTADDR")?,
        },
    )
}

fn validate_production_database_uri(
    database_uri: &str,
    environment: &DatabaseSecurityEnvironment,
) -> Result<()> {
    let database_uri = database_uri.trim();
    if database_uri.is_empty() {
        return Err(Error::BadRequest(
            "Production database URI must not be empty".to_string(),
        ));
    }

    if database_uri
        .split_once(':')
        .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("sqlite"))
    {
        return Err(Error::BadRequest(
            "Production database configuration must not use development credentials or local placeholders"
                .to_string(),
        ));
    }

    let parsed = url::Url::parse(database_uri).map_err(|_| {
        Error::BadRequest("Production database URI must be a valid absolute URL".to_string())
    })?;
    if parsed.fragment().is_some() {
        return Err(Error::BadRequest(
            "Production database URI must not contain a URL fragment; percent-encode reserved credential characters"
                .to_string(),
        ));
    }

    let username = decode_percent_encoded_component(parsed.username()).ok_or_else(|| {
        Error::BadRequest("Production database URI contains invalid percent-encoding".to_string())
    })?;
    let password = parsed
        .password()
        .map(|password| {
            decode_percent_encoded_component(password).ok_or_else(|| {
                Error::BadRequest(
                    "Production database URI contains invalid percent-encoding".to_string(),
                )
            })
        })
        .transpose()?;

    // SQLx also accepts query parameters that override authority credentials
    // or the TCP address independently of the hostname used for TLS/SNI.
    // Reject ambiguous repeated security selectors instead of relying on their
    // order and validate both the explicit and the effective credentials.
    let mut query_user = None;
    let mut query_password = None;
    let mut query_hostaddr = None;
    for (key, value) in parsed.query_pairs() {
        let slot = match key.as_ref() {
            "user" => &mut query_user,
            "password" => &mut query_password,
            "hostaddr" => &mut query_hostaddr,
            _ => continue,
        };
        if slot.replace(value.into_owned()).is_some() {
            return Err(Error::BadRequest(format!(
                "Production database URI contains repeated {key} parameters"
            )));
        }
    }
    let effective_username = query_user
        .as_deref()
        .or_else(|| (!username.is_empty()).then_some(username.as_str()))
        .or(environment.username.as_deref())
        .unwrap_or_default();
    let effective_password = query_password
        .as_deref()
        .or(password.as_deref())
        .or(environment.password.as_deref())
        .unwrap_or_default();
    let uses_forbidden_credentials =
        forbidden_database_credentials(&username, password.as_deref().unwrap_or_default())
            || forbidden_database_credentials(effective_username, effective_password);

    // PostgreSQL also accepts `host` in the query string. Inspect both URL authority
    // and query-parameter hosts so a hostless URI cannot silently fall back to a
    // local socket/default endpoint, and an override cannot bypass this check.
    let authority_host = parsed
        .host_str()
        .filter(|host| !host.trim().is_empty())
        .ok_or_else(|| {
            Error::BadRequest(
                "Production database URI must specify an explicit host in its authority"
                    .to_string(),
            )
        })?;
    let authority_host = decode_percent_encoded_component(authority_host).ok_or_else(|| {
        Error::BadRequest("Production database URI contains invalid host encoding".to_string())
    })?;
    let mut configured_hosts = vec![authority_host];
    if let Some(hostaddr) = query_hostaddr
        .as_deref()
        .or(environment.hostaddr.as_deref())
    {
        let address = hostaddr.parse::<std::net::IpAddr>().map_err(|_| {
            Error::BadRequest("Production database hostaddr must be a valid IP address".to_string())
        })?;
        configured_hosts.push(address.to_string());
    }
    configured_hosts.extend(
        parsed.query_pairs().filter_map(|(key, value)| {
            key.eq_ignore_ascii_case("host").then(|| value.into_owned())
        }),
    );
    if configured_hosts.iter().any(|host| host.trim().is_empty()) {
        return Err(Error::BadRequest(
            "Production database URI contains an invalid host".to_string(),
        ));
    }

    let hosts = configured_hosts
        .iter()
        .flat_map(|host| host.split(','))
        .map(|host| {
            host.trim()
                .trim_start_matches('[')
                .trim_end_matches(']')
                .trim_end_matches('.')
                .to_ascii_lowercase()
        })
        .collect::<Vec<_>>();
    if hosts.is_empty() || hosts.iter().any(String::is_empty) {
        return Err(Error::BadRequest(
            "Production database URI contains an invalid host".to_string(),
        ));
    }

    let host_is_local = hosts.iter().any(|host| {
        host.starts_with('/')
            || host.starts_with("unix:")
            || host == "localhost"
            || host == "localhost.localdomain"
            || host.ends_with(".localhost")
            || host.parse::<std::net::IpAddr>().is_ok_and(|address| {
                let address = address.to_canonical();
                address.is_loopback() || address.is_unspecified()
            })
    });
    let host_is_placeholder = hosts.iter().any(|host| {
        matches!(host.as_str(), "example.com" | "example.net" | "example.org")
            || host.ends_with(".example.com")
            || host.ends_with(".example.net")
            || host.ends_with(".example.org")
            || host.ends_with(".example")
            || host.ends_with(".invalid")
            || host.ends_with(".test")
    });
    // Retain validation of the database path even though its name cannot
    // make a prohibited production endpoint acceptable.
    decode_percent_encoded_component(parsed.path().trim_matches('/')).ok_or_else(|| {
        Error::BadRequest("Production database URI contains invalid percent-encoding".to_string())
    })?;

    if uses_forbidden_credentials || host_is_local || host_is_placeholder {
        return Err(Error::BadRequest(
            "Production database configuration must not use development credentials or local placeholders"
                .to_string(),
        ));
    }

    Ok(())
}

fn forbidden_database_credentials(username: &str, password: &str) -> bool {
    let username = username.to_ascii_lowercase();
    let password = password.to_ascii_lowercase();
    let uses_development_credentials = match username.as_str() {
        "rustok" => password.starts_with("rustok"),
        "postgres" => password.starts_with("postgres"),
        "admin" => password.starts_with("admin"),
        "root" => password.starts_with("root"),
        "user" => password.starts_with("password"),
        _ => false,
    };
    uses_development_credentials
        || known_placeholder_fragment(&username).is_some()
        || known_placeholder_fragment(&password).is_some()
}

fn decode_percent_encoded_component(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = decode_hex_digit(*bytes.get(index + 1)?)?;
            let low = decode_hex_digit(*bytes.get(index + 2)?)?;
            decoded.push((high << 4) | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }

    String::from_utf8(decoded).ok()
}

fn decode_hex_digit(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

fn application_router(
    host_mode: crate::common::settings::RuntimeHostMode,
    settings: &crate::common::settings::RustokSettings,
) -> ServerRouter {
    crate::routes::build_application_router(host_mode, settings)
}

fn resolve_database_uri(database_url: Option<&str>, configured_uri: &str) -> String {
    database_url.unwrap_or(configured_uri).trim().to_string()
}

fn read_optional_env(name: &str) -> Result<Option<String>> {
    match std::env::var(name) {
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => {
            Err(Error::BadRequest(format!("{name} must be valid UTF-8")))
        }
    }
}

fn parse_env_value<T>(name: &str, value: &str) -> Result<T>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    value
        .trim()
        .parse()
        .map_err(|error| Error::BadRequest(format!("Invalid {name} value: {error}")))
}

fn validate_server_port(name: &str, port: u16) -> Result<u16> {
    if port == 0 {
        return Err(Error::BadRequest(format!(
            "Invalid port '0' in {name}: port must be between 1 and 65535"
        )));
    }

    Ok(port)
}

fn parse_server_port(name: &str, value: &str) -> Result<u16> {
    let port = value
        .trim()
        .parse::<u16>()
        .map_err(|error| Error::BadRequest(format!("Invalid port '{value}' in {name}: {error}")))?;
    validate_server_port(name, port)
}

fn parse_env_bool(name: &str, value: &str) -> Result<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => Err(Error::BadRequest(format!(
            "Invalid boolean value for {name}; expected true or false"
        ))),
    }
}

fn apply_auth_environment_overrides(config: &mut HostConfig) -> Result<()> {
    if let Some(secret) = read_optional_env("RUSTOK_JWT_SECRET")? {
        config.auth.jwt.mac_root = secret;
    } else if let Some(secret) = read_optional_env("JWT_SECRET")? {
        config.auth.jwt.mac_root = secret;
    }

    if let Some(expiration) = read_optional_env("JWT_EXPIRATION")? {
        config.auth.jwt.expiration = parse_env_value("JWT_EXPIRATION", &expiration)?;
    }

    let mut overrides = serde_json::Map::new();
    if let Some(expiration) = read_optional_env("REFRESH_TOKEN_EXPIRATION")? {
        overrides.insert(
            "refresh_expiration".to_string(),
            serde_json::Value::from(parse_env_value::<u64>(
                "REFRESH_TOKEN_EXPIRATION",
                &expiration,
            )?),
        );
    }
    if let Some(issuer) = read_optional_env("JWT_ISSUER")? {
        overrides.insert("issuer".to_string(), serde_json::Value::String(issuer));
    }
    if let Some(audience) = read_optional_env("JWT_AUDIENCE")? {
        overrides.insert("audience".to_string(), serde_json::Value::String(audience));
    }

    if !overrides.is_empty() {
        if config.settings.is_null() {
            config.settings = serde_json::Value::Object(serde_json::Map::new());
        }
        let settings = config.settings.as_object_mut().ok_or_else(|| {
            Error::BadRequest(
                "Server settings must be an object for auth environment overrides".into(),
            )
        })?;
        let auth = settings
            .entry("auth".to_string())
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
        let auth = auth.as_object_mut().ok_or_else(|| {
            Error::BadRequest(
                "settings.auth must be an object for auth environment overrides".into(),
            )
        })?;
        auth.extend(overrides);
    }

    Ok(())
}

fn apply_database_environment_overrides(config: &mut DatabaseConfig) -> Result<()> {
    if let Some(value) = read_optional_env("DATABASE_MIN_CONNECTIONS")? {
        config.min_connections = parse_env_value("DATABASE_MIN_CONNECTIONS", &value)?;
    }
    if let Some(value) = read_optional_env("DATABASE_MAX_CONNECTIONS")? {
        config.max_connections = parse_env_value("DATABASE_MAX_CONNECTIONS", &value)?;
    }
    if let Some(value) = read_optional_env("DATABASE_CONNECT_TIMEOUT")? {
        config.connect_timeout = parse_env_value("DATABASE_CONNECT_TIMEOUT", &value)?;
    }
    if let Some(value) = read_optional_env("DATABASE_IDLE_TIMEOUT")? {
        config.idle_timeout = parse_env_value("DATABASE_IDLE_TIMEOUT", &value)?;
    }
    if let Some(value) = read_optional_env("DATABASE_ENABLE_LOGGING")? {
        config.enable_logging = parse_env_bool("DATABASE_ENABLE_LOGGING", &value)?;
    }
    if let Some(value) = read_optional_env("DATABASE_AUTO_MIGRATE")? {
        config.auto_migrate = parse_env_bool("DATABASE_AUTO_MIGRATE", &value)?;
    }
    Ok(())
}

const DEFAULT_POSTGRES_MAX_CONNECTIONS: u32 = 10;
const DEFAULT_SQLITE_MAX_CONNECTIONS: u32 = 1;
const MAX_DATABASE_CONNECTIONS: u32 = 1_024;
const MAX_DATABASE_CONNECT_TIMEOUT_MS: u64 = 300_000;
const MAX_DATABASE_IDLE_TIMEOUT_MS: u64 = 86_400_000;

fn database_connect_timeout(config: &DatabaseConfig) -> Duration {
    if config.connect_timeout > 0 {
        Duration::from_millis(config.connect_timeout)
    } else {
        Duration::from_secs(10)
    }
}

fn database_idle_timeout(config: &DatabaseConfig) -> Option<Duration> {
    (config.idle_timeout > 0).then(|| Duration::from_millis(config.idle_timeout))
}

fn validate_database_runtime_policy(config: &DatabaseConfig, production: bool) -> Result<()> {
    if production && config.auto_migrate {
        return Err(Error::BadRequest(
            concat!(
                "database.auto_migrate must be false in production; ",
                "apply migrations as a controlled deployment step"
            )
            .to_string(),
        ));
    }
    if production && config.enable_logging {
        return Err(Error::BadRequest(
            "database.enable_logging must be false in production to avoid logging sensitive SQL parameters"
                .to_string(),
        ));
    }

    Ok(())
}

fn database_connect_options(config: &DatabaseConfig, uri: &str) -> Result<ConnectOptions> {
    if config.max_connections > MAX_DATABASE_CONNECTIONS {
        return Err(Error::BadRequest(format!(
            "Database max_connections ({}) cannot exceed {MAX_DATABASE_CONNECTIONS}",
            config.max_connections
        )));
    }

    // Retain the backend defaults in effect before the host set the maximum
    // explicitly, including SeaORM's single-connection SQLite pool.
    let effective_max_connections = match config.max_connections {
        0 if uri.starts_with("sqlite:") => DEFAULT_SQLITE_MAX_CONNECTIONS,
        0 => DEFAULT_POSTGRES_MAX_CONNECTIONS,
        configured => configured,
    };
    if config.min_connections > effective_max_connections {
        return Err(Error::BadRequest(format!(
            "Database min_connections ({}) cannot exceed max_connections ({effective_max_connections})",
            config.min_connections
        )));
    }

    if config.connect_timeout > MAX_DATABASE_CONNECT_TIMEOUT_MS {
        return Err(Error::BadRequest(format!(
            "Database connect_timeout ({}) cannot exceed {MAX_DATABASE_CONNECT_TIMEOUT_MS} milliseconds",
            config.connect_timeout
        )));
    }
    if config.idle_timeout > MAX_DATABASE_IDLE_TIMEOUT_MS {
        return Err(Error::BadRequest(format!(
            "Database idle_timeout ({}) cannot exceed {MAX_DATABASE_IDLE_TIMEOUT_MS} milliseconds",
            config.idle_timeout
        )));
    }

    let timeout = database_connect_timeout(config);
    let mut options = ConnectOptions::new(uri.to_string());
    options
        .sqlx_logging(config.enable_logging)
        .connect_timeout(timeout)
        .acquire_timeout(timeout)
        // Explicit None disables retirement for idleness; not setting the
        // option leaves SQLx's default idle timeout active.
        .idle_timeout(database_idle_timeout(config))
        .min_connections(config.min_connections)
        .max_connections(effective_max_connections);
    Ok(options)
}

fn required_jwt_keyring_file_path_from(value: Option<&str>) -> Result<PathBuf> {
    let value = value
        .filter(|value| !value.trim().is_empty() && value.trim() == *value)
        .ok_or_else(|| {
            Error::BadRequest(format!(
                "{JWT_KEYRING_FILE_ENV} is required and must be a non-empty path"
            ))
        })?;
    Ok(PathBuf::from(value))
}

fn jwt_keyring_file_path() -> Result<PathBuf> {
    let value = read_optional_env(JWT_KEYRING_FILE_ENV)?;
    required_jwt_keyring_file_path_from(value.as_deref())
}

struct PreparedJwtBootstrap {
    generation: u64,
    auth_config: crate::auth::AuthConfig,
    keyring_path: PathBuf,
    digest: [u8; 32],
}

async fn prepare_jwt_bootstrap(
    config: &HostConfig,
    production: bool,
) -> Result<PreparedJwtBootstrap> {
    let keyring_path = jwt_keyring_file_path()?;
    let bytes = read_jwt_keyring_file(&keyring_path).await?;
    let digest = sha256_digest(&[&bytes]);
    let (generation, auth_config) = crate::auth::auth_config_from_host_document(
        config.auth.jwt.mac_root.clone(),
        config.auth.jwt.expiration,
        Some(&config.settings),
        &bytes,
    )?;
    validate_auth_deployment(&auth_config, production)?;
    Ok(PreparedJwtBootstrap {
        generation,
        auth_config,
        keyring_path,
        digest,
    })
}

pub(crate) async fn read_jwt_keyring_file(path: &Path) -> Result<Vec<u8>> {
    const MAX: usize = rustok_auth::MAX_JWT_KEYRING_DOCUMENT_BYTES;
    let metadata = tokio::fs::metadata(path)
        .await
        .map_err(|_| Error::Message("Cannot read JWT keyring file".to_string()))?;
    if !metadata.is_file() || metadata.len() > MAX as u64 {
        return Err(Error::BadRequest(
            "Invalid JWT keyring file size or type".to_string(),
        ));
    }
    let file = tokio::fs::File::open(path)
        .await
        .map_err(|_| Error::Message("Cannot open JWT keyring file".to_string()))?;
    let mut bytes = Vec::new();
    file.take((MAX + 1) as u64)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| Error::Message("Cannot read JWT keyring file".to_string()))?;
    if bytes.len() > MAX {
        return Err(Error::BadRequest(
            "JWT keyring file exceeds size limit".to_string(),
        ));
    }
    Ok(bytes)
}

struct JwtFileSource {
    path: PathBuf,
    digest: [u8; 32],
}

struct JwtRuntimeSupervisor {
    source: JwtFileSource,
    publisher: rustok_auth::JwtKeyringPublisher,
    fence: rustok_auth::JwtGenerationFence,
}

impl Drop for JwtRuntimeSupervisor {
    fn drop(&mut self) {
        self.publisher.revoke_lease();
    }
}

impl JwtRuntimeSupervisor {
    async fn run(mut self, production: bool) -> Result<()> {
        let mut interval = tokio::time::interval(JWT_RELOAD_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            // Check the durable revocation/lease authority even when the
            // file has not changed, before potentially slow file processing.
            let _granted = self
                .fence
                .renew(&self.publisher)
                .await
                .map_err(crate::auth::auth_err)?;
            Self::poll_source(&mut self.source, &self.publisher, &self.fence, production).await?;
            // A draining or stale file-backed host keeps polling to converge;
            // its JWT operations fail closed when its previous lease expires.
        }
    }

    async fn poll_source(
        source: &mut JwtFileSource,
        publisher: &rustok_auth::JwtKeyringPublisher,
        fence: &rustok_auth::JwtGenerationFence,
        production: bool,
    ) -> Result<()> {
        let bytes = match read_jwt_keyring_file(&source.path).await {
            Ok(bytes) => bytes,
            Err(_) => {
                fence.record_reload(rustok_auth::JwtReloadOutcome::SourceUnavailable);
                tracing::warn!("JWT keyring reload source unavailable");
                return Ok(());
            }
        };
        let digest = sha256_digest(&[&bytes]);
        if digest == source.digest {
            fence.record_reload(rustok_auth::JwtReloadOutcome::Unchanged);
            return Ok(());
        }
        let (generation, candidate) = match publisher.prepare_document(&bytes) {
            Ok(candidate) => candidate,
            Err(_) => {
                source.digest = digest;
                fence.record_reload(rustok_auth::JwtReloadOutcome::Rejected);
                tracing::warn!("JWT keyring reload rejected");
                return Ok(());
            }
        };
        if generation <= publisher.generation().map_err(crate::auth::auth_err)?
            || validate_auth_deployment(&candidate, production).is_err()
        {
            source.digest = digest;
            fence.record_reload(rustok_auth::JwtReloadOutcome::Rejected);
            tracing::warn!("JWT keyring reload rejected");
            return Ok(());
        }
        match fence.admit(generation, &candidate).await {
            Ok(rustok_auth::JwtAdmission::Admitted) => {}
            // Do not mark the file processed: the same candidate must retry
            // after the old database lease horizon has drained.
            Ok(rustok_auth::JwtAdmission::Draining) => {
                fence.record_reload(rustok_auth::JwtReloadOutcome::WaitingDrain(generation));
                return Ok(());
            }
            Ok(rustok_auth::JwtAdmission::AwaitingReplicas) => {
                fence.record_reload(rustok_auth::JwtReloadOutcome::WaitingReplicas(generation));
                return Ok(());
            }
            Err(rustok_auth::AuthError::Validation(_)) => {
                source.digest = digest;
                fence.record_reload(rustok_auth::JwtReloadOutcome::Rejected);
                tracing::warn!("JWT keyring generation rejected by durable fence");
                return Ok(());
            }
            Err(error) => return Err(crate::auth::auth_err(error)),
        }
        if !fence
            .activate(publisher, generation, candidate)
            .await
            .map_err(crate::auth::auth_err)?
        {
            // The current local lease remains intact. Retry this exact file
            // until a matching grant is obtained or a newer file arrives.
            fence.record_reload(rustok_auth::JwtReloadOutcome::WaitingGrant(generation));
            return Ok(());
        }
        source.digest = digest;
        fence.record_reload(rustok_auth::JwtReloadOutcome::Published);
        tracing::info!(generation, "JWT keyring generation published");
        Ok(())
    }
}

/// The offline journal operator uses the same relay policy configuration as
/// the serving host; it must never bind an invented default relay policy.
#[cfg(all(feature = "mod-forum", feature = "mod-social_graph"))]
pub(crate) async fn load_offline_outbox_relay_admission()
-> Result<rustok_outbox_ports::RelayAdmissionBinding<sea_orm::DatabaseTransaction>> {
    let config = load_config().await?;
    let settings = RustokSettings::from_settings(&Some(config.settings))
        .map_err(|error| Error::BadRequest(format!("Invalid rustok settings: {error}")))?;
    Ok(crate::services::event_transport_factory::outbox_relay_admission(&settings))
}

async fn load_config() -> Result<HostConfig> {
    let environment = crate::common::settings::resolve_environment_name()
        .map_err(|err| Error::BadRequest(err.to_string()))?;

    let configured_config_dir = std::env::var_os("RUSTOK_CONFIG_DIR")
        .map(|value| match value.to_str() {
            Some(value) => PathBuf::from(value.trim()),
            None => PathBuf::from(value.as_os_str()),
        })
        .filter(|path| !path.as_os_str().is_empty());
    let config_dir = if let Some(path) = configured_config_dir {
        path
    } else {
        let executable_config_dir = std::env::current_exe()
            .ok()
            .and_then(|executable| executable.parent().map(PathBuf::from))
            .map(|parent| parent.join("config"));
        match executable_config_dir {
            Some(path) => match tokio::fs::metadata(&path).await {
                Ok(metadata) if metadata.is_dir() => path,
                _ => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("config"),
            },
            None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("config"),
        }
    };
    let path = config_dir.join(format!("{environment}.yaml"));
    let raw = tokio::fs::read_to_string(&path).await.map_err(|error| {
        Error::Message(format!(
            "failed to read configuration file at '{}': {error}",
            path.display()
        ))
    })?;
    parse_host_config(&raw, &path)
}

fn parse_host_config(raw: &str, path: &Path) -> Result<HostConfig> {
    serde_yaml::from_str(raw).map_err(|error| {
        // Serde diagnostics can quote malformed scalar values, including secrets.
        // Preserve only the source location, never the raw parser message.
        let location = error.location().map_or_else(String::new, |location| {
            format!(" (line {}, column {})", location.line(), location.column())
        });
        Error::Message(format!(
            "failed to parse configuration file at '{}'{}",
            path.display(),
            location
        ))
    })
}

fn resolve_server_endpoint(config: &ServerConfig) -> Result<(String, u16)> {
    let binding = match read_optional_env("RUSTOK_BINDING")? {
        Some(binding) => binding,
        None => read_optional_env("HOST")?.unwrap_or_else(|| config.binding.clone()),
    }
    .trim()
    .to_string();
    if binding.is_empty() {
        return Err(Error::BadRequest(
            "Server binding address must not be empty".to_string(),
        ));
    }

    let port = match read_optional_env("RUSTOK_PORT")? {
        Some(port) => parse_server_port("RUSTOK_PORT", &port)?,
        None => match read_optional_env("PORT")? {
            Some(port) => parse_server_port("PORT", &port)?,
            None => config.port,
        },
    };
    let port = validate_server_port("server.port", port)?;
    Ok((binding, port))
}

async fn wait_for_shutdown_signal() -> Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};

        // Register both handlers before startup advances. A failed
        // registration or closed stream is not a successful OS shutdown.
        let mut terminate = signal(SignalKind::terminate())
            .map_err(|_| Error::Message("Failed to register SIGTERM shutdown handler".into()))?;
        let mut interrupt = signal(SignalKind::interrupt())
            .map_err(|_| Error::Message("Failed to register SIGINT shutdown handler".into()))?;
        tokio::select! {
            received = interrupt.recv() => {
                received.ok_or_else(|| Error::Message("SIGINT shutdown signal stream closed".into()))?;
                tracing::info!("RusTok Axum host received Ctrl-C");
            }
            received = terminate.recv() => {
                received.ok_or_else(|| Error::Message("SIGTERM shutdown signal stream closed".into()))?;
                tracing::info!("RusTok Axum host received SIGTERM");
            }
        }
    }

    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c()
            .await
            .map_err(|_| Error::Message("Failed to receive Ctrl-C shutdown signal".into()))?;
        tracing::info!("RusTok Axum host received Ctrl-C");
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn managed_shutdown_accepts_pipe_close_but_not_input() {
        assert!(super::read_managed_shutdown(std::io::empty()).is_ok());
        let error = super::read_managed_shutdown(&b"unexpected"[..]).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    }

    use super::{
        HostConfig, application_router, required_jwt_keyring_file_path_from, resolve_database_uri,
        validate_auth_deployment, validate_https_deployment, validate_oauth_metadata_issuer,
    };
    use crate::auth::test_auth_config;
    use crate::common::settings::RuntimeHostMode;

    #[test]
    fn jwt_keyring_file_path_is_mandatory_and_canonical() {
        for invalid in [
            None,
            Some(""),
            Some("   "),
            Some(" /run/rustok-jwt/jwt.json"),
            Some("/run/rustok-jwt/jwt.json "),
        ] {
            assert!(required_jwt_keyring_file_path_from(invalid).is_err());
        }
        assert_eq!(
            required_jwt_keyring_file_path_from(Some("/run/rustok-jwt/jwt.json")).unwrap(),
            std::path::PathBuf::from("/run/rustok-jwt/jwt.json"),
        );
    }

    #[test]
    fn host_config_debug_redacts_database_uri_and_raw_settings() {
        let config = HostConfig {
            server: super::ServerConfig {
                binding: "127.0.0.1".to_string(),
                port: 8080,
            },
            database: super::DatabaseConfig {
                uri: "postgres://db-user:db-password@db.example/rustok".to_string(),
                auto_migrate: false,
                enable_logging: false,
                connect_timeout: 5,
                idle_timeout: 30,
                min_connections: 1,
                max_connections: 10,
            },
            auth: super::AuthConfig {
                jwt: super::JwtConfig {
                    mac_root: "jwt-secret-value".to_string(),
                    expiration: 900,
                },
            },
            settings: serde_json::json!({
                "rustok": {
                    "cache": {
                        "redis_url": "redis://:settings-secret@cache.example/0"
                    }
                }
            }),
        };

        let debug = format!("{config:?}");
        for secret in [
            "db-user",
            "db-password",
            "jwt-secret-value",
            "settings-secret",
        ] {
            assert!(
                !debug.contains(secret),
                "Debug output leaked {secret}: {debug}"
            );
        }
    }

    #[test]
    fn jwt_config_debug_redacts_root() {
        let rendered = format!(
            "{:?}",
            super::JwtConfig {
                mac_root: "sensitive-root-value".to_string(),
                expiration: 900,
            }
        );
        assert!(!rendered.contains("sensitive-root-value"));
    }

    #[tokio::test]
    async fn supervisor_failure_signals_and_awaits_http_drain() {
        use crate::services::stop_handle::{HttpShutdown, StopHandle};

        let ctx = super::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            Default::default(),
        );
        let shutdown = HttpShutdown::ensure(&ctx);
        let signal = shutdown.clone();
        let workers = StopHandle::ensure(&ctx);
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let serve = async move {
            signal.wait().await;
            started_tx.send(()).expect("drain started");
            release_rx.await.expect("drain released");
            Err(crate::error::Error::Message("secondary drain error".into()))
        };
        let runner = tokio::spawn(async move {
            super::serve_with_supervisor(&shutdown, serve, std::future::pending(), async {
                Err(crate::error::Error::Message("supervisor failure".into()))
            })
            .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(1), started_rx)
            .await
            .expect("supervisor failure signals transport")
            .expect("drain started");
        assert!(!runner.is_finished());
        assert!(!workers.is_stopping());
        release_tx.send(()).expect("release drain");
        let error = runner.await.expect("join").expect_err("original failure");
        assert!(error.to_string().contains("supervisor failure"));
    }

    #[tokio::test]
    async fn signal_failure_drains_http_and_preserves_the_original_error() {
        use crate::services::stop_handle::{HttpShutdown, StopHandle};

        let ctx = super::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            Default::default(),
        );
        let shutdown = HttpShutdown::ensure(&ctx);
        let workers = StopHandle::ensure(&ctx);
        let signal = shutdown.clone();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let runner = tokio::spawn(async move {
            super::serve_with_supervisor(
                &shutdown,
                async move {
                    signal.wait().await;
                    started_tx.send(()).expect("HTTP drain started");
                    release_rx.await.expect("release drain");
                    Err(crate::error::Error::Message(
                        "secondary HTTP failure".into(),
                    ))
                },
                async {
                    Err(crate::error::Error::Message(
                        "shutdown signal failed".into(),
                    ))
                },
                std::future::pending(),
            )
            .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(1), started_rx)
            .await
            .expect("signal failure starts HTTP drain")
            .expect("HTTP drain started");
        assert!(!runner.is_finished());
        assert!(!workers.is_stopping());
        release_tx.send(()).expect("release drain");
        let error = runner.await.expect("join").expect_err("signal failure");
        assert!(error.to_string().contains("shutdown signal failed"));
    }

    #[tokio::test]
    async fn successful_os_signal_preserves_successful_http_drain() {
        let ctx = super::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            Default::default(),
        );
        let shutdown = crate::services::stop_handle::HttpShutdown::ensure(&ctx);
        let signal = shutdown.clone();
        super::serve_with_supervisor(
            &shutdown,
            async move {
                signal.wait().await;
                Ok(())
            },
            async { Ok(()) },
            std::future::pending(),
        )
        .await
        .expect("ordinary shutdown remains successful");
    }

    #[tokio::test]
    async fn host_shutdown_runs_after_success_and_preserves_startup_error() {
        use crate::common::settings::RustokSettings;
        use crate::services::app_lifecycle::{ModuleWorkSchedulerHandle, StopHandle};
        use crate::services::server_runtime_context::ServerRuntimeContext;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        for fail in [false, true] {
            let ctx = ServerRuntimeContext::new(db.clone(), RustokSettings::default());
            let (finished_tx, finished_rx) = tokio::sync::oneshot::channel();
            let result = super::with_runtime_shutdown(&ctx, async {
                let mut stop = StopHandle::ensure(&ctx).subscribe();
                let task = tokio::spawn(async move {
                    stop.changed().await.unwrap();
                    if finished_tx.send(()).is_err() {}
                });
                ctx.shared_insert(ModuleWorkSchedulerHandle::new(task));
                if fail {
                    Err(crate::error::Error::Message(
                        "original startup failure".into(),
                    ))
                } else {
                    Ok(42)
                }
            })
            .await;
            finished_rx.await.expect("tracked worker must be drained");
            assert!(StopHandle::ensure(&ctx).is_stopping());
            assert!(!ctx.shared_contains::<ModuleWorkSchedulerHandle>());
            match (fail, result) {
                (false, Ok(value)) => assert_eq!(value, 42),
                (true, Err(crate::error::Error::Message(message))) => {
                    assert_eq!(message, "original startup failure")
                }
                _ => panic!("host result was not preserved"),
            }
        }
    }

    #[tokio::test]
    async fn host_reports_worker_shutdown_failure_without_replacing_primary_error() {
        use crate::services::app_lifecycle::ModuleWorkSchedulerHandle;

        for primary_failure in [false, true] {
            let ctx = super::ServerRuntimeContext::new(
                sea_orm::DatabaseConnection::default(),
                Default::default(),
            );
            ctx.shared_insert(ModuleWorkSchedulerHandle::new(tokio::spawn(async {
                panic!("test worker failure");
            })));
            let result = super::with_runtime_shutdown(&ctx, async {
                if primary_failure {
                    Err(crate::error::Error::Message("primary host failure".into()))
                } else {
                    Ok(())
                }
            })
            .await
            .expect_err("host must not report successful shutdown");
            if primary_failure {
                assert!(result.to_string().contains("primary host failure"));
            } else {
                assert!(result.to_string().contains("Module work scheduler"));
            }
        }
    }

    #[test]
    fn host_lifecycle_drop_closes_admission_without_an_executor() {
        use crate::services::stop_handle::{HttpShutdown, StopHandle};

        let ctx = super::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            Default::default(),
        );
        let http = HttpShutdown::ensure(&ctx);
        let workers = StopHandle::ensure(&ctx);
        let guard = super::RuntimeShutdownOnDrop::new(ctx);
        assert!(http.admit_websocket().is_some());
        assert!(!workers.is_stopping());

        drop(guard);

        assert!(http.is_stopping());
        assert!(http.admit_websocket().is_none());
        assert!(workers.is_stopping());
    }

    #[tokio::test]
    async fn host_shutdown_is_scheduled_when_lifecycle_future_is_cancelled() {
        use crate::common::settings::RustokSettings;
        use crate::services::app_lifecycle::{ModuleWorkSchedulerHandle, StopHandle};
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use std::time::Duration;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let mut stop = StopHandle::ensure(&ctx).subscribe();
        let (stopped_tx, stopped_rx) = tokio::sync::oneshot::channel();
        let worker = tokio::spawn(async move {
            if stop.changed().await.is_ok() && *stop.borrow() && stopped_tx.send(()).is_err() {}
        });
        ctx.shared_insert(ModuleWorkSchedulerHandle::new(worker));

        let host_ctx = ctx.clone();
        let host = tokio::spawn(async move {
            super::with_runtime_shutdown(
                &host_ctx,
                std::future::pending::<crate::error::Result<()>>(),
            )
            .await
        });
        tokio::task::yield_now().await;
        host.abort();
        drop(host.await);

        tokio::time::timeout(Duration::from_secs(1), stopped_rx)
            .await
            .expect("cancellation must schedule shutdown")
            .expect("tracked worker must receive shutdown");
        crate::services::app_lifecycle::shutdown_runtime_workers(&ctx)
            .await
            .expect("runtime-owned shutdown completes");
        assert!(!ctx.shared_contains::<ModuleWorkSchedulerHandle>());
    }

    #[tokio::test]
    async fn host_shutdown_is_scheduled_when_lifecycle_future_unwinds() {
        use crate::common::settings::RustokSettings;
        use crate::services::app_lifecycle::{ModuleWorkSchedulerHandle, StopHandle};
        use crate::services::server_runtime_context::ServerRuntimeContext;
        use std::time::Duration;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let mut stop = StopHandle::ensure(&ctx).subscribe();
        let (stopped_tx, stopped_rx) = tokio::sync::oneshot::channel();
        let worker = tokio::spawn(async move {
            if stop.changed().await.is_ok() && *stop.borrow() && stopped_tx.send(()).is_err() {}
        });
        ctx.shared_insert(ModuleWorkSchedulerHandle::new(worker));

        let host_ctx = ctx.clone();
        let trigger_panic = true;
        let host = tokio::spawn(async move {
            super::with_runtime_shutdown(&host_ctx, async move {
                if trigger_panic {
                    panic!("simulated host lifecycle panic");
                }
                Ok::<(), crate::error::Error>(())
            })
            .await
        });
        let panic = host
            .await
            .expect_err("host task should preserve panic behavior");
        assert!(panic.is_panic());

        tokio::time::timeout(Duration::from_secs(1), stopped_rx)
            .await
            .expect("unwind must schedule shutdown")
            .expect("tracked worker must receive shutdown");
        crate::services::app_lifecycle::shutdown_runtime_workers(&ctx)
            .await
            .expect("runtime-owned shutdown completes");
        assert!(!ctx.shared_contains::<ModuleWorkSchedulerHandle>());
    }

    #[tokio::test]
    async fn host_shutdown_runs_when_listener_bind_fails() {
        use crate::common::settings::RustokSettings;
        use crate::services::app_lifecycle::{ModuleWorkSchedulerHandle, StopHandle};
        use crate::services::server_runtime_context::ServerRuntimeContext;

        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        let ctx = ServerRuntimeContext::new(db, RustokSettings::default());
        let occupied = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = occupied.local_addr().unwrap();
        let (finished_tx, finished_rx) = tokio::sync::oneshot::channel();
        let result = super::with_runtime_shutdown(&ctx, async {
            let mut stop = StopHandle::ensure(&ctx).subscribe();
            ctx.shared_insert(ModuleWorkSchedulerHandle::new(tokio::spawn(async move {
                stop.changed().await.unwrap();
                if finished_tx.send(()).is_err() {}
            })));
            let _listener = tokio::net::TcpListener::bind(address).await?;
            Ok(())
        })
        .await;
        assert!(matches!(result, Err(crate::error::Error::Io(error))
            if error.kind() == std::io::ErrorKind::AddrInUse));
        finished_rx.await.expect("tracked worker must be drained");
        assert!(!ctx.shared_contains::<ModuleWorkSchedulerHandle>());
    }

    #[test]
    fn registry_only_router_is_composable_without_domain_routes() {
        drop(application_router(
            RuntimeHostMode::RegistryOnly,
            &crate::common::settings::RustokSettings::default(),
        ));
    }

    #[test]
    fn worker_router_is_composable_without_http_application_surfaces() {
        drop(application_router(
            RuntimeHostMode::Worker,
            &crate::common::settings::RustokSettings::default(),
        ));
    }

    #[test]
    fn host_auth_config_rejects_legacy_algorithm_and_key_source_fields() {
        let algorithm_error = serde_yaml::from_str::<super::AuthConfig>(
            "jwt:\n  secret: test-mac-root\n  expiration: 3600\n  algorithm: HS256\n",
        )
        .expect_err("legacy JWT algorithm selectors must be rejected");
        assert!(algorithm_error.to_string().contains("unknown field"));

        let key_source_error = serde_yaml::from_str::<super::AuthConfig>(
            "jwt:\n  secret: test-mac-root\n  expiration: 3600\nkeyring_file: /tmp/keys.json\n",
        )
        .expect_err("alternate auth key sources must be rejected");
        assert!(key_source_error.to_string().contains("unknown field"));
    }

    #[test]
    fn development_config_enables_canonical_startup_migrations() {
        let config: HostConfig = serde_yaml::from_str(include_str!("../config/development.yaml"))
            .expect("development host configuration must deserialize");

        assert!(config.database.auto_migrate);
    }

    #[test]
    fn explicit_database_url_overrides_configured_uri_without_backend_heuristics() {
        assert_eq!(
            resolve_database_uri(Some("sqlite::memory:"), "postgres://localhost/rustok"),
            "sqlite::memory:"
        );
        assert_eq!(
            resolve_database_uri(None, "postgres://u:p@db:5432/rustok"),
            "postgres://u:p@db:5432/rustok"
        );
        assert_eq!(
            resolve_database_uri(None, "postgres://u:p@localhost:5432/rustok"),
            "postgres://u:p@localhost:5432/rustok"
        );
        assert_eq!(
            resolve_database_uri(
                Some("  postgres://u:p@db:5432/rustok  "),
                "postgres://fallback/rustok"
            ),
            "postgres://u:p@db:5432/rustok"
        );
        assert_eq!(
            resolve_database_uri(None, "  postgres://u:p@db:5432/rustok  "),
            "postgres://u:p@db:5432/rustok"
        );
    }

    #[test]
    fn production_requires_explicit_https_declaration() {
        let error = validate_https_deployment(true, false)
            .expect_err("production without HSTS declaration must fail closed");
        assert!(error.to_string().contains("RUSTOK_HTTPS"));
    }

    #[test]
    fn non_production_can_run_without_hsts() {
        validate_https_deployment(false, false).expect("local development may use plaintext HTTP");
    }

    #[test]
    fn production_accepts_https_declaration() {
        validate_https_deployment(true, true)
            .expect("production HTTPS declaration enables the HSTS contract");
    }

    #[test]
    fn non_production_allows_default_jwt_claims() {
        let config = test_auth_config(
            "development-secret-value-with-more-than-thirty-two-bytes".to_string(),
        );
        validate_auth_deployment(&config, false)
            .expect("development may use the framework claim defaults");
    }

    #[test]
    fn oauth_metadata_requires_an_explicit_issuer_when_enabled() {
        let config = test_auth_config(
            "development-secret-value-with-more-than-thirty-two-bytes".to_string(),
        );

        let error = validate_oauth_metadata_issuer(&config, true).expect_err(
            "OAuth discovery must not publish an issuer different from JWT issuer claims",
        );
        assert!(error.to_string().contains("absolute issuer URL"));
    }

    #[test]
    fn oauth_metadata_accepts_https_root_and_localhost_http_issuers() {
        for issuer in [
            "https://api.example.com",
            "https://api.example.com/",
            "http://localhost:3000",
            "http://127.0.0.1:3000",
        ] {
            let config = test_auth_config(
                "development-secret-value-with-more-than-thirty-two-bytes".to_string(),
            )
            .with_issuer(issuer)
            .expect("valid test issuer policy");
            validate_oauth_metadata_issuer(&config, true).unwrap_or_else(|error| {
                panic!("supported issuer must be accepted ({issuer}): {error}")
            });
        }
    }

    #[test]
    fn oauth_metadata_rejects_unsupported_issuer_forms_when_enabled() {
        for issuer in [
            "rustok",
            "http://api.example.com",
            "https://api.example.com/issuer",
            "https://api.example.com?tenant=one",
            "https://api.example.com#tenant-one",
            "https://user:password@api.example.com",
            "https://@api.example.com",
            "https://api.example.com ",
            "https:api.example.com",
            "https:///api.example.com",
            "https://api.example.com/issuer/..",
            "https://api.example.com/%2e",
            "https://api.example.com\\",
            "https://api.example.com\u{0001}",
        ] {
            let config = test_auth_config(
                "development-secret-value-with-more-than-thirty-two-bytes".to_string(),
            )
            .with_issuer(issuer)
            .expect("valid test issuer policy");
            assert!(
                validate_oauth_metadata_issuer(&config, true).is_err(),
                "unsupported issuer must be rejected: {issuer}"
            );
        }
    }

    #[test]
    fn oauth_metadata_issuer_validation_is_skipped_when_oauth_is_disabled() {
        let config = test_auth_config(
            "development-secret-value-with-more-than-thirty-two-bytes".to_string(),
        )
        .with_issuer("https://api.example.com/issuer")
        .expect("valid test issuer policy");

        validate_oauth_metadata_issuer(&config, false)
            .expect("JWT-only deployments do not publish OAuth discovery metadata");
    }

    #[test]
    fn production_rejects_default_jwt_claims() {
        let config = test_auth_config("aB3!".repeat(20));
        let error = validate_auth_deployment(&config, true)
            .expect_err("production must not share the framework claim namespace");
        assert!(error.to_string().contains("issuer"));
    }

    #[test]
    fn production_rejects_short_mac_root() {
        let config = test_auth_config("aB3!".repeat(10))
            .with_issuer("https://api.example.com")
            .expect("valid test issuer policy")
            .with_audience("rustok-production-admin")
            .expect("valid test audience policy");
        let error = validate_auth_deployment(&config, true)
            .expect_err("production MAC root needs a stronger secret floor");
        assert!(error.to_string().contains("at least 64 bytes"));
    }

    #[test]
    fn production_accepts_explicit_rsa_and_strong_mac_policy() {
        let config = test_auth_config("aB3!zY7@qW8#eR2$".repeat(5))
            .with_issuer("https://api.example.com")
            .expect("valid test issuer policy")
            .with_audience("rustok-production-admin")
            .expect("valid test audience policy");
        validate_auth_deployment(&config, true)
            .expect("explicit claims and a high-entropy secret satisfy production policy");
    }

    #[test]
    fn production_rejects_default_dev_database_credentials() {
        let error = super::validate_database_deployment(
            "postgres://rustok:rustok@localhost:5432/rustok_dev",
            true,
        )
        .expect_err("production must reject dev database defaults");
        assert!(error.to_string().contains("development credentials"));
    }

    #[test]
    fn production_rejects_sqlite_database() {
        let error = super::validate_database_deployment("sqlite::memory:", true)
            .expect_err("production must reject sqlite");
        assert!(error.to_string().contains("development credentials"));
    }

    #[test]
    fn production_accepts_secure_database_uri() {
        super::validate_database_deployment(
            "postgres://app_user:K8x%23mP9%24vL2@prod-db.internal:5432/rustok_prod",
            true,
        )
        .expect("strong production credentials should pass");
    }

    #[test]
    fn production_rejects_placeholder_database_credentials_before_connecting() {
        for uri in [
            "postgres://app_user:CHANGE_ME@prod-db.internal:5432/rustok_prod",
            "postgres://app_user:CHANGE%5FME@prod-db.internal:5432/rustok_prod",
        ] {
            let error = super::validate_database_deployment(uri, true)
                .expect_err("placeholder credentials must fail even when percent-encoded");
            assert!(error.to_string().contains("development credentials"));
        }
    }

    #[test]
    fn production_rejects_reserved_example_database_hosts() {
        let error = super::validate_database_deployment(
            "postgres://app_user:strong-secret@db.example.com:5432/rustok_prod",
            true,
        )
        .expect_err("reserved example domains are documentation placeholders");
        assert!(error.to_string().contains("local placeholders"));
    }

    #[test]
    fn production_rejects_unspecified_database_addresses() {
        for uri in [
            "postgres://app_user:strong-secret@0.0.0.0:5432/rustok_prod",
            "postgres://app_user:strong-secret@[::]:5432/rustok_prod",
            "postgres://app_user:strong-secret@[::1]:5432/rustok_prod",
        ] {
            let error = super::validate_database_deployment(uri, true)
                .expect_err("unspecified addresses are not production database endpoints");
            assert!(error.to_string().contains("local placeholders"));
        }
    }

    #[test]
    fn production_rejects_local_database_hosts_independent_of_database_name() {
        for uri in [
            "postgres://app_user:strong-secret@localhost:5432/custom_db",
            "postgres://app_user:strong-secret@127.0.0.2:5432/custom_db",
            "postgres://app_user:strong-secret@localhost.localdomain/custom_db",
            "postgres://app_user:strong-secret@db.localhost/custom_db",
            "postgres://app_user:strong-secret@prod-db.internal/custom_db?host=127.0.0.1",
        ] {
            let error = super::validate_database_deployment(uri, true)
                .expect_err("production endpoint policy is independent of database name");
            assert!(error.to_string().contains("local placeholders"));
            super::validate_database_deployment(uri, false)
                .expect("development endpoint policy is unchanged");
        }
    }

    #[test]
    fn production_rejects_ipv4_mapped_local_database_addresses() {
        for uri in [
            "postgres://app:secret@[::ffff:127.0.0.1]/custom_db",
            "postgres://app:secret@[::ffff:0.0.0.0]/custom_db",
            "postgres://app:secret@prod-db.internal/custom_db?host=%3A%3Affff%3A127.0.0.2",
            "postgres://app:secret@prod-db.internal/custom_db?host=%3A%3Affff%3A0.0.0.0",
        ] {
            let error = super::validate_database_deployment(uri, true)
                .expect_err("mapped local addresses follow the IPv4 production policy");
            assert!(error.to_string().contains("local placeholders"));
            super::validate_database_deployment(uri, false)
                .expect("development endpoint policy is unchanged");
        }
        super::validate_database_deployment(
            "postgres://app:secret@[::ffff:192.0.2.10]/custom_db",
            true,
        )
        .expect("mapped non-local IPv4 follows the existing endpoint policy");
    }

    #[test]
    fn production_rejects_database_uris_without_an_explicit_host() {
        for uri in [
            "postgres:///rustok_prod",
            "postgres:///rustok_prod?application_name=rustok",
            "postgres:///rustok_prod?host=prod-db.internal",
        ] {
            let error = super::validate_database_deployment(uri, true).expect_err(
                "hostless production database URIs must not use implicit local defaults",
            );
            assert!(error.to_string().contains("explicit host"));
        }
    }

    #[test]
    fn production_validates_libpq_host_query_parameters() {
        for uri in [
            "postgres://app:secret@prod-db.internal/rustok_prod?host=localhost",
            "postgres://app:secret@prod-db.internal/rustok_prod?host=%2Fvar%2Frun%2Fpostgresql",
            "postgres://app:secret@prod-db.internal/rustok_prod?host=db.example.com",
            "postgres://app:secret@prod-db.internal/rustok_prod?host=prod-db.internal,localhost",
        ] {
            let error = super::validate_database_deployment(uri, true)
                .expect_err("local, placeholder, or mixed host targets must fail closed");
            assert!(error.to_string().contains("local placeholders"));
        }

        super::validate_database_deployment(
            "postgres://app:secret@prod-db.internal/rustok_prod?host=other-prod.internal",
            true,
        )
        .expect("explicit remote URI and query hosts are valid production targets");

        let error = super::validate_database_deployment(
            "postgres:///rustok_prod?host=prod-db.internal",
            true,
        )
        .expect_err("a query-only host must not replace the URI authority");
        assert!(error.to_string().contains("explicit host"));
    }

    #[test]
    fn production_checks_effective_postgres_query_credentials_and_address() {
        use super::{DatabaseSecurityEnvironment, validate_production_database_uri};

        let environment = DatabaseSecurityEnvironment::default();
        for uri in [
            "postgres://app:secret@prod-db.internal/rustok?user=postgres&password=postgres",
            "postgres://postgres:secret@prod-db.internal/rustok?password=postgr%65s",
            "postgres://app:secret@prod-db.internal/rustok?password=change%5Fme",
            "postgres://app:secret@prod-db.internal/rustok?hostaddr=127.0.0.1",
            "postgres://app:secret@prod-db.internal/rustok?hostaddr=%3A%3Affff%3A127.0.0.1",
            "postgres://app:secret@prod-db.internal/rustok?hostaddr=0.0.0.0",
            "postgres://app:secret@prod-db.internal/rustok?hostaddr=not-an-ip",
            "postgres://app:secret@prod-db.internal/rustok?user=app&user=other",
            "postgres://app:secret@%2Fvar%2Frun%2Fpostgresql/rustok",
        ] {
            assert!(validate_production_database_uri(uri, &environment).is_err());
        }
        validate_production_database_uri(
            "postgres://app:secret@prod-db.internal/rustok?user=other&password=strong-secret&hostaddr=10.20.30.40",
            &environment,
        )
        .expect("safe explicit remote overrides remain supported");
    }

    #[test]
    fn production_checks_postgres_environment_overrides_when_url_is_silent() {
        use super::{DatabaseSecurityEnvironment, validate_production_database_uri};

        let environment = DatabaseSecurityEnvironment {
            username: Some("postgres".into()),
            password: Some("postgres".into()),
            hostaddr: None,
        };
        assert!(
            validate_production_database_uri("postgres://prod-db.internal/rustok", &environment)
                .is_err()
        );
        let environment = DatabaseSecurityEnvironment {
            hostaddr: Some("::1".into()),
            ..Default::default()
        };
        assert!(
            validate_production_database_uri(
                "postgres://app:secret@prod-db.internal/rustok",
                &environment
            )
            .is_err()
        );
        validate_production_database_uri(
            "postgres://app:secret@prod-db.internal/rustok?hostaddr=10.20.30.40",
            &environment,
        )
        .expect("a safe URL hostaddr overrides the environment, as in SQLx");
    }

    #[test]
    fn production_rejects_percent_encoded_default_database_credentials() {
        let error = super::validate_database_deployment(
            "postgres://r%75stok:r%75stok@prod-db.internal:5432/rustok_prod",
            true,
        )
        .expect_err("URL-encoded development credentials must still be rejected");
        assert!(error.to_string().contains("development credentials"));
    }

    #[test]
    fn production_rejects_percent_encoded_local_development_database_name() {
        let error = super::validate_database_deployment(
            "postgres://app_user:strong-secret@localhost:5433/rustok%5Fdev",
            true,
        )
        .expect_err("URL-encoded local development database names must be rejected");
        assert!(error.to_string().contains("development credentials"));
    }

    #[test]
    fn production_does_not_reject_safe_credentials_containing_placeholder_text() {
        super::validate_database_deployment(
            "postgres://app_user:secret-rustok:rustok-prod@prod-db.internal:5432/rustok_prod",
            true,
        )
        .expect("placeholder-like text in a different credential must not cause a false positive");
    }

    #[test]
    fn production_rejects_database_uri_fragments() {
        let error = super::validate_database_deployment(
            "postgres://app_user:strong-secret@prod-db.internal:5432/rustok_prod#fragment",
            true,
        )
        .expect_err("database URI fragments are ambiguous and must be rejected");
        assert!(error.to_string().contains("fragment"));
    }

    #[test]
    fn production_rejects_malformed_database_uri() {
        let error = super::validate_database_deployment("not-a-database-url", true)
            .expect_err("production database URI must be absolute");
        assert!(error.to_string().contains("valid absolute URL"));
    }

    #[test]
    fn non_production_allows_dev_database_credentials() {
        super::validate_database_deployment(
            "postgres://rustok:rustok@localhost:5432/rustok_dev",
            false,
        )
        .expect("development allows dev credentials");
    }

    static TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct EnvGuard {
        _guard: std::sync::MutexGuard<'static, ()>,
        vars: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }

    impl EnvGuard {
        fn new(keys: &[&'static str]) -> Self {
            let guard = TEST_ENV_LOCK.lock().unwrap();
            let mut vars = Vec::new();
            for &k in keys {
                vars.push((k, std::env::var_os(k)));
                unsafe {
                    std::env::remove_var(k);
                }
            }
            Self {
                _guard: guard,
                vars,
            }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (k, v) in &self.vars {
                unsafe {
                    if let Some(val) = v {
                        std::env::set_var(k, val);
                    } else {
                        std::env::remove_var(k);
                    }
                }
            }
        }
    }

    #[test]
    fn auth_environment_overrides_yaml_with_canonical_secret_precedence() {
        let _env = EnvGuard::new(&[
            "RUSTOK_JWT_SECRET",
            "JWT_SECRET",
            "JWT_EXPIRATION",
            "REFRESH_TOKEN_EXPIRATION",
            "JWT_ISSUER",
            "JWT_AUDIENCE",
        ]);
        let mut config = HostConfig {
            server: super::ServerConfig {
                binding: "127.0.0.1".to_string(),
                port: 5150,
            },
            database: database_config_for_validation(),
            auth: super::AuthConfig {
                jwt: super::JwtConfig {
                    mac_root: "yaml-secret".to_string(),
                    expiration: 900,
                },
            },
            settings: serde_json::json!({
                "auth": {
                    "refresh_expiration": 3600,
                    "issuer": "https://yaml.example",
                    "audience": "yaml-audience"
                }
            }),
        };

        unsafe {
            std::env::set_var("RUSTOK_JWT_SECRET", "canonical-secret");
            std::env::set_var("JWT_SECRET", "legacy-secret");
            std::env::set_var("JWT_EXPIRATION", "1800");
            std::env::set_var("REFRESH_TOKEN_EXPIRATION", "7200");
            std::env::set_var("JWT_ISSUER", "https://env.example");
            std::env::set_var("JWT_AUDIENCE", "env-audience");
        }
        super::apply_auth_environment_overrides(&mut config)
            .expect("valid auth environment overrides");

        assert_eq!(config.auth.jwt.mac_root, "canonical-secret");
        assert_eq!(config.auth.jwt.expiration, 1800);
        assert_eq!(
            config.settings["auth"]["refresh_expiration"],
            serde_json::json!(7200)
        );
        assert_eq!(
            config.settings["auth"]["issuer"],
            serde_json::json!("https://env.example")
        );
        assert_eq!(
            config.settings["auth"]["audience"],
            serde_json::json!("env-audience")
        );

        unsafe {
            std::env::remove_var("RUSTOK_JWT_SECRET");
        }
        let mut legacy_config = HostConfig {
            server: super::ServerConfig {
                binding: "127.0.0.1".to_string(),
                port: 5150,
            },
            database: database_config_for_validation(),
            auth: super::AuthConfig {
                jwt: super::JwtConfig {
                    mac_root: "yaml-secret".to_string(),
                    expiration: 900,
                },
            },
            settings: serde_json::Value::Null,
        };
        super::apply_auth_environment_overrides(&mut legacy_config)
            .expect("legacy JWT_SECRET compatibility alias");
        assert_eq!(legacy_config.auth.jwt.mac_root, "legacy-secret");
    }

    #[test]
    fn auth_environment_overrides_reject_invalid_expiration() {
        let _env = EnvGuard::new(&[
            "RUSTOK_JWT_SECRET",
            "JWT_SECRET",
            "JWT_EXPIRATION",
            "REFRESH_TOKEN_EXPIRATION",
            "JWT_ISSUER",
            "JWT_AUDIENCE",
        ]);
        let mut config = HostConfig {
            server: super::ServerConfig {
                binding: "127.0.0.1".to_string(),
                port: 5150,
            },
            database: database_config_for_validation(),
            auth: super::AuthConfig {
                jwt: super::JwtConfig {
                    mac_root: "yaml-secret".to_string(),
                    expiration: 900,
                },
            },
            settings: serde_json::Value::Null,
        };
        unsafe {
            std::env::set_var("JWT_EXPIRATION", "not-a-number");
        }
        let error = super::apply_auth_environment_overrides(&mut config)
            .expect_err("invalid expiration must not silently fall back to YAML");
        assert!(error.to_string().contains("JWT_EXPIRATION"));
    }

    #[test]
    fn database_environment_overrides_yaml_and_rejects_invalid_values() {
        let _env = EnvGuard::new(&[
            "DATABASE_MIN_CONNECTIONS",
            "DATABASE_MAX_CONNECTIONS",
            "DATABASE_CONNECT_TIMEOUT",
            "DATABASE_IDLE_TIMEOUT",
            "DATABASE_ENABLE_LOGGING",
            "DATABASE_AUTO_MIGRATE",
            "RUSTOK_JWT_SECRET",
            "JWT_SECRET",
            "JWT_EXPIRATION",
            "REFRESH_TOKEN_EXPIRATION",
            "JWT_ISSUER",
            "JWT_AUDIENCE",
        ]);
        let mut config = database_config_for_validation();
        config.min_connections = 1;
        config.max_connections = 4;
        config.connect_timeout = 10_000;
        config.idle_timeout = 30_000;
        config.enable_logging = true;
        config.auto_migrate = true;

        unsafe {
            std::env::set_var("DATABASE_MIN_CONNECTIONS", "2");
            std::env::set_var("DATABASE_MAX_CONNECTIONS", "8");
            std::env::set_var("DATABASE_CONNECT_TIMEOUT", "500");
            std::env::set_var("DATABASE_IDLE_TIMEOUT", "250");
            std::env::set_var("DATABASE_ENABLE_LOGGING", "false");
            std::env::set_var("DATABASE_AUTO_MIGRATE", "no");
        }
        super::apply_database_environment_overrides(&mut config)
            .expect("valid environment overrides");
        assert_eq!(config.min_connections, 2);
        assert_eq!(config.max_connections, 8);
        assert_eq!(config.connect_timeout, 500);
        assert_eq!(config.idle_timeout, 250);
        assert!(!config.enable_logging);
        assert!(!config.auto_migrate);
        super::validate_database_runtime_policy(&config, true)
            .expect("explicit false environment overrides satisfy production policy");

        unsafe {
            std::env::set_var("DATABASE_AUTO_MIGRATE", "true");
            std::env::set_var("DATABASE_ENABLE_LOGGING", "true");
        }
        super::apply_database_environment_overrides(&mut config)
            .expect("valid true database overrides");
        let production_error = super::validate_database_runtime_policy(&config, true)
            .expect_err("environment overrides must not bypass production policy");
        assert!(production_error.to_string().contains("auto_migrate"));

        unsafe {
            std::env::set_var("DATABASE_AUTO_MIGRATE", "sometimes");
        }
        let error = super::apply_database_environment_overrides(&mut config)
            .expect_err("invalid boolean must not silently fall back to YAML");
        assert!(error.to_string().contains("DATABASE_AUTO_MIGRATE"));
    }

    #[test]
    fn host_config_examples_deserialize_without_ignored_fields() {
        for (name, source) in [
            ("development", include_str!("../config/development.yaml")),
            ("test", include_str!("../config/test.yaml")),
            (
                "browser-smoke",
                include_str!("../config/browser-smoke.yaml"),
            ),
            (
                "production.redis.example",
                include_str!("../config/production.redis.example.yaml"),
            ),
        ] {
            serde_yaml::from_str::<HostConfig>(source)
                .unwrap_or_else(|error| panic!("{name} host config is invalid: {error}"));
        }
    }

    #[test]
    fn host_config_parse_failure_does_not_disclose_malformed_secret_values() {
        let raw = r#"
server:
  binding: 127.0.0.1
  port: 5150
database:
  uri: 'sqlite::memory:'
auth:
  jwt:
    secret: test-secret
    expiration: sensitive-value-in-wrong-field
"#;
        let error = super::parse_host_config(raw, std::path::Path::new("production.yaml"))
            .expect_err("invalid expiration must fail")
            .to_string();
        assert!(error.contains("production.yaml"));
        assert!(error.contains("line"));
        assert!(!error.contains("sensitive-value-in-wrong-field"));
        assert!(!error.contains("test-secret"));
    }

    #[test]
    fn host_config_rejects_unknown_top_level_server_and_database_fields() {
        let valid = r#"
server:
  binding: 127.0.0.1
  port: 5150
database:
  uri: sqlite::memory:
auth:
  jwt:
    secret: test-secret
    expiration: 3600
"#;
        let with_logger = format!("logger:\n  level: debug\n{valid}");
        let logger_error = serde_yaml::from_str::<HostConfig>(&with_logger)
            .expect_err("unknown top-level logger settings must fail");
        assert!(logger_error.to_string().contains("logger"));

        let with_server_host =
            valid.replace("  port: 5150", "  port: 5150\n  host: http://localhost");
        let host_error = serde_yaml::from_str::<HostConfig>(&with_server_host)
            .expect_err("unsupported server.host must fail");
        assert!(host_error.to_string().contains("host"));

        let with_database_typo = valid.replace(
            "  uri: sqlite::memory:",
            "  uri: sqlite::memory:\n  max_connection: 8",
        );
        let database_error = serde_yaml::from_str::<HostConfig>(&with_database_typo)
            .expect_err("unknown database fields must fail");
        assert!(database_error.to_string().contains("max_connection"));
    }

    #[test]
    fn explicit_empty_binding_override_fails_closed() {
        let _env = EnvGuard::new(&["HOST", "RUSTOK_BINDING"]);
        unsafe {
            std::env::set_var("HOST", "0.0.0.0");
            std::env::set_var("RUSTOK_BINDING", "  ");
        }
        let config = super::ServerConfig {
            binding: "127.0.0.1".to_string(),
            port: 5150,
        };
        let error = super::resolve_server_endpoint(&config)
            .expect_err("an explicitly empty canonical binding must not fall back");
        assert!(error.to_string().contains("must not be empty"));
    }

    #[cfg(unix)]
    #[test]
    fn non_unicode_environment_values_fail_closed() {
        use std::os::unix::ffi::OsStringExt;

        let _env = EnvGuard::new(&["DATABASE_URL"]);
        unsafe {
            std::env::set_var("DATABASE_URL", std::ffi::OsString::from_vec(vec![0xff]));
        }
        let error = super::read_optional_env("DATABASE_URL")
            .expect_err("non-Unicode database URLs must not be silently ignored");
        assert!(error.to_string().contains("DATABASE_URL"));
        assert!(error.to_string().contains("UTF-8"));
    }

    #[test]
    fn resolve_server_endpoint_uses_config_defaults() {
        let _env = EnvGuard::new(&[
            "PORT",
            "RUSTOK_PORT",
            "HOST",
            "RUSTOK_BINDING",
            "DATABASE_MIN_CONNECTIONS",
            "DATABASE_MAX_CONNECTIONS",
            "DATABASE_CONNECT_TIMEOUT",
            "DATABASE_IDLE_TIMEOUT",
            "DATABASE_ENABLE_LOGGING",
            "DATABASE_AUTO_MIGRATE",
        ]);
        let config = super::ServerConfig {
            binding: "127.0.0.1".to_string(),
            port: 5150,
        };
        let (binding, port) = super::resolve_server_endpoint(&config).expect("resolves defaults");
        assert_eq!(binding, "127.0.0.1");
        assert_eq!(port, 5150);
    }

    #[test]
    fn resolve_server_endpoint_rejects_invalid_port() {
        let _env = EnvGuard::new(&["PORT", "RUSTOK_PORT", "HOST", "RUSTOK_BINDING"]);
        unsafe {
            std::env::set_var("PORT", "not-a-port");
        }
        let config = super::ServerConfig {
            binding: "127.0.0.1".to_string(),
            port: 5150,
        };
        let error = super::resolve_server_endpoint(&config).expect_err("invalid port must fail");
        assert!(error.to_string().contains("Invalid port"));
    }

    #[test]
    fn parse_server_port_rejects_zero() {
        let error = super::parse_server_port("PORT", "0")
            .expect_err("port zero must not select an ephemeral listener");
        assert!(error.to_string().contains("between 1 and 65535"));
    }

    #[test]
    fn resolve_server_endpoint_rejects_zero_configured_port() {
        let _env = EnvGuard::new(&["PORT", "RUSTOK_PORT", "HOST", "RUSTOK_BINDING"]);
        let config = super::ServerConfig {
            binding: "127.0.0.1".to_string(),
            port: 0,
        };
        let error = super::resolve_server_endpoint(&config)
            .expect_err("configured port zero must not select an ephemeral listener");
        assert!(error.to_string().contains("server.port"));
        assert!(error.to_string().contains("between 1 and 65535"));
    }

    #[test]
    fn database_connect_options_rejects_min_connections_exceeding_max() {
        let config = super::DatabaseConfig {
            uri: "sqlite::memory:".to_string(),
            auto_migrate: false,
            enable_logging: false,
            connect_timeout: 5000,
            idle_timeout: 5000,
            min_connections: 20,
            max_connections: 5,
        };
        let error = super::database_connect_options(&config, &config.uri)
            .expect_err("min_connections exceeding max_connections must be rejected");
        assert!(error.to_string().contains("cannot exceed max_connections"));
    }

    #[test]
    fn validate_auth_deployment_rejects_empty_or_whitespace_issuer() {
        let config = test_auth_config("aB3!zY7@qW8#eR2$".repeat(5))
            .with_issuer("https://")
            .expect("valid test issuer policy")
            .with_audience("rustok-production-admin")
            .expect("valid test audience policy");
        let error =
            validate_auth_deployment(&config, true).expect_err("issuer without host must fail");
        assert!(error.to_string().contains("issuer"));

        let config_ws = test_auth_config("aB3!zY7@qW8#eR2$".repeat(5))
            .with_issuer("https://api .example.com")
            .expect("valid test issuer policy")
            .with_audience("rustok-production-admin")
            .expect("valid test audience policy");
        let error_ws = validate_auth_deployment(&config_ws, true)
            .expect_err("issuer with whitespace must fail");
        assert!(error_ws.to_string().contains("issuer"));
    }

    #[test]
    fn auth_config_builders_reject_zero_expiration_and_short_password() {
        let config = test_auth_config("aB3!zY7@qW8#eR2$".repeat(5));
        assert!(config.clone().with_expiration(0, 604_800).is_err());
        assert!(config.clone().with_expiration(900, 0).is_err());
        assert!(config.with_min_password_length(6).is_err());
    }

    fn database_config_for_validation() -> super::DatabaseConfig {
        super::DatabaseConfig {
            uri: "postgres://user:password@localhost:5432/rustok".to_string(),
            auto_migrate: false,
            enable_logging: false,
            connect_timeout: 0,
            idle_timeout: 0,
            min_connections: 0,
            max_connections: 0,
        }
    }

    #[test]
    fn validate_auth_deployment_rejects_https_issuer_without_a_host() {
        let config = test_auth_config("aB3!zY7@qW8#eR2$".repeat(5))
            .with_issuer("https://?")
            .expect("valid test issuer policy")
            .with_audience("rustok-production-admin")
            .expect("valid test audience policy");
        let error = validate_auth_deployment(&config, true)
            .expect_err("an HTTPS issuer without a host must fail");
        assert!(error.to_string().contains("issuer"));
    }

    #[test]
    fn production_database_runtime_policy_rejects_automatic_migrations_and_sql_logging() {
        let mut config = database_config_for_validation();
        config.auto_migrate = true;
        let migration_error = super::validate_database_runtime_policy(&config, true)
            .expect_err("production must not run automatic migrations");
        assert!(migration_error.to_string().contains("auto_migrate"));
        super::validate_database_runtime_policy(&config, false)
            .expect("development may opt into automatic migrations");

        config.auto_migrate = false;
        config.enable_logging = true;
        let logging_error = super::validate_database_runtime_policy(&config, true)
            .expect_err("production must not log SQL");
        assert!(logging_error.to_string().contains("enable_logging"));
        super::validate_database_runtime_policy(&config, false)
            .expect("development may opt into SQL logging");

        config.enable_logging = false;
        super::validate_database_runtime_policy(&config, true)
            .expect("safe production database policy");
        super::validate_database_runtime_policy(&config, false)
            .expect("development may opt into automatic migrations and SQL logging");
    }

    #[tokio::test]
    async fn database_pool_applies_explicit_idle_timeout_including_disabled() {
        use std::time::Duration;

        let mut config = database_config_for_validation();
        for (configured, expected) in [(0, None), (250, Some(Duration::from_millis(250)))] {
            config.idle_timeout = configured;
            config.connect_timeout = if configured == 0 { 0 } else { 500 };
            let options = super::database_connect_options(&config, "sqlite::memory:")
                .expect("valid database configuration");
            let db = sea_orm::Database::connect(options)
                .await
                .expect("open SQLite pool");
            let pool_options = db.get_sqlite_connection_pool().options();
            assert_eq!(pool_options.get_idle_timeout(), expected);
            assert_eq!(pool_options.get_max_connections(), 1);
            let expected_acquire_timeout = if configured == 0 {
                Duration::from_secs(10)
            } else {
                Duration::from_millis(500)
            };
            assert_eq!(pool_options.get_acquire_timeout(), expected_acquire_timeout);
            db.close().await.expect("close SQLite pool");
        }
    }

    #[test]
    fn database_minimum_is_checked_against_the_effective_backend_maximum() {
        let mut config = database_config_for_validation();
        let uri = config.uri.as_str();
        config.min_connections = super::DEFAULT_POSTGRES_MAX_CONNECTIONS + 1;
        let error = super::database_connect_options(&config, uri)
            .expect_err("minimum above the implicit PostgreSQL maximum must fail");
        assert!(
            error
                .to_string()
                .contains("cannot exceed max_connections (10)")
        );

        config.min_connections = super::DEFAULT_POSTGRES_MAX_CONNECTIONS;
        let options = super::database_connect_options(&config, uri)
            .expect("minimum equal to the implicit PostgreSQL maximum is valid");
        assert_eq!(options.get_max_connections(), Some(10));

        // The resolved URI, not the YAML URI, selects the backend's default.
        config.min_connections = 2;
        let error = super::database_connect_options(&config, "sqlite::memory:")
            .expect_err("minimum above the implicit SQLite maximum must fail");
        assert!(
            error
                .to_string()
                .contains("cannot exceed max_connections (1)")
        );
        config.max_connections = 2;
        let options = super::database_connect_options(&config, "sqlite::memory:")
            .expect("explicit SQLite maximum supersedes the default");
        assert_eq!(options.get_max_connections(), Some(2));
        assert_eq!(options.get_min_connections(), Some(2));
    }

    #[test]
    fn database_pool_sizes_and_timeouts_have_safe_upper_bounds() {
        let mut config = database_config_for_validation();
        config.max_connections = super::MAX_DATABASE_CONNECTIONS + 1;
        assert!(
            super::database_connect_options(&config, &config.uri)
                .expect_err("excessive max_connections must fail")
                .to_string()
                .contains("max_connections")
        );

        config.max_connections = 30;
        config.min_connections = 5;
        config.connect_timeout = super::MAX_DATABASE_CONNECT_TIMEOUT_MS + 1;
        assert!(
            super::database_connect_options(&config, &config.uri)
                .expect_err("excessive connect timeout must fail")
                .to_string()
                .contains("connect_timeout")
        );

        config.connect_timeout = 0;
        config.idle_timeout = super::MAX_DATABASE_IDLE_TIMEOUT_MS + 1;
        assert!(
            super::database_connect_options(&config, &config.uri)
                .expect_err("excessive idle timeout must fail")
                .to_string()
                .contains("idle_timeout")
        );
    }

    #[test]
    fn validate_database_deployment_rejects_empty_uri_and_user_password_pattern() {
        let error_empty = super::validate_database_deployment("", true)
            .expect_err("empty database URI in production must fail");
        assert!(error_empty.to_string().contains("must not be empty"));

        let error_ws = super::validate_database_deployment("   ", true)
            .expect_err("whitespace database URI in production must fail");
        assert!(error_ws.to_string().contains("must not be empty"));

        let error_pattern = super::validate_database_deployment(
            "postgres://user:password@prod-host:5432/rustok",
            true,
        )
        .expect_err("user:password placeholder pattern must fail");
        assert!(
            error_pattern
                .to_string()
                .contains("development credentials")
        );
    }

    #[test]
    fn resolve_server_endpoint_trims_binding_and_rejects_empty() {
        let _env = EnvGuard::new(&["PORT", "RUSTOK_PORT", "HOST", "RUSTOK_BINDING"]);
        unsafe {
            std::env::set_var("RUSTOK_BINDING", "  10.0.0.1  ");
        }
        let config = super::ServerConfig {
            binding: "127.0.0.1".to_string(),
            port: 8080,
        };
        let (binding, port) =
            super::resolve_server_endpoint(&config).expect("valid trimmed binding");
        assert_eq!(binding, "10.0.0.1");
        assert_eq!(port, 8080);

        unsafe {
            std::env::remove_var("RUSTOK_BINDING");
        }
        let config_empty = super::ServerConfig {
            binding: "   ".to_string(),
            port: 8080,
        };
        let error =
            super::resolve_server_endpoint(&config_empty).expect_err("empty binding must fail");
        assert!(error.to_string().contains("must not be empty"));
    }
}
