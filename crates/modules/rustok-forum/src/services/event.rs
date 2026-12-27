use rustok_api::{Action, Resource, StorageScope, bound_table::PARTITION};
use rustok_core::SecurityContext;
use sea_orm::{
    ColumnTrait, ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbBackend, QueryFilter,
    QueryOrder, QuerySelect, Statement,
};
use uuid::Uuid;

use crate::dto::{
    ForumDomainEventQuery, ForumDomainEventResponse, ForumProjectionOwnerHeadResponse,
    ForumProjectionOwnerRevisionImpact, ForumProjectionOwnerRevisionResponse,
};
use crate::entities::forum_domain_event;
use crate::error::{ForumError, ForumResult};
use crate::services::rbac::enforce_scope;

/// Append to the shared sequence in the caller's owner transaction.
pub(super) async fn append_event(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    event: forum_domain_event::ActiveModel,
) -> ForumResult<()> {
    storage
        .insert_generated_on::<forum_domain_event::Entity>(txn, event)
        .await?;
    Ok(())
}

const DEFAULT_EVENT_LIMIT: u64 = 50;
const MAX_EVENT_LIMIT: u64 = 100;
pub const MAX_FORUM_PROJECTION_OWNER_REVISION_PAGE: usize = 100;
pub const MAX_FORUM_PROJECTION_OWNER_HEAD_PAGE: usize = 256;
const FORUM_PROJECTION_INVALIDATION_EVENT_TYPE: &str = "index.reindex_requested";

#[derive(Clone)]
pub struct ForumEventService {
    db: DatabaseConnection,
}

