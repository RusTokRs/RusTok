use std::collections::HashMap;

use async_trait::async_trait;
use rustok_profiles_ports::{ProfileMentionReadError, ProfileMentionReader, ProfileMentionTarget};
use uuid::Uuid;

use crate::{
    ProfileError, ProfileRecord, ProfileResult, ProfileService, ProfileStatus, ProfileSummary,
    ProfileVisibility,
};

#[async_trait]
pub trait ProfilesReader: Send + Sync {
    async fn find_profile_summary(
        &self,
        tenant_id: Uuid,
        user_id: Uuid,
        requested_locale: Option<&str>,
        tenant_default_locale: Option<&str>,
    ) -> ProfileResult<Option<ProfileSummary>>;

    async fn find_profile_summaries(
        &self,
        tenant_id: Uuid,
        user_ids: &[Uuid],
        requested_locale: Option<&str>,
        tenant_default_locale: Option<&str>,
    ) -> ProfileResult<HashMap<Uuid, ProfileSummary>>;

    /// Resolve a bounded set of handles in one owner read.
    ///
    /// Missing handles are omitted; callers that require every handle must enforce
    /// completeness themselves. Tenant scope and localized presentation remain owned by Profiles.
    async fn find_profile_records_by_handles(
        &self,
        tenant_id: Uuid,
        handles: &[String],
        requested_locale: Option<&str>,
        tenant_default_locale: Option<&str>,
    ) -> ProfileResult<HashMap<String, ProfileRecord>>;

    async fn get_profile_by_handle(
        &self,
        tenant_id: Uuid,
        handle: &str,
        requested_locale: Option<&str>,
        tenant_default_locale: Option<&str>,
    ) -> ProfileResult<ProfileRecord>;
}

#[async_trait]
impl ProfilesReader for ProfileService {
    async fn find_profile_summary(
        &self,
        tenant_id: Uuid,
        user_id: Uuid,
        requested_locale: Option<&str>,
        tenant_default_locale: Option<&str>,
    ) -> ProfileResult<Option<ProfileSummary>> {
        match ProfileService::get_profile_summary(
            self,
            tenant_id,
            user_id,
            requested_locale,
            tenant_default_locale,
        )
        .await
        {
            Ok(summary) => Ok(Some(summary)),
            Err(crate::ProfileError::ProfileNotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn find_profile_summaries(
        &self,
        tenant_id: Uuid,
        user_ids: &[Uuid],
        requested_locale: Option<&str>,
        tenant_default_locale: Option<&str>,
    ) -> ProfileResult<HashMap<Uuid, ProfileSummary>> {
        self.find_profile_summaries_map(
            tenant_id,
            user_ids,
            requested_locale,
            tenant_default_locale,
        )
        .await
    }

    async fn find_profile_records_by_handles(
        &self,
        tenant_id: Uuid,
        handles: &[String],
        requested_locale: Option<&str>,
        tenant_default_locale: Option<&str>,
    ) -> ProfileResult<HashMap<String, ProfileRecord>> {
        ProfileService::find_profile_records_by_handles(
            self,
            tenant_id,
            handles,
            requested_locale,
            tenant_default_locale,
        )
        .await
    }

    async fn get_profile_by_handle(
        &self,
        tenant_id: Uuid,
        handle: &str,
        requested_locale: Option<&str>,
        tenant_default_locale: Option<&str>,
    ) -> ProfileResult<ProfileRecord> {
        ProfileService::get_profile_by_handle(
            self,
            tenant_id,
            handle,
            requested_locale,
            tenant_default_locale,
        )
        .await
    }
}

#[async_trait]
impl ProfileMentionReader for ProfileService {
    async fn find_mention_targets(
        &self,
        tenant_id: Uuid,
        handles: &[String],
        requested_locale: Option<&str>,
        tenant_default_locale: Option<&str>,
    ) -> Result<HashMap<String, ProfileMentionTarget>, ProfileMentionReadError> {
        let records = self
            .find_profile_records_by_handles(
                tenant_id,
                handles,
                requested_locale,
                tenant_default_locale,
            )
            .await
            .map_err(|error| match error {
                ProfileError::ProfileByHandleNotFound(_) | ProfileError::ProfileNotFound(_) => {
                    ProfileMentionReadError::TargetUnavailable
                }
                ProfileError::Database(_) => ProfileMentionReadError::StorageUnavailable,
                _ => ProfileMentionReadError::LookupFailed,
            })?;
        Ok(records
            .into_iter()
            .filter_map(|(handle, record)| {
                let target = mention_target(tenant_id, &handle, record)?;
                Some((handle, target))
            })
            .collect())
    }
}

fn mention_target(
    tenant_id: Uuid,
    requested_handle: &str,
    record: ProfileRecord,
) -> Option<ProfileMentionTarget> {
    if record.tenant_id != tenant_id
        || record.user_id.is_nil()
        || record.handle != requested_handle
        || record.status != ProfileStatus::Active
        || !matches!(
            record.visibility,
            ProfileVisibility::Public | ProfileVisibility::Authenticated
        )
    {
        return None;
    }
    Some(ProfileMentionTarget {
        tenant_id: record.tenant_id,
        user_id: record.user_id,
        handle: record.handle,
    })
}
