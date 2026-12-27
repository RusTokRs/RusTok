use rustok_api::{StorageScope, bound_table::PARTITION};
use rustok_core::events::TransactionalEventBus;
use rustok_events::{DomainEvent, ForumSearchProjectionEvent, ValidateEvent};
use sea_orm::{ConnectionTrait, DatabaseBackend, DatabaseTransaction, DbBackend, Statement};
use tracing::instrument;
use uuid::Uuid;

use crate::error::{ForumError, ForumResult};

pub(crate) const FORUM_PROJECTION_SCOPE: &str = "forum";
pub(crate) const FORUM_CATEGORY_PROJECTION_TARGET: &str = "forum_category";
pub(crate) const FORUM_TOPIC_PROJECTION_TARGET: &str = "forum_topic";

#[instrument(skip_all)]
pub(crate) async fn publish_forum_projection_scope_on_postgres_in_tx(
    event_bus: Option<&TransactionalEventBus>,
    txn: &DatabaseTransaction,
    storage: StorageScope,
    actor_id: Option<Uuid>,
) -> ForumResult<()> {
    publish_postgres_projection_invalidation_in_tx(
        event_bus,
        txn,
        storage,
        actor_id,
        FORUM_PROJECTION_SCOPE,
        None,
    )
    .await
}

#[instrument(skip_all)]
pub(crate) async fn publish_forum_category_projection_on_postgres_in_tx(
    event_bus: Option<&TransactionalEventBus>,
    txn: &DatabaseTransaction,
    storage: StorageScope,
    actor_id: Option<Uuid>,
    category_id: Uuid,
) -> ForumResult<()> {
    publish_postgres_projection_invalidation_in_tx(
        event_bus,
        txn,
        storage,
        actor_id,
        FORUM_CATEGORY_PROJECTION_TARGET,
        Some(category_id),
    )
    .await
}

#[instrument(skip_all)]
pub(crate) async fn publish_forum_topic_projection_on_postgres_in_tx(
    event_bus: Option<&TransactionalEventBus>,
    txn: &DatabaseTransaction,
    storage: StorageScope,
    actor_id: Option<Uuid>,
    topic_id: Uuid,
) -> ForumResult<()> {
    publish_postgres_projection_invalidation_in_tx(
        event_bus,
        txn,
        storage,
        actor_id,
        FORUM_TOPIC_PROJECTION_TARGET,
        Some(topic_id),
    )
    .await
}

#[instrument(skip_all)]
pub(crate) async fn publish_forum_category_projection_in_tx(
    event_bus: &TransactionalEventBus,
    txn: &DatabaseTransaction,
    storage: StorageScope,
    actor_id: Option<Uuid>,
    category_id: Uuid,
) -> ForumResult<()> {
    publish_projection_invalidation_in_tx(
        event_bus,
        txn,
        storage,
        actor_id,
        FORUM_CATEGORY_PROJECTION_TARGET,
        Some(category_id),
    )
    .await
}

#[instrument(skip_all)]
pub(crate) async fn publish_forum_topic_projection_in_tx(
    event_bus: &TransactionalEventBus,
    txn: &DatabaseTransaction,
    storage: StorageScope,
    actor_id: Option<Uuid>,
    topic_id: Uuid,
) -> ForumResult<()> {
    publish_projection_invalidation_in_tx(
        event_bus,
        txn,
        storage,
        actor_id,
        FORUM_TOPIC_PROJECTION_TARGET,
        Some(topic_id),
    )
    .await
}

async fn publish_postgres_projection_invalidation_in_tx(
    event_bus: Option<&TransactionalEventBus>,
    txn: &DatabaseTransaction,
    storage: StorageScope,
    actor_id: Option<Uuid>,
    target_type: &'static str,
    target_id: Option<Uuid>,
) -> ForumResult<()> {
    // Search has no Forum projector or revision ledger on SQLite.
    if txn.get_database_backend() != DatabaseBackend::Postgres {
        return projection_invalidation_event(target_type, target_id)
            .validate()
            .map_err(|error| {
                ForumError::Validation(format!("Forum projection invalidation failed: {error}"))
            });
    }

    let event_bus = event_bus.ok_or_else(|| {
        ForumError::Internal(rustok_core::Error::External(
            "Forum projection publication requires the host event publisher".to_owned(),
        ))
    })?;
    publish_projection_invalidation_in_tx(event_bus, txn, storage, actor_id, target_type, target_id)
        .await
}

