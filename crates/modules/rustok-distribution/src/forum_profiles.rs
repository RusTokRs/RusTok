//! Composition of Forum's native transaction seam and the Profiles owner.
//! The portable lookup is unchanged, and revalidation forwards the exact
//! Forum transaction to the Profiles implementation before relation commit.

use async_trait::async_trait;
use rustok_forum::{ForumMentionTransactionReader, SharedForumMentionReader};
use rustok_profiles::{
    ProfileMentionTransactionReader,
    api::{ProfileMentionReadError, ProfileMentionReader, ProfileMentionTarget},
    in_process_profile_mention_reader,
};
use sea_orm::{DatabaseConnection, DatabaseTransaction};
use std::{collections::HashMap, sync::Arc};
use uuid::Uuid;

struct ForumProfilesMentionAdapter(Arc<dyn ProfileMentionTransactionReader>);

#[async_trait]
impl ProfileMentionReader for ForumProfilesMentionAdapter {
    async fn find_mention_targets(
        &self,
        scope: rustok_api::StorageScope,
        handles: &[String],
        requested_locale: Option<&str>,
        tenant_default_locale: Option<&str>,
    ) -> Result<HashMap<String, ProfileMentionTarget>, ProfileMentionReadError> {
        self.0
            .find_mention_targets(scope, handles, requested_locale, tenant_default_locale)
            .await
    }
}

#[async_trait]
impl ForumMentionTransactionReader for ForumProfilesMentionAdapter {
    async fn find_mention_targets_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        handles: &[String],
    ) -> Result<HashMap<String, ProfileMentionTarget>, ProfileMentionReadError> {
        self.0
            .find_mention_targets_in_tx(
                txn,
                rustok_api::StorageScope::try_from(tenant_id)
                    .map_err(|_| ProfileMentionReadError::LookupFailed)?,
                handles,
            )
            .await
    }
}

pub fn in_process_forum_profiles_mention_reader(
    db: DatabaseConnection,
) -> SharedForumMentionReader {
    Arc::new(ForumProfilesMentionAdapter(
        in_process_profile_mention_reader(db),
    ))
}
