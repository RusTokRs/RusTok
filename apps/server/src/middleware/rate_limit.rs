use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::task::JoinHandle;

use axum::{
    extract::{Request, State},
    http::{HeaderMap, HeaderValue},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::common::{extract_effective_client_ip, peer_ip_from_extensions};

#[path = "rate_limit_base.rs"]
mod base;

pub use base::*;

/// The runtime slots shared by bootstrap, readiness, guardrails and metrics.
#[derive(Clone, Copy)]
pub(crate) enum RateLimitNamespace {
    Api,
    Auth,
    Oauth,
    Search,
}

impl RateLimitNamespace {
    pub(crate) const ALL: [Self; 4] = [Self::Api, Self::Auth, Self::Oauth, Self::Search];

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::Auth => "auth",
            Self::Oauth => "oauth",
            Self::Search => "search",
        }
    }

    pub(crate) fn resolve(
        self,
        ctx: &crate::services::server_runtime_context::ServerRuntimeContext,
    ) -> Option<Arc<RateLimiter>> {
        match self {
            Self::Api => ctx
                .shared_get::<SharedApiRateLimiter>()
                .map(|shared| shared.0),
            Self::Auth => ctx
                .shared_get::<SharedAuthRateLimiter>()
                .map(|shared| shared.0),
            Self::Oauth => ctx
                .shared_get::<SharedOAuthRateLimiter>()
                .map(|shared| shared.0),
            Self::Search => ctx
                .shared_get::<SharedSearchRateLimiter>()
                .map(|shared| shared.0),
        }
    }

    pub(crate) fn publish(
        self,
        ctx: &crate::services::server_runtime_context::ServerRuntimeContext,
        limiter: Arc<RateLimiter>,
    ) {
        match self {
            Self::Api => ctx.shared_insert(SharedApiRateLimiter(limiter)),
            Self::Auth => ctx.shared_insert(SharedAuthRateLimiter(limiter)),
            Self::Oauth => ctx.shared_insert(SharedOAuthRateLimiter(limiter)),
            Self::Search => ctx.shared_insert(SharedSearchRateLimiter(limiter)),
        }
    }
}

/// Runtime-owned handles for rate-limit maintenance loops. Keep the closed
/// registry installed for the runtime lifetime: late initializers must not
/// create a replacement registry after the shutdown snapshot.
#[derive(Clone, Default)]
pub(crate) struct RateLimitCleanupTaskRegistry(Arc<Mutex<RateLimitCleanupTaskState>>);

