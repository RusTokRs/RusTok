use crate::{
    i18n,
    model::{CacheHealthPayload, DeploymentBackend, DeploymentSource},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheDiagnosticsViewModel {
    pub backend_name: String,
    pub is_redis_configured: bool,
    pub is_redis_healthy: bool,
    pub error_message: Option<String>,
}

impl CacheDiagnosticsViewModel {
    pub fn from_payload(payload: &CacheHealthPayload) -> Self {
        Self {
            backend_name: payload.backend.clone(),
            is_redis_configured: payload.redis_configured,
            is_redis_healthy: payload.redis_healthy,
            error_message: payload.redis_error.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CacheAdminLabels {
    pub title: String,
    pub subtitle: String,
    pub health_title: String,
    pub health_backend: String,
    pub health_configured: String,
    pub health_healthy: String,
    pub health_error: String,
    pub yes: String,
    pub no: String,
    pub loading: String,
    pub health_unavailable: String,
    pub deployment_unavailable: String,
    pub deployment_title: String,
    pub deployment_backend: String,
    pub deployment_source: String,
    pub restart_required: String,
    memory: String,
    redis: String,
    configuration: String,
    environment: String,
    default_source: String,
}

impl CacheAdminLabels {
    pub fn resolve(locale: Option<&str>) -> Self {
        let t = |key, fallback| i18n::t(locale, key, fallback);
        Self {
            title: t("cache-title", "Cache"),
            subtitle: t("cache-subtitle", "Cache deployment and Redis diagnostics"),
            health_title: t("cache-health-title", "Diagnostics"),
            health_backend: t("cache-health-backend", "Backend"),
            health_configured: t("cache-health-configured", "Redis Configured"),
            health_healthy: t("cache-health-healthy", "Redis Available"),
            health_error: t("cache-health-error", "Error"),
            yes: t("cache-yes", "Yes"),
            no: t("cache-no", "No"),
            loading: t("cache-loading", "Loading cache status…"),
            health_unavailable: t(
                "cache-health-unavailable",
                "Cache diagnostics are unavailable.",
            ),
            deployment_unavailable: t(
                "cache-deployment-unavailable",
                "Cache deployment status is unavailable.",
            ),
            deployment_title: t("cache-deployment-title", "Active deployment"),
            deployment_backend: t("cache-deployment-backend", "Selected backend"),
            deployment_source: t("cache-deployment-source", "Deployment source"),
            restart_required: t("cache-deployment-restart", "Changes require a restart"),
            memory: t("cache-deployment-memory", "In-memory"),
            redis: t("cache-deployment-redis", "Redis"),
            configuration: t("cache-deployment-configuration", "Deployment configuration"),
            environment: t("cache-deployment-environment", "Environment variable"),
            default_source: t("cache-deployment-default", "Built-in default"),
        }
    }

    pub fn backend_label(&self, backend: DeploymentBackend) -> &str {
        match backend {
            DeploymentBackend::Memory => &self.memory,
            DeploymentBackend::Redis => &self.redis,
        }
    }

    pub fn source_label(&self, source: DeploymentSource) -> &str {
        match source {
            DeploymentSource::Configuration => &self.configuration,
            DeploymentSource::Environment => &self.environment,
            DeploymentSource::Default => &self.default_source,
        }
    }
}
