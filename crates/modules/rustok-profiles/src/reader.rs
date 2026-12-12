use std::collections::{BTreeSet, HashMap};

use async_trait::async_trait;
use rustok_profiles_ports::{
    ProfileMentionReadError, ProfileMentionReader, ProfileMentionTarget,
    ProfileMentionTransactionReader, normalize_profile_handle,
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, DbBackend, EntityTrait, QueryFilter,
    QueryOrder, QuerySelect, Select,
};
use uuid::Uuid;

use crate::{
    ProfileError, ProfileRecord, ProfileResult, ProfileService, ProfileStatus, ProfileSummary,
    ProfileVisibility, entities,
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
                let identity = ProfileMentionTarget {
                    tenant_id: record.tenant_id,
                    user_id: record.user_id,
                    handle: record.handle,
                };
                let target = admit_mention_target(
                    tenant_id,
                    &handle,
                    record.status,
                    record.visibility,
                    identity,
                )?;
                Some((handle, target))
            })
            .collect())
    }
}

#[async_trait]
impl ProfileMentionTransactionReader for ProfileService {
    async fn find_mention_targets_in_tx(
        &self,
        txn: &DatabaseTransaction,
        tenant_id: Uuid,
        handles: &[String],
    ) -> Result<HashMap<String, ProfileMentionTarget>, ProfileMentionReadError> {
        if tenant_id.is_nil() || handles.len() > crate::MAX_PROFILE_HANDLE_BATCH {
            return Err(ProfileMentionReadError::LookupFailed);
        }
        let handles: BTreeSet<_> = handles
            .iter()
            .map(|handle| normalize_profile_handle(handle))
            .collect::<Result<_, _>>()
            .map_err(|_| ProfileMentionReadError::LookupFailed)?;
        if handles.is_empty() {
            return Ok(HashMap::new());
        }

        // No translations or tags: the check fences only identity, status,
        // and mention visibility on the caller's connection.
        let query = mention_identity_query(
            txn.get_database_backend(),
            tenant_id,
            handles.iter().cloned(),
        )?;
        let rows = query
            .all(txn)
            .await
            .map_err(|_| ProfileMentionReadError::StorageUnavailable)?;
        Ok(rows
            .into_iter()
            .filter_map(|row| {
                let handle = handles.get(&row.handle)?;
                let identity = ProfileMentionTarget {
                    tenant_id: row.tenant_id,
                    user_id: row.user_id,
                    handle: row.handle,
                };
                let target =
                    admit_mention_target(tenant_id, handle, row.status, row.visibility, identity)?;
                Some((handle.clone(), target))
            })
            .collect())
    }
}

fn mention_identity_query(
    backend: DbBackend,
    tenant_id: Uuid,
    handles: impl IntoIterator<Item = String>,
) -> Result<Select<entities::profile::Entity>, ProfileMentionReadError> {
    let query = entities::profile::Entity::find()
        .filter(entities::profile::Column::TenantId.eq(tenant_id))
        .filter(entities::profile::Column::Handle.is_in(handles))
        // Lock all matching rows in the same order, regardless of input order.
        .order_by_asc(entities::profile::Column::UserId);
    match backend {
        DbBackend::Postgres => Ok(query.lock_shared()),
        DbBackend::Sqlite => Ok(query),
        _ => Err(ProfileMentionReadError::LookupFailed),
    }
}

fn admit_mention_target(
    tenant_id: Uuid,
    requested_handle: &str,
    status: ProfileStatus,
    visibility: ProfileVisibility,
    target: ProfileMentionTarget,
) -> Option<ProfileMentionTarget> {
    let admitted = target.tenant_id == tenant_id
        && !target.user_id.is_nil()
        && target.handle == requested_handle
        && status == ProfileStatus::Active
        && matches!(
            visibility,
            ProfileVisibility::Public | ProfileVisibility::Authenticated
        );
    admitted.then_some(target)
}

#[cfg(test)]
mod mention_transaction_tests {
    use super::*;
    use sea_orm::QueryTrait;

    #[test]
    fn postgres_mention_read_takes_ordered_share_locks_on_exact_owner_rows() {
        let sql = mention_identity_query(
            DbBackend::Postgres,
            Uuid::new_v4(),
            ["bobby".to_owned(), "alice".to_owned()],
        )
        .expect("PostgreSQL mention query")
        .build(DbBackend::Postgres)
        .sql;
        assert!(sql.contains(r#""profiles"."tenant_id" = "#), "{sql}");
        assert!(sql.contains(r#""profiles"."handle" IN ("#), "{sql}");
        assert!(
            sql.ends_with(r#"ORDER BY "profiles"."user_id" ASC FOR SHARE"#),
            "{sql}"
        );
    }
}
