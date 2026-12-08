use chrono::{DateTime, Utc};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DbErr, EntityTrait, FromQueryResult, QueryFilter, QueryOrder,
    QuerySelect, Select,
    sea_query::{Expr, Func},
};

use crate::entity::{Column, Entity, SysEventStatus};

/// All durable queue counters and the oldest pending timestamp from one database observation.
#[derive(Debug, PartialEq, Eq, FromQueryResult)]
pub struct OutboxQueueSnapshot {
    pub pending_count: i64,
    pub failed_count: i64,
    pub retries_total: i64,
    pub oldest_pending_at: Option<DateTime<Utc>>,
}

/// Outstanding Outbox counts, excluding delivered and archived rows.
#[derive(Debug, PartialEq, Eq, FromQueryResult)]
pub struct OutboxQueueCounts {
    pub pending_count: i64,
    pub failed_count: i64,
}

fn queue_counts_query() -> Select<Entity> {
    Entity::find()
        .select_only()
        .expr_as(
            Func::count(Expr::case(
                Column::Status.eq(SysEventStatus::Pending),
                Expr::col(Column::Id),
            )),
            "pending_count",
        )
        .expr_as(
            Func::count(Expr::case(
                Column::Status.eq(SysEventStatus::Failed),
                Expr::col(Column::Id),
            )),
            "failed_count",
        )
}

fn queue_snapshot_query() -> Select<Entity> {
    queue_counts_query()
        .expr_as(
            Func::coalesce([
                Func::sum(Expr::col(Column::RetryCount)).into(),
                Expr::val(0_i64),
            ]),
            "retries_total",
        )
        .expr_as(
            Func::min(Expr::case(
                Column::Status.eq(SysEventStatus::Pending),
                Expr::col(Column::CreatedAt),
            )),
            "oldest_pending_at",
        )
}

pub async fn outbox_queue_snapshot(
    db: &impl ConnectionTrait,
) -> Result<OutboxQueueSnapshot, DbErr> {
    queue_snapshot_query()
        .into_model::<OutboxQueueSnapshot>()
        .one(db)
        .await?
        .ok_or_else(|| DbErr::Custom("outbox queue snapshot did not return a row".into()))
}

pub async fn outbox_queue_counts(db: &impl ConnectionTrait) -> Result<OutboxQueueCounts, DbErr> {
    queue_counts_query()
        .filter(Column::Status.is_in([SysEventStatus::Pending, SysEventStatus::Failed]))
        .into_model::<OutboxQueueCounts>()
        .one(db)
        .await?
        .ok_or_else(|| DbErr::Custom("outbox queue counts did not return a row".into()))
}

/// Readiness needs the oldest pending timestamp only, not a scan of all queue counters.
pub async fn oldest_pending_event_at(
    db: &impl ConnectionTrait,
) -> Result<Option<DateTime<Utc>>, DbErr> {
    Entity::find()
        .select_only()
        .column(Column::CreatedAt)
        .filter(Column::Status.eq(SysEventStatus::Pending))
        .order_by_asc(Column::CreatedAt)
        .into_tuple::<DateTime<Utc>>()
        .one(db)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use sea_orm::{ActiveModelTrait, Database, Schema, Set};

    #[tokio::test]
    async fn sqlite_queue_observation_distinguishes_empty_and_mixed_statuses() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let backend = db.get_database_backend();
        db.execute_raw(backend.build(&Schema::new(backend).create_table_from_entity(Entity)))
            .await
            .unwrap();

        assert_eq!(
            outbox_queue_snapshot(&db).await.unwrap(),
            OutboxQueueSnapshot {
                pending_count: 0,
                failed_count: 0,
                retries_total: 0,
                oldest_pending_at: None,
            }
        );
        assert_eq!(
            outbox_queue_counts(&db).await.unwrap(),
            OutboxQueueCounts {
                pending_count: 0,
                failed_count: 0
            },
        );
        assert_eq!(oldest_pending_event_at(&db).await.unwrap(), None);

        let now = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        let earlier_pending = now - chrono::Duration::seconds(30);
        for (status, retries, created_at) in [
            (
                SysEventStatus::Failed,
                3,
                now - chrono::Duration::minutes(2),
            ),
            (SysEventStatus::Pending, 1, now),
            (SysEventStatus::Pending, 2, earlier_pending),
            (
                SysEventStatus::Dispatched,
                4,
                now - chrono::Duration::minutes(1),
            ),
        ] {
            crate::entity::ActiveModel {
                id: Set(uuid::Uuid::new_v4()),
                event_type: Set("test.event".to_string()),
                schema_version: Set(1),
                status: Set(status),
                retry_count: Set(retries),
                created_at: Set(created_at),
                payload: Set(serde_json::json!({})),
                ..Default::default()
            }
            .insert(&db)
            .await
            .unwrap();
        }

        assert_eq!(
            outbox_queue_snapshot(&db).await.unwrap(),
            OutboxQueueSnapshot {
                pending_count: 2,
                failed_count: 1,
                retries_total: 10,
                oldest_pending_at: Some(earlier_pending),
            }
        );
        assert_eq!(
            outbox_queue_counts(&db).await.unwrap(),
            OutboxQueueCounts {
                pending_count: 2,
                failed_count: 1
            },
        );
        assert_eq!(
            oldest_pending_event_at(&db).await.unwrap(),
            Some(earlier_pending)
        );
    }
}