async fn publish_projection_invalidation_in_tx(
    event_bus: &TransactionalEventBus,
    txn: &DatabaseTransaction,
    storage: StorageScope,
    actor_id: Option<Uuid>,
    target_type: &'static str,
    target_id: Option<Uuid>,
) -> ForumResult<()> {
    let root_event = projection_invalidation_event(target_type, target_id);
    if txn.get_database_backend() != DatabaseBackend::Postgres {
        event_bus
            .publish_bound_in_tx(txn, storage, actor_id, root_event)
            .await?;
        return Ok(());
    }

    let revision = allocate_projection_revision_in_tx(txn, storage).await?;
    let root_event_id = event_bus
        .publish_in_tx_with_envelope_id(txn, storage.for_adapter(), actor_id, root_event)
        .await?;
    event_bus
        .publish_contract_in_tx_with_causation(
            txn,
            storage.for_adapter(),
            actor_id,
            root_event_id,
            projection_invalidation_contract(revision, target_type, target_id),
        )
        .await?;
    record_projection_revision_in_tx(
        txn,
        storage,
        revision,
        root_event_id,
        target_type,
        target_id,
    )
    .await
}

fn projection_invalidation_event(
    target_type: &'static str,
    target_id: Option<Uuid>,
) -> DomainEvent {
    DomainEvent::ReindexRequested {
        target_type: target_type.to_string(),
        target_id,
    }
}

fn projection_invalidation_contract(
    owner_revision: i64,
    target_type: &'static str,
    target_id: Option<Uuid>,
) -> ForumSearchProjectionEvent {
    ForumSearchProjectionEvent::InvalidationIssued {
        owner_revision,
        target_type: target_type.to_string(),
        target_id,
    }
}

async fn allocate_projection_revision_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
) -> ForumResult<i64> {
    let row = txn
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                r#"
            INSERT INTO forum_projection_revision_counters (
                {PARTITION}, revision, updated_at
            ) VALUES ($1, 1, CURRENT_TIMESTAMP)
            ON CONFLICT ({PARTITION})
            DO UPDATE SET
                revision = forum_projection_revision_counters.revision + 1,
                updated_at = CURRENT_TIMESTAMP
            RETURNING revision
            "#
            ),
            vec![storage.for_adapter().into()],
        ))
        .await?
        .ok_or_else(|| {
            ForumError::Internal(rustok_core::Error::Internal(
                "Forum projection revision allocation returned no row".to_string(),
            ))
        })?;
    let revision: i64 = row.try_get("", "revision")?;
    if revision <= 0 {
        return Err(ForumError::Internal(rustok_core::Error::Internal(
            "Forum projection revision must be positive".to_string(),
        )));
    }
    Ok(revision)
}

