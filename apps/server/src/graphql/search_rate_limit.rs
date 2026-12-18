use std::sync::Arc;

use async_trait::async_trait;
use rustok_search::storefront_rate_limit::{
    SearchRateLimitError, SearchRateLimitExceeded, SearchRateLimiter,
    SearchRateLimiterHandle,
};

use crate::middleware::rate_limit::{RateLimitCheckError, RateLimiter, SharedSearchRateLimiter};
use crate::services::server_runtime_context::ServerRuntimeContext;

struct ServerSearchRateLimiter {
    limiter: Arc<RateLimiter>,
}

#[async_trait]
impl SearchRateLimiter for ServerSearchRateLimiter {
    fn namespace(&self) -> &str {
        self.limiter.namespace()
    }

    async fn check_rate_limit(&self, key: &str) -> Result<(), SearchRateLimitError> {
        self.limiter
            .check_rate_limit(key)
            .await
            .map(|_| ())
            .map_err(|error| match error {
                RateLimitCheckError::Exceeded(exceeded) => {
                    SearchRateLimitError::Exceeded(SearchRateLimitExceeded {
                        limit: exceeded.limit,
                        retry_after: exceeded.retry_after,
                    })
                }
                RateLimitCheckError::BackendUnavailable(reason) => {
                    SearchRateLimitError::BackendUnavailable(reason)
                }
            })
    }
}

pub fn search_rate_limiter_from_context(
    ctx: &ServerRuntimeContext,
) -> Option<SearchRateLimiterHandle> {
    ctx.shared_get::<SharedSearchRateLimiter>().map(|shared| {
        SearchRateLimiterHandle(Arc::new(ServerSearchRateLimiter {
            limiter: shared.0,
        }))
    })
}