impl ForumEventService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    pub async fn list(
        &self,
        storage: StorageScope,
        security: SecurityContext,
        query: ForumDomainEventQuery,
    ) -> ForumResult<Vec<ForumDomainEventResponse>> {
        enforce_scope(&security, Resource::ForumTopics, Action::List)?;

        let after_sequence = query.after_sequence.unwrap_or(0);
        if after_sequence < 0 {
            return Err(ForumError::Validation(
                "after_sequence must not be negative".to_string(),
            ));
        }

        let limit = query
            .limit
            .unwrap_or(DEFAULT_EVENT_LIMIT)
            .clamp(1, MAX_EVENT_LIMIT);

        let mut select = storage
            .rows::<forum_domain_event::Entity>()
            .filter(forum_domain_event::Column::SequenceNo.gt(after_sequence));

        if let Some(aggregate_type) = normalize_filter(query.aggregate_type, "aggregate_type")? {
            select = select.filter(forum_domain_event::Column::AggregateType.eq(aggregate_type));
        }
        if let Some(aggregate_id) = query.aggregate_id {
            select = select.filter(forum_domain_event::Column::AggregateId.eq(aggregate_id));
        }
        if let Some(event_type) = normalize_filter(query.event_type, "event_type")? {
            select = select.filter(forum_domain_event::Column::EventType.eq(event_type));
        }

        let events = select
            .order_by_asc(forum_domain_event::Column::SequenceNo)
            .limit(limit)
            .all(&self.db)
            .await?;

        Ok(events
            .into_iter()
            .map(|event| ForumDomainEventResponse {
                sequence_no: event.sequence_no,
                event_id: event.event_id,
                aggregate_type: event.aggregate_type,
                aggregate_id: event.aggregate_id,
                event_type: event.event_type,
                schema_version: event.schema_version,
                actor_id: event.actor_id,
                payload: event.payload,
                created_at: event.created_at.to_rfc3339(),
            })
            .collect())
    }

    /// Reads the append-only Forum projection revision ledger through a bounded
    /// owner API. The boundary exposes only causal revision and durable envelope
    /// identity; ledger targets, timestamps, actors and outbox payloads remain
    /// Forum-private.
    pub async fn list_projection_owner_revisions(
        &self,
        storage: StorageScope,
        after_owner_revision: i64,
        limit: usize,
    ) -> ForumResult<Vec<ForumProjectionOwnerRevisionResponse>> {
        if after_owner_revision < 0 {
            return Err(ForumError::Validation(
                "after_owner_revision must not be negative".to_string(),
            ));
        }
        if !(1..=MAX_FORUM_PROJECTION_OWNER_REVISION_PAGE).contains(&limit) {
            return Err(ForumError::Validation(format!(
                "projection owner revision limit must be between 1 and {MAX_FORUM_PROJECTION_OWNER_REVISION_PAGE}"
            )));
        }
        self.ensure_projection_revision_source_available()?;

        let rows = self
            .db
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                format!(
                    r#"
                SELECT revision, event_id
                FROM forum_projection_revision_ledger
                WHERE {PARTITION} = $1
                  AND revision > $2
                ORDER BY revision ASC
                LIMIT $3
                "#
                ),
                vec![
                    storage.for_adapter().into(),
                    after_owner_revision.into(),
                    (limit as i64).into(),
                ],
            ))
            .await?;

        rows.into_iter()
            .map(|row| {
                Ok(ForumProjectionOwnerRevisionResponse {
                    owner_revision: row.try_get("", "revision")?,
                    event_id: row.try_get("", "event_id")?,
                    event_type: FORUM_PROJECTION_INVALIDATION_EVENT_TYPE.to_string(),
                    impact: ForumProjectionOwnerRevisionImpact::FullRebuild,
                })
            })
            .collect()
    }

    /// Pages owner heads so Search can discover a binding whose first durable
    /// invalidation delivery was lost. The stable storage
    /// cursor exposes no ledger target or event payload.
    pub async fn list_projection_owner_revision_heads(
        &self,
        after: Option<StorageScope>,
        limit: usize,
    ) -> ForumResult<Vec<ForumProjectionOwnerHeadResponse>> {
        if !(1..=MAX_FORUM_PROJECTION_OWNER_HEAD_PAGE).contains(&limit) {
            return Err(ForumError::Validation(format!(
                "projection owner head limit must be between 1 and {MAX_FORUM_PROJECTION_OWNER_HEAD_PAGE}"
            )));
        }
        self.ensure_projection_revision_source_available()?;

        let (sql, values) = match after {
            Some(after) => (
                format!(
                    r#"
                SELECT {PARTITION} AS binding, MAX(revision) AS latest_owner_revision
                FROM forum_projection_revision_ledger
                WHERE {PARTITION} > $1
                GROUP BY {PARTITION}
                ORDER BY {PARTITION} ASC
                LIMIT $2
                "#
                ),
                vec![after.for_adapter().into(), (limit as i64).into()],
            ),
            None => (
                format!(
                    r#"
                SELECT {PARTITION} AS binding, MAX(revision) AS latest_owner_revision
                FROM forum_projection_revision_ledger
                GROUP BY {PARTITION}
                ORDER BY {PARTITION} ASC
                LIMIT $1
                "#
                ),
                vec![(limit as i64).into()],
            ),
        };
        let rows = self
            .db
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                sql,
                values,
            ))
            .await?;

        rows.into_iter()
            .map(|row| {
                Ok(ForumProjectionOwnerHeadResponse {
                    storage: super::storage_scope(row.try_get("", "binding")?)?,
                    latest_owner_revision: row.try_get("", "latest_owner_revision")?,
                })
            })
            .collect()
    }

    /// Offline maintenance only. Fence the owner ledger and counter together
    /// before a cross-owner projection coverage scan. Never repair history
    /// in this path. The caller must hold this transaction until commit.
    pub async fn lock_offline_projection_revision_source_on(
        txn: &DatabaseTransaction,
    ) -> ForumResult<()> {
        if txn.get_database_backend() != DbBackend::Postgres {
            return Err(ForumError::Validation(
                "Offline Forum revision coverage requires PostgreSQL".into(),
            ));
        }
        let isolation = txn
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT current_setting('transaction_isolation') AS isolation".to_owned(),
            ))
            .await?
            .ok_or_else(|| ForumError::Validation("Transaction isolation unavailable".into()))?;
        if isolation.try_get::<String>("", "isolation")? != "read committed" {
            return Err(ForumError::Validation(
                "Offline Forum revision coverage requires READ COMMITTED".into(),
            ));
        }
        txn.execute_unprepared(
            "LOCK TABLE forum_projection_revision_counters, forum_projection_revision_ledger IN SHARE MODE NOWAIT",
        ).await?;
        let inconsistent = txn.query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            format!("SELECT 1 FROM (
                SELECT c.{PARTITION} FROM forum_projection_revision_counters c
                LEFT JOIN forum_projection_revision_ledger l ON l.{PARTITION} = c.{PARTITION}
                GROUP BY c.{PARTITION}, c.revision
                HAVING COUNT(l.revision) <> c.revision OR MIN(l.revision) IS DISTINCT FROM 1 OR MAX(l.revision) IS DISTINCT FROM c.revision
                UNION ALL
                SELECT l.{PARTITION} FROM forum_projection_revision_ledger l
                LEFT JOIN forum_projection_revision_counters c ON c.{PARTITION} = l.{PARTITION}
                WHERE c.{PARTITION} IS NULL
             ) inconsistent LIMIT 1"),
        )).await?.is_some();
        if inconsistent {
            return Err(ForumError::Validation(
                "Forum revision ledger and counters disagree".into(),
            ));
        }
        Ok(())
    }

    /// Exact immutable head identities, in bounded storage order. Call only
    /// after lock_offline_projection_revision_source_on on this transaction.
    pub async fn offline_projection_heads_page_on(
        txn: &DatabaseTransaction,
        after: Option<StorageScope>,
    ) -> ForumResult<Vec<(StorageScope, i64, Uuid)>> {
        if txn.get_database_backend() != DbBackend::Postgres {
            return Err(ForumError::Validation(
                "Offline Forum revision coverage requires PostgreSQL".into(),
            ));
        }
        let rows = txn.query_all_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!("SELECT c.{PARTITION} AS binding, c.revision, l.event_id
             FROM forum_projection_revision_counters c
             JOIN forum_projection_revision_ledger l ON l.{PARTITION} = c.{PARTITION} AND l.revision = c.revision
             WHERE ($1::uuid IS NULL OR c.{PARTITION} > $1::uuid)
             ORDER BY c.{PARTITION} LIMIT $2"),
            vec![after.map(StorageScope::for_adapter).into(), (MAX_FORUM_PROJECTION_OWNER_HEAD_PAGE as i64).into()],
        )).await?;
        rows.into_iter()
            .map(|row| {
                Ok((
                    super::storage_scope(row.try_get("", "binding")?)?,
                    row.try_get("", "revision")?,
                    row.try_get("", "event_id")?,
                ))
            })
            .collect()
    }

    fn ensure_projection_revision_source_available(&self) -> ForumResult<()> {
        if self.db.get_database_backend() == DbBackend::Postgres {
            Ok(())
        } else {
            Err(ForumError::capability_unavailable(
                "forum_projection_revision_source",
                "FORUM_PROJECTION_REVISION_SOURCE_UNAVAILABLE",
            ))
        }
    }
}

fn normalize_filter(value: Option<String>, field: &str) -> ForumResult<Option<String>> {
    value
        .map(|value| {
            let normalized = value.trim().to_ascii_lowercase();
            if normalized.is_empty() {
                return Err(ForumError::Validation(format!("{field} must not be empty")));
            }
            if normalized.len() > 96 {
                return Err(ForumError::Validation(format!(
                    "{field} must not exceed 96 characters"
                )));
            }
            Ok(normalized)
        })
        .transpose()
}
