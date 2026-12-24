//! Framework-neutral server runtime and router bootstrap.

use axum::Router as AxumRouter;

use crate::auth::AuthConfig;
use crate::common::settings::RustokSettings;
use crate::error::Result;
use crate::services::app_lifecycle::{
    ServerBootstrapInitializationLock, connect_runtime_workers_with_runtime,
};
use crate::services::app_router::compose_application_router;
use crate::services::app_runtime::bootstrap_app_runtime_inner;
use crate::services::cache_runtime::ensure_cache_service;
use crate::services::channel_cache_invalidation::start_channel_cache_invalidation_listener;
#[cfg(feature = "mod-product")]
use crate::services::product_index_refresh_worker;
use crate::services::rbac_cache_invalidation::start_rbac_cache_invalidation_listener;
use crate::services::rbac_invalidation_generation::start_rbac_invalidation_generation_watchdog;
use crate::services::server_runtime_context::{ServerAuthRuntime, ServerRuntimeContext};
use crate::services::stop_handle::{HttpShutdown, StopHandle, await_worker_startup_or_stop};

// The outer bootstrap mutex serializes phases, but does not itself make
// replay safe. A failed or cancelled phase may have published services or
// started workers; never construct a second generation in the same context.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum BootstrapStatus {
    #[default]
    Fresh,
    Starting,
    ContextReady,
    RuntimeReady,
    RouterReady,
    Failed,
}

#[derive(Clone, Default)]
struct BootstrapProgress(std::sync::Arc<std::sync::Mutex<BootstrapStatus>>);

#[derive(Clone, Copy)]
pub(super) enum BootstrapPhase {
    Context,
    Runtime,
    Router,
}

pub(super) struct BootstrapAttempt {
    ctx: ServerRuntimeContext,
    progress: BootstrapProgress,
    target: BootstrapStatus,
    completed: bool,
}

impl BootstrapAttempt {
    /// Call while holding ServerBootstrapInitializationLock. No async work
    /// occurs under the progress mutex, including during cancellation.
    pub(super) fn begin(ctx: &ServerRuntimeContext, phase: BootstrapPhase) -> Result<Self> {
        Self::begin_validated(ctx, phase, || Ok(())).map(|(attempt, ())| attempt)
    }

    /// Validate synchronous phase inputs after checking eligibility but before
    /// consuming the generation. The caller holds the bootstrap mutex.
    fn begin_validated<T>(
        ctx: &ServerRuntimeContext,
        phase: BootstrapPhase,
        validate: impl FnOnce() -> Result<T>,
    ) -> Result<(Self, T)> {
        let progress = ctx.shared_get_or_insert_with(BootstrapProgress::default);
        let target = match phase {
            BootstrapPhase::Context => BootstrapStatus::ContextReady,
            BootstrapPhase::Runtime => BootstrapStatus::RuntimeReady,
            BootstrapPhase::Router => BootstrapStatus::RouterReady,
        };
        let validated = {
            let mut status = progress
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let allowed = match phase {
                BootstrapPhase::Context => *status == BootstrapStatus::Fresh,
                BootstrapPhase::Runtime | BootstrapPhase::Router => {
                    matches!(
                        *status,
                        BootstrapStatus::Fresh | BootstrapStatus::ContextReady
                    )
                }
            };
            if !allowed {
                return Err(crate::error::Error::Message(
                    "runtime bootstrap has already started or completed; use a fresh runtime context"
                        .to_string(),
                ));
            }
            let validated = validate()?;
            *status = BootstrapStatus::Starting;
            validated
        };
        Ok((
            Self {
                ctx: ctx.clone(),
                progress,
                target,
                completed: false,
            },
            validated,
        ))
    }

    pub(super) fn complete(mut self) {
        *self
            .progress
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = self.target;
        self.completed = true;
    }
}

impl Drop for BootstrapAttempt {
    fn drop(&mut self) {
        if !self.completed {
            *self
                .progress
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = BootstrapStatus::Failed;

            // A claimed bootstrap is terminal on failure, even when invoked
            // directly rather than through the executable's lifecycle guard.
            // Close transport and worker admission synchronously before
            // releasing the bootstrap mutex. Existing HTTP upgrades must not
            // admit new connections while the asynchronous drain is pending.
            // The shared drain joins published handles after this guard unwinds.
            HttpShutdown::ensure(&self.ctx).request_stop();
            StopHandle::ensure(&self.ctx).request_stop();
            match tokio::runtime::Handle::try_current() {
                Ok(runtime) => {
                    let ctx = self.ctx.clone();
                    runtime.spawn(async move {
                        if crate::services::app_lifecycle::shutdown_runtime_workers(&ctx)
                            .await
                            .is_err()
                        {
                            tracing::error!(
                                failure_code = "bootstrap_shutdown_incomplete",
                                "Runtime drain after failed bootstrap did not complete cleanly"
                            );
                        }
                    });
                }
                Err(_) => {
                    tracing::error!(
                        failure_code = "bootstrap_shutdown_without_runtime",
                        "Bootstrap failed outside a Tokio runtime; worker admission is closed but drain must be performed by the caller"
                    );
                }
            }
        }
    }
}

