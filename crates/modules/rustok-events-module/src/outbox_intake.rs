//! SQL delivery intake through Events. The Outbox source and acknowledgement
//! ledger stay behind the backend boundary; this adapter knows no consumer schema.

use async_trait::async_trait;
use rustok_core::events::{
    MAX_SQL_EVENT_INTAKE_BATCH_SIZE, SqlEventIntakeCursor, SqlEventIntakePage,
    SqlEventIntakeRecord, SqlEventIntakeSource,
};
use rustok_outbox_storage::{
    OutboxConsumer,
    entity::{Column, Entity},
};
use sea_orm::{
    ColumnTrait, Condition, ConnectionTrait, DatabaseBackend, DatabaseConnection,
    DatabaseTransaction, DbErr, EntityTrait, QueryFilter, QueryOrder, QuerySelect, Value,
    prelude::{DateTimeUtc, Json, Uuid},
    sea_query::{LockBehavior, LockType, SelectStatement},
};

#[derive(Clone)]
pub struct OutboxIntakeSource {
    db: DatabaseConnection,
}

impl OutboxIntakeSource {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    pub async fn register_required_event_types(
        &self,
        consumer_key: &str,
        event_types: &[String],
    ) -> rustok_core::Result<()> {
        OutboxConsumer::new(self.db.clone())
            .register_required_event_types(consumer_key, event_types)
            .await
    }

    /// Register a complete decoder claim set without forgetting any durable
    /// historical obligation. The Events owner checks and registers atomically.
    pub async fn register_complete_required_event_types(
        &self,
        consumer_key: &str,
        event_types: &[String],
    ) -> rustok_core::Result<()> {
        OutboxConsumer::new(self.db.clone())
            .register_complete_required_event_types(consumer_key, event_types)
            .await
    }

    pub async fn acknowledge_existing(
        &self,
        consumer_key: &str,
        event_id: Uuid,
    ) -> rustok_core::Result<()> {
        OutboxConsumer::new(self.db.clone())
            .acknowledge_existing(consumer_key, event_id)
            .await
    }

    pub async fn acknowledge_in_transaction(
        transaction: &DatabaseTransaction,
        consumer_key: &str,
        event_id: Uuid,
        event_type: &str,
    ) -> Result<(), DbErr> {
        OutboxConsumer::acknowledge_in_transaction(transaction, consumer_key, event_id, event_type)
            .await
    }
}

#[async_trait]
impl SqlEventIntakeSource for OutboxIntakeSource {
    async fn pending_page(
        &self,
        claimed_types: Vec<String>,
        terminal_ids: Vec<SelectStatement>,
        after: Option<&SqlEventIntakeCursor>,
        limit: usize,
    ) -> Result<SqlEventIntakePage, DbErr> {
        if !(1..=MAX_SQL_EVENT_INTAKE_BATCH_SIZE).contains(&limit) {
            return Err(DbErr::Custom("invalid SQL event intake page size".into()));
        }
        let mut select = Entity::find();
        if !claimed_types.is_empty() {
            select = select.filter(Column::EventType.is_in(claimed_types));
        }
        if let Some(cursor) = after {
            select = select.filter(
                Condition::any()
                    .add(Column::CreatedAt.gt(cursor.created_at.clone()))
                    .add(
                        Condition::all()
                            .add(Column::CreatedAt.eq(cursor.created_at.clone()))
                            .add(Column::Id.gt(cursor.id)),
                    ),
            );
        }
        for ids in terminal_ids {
            select = select.filter(Column::Id.not_in_subquery(ids));
        }
        let select = select
            .select_only()
            .column(Column::Id)
            .column(Column::CreatedAt)
            .order_by_asc(Column::CreatedAt)
            .order_by_asc(Column::Id)
            .limit(limit as u64);

        // SQLite orders stored timestamp text, not chrono's normalized value.
        let rows: Vec<(Uuid, Value)> = if self.db.get_database_backend() == DatabaseBackend::Sqlite
        {
            select
                .into_tuple::<(Uuid, String)>()
                .all(&self.db)
                .await?
                .into_iter()
                .map(|(id, created_at)| (id, created_at.into()))
                .collect()
        } else {
            select
                .into_tuple::<(Uuid, DateTimeUtc)>()
                .all(&self.db)
                .await?
                .into_iter()
                .map(|(id, created_at)| (id, created_at.into()))
                .collect()
        };
        let next_cursor = if rows.len() == limit {
            rows.last().map(|(id, created_at)| SqlEventIntakeCursor {
                created_at: created_at.clone(),
                id: *id,
            })
        } else {
            None
        };
        Ok(SqlEventIntakePage {
            event_ids: rows.into_iter().map(|(id, _)| id).collect(),
            next_cursor,
        })
    }

    async fn lock_committed_event(
        &self,
        transaction: &DatabaseTransaction,
        event_id: Uuid,
    ) -> Result<Option<SqlEventIntakeRecord>, DbErr> {
        // Use the canonical Outbox entity but only read the intake projection.
        // Lock the original row before owner mutation or retention settlement.
        let query = Entity::find_by_id(event_id)
            .select_only()
            .column(Column::Id)
            .column(Column::EventType)
            .column(Column::SchemaVersion)
            .column(Column::Payload);
        let query = if transaction.get_database_backend() == DatabaseBackend::Postgres {
            query.lock_with_behavior(LockType::Update, LockBehavior::Nowait)
        } else {
            query
        };
        Ok(query
            .into_tuple::<(Uuid, String, i16, Json)>()
            .one(transaction)
            .await?
            .map(
                |(id, event_type, schema_version, payload)| SqlEventIntakeRecord {
                    id,
                    event_type,
                    schema_version,
                    payload,
                },
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_outbox_storage::SysEventsMigration;
    use sea_orm_migration::{MigrationTrait, SchemaManager};

    #[tokio::test]
    async fn complete_intake_claims_reject_an_omitted_existing_subscription() {
        let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
        SysEventsMigration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        let source = OutboxIntakeSource::new(db);
        let key = "external.decoder";
        source
            .register_required_event_types(key, &["tenant.updated".into()])
            .await
            .unwrap();
        let error = source
            .register_complete_required_event_types(key, &["tenant.created".into()])
            .await
            .expect_err("historical claim cannot silently disappear");
        assert!(error.to_string().contains("tenant.updated"), "{error}");
        source
            .register_complete_required_event_types(
                key,
                &["tenant.updated".into(), "tenant.created".into()],
            )
            .await
            .unwrap();
    }
}
