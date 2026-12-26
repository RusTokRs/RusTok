use rustok_api::StorageScope;
use std::collections::{BTreeSet, HashMap};

use async_trait::async_trait;
use rustok_profiles_ports::{
    ProfileMentionReadError, ProfileMentionReader, ProfileMentionTarget, normalize_profile_handle,
};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseTransaction, DbBackend, QueryFilter, QueryOrder,
    QuerySelect, Select,
};
use uuid::Uuid;

use crate::{
    ProfileRecord, ProfileResult, ProfileService, ProfileStatus, ProfileSummary, ProfileVisibility,
    entities,
};

#[async_trait]
pub trait ProfilesReader: Send + Sync {
    async fn find_profile_summary(
        &self,
        scope: StorageScope,
        user_id: Uuid,
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<Option<ProfileSummary>>;

    async fn find_profile_summaries(
        &self,
        scope: StorageScope,
        user_ids: &[Uuid],
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<HashMap<Uuid, ProfileSummary>>;

    /// Resolve a bounded set of handles in one owner read.
    ///
    /// Missing handles are omitted; callers that require every handle must enforce
    /// completeness themselves. Tenant scope and localized presentation remain owned by Profiles.
    async fn find_profile_records_by_handles(
        &self,
        scope: StorageScope,
        handles: &[String],
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<HashMap<String, ProfileRecord>>;

    async fn get_profile_by_handle(
        &self,
        scope: StorageScope,
        handle: &str,
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<ProfileRecord>;
}

#[async_trait]
impl ProfilesReader for ProfileService {
    async fn find_profile_summary(
        &self,
        scope: StorageScope,
        user_id: Uuid,
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<Option<ProfileSummary>> {
        match self
            .bind(scope)
            .get_profile_summary(user_id, requested_locale, default_locale)
            .await
        {
            Ok(summary) => Ok(Some(summary)),
            Err(crate::ProfileError::ProfileNotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn find_profile_summaries(
        &self,
        scope: StorageScope,
        user_ids: &[Uuid],
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<HashMap<Uuid, ProfileSummary>> {
        self.bind(scope)
            .find_profile_summaries_map(user_ids, requested_locale, default_locale)
            .await
    }

    async fn find_profile_records_by_handles(
        &self,
        scope: StorageScope,
        handles: &[String],
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<HashMap<String, ProfileRecord>> {
        self.bind(scope)
            .find_profile_records_by_handles(handles, requested_locale, default_locale)
            .await
    }

    async fn get_profile_by_handle(
        &self,
        scope: StorageScope,
        handle: &str,
        requested_locale: Option<&str>,
        default_locale: Option<&str>,
    ) -> ProfileResult<ProfileRecord> {
        self.bind(scope)
            .get_profile_by_handle(handle, requested_locale, default_locale)
            .await
    }
}

#[async_trait]
impl ProfileMentionReader for ProfileService {
    async fn find_mention_targets(
        &self,
        scope: StorageScope,
        handles: &[String],
        _requested_locale: Option<&str>,
        _default_locale: Option<&str>,
    ) -> Result<HashMap<String, ProfileMentionTarget>, ProfileMentionReadError> {
        let handles = normalize_mention_handles(handles)?;
        if handles.is_empty() {
            return Ok(HashMap::new());
        }

        let rows = self
            .bind(scope)
            .load_mention_identity_rows(handles.iter().cloned())
            .await
            .map_err(|_| ProfileMentionReadError::StorageUnavailable)?;
        Ok(collect_mention_targets(scope, &handles, rows))
    }
}

/// Revalidate identity on the caller's write transaction before committing a
/// mention relation. Implementations may not substitute a pool connection.
///
/// PostgreSQL implementations hold the matching owner rows until transaction
/// settlement so visibility, status, and handle changes cannot interleave
/// between successful admission and the caller's write.
#[async_trait]
pub trait ProfileMentionTransactionReader: ProfileMentionReader {
    async fn find_mention_targets_in_tx(
        &self,
        txn: &DatabaseTransaction,
        scope: StorageScope,
        handles: &[String],
    ) -> Result<HashMap<String, ProfileMentionTarget>, ProfileMentionReadError>;
}

/// Embedded owner factory. The portable read and native transaction recheck
/// must use the same selected Profiles authority.
pub fn in_process_profile_mention_reader(
    db: sea_orm::DatabaseConnection,
) -> std::sync::Arc<dyn ProfileMentionTransactionReader> {
    std::sync::Arc::new(ProfileService::new(db))
}

#[async_trait]
impl ProfileMentionTransactionReader for ProfileService {
    async fn find_mention_targets_in_tx(
        &self,
        txn: &DatabaseTransaction,
        scope: StorageScope,
        handles: &[String],
    ) -> Result<HashMap<String, ProfileMentionTarget>, ProfileMentionReadError> {
        let handles = normalize_mention_handles(handles)?;
        if handles.is_empty() {
            return Ok(HashMap::new());
        }

        let query =
            mention_identity_query(txn.get_database_backend(), scope, handles.iter().cloned())?;
        let rows = query
            .all(txn)
            .await
            .map_err(|_| ProfileMentionReadError::StorageUnavailable)?;
        Ok(collect_mention_targets(scope, &handles, rows))
    }
}

fn normalize_mention_handles(
    handles: &[String],
) -> Result<BTreeSet<String>, ProfileMentionReadError> {
    if handles.len() > crate::MAX_PROFILE_HANDLE_BATCH {
        return Err(ProfileMentionReadError::LookupFailed);
    }
    handles
        .iter()
        .map(|handle| normalize_profile_handle(handle))
        .collect::<Result<_, _>>()
        .map_err(|_| ProfileMentionReadError::LookupFailed)
}

/// Read the owner identity without joining profile copy, tags or other modules.
pub(crate) fn mention_identity_selection(
    scope: StorageScope,
    handles: impl IntoIterator<Item = String>,
) -> Select<entities::profile::Entity> {
    scope
        .rows::<entities::profile::Entity>()
        .filter(entities::profile::Column::Handle.is_in(handles))
}

fn mention_identity_query(
    backend: DbBackend,
    scope: StorageScope,
    handles: impl IntoIterator<Item = String>,
) -> Result<Select<entities::profile::Entity>, ProfileMentionReadError> {
    // Lock all matching rows in the same order, regardless of input order.
    let query =
        mention_identity_selection(scope, handles).order_by_asc(entities::profile::Column::UserId);
    match backend {
        DbBackend::Postgres => Ok(query.lock_shared()),
        DbBackend::Sqlite => Ok(query),
        _ => Err(ProfileMentionReadError::LookupFailed),
    }
}

fn collect_mention_targets(
    scope: StorageScope,
    handles: &BTreeSet<String>,
    rows: Vec<entities::profile::Model>,
) -> HashMap<String, ProfileMentionTarget> {
    rows.into_iter()
        .filter_map(|row| {
            let handle = handles.get(&row.handle)?;
            let identity = ProfileMentionTarget {
                scope,
                user_id: row.user_id,
                handle: row.handle,
            };
            let target = admit_mention_target(scope, handle, row.status, row.visibility, identity)?;
            Some((handle.clone(), target))
        })
        .collect()
}

fn admit_mention_target(
    scope: StorageScope,
    requested_handle: &str,
    status: ProfileStatus,
    visibility: ProfileVisibility,
    target: ProfileMentionTarget,
) -> Option<ProfileMentionTarget> {
    let admitted = target.scope == scope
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
            StorageScope::try_from(Uuid::new_v4()).unwrap(),
            ["bobby".to_owned(), "alice".to_owned()],
        )
        .expect("PostgreSQL mention query")
        .build(DbBackend::Postgres)
        .sql;
        assert!(
            sql.contains(&format!(
                r#""profiles"."{}" = "#,
                rustok_api::bound_table::PARTITION
            )),
            "{sql}"
        );
        assert!(sql.contains(r#""profiles"."handle" IN ("#), "{sql}");
        assert!(
            sql.ends_with(r#"ORDER BY "profiles"."user_id" ASC FOR SHARE"#),
            "{sql}"
        );
    }
}