/// Standalone lower-level callers may construct contexts without host
/// bootstrap. Only report an observed incomplete/failed bootstrap attempt.
pub(crate) fn bootstrap_readiness_failure(ctx: &ServerRuntimeContext) -> Option<&'static str> {
    let progress = ctx.shared_get::<BootstrapProgress>()?;
    let status = *progress
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match status {
        BootstrapStatus::Starting => Some("runtime bootstrap is in progress"),
        BootstrapStatus::ContextReady => Some("application runtime bootstrap has not completed"),
        BootstrapStatus::Failed => {
            Some("runtime bootstrap failed or was cancelled; restart required")
        }
        BootstrapStatus::Fresh | BootstrapStatus::RuntimeReady | BootstrapStatus::RouterReady => {
            None
        }
    }
}

/// Runs host-independent startup validation and one-time initialization.
pub async fn initialize_server_context(
    runtime_ctx: &ServerRuntimeContext,
    mac_root: &str,
    database_uri: &str,
) -> Result<()> {
    let stop = StopHandle::ensure(runtime_ctx);
    let initialization = ServerBootstrapInitializationLock::ensure(runtime_ctx);
    let Some(_initialization_guard) =
        await_worker_startup_or_stop(&stop, initialization.lock()).await
    else {
        return Err(crate::error::Error::Message(
            "server shutdown started before runtime initialization".to_string(),
        ));
    };
    let attempt = BootstrapAttempt::begin(runtime_ctx, BootstrapPhase::Context)?;
    check_production_environment(
        mac_root,
        database_uri,
        crate::common::is_production_security_mode(),
    )?;
    // Initialize the Argon2 dummy credential before accepting traffic. The
    // first unknown-email login must not pay a one-time hash-generation cost
    // that would itself reveal account existence.
    crate::auth::dummy_password_hash_async().await?;
    start_rbac_invalidation_generation_watchdog(runtime_ctx).await?;
    let cache = ensure_cache_service(runtime_ctx);
    start_channel_cache_invalidation_listener(runtime_ctx, cache.clone()).await?;
    start_rbac_cache_invalidation_listener(runtime_ctx, cache).await?;
    if stop.is_stopping() {
        return Err(crate::error::Error::Message(
            "server shutdown started during runtime initialization".to_string(),
        ));
    }
    attempt.complete();
    Ok(())
}

pub(super) fn should_initialize_default_superadmin_for_mode(
    host_mode: crate::common::settings::RuntimeHostMode,
) -> bool {
    matches!(
        host_mode,
        crate::common::settings::RuntimeHostMode::Full
            | crate::common::settings::RuntimeHostMode::Api
            | crate::common::settings::RuntimeHostMode::AdminSsr
    )
}

pub(crate) fn check_production_environment(
    mac_root: &str,
    database_uri: &str,
    production: bool,
) -> Result<()> {
    if !production {
        return Ok(());
    }

    let trimmed_mac_root = mac_root.trim();
    if known_dev_mac_root_fragment(trimmed_mac_root).is_some() {
        return Err(crate::error::Error::Message(
            "FATAL: MAC root contains a known development value. Set an independently generated random MAC root in the production configuration."
                .to_string(),
        ));
    }

    let mac_root_bytes = mac_root
        .chars()
        .filter(|character| !character.is_whitespace())
        .map(char::len_utf8)
        .sum::<usize>();
    if mac_root_bytes < 64 {
        return Err(crate::error::Error::Message(
            "FATAL: MAC root must contain at least 64 non-whitespace bytes for production use."
                .to_string(),
        ));
    }

    let trimmed_uri = database_uri.trim();
    if trimmed_uri.is_empty() {
        return Err(crate::error::Error::Message(
            "FATAL: database URI must not be empty in production.".to_string(),
        ));
    }

    if sample_database_credentials_pattern(trimmed_uri).is_some() {
        return Err(crate::error::Error::Message(
            "FATAL: database URI matches known sample credentials. Set production database credentials before starting the release build."
                .to_string(),
        ));
    }

    match std::env::var("RUSTOK_DEV_SEED_PASSWORD") {
        Ok(value) if !value.trim().is_empty() => {
            return Err(crate::error::Error::Message(
                concat!(
                    "FATAL: RUSTOK_DEV_SEED_PASSWORD is development-only; ",
                    "use SUPERADMIN_PASSWORD or SEED_ADMIN_PASSWORD for production provisioning."
                )
                .to_string(),
            ));
        }
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err(crate::error::Error::Message(
                "FATAL: RUSTOK_DEV_SEED_PASSWORD must be valid UTF-8 in production.".to_string(),
            ));
        }
        _ => {}
    }

    if let Some((variable, password)) = configured_superadmin_password()? {
        let trimmed_password = password.trim();
        if known_sample_superadmin_password(trimmed_password).is_some()
            || trimmed_password.chars().count() < crate::auth::DEFAULT_MIN_PASSWORD_LENGTH_CHARS
        {
            return Err(crate::error::Error::Message(format!(
                "FATAL: env var {variable} contains a weak or known sample superadmin password. Set a unique secret of at least {} characters before starting the release build.",
                crate::auth::DEFAULT_MIN_PASSWORD_LENGTH_CHARS
            )));
        }
    }

    Ok(())
}

