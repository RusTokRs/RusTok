use async_trait::async_trait;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchRateLimitExceeded {
    pub limit: usize,
    pub retry_after: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchRateLimitError {
    Exceeded(SearchRateLimitExceeded),
    BackendUnavailable(String),
}

#[async_trait]
pub trait SearchRateLimiter: Send + Sync {
    fn namespace(&self) -> &str;

    async fn check_rate_limit(&self, key: &str) -> Result<(), SearchRateLimitError>;
}

#[derive(Clone)]
pub struct SearchRateLimiterHandle(pub Arc<dyn SearchRateLimiter>);

/// Internal header rewritten by the HTTP host's request-trust middleware.
pub const TRUSTED_CLIENT_IP_HEADER: &str = "x-rustok-trusted-client-ip";
pub const STOREFRONT_SEARCH_SURFACE: &str = "storefront_search";

/// The caller supplies only the host-rewritten IP, never a forwarding header.
pub fn storefront_rate_limit_key(
    tenant_id: uuid::Uuid,
    user_id: Option<uuid::Uuid>,
    trusted_ip: Option<&str>,
    surface: &str,
) -> String {
    let client_key = trusted_ip
        .map(str::trim)
        .filter(|value| value.parse::<std::net::IpAddr>().is_ok())
        .map(|value| format!("ip:{value}"))
        .or_else(|| user_id.map(|id| format!("user:{id}")))
        .unwrap_or_else(|| "anonymous".to_string());
    format!("tenant:{tenant_id}:{surface}:{client_key}")
}
