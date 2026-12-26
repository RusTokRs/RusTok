use leptos::server_fn::ServerFnError;
use rustok_ui_transport::UiTransportPath;
use serde::Serialize;

use crate::model::*;

fn selected_transport_path() -> UiTransportPath {
    if cfg!(all(target_arch = "wasm32", not(feature = "hydrate"))) {
        UiTransportPath::Graphql
    } else {
        UiTransportPath::NativeServer
    }
}

const CACHE_HEALTH_QUERY: &str = r#"
query CacheHealth {
  cacheHealth {
    redisConfigured
    redisHealthy
    redisError
    backend
  }
}
"#;

const CACHE_DEPLOYMENT_STATUS_QUERY: &str = r#"
query CacheDeploymentStatus {
  cacheDeploymentStatus {
    backend
    source
    restartRequired
  }
}
"#;

#[derive(Clone, Debug, Serialize)]
struct EmptyVariables {}

pub async fn fetch_cache_health(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<GraphqlCacheHealthResponse, String> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => native_server_adapter::cache_health_native()
            .await
            .map_err(|e| e.to_string()),
        UiTransportPath::Graphql => rustok_graphql::execute(
            &rustok_graphql::graphql_url(),
            rustok_graphql::GraphqlRequest::new(CACHE_HEALTH_QUERY, Some(EmptyVariables {})),
            token,
            tenant_slug,
            None,
        )
        .await
        .map_err(|e| e.to_string()),
    }
}

pub async fn fetch_cache_deployment_status(
    token: Option<String>,
    tenant_slug: Option<String>,
) -> Result<DeploymentStatus, String> {
    match selected_transport_path() {
        UiTransportPath::NativeServer => native_server_adapter::cache_deployment_status_native()
            .await
            .map_err(|error| error.to_string()),
        UiTransportPath::Graphql => {
            let response: GraphqlCacheDeploymentResponse = rustok_graphql::execute(
                &rustok_graphql::graphql_url(),
                rustok_graphql::GraphqlRequest::new(
                    CACHE_DEPLOYMENT_STATUS_QUERY,
                    Some(EmptyVariables {}),
                ),
                token,
                tenant_slug,
                None,
            )
            .await
            .map_err(|error| error.to_string())?;
            Ok(response.cache_deployment_status)
        }
    }
}

mod native_server_adapter {
    use super::*;
    use leptos::server;

    /// Preserve the independent host-or-tenant authority rule for cache health.
    ///
    /// The rule is owned by the host contract ([`rustok_api::authorizes_host_or_permission`]):
    /// a tenant administrator whose snapshot carries the required settings permission, or a host
    /// operator whose request carries host-global authority. The GraphQL health
    /// resolver evaluates the same rule.
    #[cfg(feature = "ssr")]
    fn ensure_cache_admin_authority(
        auth: &rustok_api::AuthContext,
        required: &rustok_api::Permission,
        host_authority: rustok_api::HostAuthority,
    ) -> Result<(), ServerFnError> {
        if rustok_api::authorizes_host_or_permission(Some(auth), required, host_authority) {
            return Ok(());
        }
        Err(ServerFnError::new(format!(
            "Permission denied: {required} or host-global authority required"
        )))
    }

    #[cfg(feature = "ssr")]
    async fn native_scope()
    -> Result<(rustok_api::HostRuntimeContext, rustok_api::AuthContext), ServerFnError> {
        let auth = leptos_axum::extract::<rustok_api::AuthContext>()
            .await
            .map_err(|error| ServerFnError::new(format!("cache admin authentication: {error}")))?;
        let tenant = leptos_axum::extract::<rustok_api::TenantContext>()
            .await
            .map_err(|error| ServerFnError::new(format!("cache admin tenant scope: {error}")))?;
        // The native server function runs within the authenticated tenant scope.
        if !tenant.matches_actor(&auth) {
            tracing::warn!(
                auth_tenant_id = %auth.tenant_id,
                resolved_tenant_id = %tenant.id,
                code = "cache.tenant_scope_mismatch",
                "cache admin authority cannot cross the resolved tenant boundary"
            );
            return Err(ServerFnError::new("Cache admin access is denied"));
        }
        let host = leptos::prelude::use_context::<rustok_api::HostRuntimeContext>()
            .ok_or_else(|| ServerFnError::new("cache admin runtime context is not available"))?;
        Ok((host, auth))
    }

    #[server(CacheHealthNative, "/api")]
    pub async fn cache_health_native() -> Result<GraphqlCacheHealthResponse, ServerFnError> {
        #[cfg(feature = "ssr")]
        {
            let (host, auth) = native_scope().await?;
            ensure_cache_admin_authority(
                &auth,
                &rustok_api::Permission::SETTINGS_READ,
                rustok_api::HostAuthority::Read,
            )?;
            let cache = host
                .shared_get::<rustok_cache::CacheService>()
                .ok_or_else(|| {
                    ServerFnError::new("cache runtime is not published in the host context")
                })?;

            let report = cache.health().await;
            let backend = report.backend_name().to_string();

            Ok(GraphqlCacheHealthResponse {
                cache_health: CacheHealthPayload {
                    redis_configured: report.redis_configured,
                    redis_healthy: report.redis_healthy,
                    redis_error: report.redis_error,
                    backend,
                },
            })
        }
        #[cfg(not(feature = "ssr"))]
        {
            Err(ServerFnError::ServerError("SSR feature not enabled".into()))
        }
    }

    #[server(CacheDeploymentStatusNative, "/api")]
    pub async fn cache_deployment_status_native() -> Result<DeploymentStatus, ServerFnError> {
        #[cfg(feature = "ssr")]
        {
            let (host, auth) = native_scope().await?;
            if !rustok_api::has_effective_permission(
                &auth.permissions,
                &rustok_api::Permission::SETTINGS_READ,
            ) {
                return Err(ServerFnError::new(
                    "Cache deployment status requires settings:read",
                ));
            }

            let cache = host
                .shared_get::<rustok_cache::CacheService>()
                .ok_or_else(|| ServerFnError::new("Cache deployment status is unavailable"))?;
            let status = cache.deployment_status();
            Ok(DeploymentStatus {
                backend: match status.backend {
                    rustok_cache::CacheDeploymentBackend::Memory => DeploymentBackend::Memory,
                    rustok_cache::CacheDeploymentBackend::Redis => DeploymentBackend::Redis,
                },
                source: match status.source {
                    rustok_cache::CacheDeploymentSource::Configuration => {
                        DeploymentSource::Configuration
                    }
                    rustok_cache::CacheDeploymentSource::Environment => {
                        DeploymentSource::Environment
                    }
                    rustok_cache::CacheDeploymentSource::Default => DeploymentSource::Default,
                },
                restart_required: status.restart_required,
            })
        }
        #[cfg(not(feature = "ssr"))]
        {
            Err(ServerFnError::ServerError("SSR feature not enabled".into()))
        }
    }
}