pub(crate) fn known_placeholder_fragment(value: &str) -> Option<&'static str> {
    const PLACEHOLDER_FRAGMENTS: &[&str] = &[
        "change_me",
        "change-me",
        "changeme",
        "replace_me",
        "replace-me",
        "placeholder",
    ];
    let normalized = value.trim().to_ascii_lowercase();
    PLACEHOLDER_FRAGMENTS
        .iter()
        .copied()
        .find(|fragment| normalized.contains(fragment))
}

pub(crate) fn known_dev_mac_root_fragment(mac_root: &str) -> Option<&'static str> {
    const KNOWN_DEV_SUBSTRINGS: &[&str] = &[
        "dev-secret",
        "test-secret",
        "change-in-production",
        "dev_secret",
        "rustok-dev-secret",
    ];
    known_placeholder_fragment(mac_root).or_else(|| {
        let normalized = mac_root.trim().to_ascii_lowercase();
        KNOWN_DEV_SUBSTRINGS
            .iter()
            .copied()
            .find(|fragment| normalized.contains(fragment))
    })
}

pub(crate) fn sample_database_credentials_pattern(uri: &str) -> Option<&'static str> {
    const SAMPLE_PATTERNS: &[&str] = &[
        "://postgres:postgres@",
        "://rustok:rustok@",
        "://admin:admin@",
        "://root:root@",
        "://user:password@",
        "user:password",
        "sqlite:",
        "localhost:5432/rustok_dev",
        "127.0.0.1:5432/rustok_dev",
    ];
    let normalized = uri.trim().to_ascii_lowercase();
    known_placeholder_fragment(&normalized)
        .or_else(|| {
            SAMPLE_PATTERNS
                .iter()
                .copied()
                .find(|pattern| normalized.contains(pattern))
        })
        .or_else(|| {
            let host = url::Url::parse(uri.trim())
                .ok()?
                .host_str()?
                .trim_end_matches('.')
                .to_ascii_lowercase();
            let reserved_domain = [
                ("example.com", ".example.com"),
                ("example.net", ".example.net"),
                ("example.org", ".example.org"),
            ]
            .into_iter()
            .find_map(|(suffix, pattern)| {
                (host == suffix || host.ends_with(&format!(".{suffix}"))).then_some(pattern)
            });
            reserved_domain.or_else(|| match host.rsplit('.').next()? {
                "example" => Some(".example"),
                "invalid" => Some(".invalid"),
                "test" => Some(".test"),
                _ => None,
            })
        })
}

fn configured_superadmin_password() -> Result<Option<(&'static str, String)>> {
    for key in ["SUPERADMIN_PASSWORD", "SEED_ADMIN_PASSWORD"] {
        match std::env::var(key) {
            Ok(value) => {
                let value = value.trim().to_string();
                if !value.is_empty() {
                    return Ok(Some((key, value)));
                }
            }
            Err(std::env::VarError::NotPresent) => {}
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err(crate::error::Error::Message(format!(
                    "FATAL: env var {key} must be valid UTF-8 in production."
                )));
            }
        }
    }
    Ok(None)
}

pub(crate) fn known_sample_superadmin_password(password: &str) -> Option<&'static str> {
    const SAMPLE_PASSWORDS: &[&str] = &[
        "change-me-in-production",
        "admin12345",
        "dev-password-123",
        "changeme",
        "password",
        "admin",
        "root",
        "12345678",
    ];
    let normalized = password.trim().to_ascii_lowercase();
    SAMPLE_PASSWORDS
        .iter()
        .copied()
        .find(|candidate| normalized == *candidate)
        .or_else(|| known_placeholder_fragment(&normalized))
}