#[derive(Default)]
struct RateLimitCleanupTaskState {
    closed: bool,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for RateLimitCleanupTaskState {
    fn drop(&mut self) {
        // A runtime dropped without the explicit drain still owns these
        // tasks. Dropping their JoinHandles alone would leave them running.
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl RateLimitCleanupTaskRegistry {
    /// Serialize limiter resolution, publication and cleanup registration
    /// against shutdown. The initializer must be synchronous and must not
    /// reacquire this registry's mutex.
    pub(crate) fn with_open<T>(
        &self,
        initialize: impl FnOnce(&mut Vec<JoinHandle<()>>) -> crate::error::Result<T>,
    ) -> crate::error::Result<T> {
        let mut state = self.0.lock().map_err(|_| {
            crate::error::Error::Message("rate-limit cleanup task registry is poisoned".to_string())
        })?;
        if state.closed {
            return Err(crate::error::Error::Message(
                "rate-limit runtime is closed for shutdown".to_string(),
            ));
        }
        initialize(&mut state.tasks)
    }

    pub(crate) fn close_and_take_tasks(&self) -> Vec<JoinHandle<()>> {
        let mut state = self.0.lock().unwrap_or_else(|error| {
            tracing::error!("rate-limit cleanup task registry is poisoned during shutdown");
            error.into_inner()
        });
        state.closed = true;
        std::mem::take(&mut state.tasks)
    }
}

/// Host-internal header populated only after applying the configured proxy trust policy.
/// Incoming values are always removed before a trusted value is inserted.
pub const TRUSTED_CLIENT_IP_HEADER: &str = "x-rustok-trusted-client-ip";

/// Public readiness performs multiple runtime checks and is public in every host profile.
/// Keep it on the distributed API limiter to bound probe-driven resource consumption.
pub const PUBLIC_READINESS_RATE_LIMIT_PREFIXES: &[&str] = &["/health/ready"];

/// Path-aware rate limiting plus propagation of the already-resolved client IP.
///
/// GraphQL module policies must consume this internal value rather than parsing
/// client-controlled forwarded headers independently.
pub async fn rate_limit_for_paths(
    State(state): State<PathRateLimitMiddlewareState>,
    headers: HeaderMap,
    mut request: Request,
    next: Next,
) -> Result<Response, impl IntoResponse> {
    tracing::debug!(
        path_group = crate::middleware::http_stack::trace_path_family(request.uri().path()),
        "rate_limit_for_paths entry"
    );
    request.headers_mut().remove(TRUSTED_CLIENT_IP_HEADER);

    if let Some(client_ip) = extract_effective_client_ip(
        &headers,
        peer_ip_from_extensions(request.extensions()),
        &state.request_trust,
    ) && let Ok(value) = HeaderValue::from_str(&client_ip.to_string())
    {
        request
            .headers_mut()
            .insert(TRUSTED_CLIENT_IP_HEADER, value);
    }

    base::rate_limit_for_paths(State(state), headers, request, next).await
}

fn cleanup_task_has_external_owners(limiter: &Arc<RateLimiter>) -> bool {
    Arc::strong_count(limiter) > 1
}

/// Reclaim expired fixed-window counters while the limiter is owned by the runtime.
///
/// The spawned maintenance task holds one `Arc` itself. Once every context,
/// middleware state and request clone has been dropped, that task-owned reference
/// is the only remaining strong reference and the worker exits instead of keeping
/// the complete limiter/cache alive forever.
pub async fn cleanup_task(limiter: Arc<RateLimiter>) {
    let mut interval = tokio::time::interval(Duration::from_secs(300));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        interval.tick().await;
        if !cleanup_task_has_external_owners(&limiter) {
            tracing::debug!(
                namespace = limiter.namespace(),
                "Rate limit cleanup worker released its final runtime-owned limiter"
            );
            return;
        }
        limiter.cleanup_expired().await;
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    #[tokio::test]
    async fn dropping_last_registry_owner_aborts_registered_cleanup() {
        let registry = RateLimitCleanupTaskRegistry::default();
        let last_owner = registry.clone();
        let (held_tx, held_rx) = tokio::sync::oneshot::channel::<()>();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        registry
            .with_open(|tasks| {
                tasks.push(tokio::spawn(async move {
                    let _held = held_tx;
                    started_tx.send(()).expect("observe worker startup");
                    std::future::pending::<()>().await;
                }));
                Ok(())
            })
            .expect("register cleanup task");
        started_rx.await.expect("worker started");

        drop(registry);
        let mut held_rx = held_rx;
        assert!(matches!(
            held_rx.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));

        drop(last_owner);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), held_rx)
                .await
                .expect("worker dropped promptly")
                .is_err()
        );
    }

    #[tokio::test]
    async fn explicitly_taken_cleanup_remains_owned_by_the_drain() {
        let registry = RateLimitCleanupTaskRegistry::default();
        let (finish_tx, finish_rx) = tokio::sync::oneshot::channel();
        registry
            .with_open(|tasks| {
                tasks.push(tokio::spawn(async move {
                    finish_rx.await.expect("drain controls worker completion");
                }));
                Ok(())
            })
            .expect("register cleanup task");
        let tasks = registry.close_and_take_tasks();
        assert_eq!(tasks.len(), 1);
        drop(registry);

        finish_tx.send(()).expect("drain still owns worker");
        for task in tasks {
            task.await.expect("worker was not aborted by registry drop");
        }
    }

    #[test]
    fn cleanup_worker_detects_when_only_its_own_arc_remains() {
        let limiter = Arc::new(RateLimiter::new(RateLimitConfig::default()));
        let worker_limiter = Arc::clone(&limiter);
        assert!(cleanup_task_has_external_owners(&worker_limiter));

        drop(limiter);

        assert!(!cleanup_task_has_external_owners(&worker_limiter));
    }
}