/// Tenant-scoped operational counters, read in one aggregate pass.
///
/// Previously each card ran its own tenant-filtered scan of `sys_events`,
/// so opening the page cost four passes over the table's tenant slice and
/// a read error was silently rendered as "0 events". Errors now propagate.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TenantOutboxCounters {
    pub pending: u64,
    pub dispatched: u64,
    pub failed: u64,
    pub max_retry_count: u64,
}

pub async fn tenant_outbox_counters(
    db: &sea_orm::DatabaseConnection,
    tenant_id: uuid::Uuid,
) -> Result<TenantOutboxCounters, sea_orm::DbErr> {
    use sea_orm::{ConnectionTrait, DbBackend, Statement};

    let backend = db.get_database_backend();
    if !matches!(backend, DbBackend::Postgres | DbBackend::Sqlite) || tenant_id.is_nil() {
        return Err(DbErr::Custom(
            "invalid tenant queue diagnostics scope".into(),
        ));
    }
    let rows = db
        .query_all_raw(Statement::from_sql_and_values(
            backend,
            tenant_scoped_counters_sql(backend),
            [tenant_id.to_string().into()],
        ))
        .await?;
    let mut counters = TenantOutboxCounters::default();
    for row in rows {
        let status: String = row.try_get("", "status")?;
        let count: i64 = row.try_get("", "value")?;
        let max_retry: i64 = row.try_get("", "max_retry")?;
        match status.as_str() {
            "pending" => counters.pending = count as u64,
            "dispatched" => counters.dispatched = count as u64,
            "failed" => counters.failed = count as u64,
            // Unknown statuses cannot be produced by the relay; ignore
            // them rather than inventing a card for them.
            _ => {}
        }
        counters.max_retry_count = counters.max_retry_count.max(max_retry as u64);
    }
    Ok(counters)
}

/// Tenant predicate for operator reads: the denormalised `tenant_id`
/// column is authoritative (and indexed); the payload extraction remains
/// only as a fallback for rows written before the column was backfilled.
fn tenant_scoped_counters_sql(backend: sea_orm::DbBackend) -> &'static str {
    match backend {
        sea_orm::DbBackend::Sqlite => {
            "SELECT status, COUNT(*) AS value, COALESCE(MAX(retry_count), 0) AS max_retry FROM sys_events WHERE tenant_id = ?1 OR (tenant_id IS NULL AND (CASE WHEN json_type(payload, '$.tenant_id') IS NOT NULL THEN json_extract(payload, '$.tenant_id') = ?1 ELSE json_extract(payload, '$.event.tenant_id') = ?1 END)) GROUP BY status"
        }
        _ => {
            "SELECT status, COUNT(*) AS value, COALESCE(MAX(retry_count), 0)::bigint AS max_retry FROM sys_events WHERE tenant_id = $1::uuid OR (tenant_id IS NULL AND (CASE WHEN payload->'tenant_id' IS NOT NULL THEN payload->>'tenant_id' = $1 ELSE payload->'event'->>'tenant_id' = $1 END)) GROUP BY status"
        }
    }
}

#[cfg(test)]
mod tenant_tests {
    use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};

    use super::{TenantOutboxCounters, tenant_outbox_counters, tenant_scoped_counters_sql};

    #[test]
    fn operational_queries_prefer_the_tenant_column_over_payload_fallback() {
        for backend in [DbBackend::Postgres, DbBackend::Sqlite] {
            let sql = tenant_scoped_counters_sql(backend);
            assert!(sql.contains("tenant_id ="));
            assert!(sql.contains("tenant_id IS NULL"));
            assert!(sql.contains("GROUP BY status"));
        }
    }

    #[tokio::test]
    async fn operational_counts_do_not_cross_canonical_tenant_boundary() {
        let db = Database::connect("sqlite::memory:")
            .await
            .expect("SQLite database");
        db.execute_unprepared(
            "CREATE TABLE sys_events (id TEXT PRIMARY KEY, tenant_id TEXT, status TEXT NOT NULL, payload JSON NOT NULL, retry_count INTEGER NOT NULL)",
        )
        .await
        .expect("create minimal outbox table");

        let tenant_a = uuid::Uuid::new_v4();
        let tenant_b = uuid::Uuid::new_v4();
        // (tenant_id column, payload, retry_count): the column wins when
        // populated; the payload fallback covers un-backfilled rows.
        let rows = [
            (
                Some(tenant_a),
                serde_json::json!({
                    "tenant_id": tenant_a,
                    "event": {"tenant_id": tenant_b}
                }),
                9_i64,
            ),
            (
                None,
                serde_json::json!({"event": {"tenant_id": tenant_b}}),
                3_i64,
            ),
            (
                Some(tenant_b),
                serde_json::json!({"tenant_id": tenant_b}),
                5_i64,
            ),
        ];

        for (tenant_id, payload, retry_count) in rows {
            db.execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO sys_events (id, tenant_id, status, payload, retry_count) VALUES (?1, ?2, 'pending', ?3, ?4)",
                [
                    uuid::Uuid::new_v4().to_string().into(),
                    tenant_id.map(|id| id.to_string()).into(),
                    payload.to_string().into(),
                    retry_count.into(),
                ],
            ))
            .await
            .expect("insert outbox event");
        }

        assert_eq!(
            tenant_outbox_counters(&db, tenant_a)
                .await
                .expect("tenant A counters"),
            TenantOutboxCounters {
                pending: 1,
                dispatched: 0,
                failed: 0,
                max_retry_count: 9,
            }
        );
        assert_eq!(
            tenant_outbox_counters(&db, tenant_b)
                .await
                .expect("tenant B counters"),
            TenantOutboxCounters {
                pending: 2,
                dispatched: 0,
                failed: 0,
                max_retry_count: 5,
            }
        );
    }
}