/// Builds the fully composed HTTP router from explicit host-owned inputs.
///
/// No framework-global context crosses this boundary. The Axum entrypoint
/// provides these explicit inputs to the single bootstrap path.
pub async fn bootstrap_application_router(
    router: AxumRouter,
    runtime_ctx: ServerRuntimeContext,
    auth_config: AuthConfig,
    settings_snapshot: serde_json::Value,
    rustok_settings: RustokSettings,
) -> Result<AxumRouter> {
    let stop = StopHandle::ensure(&runtime_ctx);
    let initialization = ServerBootstrapInitializationLock::ensure(&runtime_ctx);
    let Some(_initialization_guard) =
        await_worker_startup_or_stop(&stop, initialization.lock()).await
    else {
        return Err(crate::error::Error::Message(
            "server shutdown started before application router bootstrap".to_string(),
        ));
    };
    // Reject conflicting caller input before claiming a generation or
    // publishing services. An invalid settings argument does not consume
    // the bootstrap generation.
    runtime_ctx.require_matching_settings(&rustok_settings)?;
    let (attempt, settings_snapshot) =
        BootstrapAttempt::begin_validated(&runtime_ctx, BootstrapPhase::Router, || {
            runtime_ctx.bind_router_settings_snapshot(settings_snapshot)
        })?;
    tracing::info!("RusTok application bootstrap started");

    let runtime = bootstrap_app_runtime_inner(runtime_ctx.clone(), auth_config.clone()).await?;
    if stop.is_stopping() {
        return Err(crate::error::Error::Message(
            "server shutdown started after application runtime bootstrap".to_string(),
        ));
    }
    tracing::info!("RusTok app runtime bootstrap completed");

    let router = compose_application_router(
        router,
        runtime_ctx.clone(),
        ServerAuthRuntime::new(runtime_ctx.clone(), auth_config),
        settings_snapshot.as_ref().clone(),
        runtime,
        runtime_ctx.settings(),
    )?;
    if stop.is_stopping() {
        return Err(crate::error::Error::Message(
            "server shutdown started during application router composition".to_string(),
        ));
    }
    tracing::info!("RusTok application router composed");

    #[cfg(feature = "mod-comments")]
    crate::services::comments_provider_runtime::start_comments_tcp_listener_if_enabled(
        &runtime_ctx,
    )
    .await?;

    #[cfg(feature = "mod-comments")]
    crate::services::comments_provider_runtime::start_comments_tcp_delegation_schedule_audit_handoff_worker_if_enabled(
        &runtime_ctx,
    )?;

    crate::services::event_dlq_duplicate_alert_observer::start_event_dlq_duplicate_alert_observer(
        &runtime_ctx,
    )
    .await;
    crate::services::event_dlq_duplicate_alert_observability::start_event_dlq_duplicate_alert_observability(
        &runtime_ctx,
    );

    #[cfg(feature = "mod-notifications")]
    crate::services::notification_outbox_intake_worker::start_notification_outbox_intake_if_enabled(
        &runtime_ctx,
    )
    .await?;

    #[cfg(feature = "mod-notifications")]
    crate::services::notification_fanout_worker::start_notification_fanout_worker_if_ready(
        &runtime_ctx,
    )?;

    #[cfg(feature = "mod-notifications")]
    crate::services::notification_candidate_worker::start_notification_candidate_worker_if_ready(
        &runtime_ctx,
    )?;

    crate::services::search_product_channel_reconciliation::start_product_channel_projection_reconciliation_if_ready(
        &runtime_ctx,
    )?;

    #[cfg(feature = "mod-forum")]
    crate::services::forum_search_inbox_worker::start_forum_search_inbox_worker_if_ready(
        &runtime_ctx,
    )?;

    #[cfg(feature = "mod-forum")]
    crate::services::forum_search_inbox_worker::start_forum_search_contract_consumer_if_enabled(
        &runtime_ctx,
    )
    .await?;

    #[cfg(feature = "mod-product")]
    product_index_refresh_worker::start_product_index_refresh_worker_if_enabled(&runtime_ctx)
        .await?;

    #[cfg(feature = "mod-social_graph")]
    crate::services::social_graph_index_worker::start_social_graph_index_worker_if_enabled(
        &runtime_ctx,
    )
    .await?;

    #[cfg(feature = "mod-social_graph")]
    crate::services::social_graph_index_position_observer::start_social_graph_index_position_observer_if_enabled(
        &runtime_ctx,
    )
    .await?;

    #[cfg(feature = "mod-social_graph")]
    crate::services::social_graph_index_poison_observer::start_social_graph_index_poison_observer_if_enabled(
        &runtime_ctx,
    )
    .await?;

    connect_runtime_workers_with_runtime(runtime_ctx.clone()).await?;
    if stop.is_stopping() {
        return Err(crate::error::Error::Message(
            "server shutdown started during runtime worker startup".to_string(),
        ));
    }
    tracing::info!("RusTok runtime workers connected");
    attempt.complete();
    Ok(router)
}

#[cfg(test)]
mod tests {
    use super::{
        check_production_environment, known_dev_mac_root_fragment,
        known_sample_superadmin_password, sample_database_credentials_pattern,
        should_initialize_default_superadmin_for_mode,
    };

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

    const SUPERADMIN_ENV_KEYS: &[&str] = &[
        "SUPERADMIN_PASSWORD",
        "SEED_ADMIN_PASSWORD",
        "RUSTOK_DEV_SEED_PASSWORD",
    ];

