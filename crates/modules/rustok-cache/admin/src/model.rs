use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CacheHealthPayload {
    #[serde(rename = "redisConfigured")]
    pub redis_configured: bool,
    #[serde(rename = "redisHealthy")]
    pub redis_healthy: bool,
    #[serde(rename = "redisError")]
    pub redis_error: Option<String>,
    pub backend: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct GraphqlCacheHealthResponse {
    #[serde(rename = "cacheHealth")]
    pub cache_health: CacheHealthPayload,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentBackend {
    Memory,
    Redis,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentSource {
    Configuration,
    Environment,
    Default,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeploymentStatus {
    pub backend: DeploymentBackend,
    pub source: DeploymentSource,
    pub restart_required: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphqlCacheDeploymentResponse {
    pub cache_deployment_status: DeploymentStatus,
}
