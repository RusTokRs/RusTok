use rustok_api::StorageScope;
use std::collections::HashMap;

use async_trait::async_trait;
use uuid::Uuid;

use crate::{ProfileSummary, ProfileSummaryAudience, ProfileSummaryReadResult};

#[async_trait]
pub trait ProfileSummaryReader: Send + Sync {
    async fn find_profile_summaries(
        &self,
        scope: StorageScope,
        user_ids: &[Uuid],
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
        audience: ProfileSummaryAudience,
    ) -> ProfileSummaryReadResult<HashMap<Uuid, ProfileSummary>>;
}