    #[test]
    fn bootstrap_phase_replay_cannot_replace_published_runtime() {
        use super::{BootstrapAttempt, BootstrapPhase, bootstrap_readiness_failure};
        let ctx = super::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            super::RustokSettings::default(),
        );
        let clone = ctx.clone();
        let context = BootstrapAttempt::begin(&ctx, BootstrapPhase::Context).unwrap();
        assert!(bootstrap_readiness_failure(&clone).is_some());
        assert!(BootstrapAttempt::begin(&clone, BootstrapPhase::Router).is_err());
        context.complete();
        assert!(bootstrap_readiness_failure(&clone).is_some());
        assert!(BootstrapAttempt::begin(&clone, BootstrapPhase::Context).is_err());
        BootstrapAttempt::begin(&clone, BootstrapPhase::Router)
            .unwrap()
            .complete();
        assert!(bootstrap_readiness_failure(&ctx).is_none());
        for phase in [
            BootstrapPhase::Context,
            BootstrapPhase::Runtime,
            BootstrapPhase::Router,
        ] {
            assert!(BootstrapAttempt::begin(&ctx, phase).is_err());
        }
        assert!(
            bootstrap_readiness_failure(&ctx).is_none(),
            "rejected replay must not poison the winner"
        );
    }

    #[tokio::test]
    async fn cancelled_bootstrap_is_terminal_for_all_entrypoints() {
        use super::{BootstrapAttempt, BootstrapPhase, bootstrap_readiness_failure};
        let ctx = super::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            super::RustokSettings::default(),
        );
        let clone = ctx.clone();
        let mut startup = Box::pin(async move {
            let initialization = super::ServerBootstrapInitializationLock::ensure(&clone);
            let _guard = initialization.lock().await;
            let _attempt = BootstrapAttempt::begin(&clone, BootstrapPhase::Runtime).unwrap();
            clone.shared_insert(17_u32);
            std::future::pending::<()>().await;
        });
        assert!(futures_util::poll!(&mut startup).is_pending());
        drop(startup);
        assert!(super::StopHandle::ensure(&ctx).is_stopping());
        let http = super::HttpShutdown::ensure(&ctx);
        assert!(http.is_stopping());
        assert!(
            http.admit_websocket().is_none(),
            "shutdown must close transport admission before spawning the drain"
        );
        assert!(
            bootstrap_readiness_failure(&ctx)
                .unwrap()
                .contains("cancelled")
        );
        assert_eq!(
            ctx.shared_get::<u32>(),
            Some(17),
            "published state remains owned by shutdown"
        );
        for phase in [
            BootstrapPhase::Context,
            BootstrapPhase::Runtime,
            BootstrapPhase::Router,
        ] {
            assert!(BootstrapAttempt::begin(&ctx, phase).is_err());
        }
        let fresh = super::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            super::RustokSettings::default(),
        );
        BootstrapAttempt::begin(&fresh, BootstrapPhase::Runtime)
            .unwrap()
            .complete();
        assert!(!super::StopHandle::ensure(&fresh).is_stopping());
        assert!(!super::HttpShutdown::ensure(&fresh).is_stopping());
    }

    #[tokio::test]
    async fn failed_bootstrap_drains_published_workers_without_executable_guard() {
        use super::{BootstrapAttempt, BootstrapPhase};
        use crate::services::app_lifecycle::ModuleWorkSchedulerHandle;

        let ctx = super::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            super::RustokSettings::default(),
        );
        let stop = super::StopHandle::ensure(&ctx);
        let initialization = super::ServerBootstrapInitializationLock::ensure(&ctx);
        let guard = initialization.lock().await;
        let attempt = BootstrapAttempt::begin(&ctx, BootstrapPhase::Runtime).unwrap();
        let (finished_tx, finished_rx) = tokio::sync::oneshot::channel();
        let mut stopped = stop.subscribe();
        ctx.shared_insert(ModuleWorkSchedulerHandle::new(tokio::spawn(async move {
            if !*stopped.borrow() {
                stopped
                    .changed()
                    .await
                    .expect("bootstrap stop signal must remain live");
            }
            finished_tx
                .send(())
                .expect("bootstrap worker completion receiver must remain live");
        })));

        drop(attempt);
        assert!(
            stop.is_stopping(),
            "admission closes before bootstrap unlocks"
        );
        drop(guard);
        tokio::time::timeout(std::time::Duration::from_secs(2), finished_rx)
            .await
            .expect("published worker must be stopped")
            .expect("published worker must finish");
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while ctx.shared_contains::<ModuleWorkSchedulerHandle>() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("runtime-owned drain must take the published worker");
        crate::services::app_lifecycle::shutdown_runtime_workers(&ctx)
            .await
            .expect("repeated shutdown observes the same completed drain");
    }

    #[tokio::test]
    async fn mismatched_router_settings_fail_before_bootstrap_publication() {
        let ctx = super::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            super::RustokSettings::default(),
        );
        let mut supplied = ctx.settings().clone();
        supplied
            .runtime
            .request_trust
            .trusted_proxy_cidrs
            .push("127.0.0.1/32".into());
        let error = super::bootstrap_application_router(
            axum::Router::new(),
            ctx.clone(),
            crate::auth::test_auth_config("test-secret-must-be-at-least-32-bytes-long".into()),
            serde_json::json!({}),
            supplied,
        )
        .await
        .expect_err("conflicting settings must fail before any bootstrap work");
        assert!(error.to_string().contains("settings do not match"));
        assert!(!ctx.shared_contains::<super::BootstrapProgress>());
        assert!(!ctx.shared_contains::<rustok_core::ModuleRegistry>());
        assert!(super::bootstrap_readiness_failure(&ctx).is_none());
        assert!(!super::StopHandle::ensure(&ctx).is_stopping());
    }

    #[tokio::test]
    async fn mismatched_raw_router_snapshot_does_not_consume_bootstrap_generation() {
        use super::{BootstrapAttempt, BootstrapPhase, BootstrapProgress, BootstrapStatus};

        let ctx = super::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            super::RustokSettings::default(),
        );
        let original = serde_json::json!({"cors": {"allowed_origins": ["https://example.com"]}});
        ctx.bind_router_settings_snapshot(original.clone()).unwrap();
        BootstrapAttempt::begin(&ctx, BootstrapPhase::Context)
            .unwrap()
            .complete();

        let error = super::bootstrap_application_router(
            axum::Router::new(),
            ctx.clone(),
            crate::auth::test_auth_config("test-secret-must-be-at-least-32-bytes-long".into()),
            serde_json::json!({"cors": {"allowed_origins": []}}),
            ctx.settings().clone(),
        )
        .await
        .expect_err("conflicting raw settings must be rejected");
        assert!(
            error
                .to_string()
                .contains("settings snapshot does not match")
        );
        let progress = ctx.shared_get::<BootstrapProgress>().unwrap();
        assert_eq!(*progress.0.lock().unwrap(), BootstrapStatus::ContextReady);
        assert!(!ctx.shared_contains::<rustok_core::ModuleRegistry>());

        // The correct snapshot can still claim the same generation. Avoid
        // real runtime startup here; it requires deployment infrastructure.
        let initialization = super::ServerBootstrapInitializationLock::ensure(&ctx);
        let _guard = initialization.lock().await;
        let (attempt, snapshot) =
            BootstrapAttempt::begin_validated(&ctx, BootstrapPhase::Router, || {
                ctx.bind_router_settings_snapshot(original.clone())
            })
            .unwrap();
        assert_eq!(snapshot.as_ref(), &original);
        attempt.complete();
        assert!(super::bootstrap_readiness_failure(&ctx).is_none());
    }

    #[tokio::test]
    async fn waiting_context_initialization_exits_on_stop_without_acquiring_lock() {
        let ctx = super::ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            super::RustokSettings::default(),
        );
        let initialization = super::ServerBootstrapInitializationLock::ensure(&ctx);
        let _held = initialization.lock().await;
        let mut startup = Box::pin(super::initialize_server_context(&ctx, "", ""));
        assert!(futures_util::poll!(&mut startup).is_pending());

        super::StopHandle::ensure(&ctx).stop().await;
        let error = tokio::time::timeout(std::time::Duration::from_secs(1), startup)
            .await
            .expect("shutdown interrupts queued context initialization")
            .expect_err("stopped host must reject context initialization");
        assert!(
            error
                .to_string()
                .contains("shutdown started before runtime initialization")
        );
    }

    #[test]
    fn provisioning_is_limited_to_user_serving_host_modes() {
        for host_mode in [
            crate::common::settings::RuntimeHostMode::Full,
            crate::common::settings::RuntimeHostMode::Api,
            crate::common::settings::RuntimeHostMode::AdminSsr,
        ] {
            assert!(
                should_initialize_default_superadmin_for_mode(host_mode),
                "{host_mode:?}"
            );
        }
        for host_mode in [
            crate::common::settings::RuntimeHostMode::RegistryOnly,
            crate::common::settings::RuntimeHostMode::Worker,
            crate::common::settings::RuntimeHostMode::StorefrontSsr,
        ] {
            assert!(
                !should_initialize_default_superadmin_for_mode(host_mode),
                "{host_mode:?}"
            );
        }
    }

    #[test]
    fn production_secret_validation_is_disabled_outside_production() {
        check_production_environment(
            "dev-secret",
            "postgres://postgres:postgres@db/rustok",
            false,
        )
        .expect("non-production startup may use development values");
    }

    #[test]
    fn production_secret_validation_rejects_empty_mac_root_without_exposing_it() {
        let _env = EnvGuard::new(SUPERADMIN_ENV_KEYS);
        let error = check_production_environment("", "postgres://app:strong@db/rustok", true)
            .expect_err("production must reject an empty MAC root");
        let message = error.to_string();
        assert!(message.contains("MAC root must contain at least 64 non-whitespace bytes"));
    }

    #[test]
    fn production_secret_validation_rejects_whitespace_mac_root() {
        let _env = EnvGuard::new(SUPERADMIN_ENV_KEYS);
        let error = check_production_environment("   ", "postgres://app:strong@db/rustok", true)
            .expect_err("production must reject whitespace MAC root");
        let message = error.to_string();
        assert!(message.contains("MAC root must contain at least 64 non-whitespace bytes"));
    }

    #[test]
    fn production_mac_root_requires_64_non_whitespace_bytes() {
        let _env = EnvGuard::new(SUPERADMIN_ENV_KEYS);
        let short = "x".repeat(63);
        let error = check_production_environment(&short, "postgres://app:strong@db/rustok", true)
            .expect_err("63 non-whitespace bytes must fail the production MAC-root floor");
        assert!(error.to_string().contains("64 non-whitespace bytes"));

        let sufficient = "x".repeat(64);
        check_production_environment(&sufficient, "postgres://app:strong@db/rustok", true)
            .expect("64 non-whitespace bytes pass the length floor");
    }

    #[test]
    fn production_secret_validation_rejects_padded_placeholder_mac_root() {
        let _env = EnvGuard::new(SUPERADMIN_ENV_KEYS);
        let secret = format!("CHANGE_ME{}", "x".repeat(64));
        let error = check_production_environment(
            &secret,
            "postgres://app:strong@prod-db.internal/rustok_prod",
            true,
        )
        .expect_err("padding a placeholder must not make it a valid production MAC root");
        assert!(error.to_string().contains("known development value"));
    }

    #[test]
    fn production_mac_root_does_not_count_unicode_whitespace_bytes() {
        let _env = EnvGuard::new(SUPERADMIN_ENV_KEYS);
        let secret = format!("{}\u{00a0}", "x".repeat(63));
        let error = check_production_environment(
            &secret,
            "postgres://app:strong@prod-db.internal/rustok_prod",
            true,
        )
        .expect_err("Unicode whitespace must not satisfy the non-whitespace byte floor");
        assert!(error.to_string().contains("64 non-whitespace bytes"));
    }

    #[test]
    fn production_secret_validation_rejects_change_me_database_password() {
        let _env = EnvGuard::new(SUPERADMIN_ENV_KEYS);
        let secret = "aB3!zY7@qW8#eR2$".repeat(5);
        let error = check_production_environment(
            &secret,
            "postgres://rustok:CHANGE_ME@prod-db.internal:5432/rustok_prod",
            true,
        )
        .expect_err("sample database password must be rejected");
        assert!(error.to_string().contains("known sample credentials"));
    }

    #[test]
    fn production_secret_validation_rejects_change_me_superadmin_password() {
        let _env = EnvGuard::new(SUPERADMIN_ENV_KEYS);
        unsafe {
            std::env::set_var("SUPERADMIN_PASSWORD", "CHANGE_ME");
        }
        let secret = "aB3!zY7@qW8#eR2$".repeat(5);
        let error = check_production_environment(
            &secret,
            "postgres://app:strong@prod-db.internal:5432/rustok_prod",
            true,
        )
        .expect_err("placeholder superadmin password must be rejected");
        assert!(error.to_string().contains("weak or known sample"));
    }

    #[test]
    fn production_secret_validation_rejects_development_seed_password_variable() {
        let _env = EnvGuard::new(SUPERADMIN_ENV_KEYS);
        unsafe {
            std::env::set_var(
                "RUSTOK_DEV_SEED_PASSWORD",
                "a-strong-but-development-only-password",
            );
        }
        let secret = "aB3!zY7@qW8#eR2$".repeat(5);
        let error = check_production_environment(
            &secret,
            "postgres://app:strong@prod-db.internal:5432/rustok_prod",
            true,
        )
        .expect_err("development-only seed variable must not be accepted in production");
        assert!(error.to_string().contains("RUSTOK_DEV_SEED_PASSWORD"));
    }

    #[test]
    fn production_secret_validation_rejects_empty_and_whitespace_database_uri() {
        let _env = EnvGuard::new(SUPERADMIN_ENV_KEYS);
        let secret = "aB3!zY7@qW8#eR2$".repeat(5);
        let error_empty = check_production_environment(&secret, "", true)
            .expect_err("production must reject empty database URI");
        assert!(
            error_empty
                .to_string()
                .contains("database URI must not be empty")
        );

        let error_ws = check_production_environment(&secret, "   ", true)
            .expect_err("production must reject whitespace database URI");
        assert!(
            error_ws
                .to_string()
                .contains("database URI must not be empty")
        );
    }

    #[test]
    fn production_secret_validation_redacts_development_mac_root_fragment() {
        let _env = EnvGuard::new(SUPERADMIN_ENV_KEYS);
        let secret = "prefix-dev-secret-suffix";
        let error = check_production_environment(secret, "postgres://app:strong@db/rustok", true)
            .expect_err("known development MAC root material must be rejected");
        let message = error.to_string();
        assert!(message.contains("known development value"));
        assert!(!message.contains("dev-secret"));
    }

    #[test]
    fn production_secret_validation_redacts_database_sample_credentials() {
        let _env = EnvGuard::new(SUPERADMIN_ENV_KEYS);
        let uri = "postgres://postgres:postgres@db/rustok";
        let error = check_production_environment("aB3!zY7@qW8#eR2$".repeat(5).as_str(), uri, true)
            .expect_err("sample database credentials must be rejected");
        let message = error.to_string();
        assert!(message.contains("known sample credentials"));
        assert!(!message.contains("postgres:postgres"));
    }

    #[test]
    fn production_secret_validation_rejects_user_password_database_uri() {
        let _env = EnvGuard::new(SUPERADMIN_ENV_KEYS);
        let uri = "postgres://user:password@prod-host:5432/rustok";
        let error = check_production_environment("aB3!zY7@qW8#eR2$".repeat(5).as_str(), uri, true)
            .expect_err("user:password credentials must be rejected");
        assert!(error.to_string().contains("known sample credentials"));
    }

    #[cfg(unix)]
    #[test]
    fn production_secret_validation_rejects_non_unicode_superadmin_password() {
        use std::os::unix::ffi::OsStringExt;

        let _env = EnvGuard::new(SUPERADMIN_ENV_KEYS);
        unsafe {
            std::env::set_var(
                "SUPERADMIN_PASSWORD",
                std::ffi::OsString::from_vec(vec![0xff]),
            );
        }
        let error = check_production_environment(
            &"aB3!zY7@qW8#eR2$".repeat(5),
            "postgres://app:strong@db/rustok",
            true,
        )
        .expect_err("non-UTF-8 superadmin secrets must fail closed");
        assert!(
            error
                .to_string()
                .contains("SUPERADMIN_PASSWORD must be valid UTF-8 in production")
        );
    }

    #[test]
    fn production_secret_validation_rejects_weak_or_short_superadmin_password() {
        let _env = EnvGuard::new(SUPERADMIN_ENV_KEYS);
        let secret = "aB3!zY7@qW8#eR2$".repeat(5);
        unsafe {
            std::env::set_var("SUPERADMIN_PASSWORD", "short");
        }
        let error_short =
            check_production_environment(&secret, "postgres://app:strong@db/rustok", true)
                .expect_err("short superadmin password must fail");
        assert!(
            error_short
                .to_string()
                .contains("weak or known sample superadmin password")
        );

        let multibyte_short = "🔐".repeat(crate::auth::DEFAULT_MIN_PASSWORD_LENGTH_CHARS - 1);
        unsafe {
            std::env::set_var("SUPERADMIN_PASSWORD", &multibyte_short);
        }
        let error_multibyte =
            check_production_environment(&secret, "postgres://app:strong@db/rustok", true)
                .expect_err(
                    "passwords below the character limit must fail regardless of UTF-8 byte length",
                );
        assert!(
            error_multibyte
                .to_string()
                .contains("weak or known sample superadmin password")
        );

        unsafe {
            std::env::set_var("SUPERADMIN_PASSWORD", "admin12345");
        }
        let error_sample =
            check_production_environment(&secret, "postgres://app:strong@db/rustok", true)
                .expect_err("sample superadmin password must fail");
        assert!(
            error_sample
                .to_string()
                .contains("weak or known sample superadmin password")
        );
    }

    #[test]
    fn sample_superadmin_matcher_identifies_sample_values_without_log_disclosure() {
        assert_eq!(
            known_sample_superadmin_password("change-me-in-production"),
            Some("change-me-in-production")
        );
    }

    #[test]
    fn helper_matchers_still_identify_known_samples_without_disclosing_them() {
        assert_eq!(
            known_dev_mac_root_fragment("dev-secret-value"),
            Some("dev-secret")
        );
        assert_eq!(
            known_dev_mac_root_fragment("MY-DEV_SECRET-TOKEN"),
            Some("dev_secret")
        );
        assert_eq!(
            known_dev_mac_root_fragment("something-CHANGEME-token"),
            Some("changeme")
        );
        assert_eq!(
            known_dev_mac_root_fragment("prefix-CHANGE_ME-suffix"),
            Some("change_me")
        );
        assert_eq!(
            known_dev_mac_root_fragment("prefix-change-me-suffix"),
            Some("change-me")
        );
        assert_eq!(
            sample_database_credentials_pattern("postgres://postgres:postgres@db/rustok"),
            Some("://postgres:postgres@")
        );
        assert_eq!(
            sample_database_credentials_pattern("postgres://admin:admin@db/rustok"),
            Some("://admin:admin@")
        );
        assert_eq!(
            sample_database_credentials_pattern("sqlite://local.db"),
            Some("sqlite:")
        );
        assert_eq!(
            sample_database_credentials_pattern(
                "postgres://rustok:CHANGE_ME@db.example.com:5432/rustok_prod"
            ),
            Some("change_me")
        );
        assert_eq!(
            sample_database_credentials_pattern(
                "postgres://app:strong@db.example.com:5432/rustok_prod"
            ),
            Some(".example.com")
        );
        assert_eq!(
            sample_database_credentials_pattern("postgres://app:strong@db.test:5432/rustok_prod"),
            Some(".test")
        );
        assert_eq!(
            sample_database_credentials_pattern(
                "postgres://app:strong@db.testnet.internal:5432/rustok_prod"
            ),
            None,
            "a host label that merely starts with a reserved suffix must not be rejected"
        );
        assert_eq!(
            sample_database_credentials_pattern(
                "postgres://app:strong@db.testing:5432/rustok_prod"
            ),
            None,
            "the testing label is not the reserved .test TLD"
        );
        assert_eq!(
            known_sample_superadmin_password("dev-password-123"),
            Some("dev-password-123")
        );
        assert_eq!(
            known_sample_superadmin_password("ADMIN12345"),
            Some("admin12345")
        );
        assert_eq!(
            known_sample_superadmin_password("CHANGE_ME"),
            Some("change_me")
        );
        assert_eq!(
            known_sample_superadmin_password("prefix-replace-me-suffix"),
            Some("replace-me")
        );
    }
}
