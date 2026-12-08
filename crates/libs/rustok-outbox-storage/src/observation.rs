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