async fn record_projection_revision_in_tx(
    txn: &DatabaseTransaction,
    storage: StorageScope,
    revision: i64,
    event_id: Uuid,
    target_type: &'static str,
    target_id: Option<Uuid>,
) -> ForumResult<()> {
    let inserted = txn
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            format!(
                r#"
        INSERT INTO forum_projection_revision_ledger (
            {PARTITION}, revision, event_id, target_type, target_id, created_at
        ) VALUES ($1, $2, $3, $4, $5, CURRENT_TIMESTAMP)
        "#
            ),
            vec![
                storage.for_adapter().into(),
                revision.into(),
                event_id.into(),
                target_type.to_string().into(),
                target_id.into(),
            ],
        ))
        .await?;
    if inserted.rows_affected() != 1 {
        return Err(ForumError::Internal(rustok_core::Error::Internal(
            "Forum projection revision ledger insert did not write one row".to_owned(),
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustok_core::events::{EventTransport, ReliabilityLevel};
    use rustok_events::{ContractEventEnvelope, EventEnvelope};
    use sea_orm::{ConnectOptions, Database, TransactionTrait};
    use std::sync::Arc;

    struct TransactionRecorder;

    #[async_trait::async_trait]
    impl EventTransport for TransactionRecorder {
        async fn publish(&self, _: EventEnvelope) -> rustok_core::Result<()> {
            Err(rustok_core::Error::Internal(
                "Forum projection must publish on the owner transaction".to_owned(),
            ))
        }

        fn reliability_level(&self) -> ReliabilityLevel {
            ReliabilityLevel::Streaming
        }

        fn supports_transactional_writes(&self) -> bool {
            true
        }

        fn as_any(&self) -> &dyn std::any::Any {
            self
        }

        async fn write_root_in_transaction(
            &self,
            txn: &DatabaseTransaction,
            envelope: EventEnvelope,
        ) -> rustok_core::Result<()> {
            txn.execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO forum_test_projection_events (id) VALUES ($1)",
                [envelope.id.into()],
            ))
            .await?;
            Ok(())
        }

        async fn write_contract_in_transaction(
            &self,
            txn: &DatabaseTransaction,
            envelope: ContractEventEnvelope,
        ) -> rustok_core::Result<()> {
            txn.execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO forum_test_projection_events (id, causation_id) VALUES ($1, $2)",
                [envelope.id().into(), envelope.causation_id().into()],
            ))
            .await?;
            Ok(())
        }
    }

    #[tokio::test]
    async fn postgres_projection_publication_uses_selected_publisher_and_rolls_back() {
        let Ok(url) = std::env::var("FORUM_PROJECTION_TEST_DATABASE_URL") else {
            tracing::info!("skipped: FORUM_PROJECTION_TEST_DATABASE_URL is unset");
            return;
        };
        let mut connection = ConnectOptions::new(url);
        connection.max_connections(1);
        let db = Database::connect(connection).await.unwrap();
        db.execute_unprepared(
            "CREATE TEMP TABLE forum_projection_revision_counters (
                 tenant_id UUID PRIMARY KEY, revision BIGINT NOT NULL, updated_at TIMESTAMPTZ
             );
             CREATE TEMP TABLE forum_projection_revision_ledger (
                 tenant_id UUID, revision BIGINT, event_id UUID, target_type TEXT,
                 target_id UUID, created_at TIMESTAMPTZ
             );
             CREATE TEMP TABLE forum_test_projection_events (
                 id UUID PRIMARY KEY, causation_id UUID REFERENCES forum_test_projection_events,
                 CONSTRAINT fail_contract CHECK (causation_id IS NULL)
             );",
        )
        .await
        .unwrap();

        let events = TransactionalEventBus::new(Arc::new(TransactionRecorder));
        let storage = StorageScope::try_from(Uuid::new_v4()).unwrap();
        let topic_id = Uuid::new_v4();
        let txn = db.begin().await.unwrap();
        let result =
            publish_forum_topic_projection_on_postgres_in_tx(None, &txn, storage, None, topic_id)
                .await;
        assert!(result.is_err());
        txn.rollback().await.unwrap();

        let txn = db.begin().await.unwrap();
        let result = publish_forum_topic_projection_on_postgres_in_tx(
            Some(&events),
            &txn,
            storage,
            None,
            topic_id,
        )
        .await;
        assert!(result.is_err());
        txn.rollback().await.unwrap();
        let counts = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT (SELECT COUNT(*) FROM forum_projection_revision_counters) AS counters,
                    (SELECT COUNT(*) FROM forum_projection_revision_ledger) AS revisions,
                    (SELECT COUNT(*) FROM forum_test_projection_events) AS events,
                    to_regclass('sys_events') IS NULL AS no_outbox",
            ))
            .await
            .unwrap()
            .unwrap();
        for key in ["counters", "revisions", "events"] {
            assert_eq!(counts.try_get::<i64>("", key).unwrap(), 0, "{key}");
        }
        assert!(counts.try_get::<bool>("", "no_outbox").unwrap());

        db.execute_unprepared(
            "ALTER TABLE forum_test_projection_events DROP CONSTRAINT fail_contract",
        )
        .await
        .unwrap();
        let txn = db.begin().await.unwrap();
        publish_forum_topic_projection_on_postgres_in_tx(
            Some(&events),
            &txn,
            storage,
            None,
            topic_id,
        )
        .await
        .unwrap();
        txn.commit().await.unwrap();
        let linked = db
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT l.revision, l.target_id, root.id
             FROM forum_projection_revision_ledger l
             JOIN forum_test_projection_events root ON root.id = l.event_id
             JOIN forum_test_projection_events typed ON typed.causation_id = root.id",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(linked.try_get::<i64>("", "revision").unwrap(), 1);
        assert_eq!(linked.try_get::<Uuid>("", "target_id").unwrap(), topic_id);

        let other = StorageScope::try_from(Uuid::new_v4()).unwrap();
        let txn = db.begin().await.unwrap();
        publish_forum_topic_projection_on_postgres_in_tx(
            Some(&events),
            &txn,
            other,
            None,
            topic_id,
        )
        .await
        .unwrap();
        txn.commit().await.unwrap();

        let journal = crate::services::ForumEventService::new(db.clone());
        let first = journal
            .list_projection_owner_revisions(storage, 0, 100)
            .await
            .unwrap();
        let second = journal
            .list_projection_owner_revisions(other, 0, 100)
            .await
            .unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(second.len(), 1);
        assert_eq!(first[0].owner_revision, 1);
        assert_eq!(second[0].owner_revision, 1);
        assert_eq!(first[0].event_id, linked.try_get::<Uuid>("", "id").unwrap());
        assert_ne!(first[0].event_id, second[0].event_id);

        let page = journal
            .list_projection_owner_revision_heads(None, 1)
            .await
            .unwrap();
        let next = journal
            .list_projection_owner_revision_heads(Some(page[0].storage), 1)
            .await
            .unwrap();
        let mut expected = [storage, other];
        expected.sort_by_key(|scope| scope.for_adapter());
        assert_eq!([page[0].storage, next[0].storage], expected);
        assert_eq!(page[0].latest_owner_revision, 1);
        assert_eq!(next[0].latest_owner_revision, 1);
    }
}
