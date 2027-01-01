use rustok_outbox::RelayExecutionAdmission;
use std::any::Any;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use chrono::Utc;
use rustok_core::events::{EventTransport, ReliabilityLevel};
use rustok_core::{Error, Result};
use rustok_events::{DomainEvent, EventEnvelope};
use rustok_outbox::entity::{self, SysEventStatus};
use rustok_outbox::{
    OutboxConsumer, OutboxRelay, OutboxRelayPort, OutboxRelayRunOnceRequest, RelayConfig,
    SysEventsMigration,
};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, ConnectOptions, ConnectionTrait, Database, DatabaseBackend,
    DatabaseConnection, EntityTrait, PaginatorTrait, QueryFilter, QueryOrder, Set, Statement,
    TransactionTrait,
};
use sea_orm_migration::prelude::{MigrationTrait, SchemaManager};
use tokio::sync::Mutex;
use tokio::sync::Semaphore;
use uuid::Uuid;

#[derive(Default)]
struct MockTransport {
    delivered: Mutex<Vec<Uuid>>,
    remaining_failures: Mutex<HashMap<Uuid, usize>>,
}

#[derive(Default)]
struct TrackingTransport {
    active: AtomicUsize,
    max_active: AtomicUsize,
}

impl TrackingTransport {
    fn max_active(&self) -> usize {
        self.max_active.load(Ordering::SeqCst)
    }
}

impl MockTransport {
    async fn fail_n_times_for(&self, event_id: Uuid, n: usize) {
        self.remaining_failures.lock().await.insert(event_id, n);
    }

    async fn delivered(&self) -> Vec<Uuid> {
        self.delivered.lock().await.clone()
    }
}

#[async_trait]
impl EventTransport for MockTransport {
    async fn publish(&self, envelope: EventEnvelope) -> Result<()> {
        let mut remaining_failures = self.remaining_failures.lock().await;
        if let Some(remaining) = remaining_failures.get_mut(&envelope.id)
            && *remaining > 0
        {
            *remaining -= 1;
            return Err(Error::External("temporary transport error".to_string()));
        }

        self.delivered.lock().await.push(envelope.id);
        Ok(())
    }

    fn reliability_level(&self) -> ReliabilityLevel {
        ReliabilityLevel::Outbox
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[async_trait]
impl EventTransport for TrackingTransport {
    async fn publish(&self, _envelope: EventEnvelope) -> Result<()> {
        let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(active, Ordering::SeqCst);
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        self.active.fetch_sub(1, Ordering::SeqCst);
        Ok(())
    }

    fn reliability_level(&self) -> ReliabilityLevel {
        ReliabilityLevel::Outbox
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

type TestResult<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

struct AcceptedThenLocalFailure {
    accepted: Mutex<Vec<Uuid>>,
}

#[async_trait]
impl EventTransport for AcceptedThenLocalFailure {
    async fn publish(&self, envelope: EventEnvelope) -> Result<()> {
        let mut accepted = self.accepted.lock().await;
        accepted.push(envelope.id);
        if accepted.len() == 1 {
            return Err(Error::Validation(
                "local projection failed after primary acceptance".to_string(),
            ));
        }
        Ok(())
    }
    fn reliability_level(&self) -> ReliabilityLevel {
        ReliabilityLevel::Streaming
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

async fn assert_event_envelope_integrity(db: &DatabaseConnection) -> TestResult<()> {
    let invalid_insert = entity::ActiveModel {
        id: Set(Uuid::new_v4()),
        tenant_id: Set(None),
        event_type: Set("forged.failed".to_string()),
        schema_version: Set(1),
        payload: Set(serde_json::json!({"forged": true})),
        status: Set(SysEventStatus::Failed),
        retry_count: Set(1),
        next_attempt_at: Set(None),
        last_error: Set(Some("forged".to_string())),
        claimed_by: Set(None),
        claimed_at: Set(None),
        created_at: Set(Utc::now()),
        dispatched_at: Set(None),
    }
    .insert(db)
    .await;
    assert!(
        invalid_insert.is_err(),
        "events must enter through the pristine pending state"
    );
    let event = seed_event(db).await?;
    let before = entity::Entity::find_by_id(event.id)
        .one(db)
        .await?
        .expect("event");
    for sql in [
        "UPDATE sys_events SET tenant_id = NULL",
        "UPDATE sys_events SET event_type = 'other.event'",
        "UPDATE sys_events SET schema_version = schema_version + 1",
        "UPDATE sys_events SET payload = '{}'",
        "UPDATE sys_events SET created_at = '2000-01-01T00:00:00+00:00'",
        "UPDATE sys_events SET id = tenant_id",
        "DELETE FROM sys_events",
        "UPDATE sys_events SET retry_count = retry_count + 1",
        "UPDATE sys_events SET next_attempt_at = CURRENT_TIMESTAMP",
        "UPDATE sys_events SET last_error = 'forged'",
        "UPDATE sys_events SET dispatched_at = CURRENT_TIMESTAMP",
        "UPDATE sys_events SET status = 'failed'",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
    }
    if db.get_database_backend() == DatabaseBackend::Sqlite {
        db.execute_unprepared("PRAGMA recursive_triggers = OFF")
            .await?;
        let changed = db.execute_unprepared(
            "INSERT OR REPLACE INTO sys_events (id, tenant_id, event_type, schema_version, payload, status, retry_count, next_attempt_at, last_error, claimed_by, claimed_at, created_at, dispatched_at) SELECT id, tenant_id, 'changed.event', schema_version, payload, status, retry_count, next_attempt_at, last_error, claimed_by, claimed_at, created_at, dispatched_at FROM sys_events"
        ).await?;
        assert_eq!(changed.rows_affected(), 0);
        assert!(db.execute_unprepared(&format!(
            "INSERT OR REPLACE INTO sys_events (id, tenant_id, event_type, schema_version, payload, status, retry_count, created_at) SELECT CASE WHEN typeof(id) = 'blob' THEN lower(hex(id)) ELSE X'{}' END, tenant_id, event_type, schema_version, payload, status, retry_count, created_at FROM sys_events",
            event.id.simple(),
        )).await.is_err());
        assert!(
            db.execute_unprepared("UPDATE sys_events SET rowid = rowid + 100")
                .await
                .is_err()
        );
        assert!(db.execute_unprepared(&format!(
            "INSERT OR REPLACE INTO sys_events (rowid, id, event_type, schema_version, payload, status, retry_count, created_at) SELECT rowid, '{}', event_type, schema_version, payload, status, retry_count, created_at FROM sys_events",
            Uuid::new_v4(),
        )).await.is_err());
    }
    assert_eq!(
        entity::Entity::find_by_id(event.id).one(db).await?,
        Some(before.clone())
    );
    let consumer = rustok_outbox::OutboxConsumer::new(db.clone());
    consumer
        .register_required_event_types(
            "integrity.consumer",
            std::slice::from_ref(&before.event_type),
        )
        .await?;
    let relay = OutboxRelay::new(db.clone(), Arc::new(MockTransport::default()));
    assert_eq!(relay.process_pending_once(None).await?, 1);
    assert!(
        db.execute_unprepared("DELETE FROM sys_events")
            .await
            .is_err()
    );
    consumer
        .acknowledge_existing("integrity.consumer", event.id)
        .await?;
    if db.get_database_backend() == DatabaseBackend::Sqlite {
        let error = db
            .execute_unprepared("INSERT OR REPLACE INTO sys_events SELECT * FROM sys_events")
            .await
            .expect_err("terminal rows cannot be inserted again");
        assert!(
            error.to_string().contains("pristine pending state"),
            "{error}"
        );
        for table in [
            "outbox_dispatch_attempts",
            "outbox_delivery_checkpoints",
            "sys_event_consumer_receipts",
        ] {
            let count: i64 = db
                .query_one_raw(Statement::from_string(
                    db.get_database_backend(),
                    format!("SELECT COUNT(*) AS count FROM {table}"),
                ))
                .await?
                .expect("history count")
                .try_get("", "count")?;
            assert_eq!(count, 1, "{table}");
        }
    }
    for sql in [
        "UPDATE sys_events SET status = 'pending'",
        "UPDATE sys_events SET retry_count = retry_count + 1",
        "UPDATE sys_events SET next_attempt_at = CURRENT_TIMESTAMP",
        "UPDATE sys_events SET last_error = 'forged'",
        "UPDATE sys_events SET dispatched_at = CURRENT_TIMESTAMP",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
    }
    let retention = rustok_outbox::OutboxRetention::new(db.clone()).with_config(
        rustok_outbox::OutboxRetentionConfig {
            retention: chrono::Duration::milliseconds(1),
            ..Default::default()
        },
    );
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    assert_eq!(retention.prune_once().await?.pruned, 1);
    assert!(
        entity::Entity::find_by_id(event.id)
            .one(db)
            .await?
            .is_none()
    );
    let transport = rustok_outbox::OutboxTransport::new(db.clone());
    assert!(
        transport.publish(event.clone()).await.is_err(),
        "pruned exact replay must not republish"
    );
    let mut changed = event.clone();
    changed.tenant_id = Uuid::new_v4();
    assert!(
        transport.publish(changed).await.is_err(),
        "pruned identity cannot change tenant"
    );
    assert!(transport.acknowledge(event.id).await.is_err());
    let original: entity::ActiveModel = before.into();
    assert!(
        original.insert(db).await.is_err(),
        "direct INSERT cannot resurrect a pruned UUID"
    );
    for sql in [
        "UPDATE outbox_event_identities SET event_id = event_id",
        "DELETE FROM outbox_event_identities",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
    }
    if db.get_database_backend() == DatabaseBackend::Sqlite {
        assert!(db.execute_unprepared("INSERT OR REPLACE INTO outbox_event_identities SELECT * FROM outbox_event_identities").await.is_err());
        for id in [
            format!("X'{}'", event.id.simple()),
            format!("'{}'", event.id.hyphenated()),
        ] {
            assert!(db.execute_unprepared(&format!(
                "INSERT OR REPLACE INTO sys_events (id, event_type, schema_version, payload, status, retry_count, created_at) VALUES ({id}, 'other.event', 1, '{{}}', 'pending', 0, CURRENT_TIMESTAMP)"
            )).await.is_err(), "UUID aliases cannot resurrect a reservation");
        }
    } else {
        assert!(
            db.execute_unprepared("TRUNCATE outbox_event_identities")
                .await
                .is_err()
        );
    }
    let count: i64 = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT COUNT(*) AS count FROM outbox_event_identities",
        ))
        .await?
        .expect("identity count")
        .try_get("", "count")?;
    assert_eq!(count, 1);

    // A rolled-back owner append must not permanently consume its UUID.
    let fresh = EventEnvelope::new(
        Uuid::new_v4(),
        None,
        DomainEvent::UserAccountRegistered {
            user_id: Uuid::new_v4(),
        },
    );
    let txn = db.begin().await?;
    transport.write_to_outbox(&txn, fresh.clone()).await?;
    txn.rollback().await?;
    transport.publish(fresh.clone()).await?;
    assert!(
        entity::Entity::find_by_id(fresh.id)
            .one(db)
            .await?
            .is_some()
    );
    Ok(())
}

async fn assert_durable_event_retention_policy(db: &DatabaseConnection) -> TestResult<()> {
    seed_event(db).await?;
    let relay = OutboxRelay::new(db.clone(), Arc::new(MockTransport::default()));
    assert_eq!(relay.process_pending_once(None).await?, 1);
    assert!(
        db.execute_unprepared("DELETE FROM sys_events")
            .await
            .is_err(),
        "unbound policy"
    );
    let retention = rustok_outbox::OutboxRetention::new(db.clone());
    assert_eq!(retention.prune_once().await?.pruned, 0);
    assert!(
        db.execute_unprepared("DELETE FROM sys_events")
            .await
            .is_err(),
        "fresh event"
    );
    let changed = rustok_outbox::OutboxRetention::new(db.clone()).with_config(
        rustok_outbox::OutboxRetentionConfig {
            retention: chrono::Duration::milliseconds(1),
            ..Default::default()
        },
    );
    assert!(changed.prune_once().await.is_err());
    for sql in [
        "DELETE FROM outbox_event_retention_policy",
        "UPDATE outbox_event_retention_policy SET delivered_retention_ms = NULL",
        "UPDATE outbox_event_retention_policy SET delivered_retention_ms = 0",
        "INSERT INTO outbox_event_retention_policy (id) VALUES (1) ON CONFLICT (id) DO NOTHING",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
    }
    if db.get_database_backend() == DatabaseBackend::Sqlite {
        for sql in [
            "INSERT OR REPLACE INTO outbox_event_retention_policy VALUES (1, 1, NULL)",
            "UPDATE outbox_event_retention_policy SET delivered_retention_ms = 1.5",
        ] {
            assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
        }
    } else {
        assert!(
            db.execute_unprepared("TRUNCATE outbox_event_retention_policy")
                .await
                .is_err()
        );
    }
    // Coordinated maintenance changes the durable policy, not local config.
    db.execute_unprepared(
        "UPDATE outbox_event_retention_policy SET delivered_retention_ms = 1 WHERE id = 1",
    )
    .await?;
    assert!(retention.prune_once().await.is_err());
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    assert_eq!(changed.prune_once().await?.pruned, 1);
    Ok(())
}

#[tokio::test]
async fn sqlite_durable_event_retention_policy() -> TestResult<()> {
    let db = setup_sqlite_db().await?;
    assert_durable_event_retention_policy(&db).await
}

#[tokio::test]
async fn postgres_durable_event_retention_policy() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }
    assert_durable_event_retention_policy(&db).await
}

#[tokio::test]
async fn postgres_retention_policy_writer_fences_direct_delete_without_waiting() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }

    let schema = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT current_schema() AS schema_name",
        ))
        .await?
        .expect("schema")
        .try_get::<String>("", "schema_name")?;
    assert!(schema.starts_with("rustok_outbox_test_"));
    assert!(
        schema
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    );
    let database_url = std::env::var("RUSTOK_OUTBOX_TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))?;
    let mut options = ConnectOptions::new(database_url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let second = Database::connect(options).await?;
    second
        .execute_unprepared(&format!(r#"SET search_path TO "{schema}""#))
        .await?;

    let event = seed_event(&db).await?;
    let relay = OutboxRelay::new(db.clone(), Arc::new(MockTransport::default()));
    assert_eq!(relay.process_pending_once(None).await?, 1);
    let retention = rustok_outbox::OutboxRetention::new(db.clone());
    assert_eq!(retention.prune_once().await?.pruned, 0);
    let writer = db.begin().await?;
    writer.execute_unprepared(
        "UPDATE outbox_event_retention_policy SET delivered_retention_ms = 5184000000 WHERE id = 1"
    ).await?;
    let denied = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        second.execute_unprepared("DELETE FROM sys_events"),
    )
    .await
    .expect("direct DELETE must not wait on the retention policy writer");
    assert!(denied.is_err());
    writer.commit().await?;
    assert!(
        second
            .execute_unprepared("DELETE FROM sys_events")
            .await
            .is_err(),
        "the committed sixty-day window still holds the fresh event"
    );
    assert!(
        retention.prune_once().await.is_err(),
        "old thirty-day configuration"
    );
    assert_eq!(
        rustok_outbox::OutboxRetention::new(second.clone())
            .with_config(rustok_outbox::OutboxRetentionConfig {
                retention: chrono::Duration::days(60),
                ..Default::default()
            },)
            .prune_once()
            .await?
            .pruned,
        0
    );
    assert!(
        entity::Entity::find_by_id(event.id)
            .one(&second)
            .await?
            .is_some()
    );
    Ok(())
}

#[tokio::test]
async fn postgres_retention_skips_locked_delivered_and_failed_events() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }

    let schema = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT current_schema() AS schema_name",
        ))
        .await?
        .expect("schema")
        .try_get::<String>("", "schema_name")?;
    assert!(schema.starts_with("rustok_outbox_test_"));
    assert!(
        schema
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    );
    let database_url = std::env::var("RUSTOK_OUTBOX_TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))?;
    let mut options = ConnectOptions::new(database_url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let second = Database::connect(options).await?;
    second
        .execute_unprepared(&format!(r#"SET search_path TO "{schema}""#))
        .await?;

    let target = Arc::new(MockTransport::default());
    for _ in 0..2 {
        seed_event(&db).await?;
    }
    for _ in 0..2 {
        let event = seed_event(&db).await?;
        target.fail_n_times_for(event.id, 1).await;
    }
    let relay = OutboxRelay::new(db.clone(), target).with_config(RelayConfig {
        max_attempts: 1,
        ..Default::default()
    });
    assert_eq!(relay.process_pending_once(None).await?, 4);
    let delivered = entity::Entity::find()
        .filter(entity::Column::Status.eq(SysEventStatus::Dispatched))
        .order_by_asc(entity::Column::DispatchedAt)
        .order_by_asc(entity::Column::Id)
        .all(&db)
        .await?;
    let failed = entity::Entity::find()
        .filter(entity::Column::Status.eq(SysEventStatus::Failed))
        .order_by_asc(entity::Column::CreatedAt)
        .order_by_asc(entity::Column::Id)
        .all(&db)
        .await?;
    assert_eq!(delivered.len(), 2);
    assert_eq!(failed.len(), 2);
    tokio::time::sleep(std::time::Duration::from_millis(10)).await;

    let locker = db.begin().await?;
    locker
        .query_all_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT id FROM sys_events WHERE id IN ($1, $2) FOR UPDATE",
            [delivered[0].id.into(), failed[0].id.into()],
        ))
        .await?;
    let retention = rustok_outbox::OutboxRetention::new(second.clone()).with_config(
        rustok_outbox::OutboxRetentionConfig {
            retention: chrono::Duration::milliseconds(1),
            failed_retention: Some(chrono::Duration::milliseconds(1)),
            batch_size: 1,
            ..Default::default()
        },
    );
    let result =
        tokio::time::timeout(std::time::Duration::from_secs(2), retention.prune_once()).await;
    locker.rollback().await?;
    let report =
        result.expect("retention must skip locked rows instead of holding shared fences")?;
    assert_eq!((report.pruned, report.pruned_failed), (1, 1));
    for rows in [&delivered, &failed] {
        assert!(
            entity::Entity::find_by_id(rows[0].id)
                .one(&second)
                .await?
                .is_some()
        );
        assert!(
            entity::Entity::find_by_id(rows[1].id)
                .one(&second)
                .await?
                .is_none()
        );
    }
    // The remaining events have durable attempts and checkpoints. Add
    // consumer ACKs so all three cascading child relations are exercised.
    let consumer = OutboxConsumer::new(db.clone());
    let key = "retention.cascade";
    consumer
        .register_required_event_types(key, &[delivered[0].event_type.clone()])
        .await?;
    for event in [&delivered[0], &failed[0]] {
        consumer.acknowledge_existing(key, event.id).await?;
    }
    // The incremental installer must restore the fence on an already
    // populated schema, and reinstallation must remain idempotent.
    let manager = SchemaManager::new(&db);
    rustok_outbox::migration::drop_outbox_delete_lock_fence(&manager).await?;
    rustok_outbox::migration::create_outbox_delete_lock_fence(&manager).await?;
    rustok_outbox::migration::create_outbox_delete_lock_fence(&manager).await?;
    for (table, parent_column) in [
        ("outbox_dispatch_attempts", "event_id"),
        ("outbox_delivery_checkpoints", "event_id"),
        ("sys_event_consumer_receipts", "outbox_event_id"),
    ] {
        let locker = db.begin().await?;
        let rows = locker
            .query_all_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                format!(
                    "SELECT {parent_column} FROM {table} WHERE {parent_column} = $1 FOR UPDATE"
                ),
                [delivered[0].id.into()],
            ))
            .await?;
        assert!(!rows.is_empty(), "{table}");
        let denied =
            tokio::time::timeout(std::time::Duration::from_secs(2), retention.prune_once()).await;
        let direct = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            second.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "DELETE FROM sys_events WHERE id = $1",
                [delivered[0].id.into()],
            )),
        )
        .await;
        locker.rollback().await?;
        assert!(
            denied
                .expect("retention must not wait on locked cascade rows")
                .is_err(),
            "{table}"
        );
        assert!(
            direct
                .expect("direct DELETE must not wait on locked cascade rows")
                .is_err(),
            "{table}"
        );
        for event in [&delivered[0], &failed[0]] {
            assert_eq!(
                entity::Entity::find_by_id(event.id)
                    .one(&second)
                    .await?
                    .as_ref(),
                Some(event)
            );
        }
    }
    for table in [
        "sys_events",
        "outbox_dispatch_attempts",
        "outbox_delivery_checkpoints",
        "sys_event_consumer_receipts",
    ] {
        let locker = db.begin().await?;
        locker
            .execute_unprepared(&format!("LOCK TABLE {table} IN SHARE MODE"))
            .await?;
        let denied =
            tokio::time::timeout(std::time::Duration::from_secs(2), retention.prune_once()).await;
        locker.rollback().await?;
        assert!(
            denied
                .expect("retention must not wait on cascade relation write admission")
                .is_err(),
            "{table}"
        );
        assert!(
            entity::Entity::find_by_id(delivered[0].id)
                .one(&second)
                .await?
                .is_some()
        );
    }
    // Direct DELETE can already own the source row while the earlier
    // retention policy relation or a later history relation is fenced.
    for sql in [
        "LOCK TABLE outbox_event_retention_policy IN ACCESS EXCLUSIVE MODE",
        "LOCK TABLE sys_event_consumers IN ACCESS EXCLUSIVE MODE",
        "LOCK TABLE outbox_dispatch_attempts IN SHARE MODE",
        "LOCK TABLE outbox_delivery_checkpoints IN SHARE MODE",
        "LOCK TABLE sys_event_consumer_receipts IN SHARE MODE",
        "LOCK TABLE outbox_event_identities IN ACCESS EXCLUSIVE MODE",
        "LOCK TABLE outbox_temporal_clock IN ACCESS EXCLUSIVE MODE",
    ] {
        let locker = db.begin().await?;
        locker.execute_unprepared(sql).await?;
        let denied = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            second.execute_raw(Statement::from_sql_and_values(
                DatabaseBackend::Postgres,
                "DELETE FROM sys_events WHERE id = $1",
                [delivered[0].id.into()],
            )),
        )
        .await;
        locker.rollback().await?;
        assert!(
            denied
                .expect("direct DELETE must not wait on a late relation")
                .is_err(),
            "{sql}"
        );
        assert_eq!(
            entity::Entity::find_by_id(delivered[0].id)
                .one(&second)
                .await?
                .as_ref(),
            Some(&delivered[0])
        );
    }
    let removed = second
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "DELETE FROM sys_events WHERE id = $1",
            [delivered[0].id.into()],
        ))
        .await?;
    assert_eq!(removed.rows_affected(), 1);
    let report = retention.prune_once().await?;
    assert_eq!((report.pruned, report.pruned_failed), (0, 1));
    for event in [&delivered[0], &failed[0]] {
        assert!(
            entity::Entity::find_by_id(event.id)
                .one(&second)
                .await?
                .is_none()
        );
    }
    Ok(())
}

async fn assert_replay_audit_obligation(db: &DatabaseConnection) -> TestResult<()> {
    use rustok_outbox::{
        idempotency::{self, Admission, OwnerOperationScope},
        replay_audit,
    };
    let manager = SchemaManager::new(db);
    rustok_outbox::migration::drop_outbox_replay_audit_obligation(&manager).await?;
    rustok_outbox::migration::create_outbox_replay_audit_obligation(&manager).await?;
    rustok_outbox::migration::create_outbox_replay_audit_obligation(&manager).await?;
    RelayConfig::default()
        .verify_execution_admission(db)
        .await?;
    let event = seed_event(db).await?;
    entity::Entity::update_many()
        .filter(entity::Column::Id.eq(event.id))
        .set(entity::ActiveModel {
            claimed_by: Set(Some("replay-obligation".into())),
            claimed_at: Set(Some(rustok_outbox_storage::database_now(db).await?)),
            ..Default::default()
        })
        .exec(db)
        .await?;
    db.execute_unprepared("UPDATE sys_events SET status = 'failed', retry_count = 1, last_error = 'failed', claimed_by = NULL, claimed_at = NULL").await?;
    let before = entity::Entity::find_by_id(event.id).one(db).await?;
    let requeue = "UPDATE sys_events SET status = 'pending', retry_count = 0, last_error = NULL, replay_generation = replay_generation + 1";
    let txn = db.begin().await?;
    assert_eq!(txn.execute_unprepared(requeue).await?.rows_affected(), 1);
    assert!(
        txn.commit().await.is_err(),
        "unaudited requeue must not commit"
    );
    assert_eq!(entity::Entity::find_by_id(event.id).one(db).await?, before);

    let actor = Uuid::new_v4();
    let lease = match idempotency::admit(
        db,
        OwnerOperationScope::Tenant(event.tenant_id),
        "outbox",
        "replay-obligation",
        "dlq-replay",
        &replay_audit::request(event.id, actor, None, 0),
    )
    .await
    .unwrap()
    {
        Admission::Run(lease) => lease,
        _ => panic!("fresh receipt"),
    };
    let txn = db.begin().await?;
    idempotency::lock_current(&txn, lease).await.unwrap();
    txn.execute_unprepared(requeue).await?;
    for sql in [
        "UPDATE outbox_replay_obligations SET replay_generation = 1",
        "DELETE FROM outbox_replay_obligations",
    ] {
        let nested = txn.begin().await?;
        assert!(nested.execute_unprepared(sql).await.is_err(), "{sql}");
        nested.rollback().await?;
    }
    let audit = replay_audit::append(
        &txn,
        lease,
        replay_audit::ReplayAuditIdentity {
            operation_id: lease.operation_id,
            event_id: event.id,
            tenant_id: event.tenant_id,
            actor_id: actor,
            client_id: None,
            generation: 0,
        },
    )
    .await?;
    idempotency::complete(
        &txn,
        lease,
        &serde_json::json!({"id": event.id, "status": "requeued"}),
    )
    .await
    .unwrap();
    replay_audit::verify(&txn, &audit).await?;
    txn.commit().await?;
    assert_eq!(
        entity::Entity::find_by_id(event.id)
            .one(db)
            .await?
            .expect("event")
            .status,
        SysEventStatus::Pending
    );
    let count = db.query_one_raw(Statement::from_string(db.get_database_backend(),
        "SELECT COUNT(*) AS count FROM outbox_replay_obligations o JOIN outbox_dlq_replay_audit a ON a.event_id = o.event_id AND a.replay_generation = o.replay_generation"
    )).await?.expect("count").try_get::<i64>("", "count")?;
    assert_eq!(count, 1);
    Ok(())
}

#[tokio::test]
async fn sqlite_replay_requires_atomic_audit() -> TestResult<()> {
    let db = setup_sqlite_db().await?;
    assert_replay_audit_obligation(&db).await
}

#[tokio::test]
async fn postgres_replay_requires_atomic_audit() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }
    assert_replay_audit_obligation(&db).await
}

async fn assert_event_clock_fence(db: &DatabaseConnection) -> TestResult<()> {
    let manager = SchemaManager::new(db);
    rustok_outbox::migration::drop_outbox_event_clock_fence(&manager).await?;
    rustok_outbox::migration::create_outbox_event_clock_fence(&manager).await?;
    rustok_outbox::migration::create_outbox_event_clock_fence(&manager).await?;

    RelayConfig::default()
        .verify_execution_admission(db)
        .await?;
    let (now_ms, stamp, clock_guard) = match db.get_database_backend() {
        DatabaseBackend::Postgres => (
            "CAST(FLOOR(EXTRACT(EPOCH FROM clock_timestamp()) * 1000) AS BIGINT)",
            "clock_timestamp()",
            "DROP TRIGGER outbox_temporal_clock_guard ON outbox_temporal_clock",
        ),
        DatabaseBackend::Sqlite => (
            "CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)",
            "strftime('%Y-%m-%dT%H:%M:%f+00:00','now')",
            "DROP TRIGGER outbox_temporal_clock_guard",
        ),
        _ => unreachable!(),
    };
    let event = seed_event(db).await?;
    let before = entity::Entity::find_by_id(event.id)
        .one(db)
        .await?
        .expect("event");
    let insert = |id: Uuid, created_at: &str| {
        format!(
            "INSERT INTO sys_events (id, tenant_id, event_type, schema_version, payload, status, retry_count, created_at) SELECT '{id}', tenant_id, event_type, schema_version, payload, 'pending', 0, {created_at} FROM sys_events WHERE status = 'pending' AND claimed_by IS NULL"
        )
    };
    let new_id = Uuid::new_v4();
    let sql = insert(new_id, stamp);
    let txn = db.begin().await?;
    assert_eq!(txn.execute_unprepared(&sql).await?.rows_affected(), 1);
    txn.rollback().await?;
    let error = db
        .execute_unprepared(&insert(new_id, "'2099-01-01T00:00:00+00:00'"))
        .await
        .expect_err("future creation timestamp");
    assert!(
        error
            .to_string()
            .contains("invalid outbox event creation time"),
        "{error}"
    );

    // Check an unclaimed ACK, then prepare a terminal row for replay.
    let ack = format!(
        "UPDATE sys_events SET status = 'dispatched', dispatched_at = {stamp} WHERE status = 'pending' AND claimed_by IS NULL"
    );
    let txn = db.begin().await?;
    assert_eq!(txn.execute_unprepared(&ack).await?.rows_affected(), 1);
    txn.rollback().await?;
    let claimed = seed_event(db).await?;
    entity::Entity::update_many()
        .filter(entity::Column::Id.eq(claimed.id))
        .set(entity::ActiveModel {
            claimed_by: Set(Some("clock-release".into())),
            claimed_at: Set(Some(rustok_outbox_storage::database_now(db).await?)),
            ..Default::default()
        })
        .exec(db)
        .await?;
    let failed = seed_event(db).await?;
    entity::Entity::update_many()
        .filter(entity::Column::Id.eq(failed.id))
        .set(entity::ActiveModel {
            claimed_by: Set(Some("clock-failed".into())),
            claimed_at: Set(Some(rustok_outbox_storage::database_now(db).await?)),
            ..Default::default()
        })
        .exec(db)
        .await?;
    db.execute_unprepared("UPDATE sys_events SET status = 'failed', retry_count = 1, last_error = 'invalid envelope', claimed_by = NULL, claimed_at = NULL WHERE claimed_by = 'clock-failed'").await?;
    let release = "UPDATE sys_events SET claimed_by = NULL, claimed_at = NULL WHERE claimed_by = 'clock-release'";
    let fail = "UPDATE sys_events SET status = 'failed', retry_count = 1, last_error = 'invalid envelope', claimed_by = NULL, claimed_at = NULL WHERE claimed_by = 'clock-release'";
    let replay = "UPDATE sys_events SET status = 'pending', retry_count = 0, last_error = NULL, replay_generation = replay_generation + 1 WHERE status = 'failed'";
    for sql in [release, fail, replay] {
        let txn = db.begin().await?;
        assert_eq!(
            txn.execute_unprepared(sql).await?.rows_affected(),
            1,
            "{sql}"
        );
        txn.rollback().await?;
    }

    // Model a backwards wall clock without changing the historical events.
    db.execute_unprepared(clock_guard).await?;
    db.execute_unprepared(&format!(
        "UPDATE outbox_temporal_clock SET high_water_ms = {now_ms} + 600000 WHERE id = 1"
    ))
    .await?;
    rustok_outbox::migration::create_outbox_temporal_clock_integrity(&manager).await?;
    let insert = insert(new_id, stamp);
    for sql in [insert.as_str(), ack.as_str(), release, fail, replay] {
        let error = db
            .execute_unprepared(sql)
            .await
            .expect_err("clock regression must reject event write");
        assert!(
            error
                .to_string()
                .contains("event clock is behind its durable floor"),
            "{sql}: {error}"
        );
    }
    // A genuine no-op is not a state transition. The existing immutable
    // envelope and state guards remain active.
    db.execute_unprepared("UPDATE sys_events SET retry_count = retry_count")
        .await?;
    assert_eq!(
        entity::Entity::find_by_id(event.id).one(db).await?,
        Some(before)
    );
    assert!(entity::Entity::find_by_id(new_id).one(db).await?.is_none());
    assert_eq!(
        entity::Entity::find_by_id(failed.id)
            .one(db)
            .await?
            .expect("failed")
            .status,
        SysEventStatus::Failed
    );
    assert_eq!(
        entity::Entity::find_by_id(claimed.id)
            .one(db)
            .await?
            .expect("claimed")
            .claimed_by
            .as_deref(),
        Some("clock-release")
    );
    Ok(())
}

#[tokio::test]
async fn sqlite_event_clock_fence_rejects_regression() -> TestResult<()> {
    let db = setup_sqlite_db().await?;
    assert_event_clock_fence(&db).await
}

#[tokio::test]
async fn postgres_event_clock_fence_rejects_regression() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }
    assert_event_clock_fence(&db).await
}

async fn assert_receipt_admission_clock_fence(db: &DatabaseConnection) -> TestResult<()> {
    use rustok_outbox::idempotency::{self, Admission, OwnerOperationScope};

    let manager = SchemaManager::new(db);
    rustok_outbox::migration::drop_outbox_receipt_and_admission_clock_fence(&manager).await?;
    rustok_outbox::migration::create_outbox_receipt_and_admission_clock_fence(&manager).await?;
    rustok_outbox::migration::create_outbox_receipt_and_admission_clock_fence(&manager).await?;

    RelayConfig::default()
        .verify_execution_admission(db)
        .await?;
    let event = seed_event(db).await?;
    let consumer = rustok_outbox::OutboxConsumer::new(db.clone());
    consumer
        .register_required_event_types("clock-ack", std::slice::from_ref(&event.event_type))
        .await?;
    consumer
        .register_required_event_types("clock-retire", std::slice::from_ref(&event.event_type))
        .await?;
    consumer
        .acknowledge_existing("clock-retire", event.id)
        .await?;
    match idempotency::admit(
        db,
        OwnerOperationScope::Platform,
        "clock-owner",
        "existing",
        "write",
        &serde_json::json!({"request": true}),
    )
    .await
    .unwrap()
    {
        Admission::Run(_) => {}
        _ => panic!("fresh receipt"),
    };

    let backend = db.get_database_backend();
    let (now_ms, clock_guard) = match backend {
        DatabaseBackend::Postgres => (
            "CAST(FLOOR(EXTRACT(EPOCH FROM clock_timestamp()) * 1000) AS BIGINT)",
            "DROP TRIGGER outbox_temporal_clock_guard ON outbox_temporal_clock",
        ),
        DatabaseBackend::Sqlite => (
            "CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)",
            "DROP TRIGGER outbox_temporal_clock_guard",
        ),
        _ => panic!("unsupported test backend"),
    };
    let waiter = Uuid::new_v4();
    db.execute_unprepared(&format!(
        "INSERT INTO outbox_admission_waiters (ticket, incarnation, expires_at_ms) VALUES (1, '{waiter}', {now_ms} + 3000)"
    )).await?;
    // Use a real persisted timestamp/UUID representation on both engines.
    // These are otherwise-valid DML statements; prove that first with
    // individual rollback transactions before injecting clock regression.
    let writes = [
        format!(
            "INSERT INTO owner_operation_receipts (id, scope_key, owner_slug, idempotency_key, operation, request_hash, lease_token, status, created_at, updated_at) SELECT '{}', scope_key, owner_slug, 'new', operation, request_hash, '{}', 'processing', created_at, created_at FROM owner_operation_receipts WHERE owner_slug = 'clock-owner' AND idempotency_key = 'existing'",
            Uuid::new_v4(), Uuid::new_v4(),
        ),
        format!(
            "UPDATE owner_operation_receipts SET status = 'released', lease_token = '{}' WHERE owner_slug = 'clock-owner' AND idempotency_key = 'existing'",
            Uuid::new_v4(),
        ),
        "INSERT INTO sys_event_consumers (event_type, consumer_key, created_at) SELECT event_type, 'clock-new', created_at FROM sys_event_consumers WHERE consumer_key = 'clock-ack'".to_string(),
        "DELETE FROM sys_event_consumers WHERE consumer_key = 'clock-retire'".to_string(),
        "INSERT INTO sys_event_consumer_receipts (outbox_event_id, consumer_key, event_type, acknowledged_at) SELECT id, 'clock-ack', event_type, created_at FROM sys_events".to_string(),
        format!(
            "INSERT INTO outbox_admission_waiters (ticket, incarnation, expires_at_ms) VALUES (2, '{}', {now_ms} + 3000)",
            Uuid::new_v4(),
        ),
        format!("UPDATE outbox_admission_waiters SET expires_at_ms = {now_ms} + 4000 WHERE ticket = 1"),
    ];
    for sql in &writes {
        let txn = db.begin().await?;
        assert_eq!(
            txn.execute_unprepared(sql).await?.rows_affected(),
            1,
            "{sql}"
        );
        txn.rollback().await?;
    }

    // Fault injection: a floor from the future models a wall-clock rollback.
    // Reinstall the real monotonicity guard without resetting that floor.
    db.execute_unprepared(clock_guard).await?;
    db.execute_unprepared(&format!(
        "UPDATE outbox_temporal_clock SET high_water_ms = {now_ms} + 600000 WHERE id = 1"
    ))
    .await?;
    rustok_outbox::migration::create_outbox_temporal_clock_integrity(&manager).await?;
    for sql in &writes {
        let error = db
            .execute_unprepared(sql)
            .await
            .expect_err("clock regression must reject DML");
        assert!(
            error
                .to_string()
                .contains("receipt/admission clock is behind its durable floor"),
            "{sql}: {error}"
        );
    }
    // A waiter may still withdraw without relying on a time decision.
    assert_eq!(
        db.execute_unprepared("DELETE FROM outbox_admission_waiters WHERE ticket = 1")
            .await?
            .rows_affected(),
        1,
    );
    Ok(())
}

#[tokio::test]
async fn sqlite_receipt_admission_clock_fence_rejects_regression() -> TestResult<()> {
    let db = setup_sqlite_db().await?;
    assert_receipt_admission_clock_fence(&db).await
}

#[tokio::test]
async fn postgres_receipt_admission_clock_fence_rejects_regression() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }
    assert_receipt_admission_clock_fence(&db).await
}

#[tokio::test]
async fn postgres_owner_receipt_integrity_and_retention_lock_order() -> TestResult<()> {
    use rustok_outbox::idempotency::{self, Admission, OwnerOperationScope};
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }
    let schema = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT current_schema() AS schema_name",
        ))
        .await?
        .expect("schema")
        .try_get::<String>("", "schema_name")?;
    assert!(schema.starts_with("rustok_outbox_test_"));
    assert!(
        schema
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    );
    let database_url = std::env::var("RUSTOK_OUTBOX_TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))?;
    let mut options = ConnectOptions::new(database_url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let second = Database::connect(options).await?;
    second
        .execute_unprepared(&format!(r#"SET search_path TO "{schema}""#))
        .await?;

    let scope = OwnerOperationScope::Tenant(Uuid::new_v4());
    let request = serde_json::json!({"request": true});
    let lease = match idempotency::admit(&db, scope, "owner", "terminal", "write", &request)
        .await
        .unwrap()
    {
        Admission::Run(lease) => lease,
        _ => panic!("fresh receipt"),
    };
    let pending = match idempotency::admit(&db, scope, "owner", "nonterminal", "write", &request)
        .await
        .unwrap()
    {
        Admission::Run(lease) => lease,
        _ => panic!("fresh receipt"),
    };
    assert!(
        db.execute_unprepared("DELETE FROM owner_operation_receipts")
            .await
            .is_err()
    );
    assert!(
        db.execute_unprepared("UPDATE owner_operation_receipts SET request_hash = repeat('a', 64)")
            .await
            .is_err()
    );
    let completion_txn = db.begin().await.unwrap();
    idempotency::complete(&completion_txn, lease, &serde_json::json!({"ok": true}))
        .await
        .unwrap();
    completion_txn.commit().await.unwrap();
    idempotency::release_retryable(
        &db,
        pending,
        &rustok_api::PortError::unavailable("test.retry", "retry"),
    )
    .await
    .unwrap();

    for sql in [
        "UPDATE owner_operation_receipts SET response_json = '{}' WHERE status = 'completed'",
        "UPDATE owner_operation_receipts SET completed_at = completed_at - interval '1 day' WHERE status = 'completed'",
        "UPDATE owner_operation_receipts SET status = 'processing' WHERE status = 'completed'",
        "TRUNCATE owner_operation_receipts",
        "TRUNCATE outbox_owner_receipt_retention_policy",
        "DELETE FROM owner_operation_receipts",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
    }
    idempotency::verify_receipt_retention_policy(&db, None)
        .await
        .unwrap();
    assert!(
        idempotency::prune_terminal_receipts(&db, chrono::Duration::days(1), 10)
            .await
            .is_err()
    );
    assert!(
        db.execute_unprepared("DELETE FROM owner_operation_receipts WHERE status = 'completed'")
            .await
            .is_err()
    );

    // Simulate coordinated reconfiguration. The direct DELETE obtains the
    // receipt row before its trigger sees the policy; it must not wait.
    let writer = db.begin().await?;
    writer
        .execute_unprepared(
            "UPDATE outbox_owner_receipt_retention_policy SET retention_ms = 86400000 WHERE id = 1",
        )
        .await?;
    let denied = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        second
            .execute_unprepared("DELETE FROM owner_operation_receipts WHERE status = 'completed'"),
    )
    .await
    .expect("reverse-order direct DELETE must not wait");
    assert!(denied.is_err());
    writer.commit().await?;
    let clock_blocker = db.begin().await?;
    clock_blocker
        .execute_unprepared("LOCK TABLE outbox_temporal_clock IN ACCESS EXCLUSIVE MODE")
        .await?;
    let denied = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        second
            .execute_unprepared("DELETE FROM owner_operation_receipts WHERE status = 'completed'"),
    )
    .await;
    clock_blocker.rollback().await?;
    assert!(
        denied
            .expect("direct receipt DELETE must not wait on temporal relation")
            .is_err()
    );
    assert!(
        second
            .execute_unprepared("DELETE FROM owner_operation_receipts WHERE status = 'completed'")
            .await
            .is_err()
    );
    assert!(
        idempotency::verify_receipt_retention_policy(&second, None)
            .await
            .is_err()
    );
    assert_eq!(
        idempotency::prune_terminal_receipts(&second, chrono::Duration::days(1), 10)
            .await
            .unwrap(),
        0
    );
    assert!(
        matches!(idempotency::admit(&second, scope, "owner", "terminal", "write", &request).await.unwrap(),
        Admission::Replay(value) if value == serde_json::json!({"ok": true}))
    );
    assert!(
        matches!(idempotency::admit(&second, scope, "owner", "nonterminal", "write", &request).await.unwrap(),
        Admission::Run(next) if next.operation_id == pending.operation_id && next.token != pending.token)
    );
    Ok(())
}

#[tokio::test]
async fn postgres_consumer_receipt_integrity_fences_direct_registry_and_receipt_dml()
-> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }

    let event = seed_event(&db).await?;
    let consumer = OutboxConsumer::new(db.clone());
    let key = "consumer.database-guard";
    consumer
        .register_required_event_types(key, std::slice::from_ref(&event.event_type))
        .await?;

    assert!(
        db.execute_unprepared("UPDATE sys_event_consumers SET created_at = CURRENT_TIMESTAMP")
            .await
            .is_err(),
        "registry identity/history cannot be rewritten"
    );
    assert!(
        db.execute_unprepared(&format!(
            "DELETE FROM sys_event_consumers WHERE consumer_key = '{key}'"
        ))
        .await
        .is_err(),
        "raw SQL cannot retire an unacknowledged consumer"
    );
    assert!(
        db.execute_unprepared("TRUNCATE sys_event_consumers")
            .await
            .is_err()
    );

    let forged_unregistered = format!(
        "INSERT INTO sys_event_consumer_receipts (outbox_event_id, consumer_key, event_type, acknowledged_at) VALUES ('{}', 'unregistered.consumer', '{}', CURRENT_TIMESTAMP)",
        event.id, event.event_type,
    );
    let forged_wrong_type = format!(
        "INSERT INTO sys_event_consumer_receipts (outbox_event_id, consumer_key, event_type, acknowledged_at) VALUES ('{}', '{key}', 'wrong.event', CURRENT_TIMESTAMP)",
        event.id,
    );
    assert!(db.execute_unprepared(&forged_unregistered).await.is_err());
    assert!(db.execute_unprepared(&forged_wrong_type).await.is_err());

    consumer.acknowledge_existing(key, event.id).await?;
    assert!(
        db.execute_unprepared("UPDATE sys_event_consumer_receipts SET event_type = 'wrong.event'")
            .await
            .is_err(),
        "terminal ACK identity is immutable"
    );
    assert!(
        db.execute_unprepared("DELETE FROM sys_event_consumer_receipts")
            .await
            .is_err(),
        "receipt deletion is reserved for source-event retention"
    );
    assert!(
        db.execute_unprepared("TRUNCATE sys_event_consumer_receipts")
            .await
            .is_err()
    );

    let retired = db
        .execute_unprepared(&format!(
            "DELETE FROM sys_event_consumers WHERE consumer_key = '{key}'"
        ))
        .await?;
    assert_eq!(
        retired.rows_affected(),
        1,
        "a fully drained registration may retire"
    );
    let count = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS count FROM sys_event_consumer_receipts",
        ))
        .await?
        .expect("receipt count")
        .try_get::<i64>("", "count")?;
    assert_eq!(
        count, 1,
        "retirement preserves historical terminal receipts"
    );
    Ok(())
}

#[tokio::test]
async fn sqlite_event_envelope_and_consumer_hold_are_immutable() -> TestResult<()> {
    let db = setup_sqlite_db().await?;
    assert_event_envelope_integrity(&db).await
}

#[tokio::test]
async fn postgres_event_envelope_and_consumer_hold_are_immutable() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }
    assert_event_envelope_integrity(&db).await
}

#[tokio::test]
async fn post_acceptance_validation_failure_retries_original_identity() -> TestResult<()> {
    let db = setup_sqlite_db().await?;
    assert_dispatch_attempt_history(&db).await
}

#[tokio::test]
async fn postgres_dispatch_attempt_history_and_retention() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }
    assert_dispatch_attempt_history(&db).await
}

async fn assert_dispatch_attempt_history(db: &DatabaseConnection) -> TestResult<()> {
    let event = seed_event(db).await?;
    let transport = Arc::new(AcceptedThenLocalFailure {
        accepted: Mutex::new(Vec::new()),
    });
    let relay = OutboxRelay::new(db.clone(), transport.clone()).with_config(RelayConfig {
        max_attempts: 3,
        backoff_base: std::time::Duration::from_millis(1),
        backoff_max: std::time::Duration::from_millis(2),
        ..Default::default()
    });
    assert_eq!(relay.process_pending_once(None).await?, 1);
    let row = entity::Entity::find_by_id(event.id)
        .one(db)
        .await?
        .expect("event");
    assert_eq!(row.status, SysEventStatus::Pending);
    assert_eq!(row.retry_count, 1);
    assert_eq!(relay.metrics().dlq_total, 0);
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    assert_eq!(relay.process_pending_once(None).await?, 1);
    let row = entity::Entity::find_by_id(event.id)
        .one(db)
        .await?
        .expect("event");
    assert_eq!(row.status, SysEventStatus::Dispatched);
    assert_eq!(*transport.accepted.lock().await, vec![event.id, event.id]);
    async fn count_state(db: &DatabaseConnection, state: &str) -> TestResult<i64> {
        let sql = match state {
            "confirmed" => {
                "SELECT COUNT(*) AS count FROM outbox_dispatch_attempts WHERE state = 'confirmed'"
            }
            "uncertain" => {
                "SELECT COUNT(*) AS count FROM outbox_dispatch_attempts WHERE state = 'uncertain'"
            }
            "open" => "SELECT COUNT(*) AS count FROM outbox_dispatch_attempts WHERE state = 'open'",
            _ => unreachable!(),
        };
        Ok(db
            .query_one_raw(Statement::from_string(db.get_database_backend(), sql))
            .await?
            .expect("attempt count")
            .try_get("", "count")?)
    }
    assert_eq!(count_state(db, "confirmed").await?, 1);
    assert_eq!(count_state(db, "uncertain").await?, 1);
    assert_eq!(count_state(db, "open").await?, 0);
    // Closed evidence cannot be reopened or erased while its parent exists.
    for sql in [
        "UPDATE outbox_dispatch_attempts SET state = 'open', finished_at = NULL WHERE state = 'uncertain'",
        "UPDATE outbox_dispatch_attempts SET claim_token = 'forged'",
        "DELETE FROM outbox_dispatch_attempts",
        "UPDATE outbox_delivery_checkpoints SET route_key = 'other-route'",
        "DELETE FROM outbox_delivery_checkpoints",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
    }
    if db.get_database_backend() == DatabaseBackend::Postgres {
        for sql in [
            "TRUNCATE outbox_dispatch_attempts",
            "TRUNCATE outbox_delivery_checkpoints",
            "TRUNCATE sys_events CASCADE",
        ] {
            assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
        }
    } else {
        db.execute_unprepared("PRAGMA recursive_triggers = OFF")
            .await?;
        for sql in [
            "INSERT OR REPLACE INTO outbox_dispatch_attempts SELECT * FROM outbox_dispatch_attempts",
            "INSERT OR REPLACE INTO outbox_delivery_checkpoints SELECT * FROM outbox_delivery_checkpoints",
        ] {
            assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
        }
    }
    assert_eq!(count_state(db, "confirmed").await?, 1);
    assert_eq!(count_state(db, "uncertain").await?, 1);
    let retention = rustok_outbox::OutboxRetention::new(db.clone()).with_config(
        rustok_outbox::OutboxRetentionConfig {
            retention: chrono::Duration::milliseconds(1),
            ..Default::default()
        },
    );
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    assert_eq!(retention.prune_once().await?.pruned, 1);
    assert_eq!(count_state(db, "confirmed").await?, 0);
    assert_eq!(count_state(db, "uncertain").await?, 0);
    let row = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT COUNT(*) AS count FROM outbox_attempt_settlements",
        ))
        .await?
        .expect("settlement count");
    assert_eq!(row.try_get::<i64>("", "count")?, 0);
    Ok(())
}

#[tokio::test]
async fn postgres_attempt_settlement_requires_atomic_event_and_attempt_update() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }

    RelayConfig::default()
        .verify_execution_admission(&db)
        .await?;
    let event = seed_event(&db).await?;
    db.execute_unprepared(&format!(
        "UPDATE sys_events SET claimed_by = 'settlement-worker', claimed_at = clock_timestamp() WHERE id = '{}'", event.id,
    )).await?;
    db.execute_unprepared(&format!(
        "INSERT INTO outbox_delivery_checkpoints (event_id, route_key) VALUES ('{}', 'raw-route')",
        event.id,
    ))
    .await?;
    let attempt = Uuid::new_v4();
    db.execute_unprepared(&format!(
        "INSERT INTO outbox_dispatch_attempts (id, event_id, claim_token, started_at, state) VALUES ('{attempt}', '{}', 'settlement-worker', clock_timestamp(), 'open')", event.id,
    )).await?;
    let before = entity::Entity::find_by_id(event.id)
        .one(&db)
        .await?
        .expect("event");
    let release = format!(
        "UPDATE sys_events SET claimed_by = NULL, claimed_at = NULL WHERE id = '{}'",
        event.id
    );
    let fail = format!(
        "UPDATE sys_events SET status = 'failed', retry_count = retry_count + 1, last_error = 'failed', claimed_by = NULL, claimed_at = NULL WHERE id = '{}'",
        event.id
    );
    let dispatch = format!(
        "UPDATE sys_events SET status = 'dispatched', dispatched_at = clock_timestamp(), claimed_by = NULL, claimed_at = NULL WHERE id = '{}'",
        event.id
    );
    for sql in [&release, &fail, &dispatch] {
        let txn = db.begin().await?;
        assert_eq!(txn.execute_unprepared(sql).await?.rows_affected(), 1);
        let error = txn
            .commit()
            .await
            .expect_err("an open attempt cannot survive settlement");
        assert!(
            error.to_string().contains("must close its open attempt")
                || error.to_string().contains("outbox_attempt_settlement_fk"),
            "{error}"
        );
        assert_eq!(
            entity::Entity::find_by_id(event.id)
                .one(&db)
                .await?
                .as_ref(),
            Some(&before)
        );
    }

    // Direct parent settlement must prelock the attempt row and its
    // eventual write relation, not defer the conflict until child UPDATE
    // or the deferred composite foreign key at commit.
    let manager = SchemaManager::new(&db);
    rustok_outbox::migration::drop_outbox_settlement_lock_fence(&manager).await?;
    rustok_outbox::migration::create_outbox_settlement_lock_fence(&manager).await?;
    rustok_outbox::migration::create_outbox_settlement_lock_fence(&manager).await?;

    let schema = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT current_schema() AS schema_name",
        ))
        .await?
        .expect("schema")
        .try_get::<String>("", "schema_name")?;
    assert!(schema.starts_with("rustok_outbox_test_"));
    assert!(
        schema
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    );
    let database_url = std::env::var("RUSTOK_OUTBOX_TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))?;
    let mut options = ConnectOptions::new(database_url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let second = Database::connect(options).await?;
    second
        .execute_unprepared(&format!(r#"SET search_path TO "{schema}""#))
        .await?;

    for lock in [
        "LOCK TABLE outbox_dispatch_attempts IN SHARE MODE".to_string(),
        format!("SELECT 1 FROM outbox_dispatch_attempts WHERE id = '{attempt}' FOR UPDATE"),
    ] {
        let blocker = second.begin().await?;
        blocker.execute_unprepared(&lock).await?;
        for sql in [&release, &fail, &dispatch] {
            let txn = db.begin().await?;
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                txn.execute_unprepared(sql),
            )
            .await;
            let error = result
                .expect("parent settlement must not wait on the attempt")
                .expect_err("parent settlement must reject attempt contention");
            assert!(
                error.to_string().contains("could not obtain lock"),
                "{error}"
            );
            txn.rollback().await?;
        }
        blocker.rollback().await?;
        assert_eq!(
            entity::Entity::find_by_id(event.id)
                .one(&db)
                .await?
                .as_ref(),
            Some(&before),
        );
    }

    // Reject a stale snapshot even if no contention is currently visible.
    let txn = db.begin().await?;
    txn.execute_unprepared("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .await?;
    assert!(txn.execute_unprepared(&release).await.is_err());
    txn.rollback().await?;

    // The exact canonical two-statement settlement remains admissible.
    let txn = db.begin().await?;
    assert_eq!(txn.execute_unprepared(&dispatch).await?.rows_affected(), 1);
    assert_eq!(txn.execute_unprepared(&format!(
        "UPDATE outbox_dispatch_attempts SET state = 'confirmed', finished_at = clock_timestamp() WHERE id = '{attempt}'",
    )).await?.rows_affected(), 1);
    txn.commit().await?;
    let after = entity::Entity::find_by_id(event.id)
        .one(&db)
        .await?
        .expect("event");
    assert_eq!(after.status, SysEventStatus::Dispatched);
    assert!(after.claimed_by.is_none());
    Ok(())
}

// Match the native database's UUID representation in the deliberately raw
// SQL guard fixtures. A text predicate in SQLite against a BLOB UUID is a
// silent no-op and does not exercise the trigger under test.
fn fixture_uuid_sql(db: &DatabaseConnection, id: Uuid) -> String {
    match db.get_database_backend() {
        DatabaseBackend::Sqlite => format!("X'{}'", id.simple()),
        DatabaseBackend::Postgres => format!("'{id}'"),
        _ => unreachable!(),
    }
}

async fn assert_delivery_time_integrity(db: &DatabaseConnection) -> TestResult<()> {
    let config = RelayConfig {
        claim_ttl: std::time::Duration::from_secs(2),
        publish_timeout: std::time::Duration::from_millis(200),
        ..Default::default()
    };
    config.verify_execution_admission(db).await?;
    let event = seed_event(db).await?;
    let now = rustok_outbox_storage::database_now(db).await?;
    entity::Entity::update_many()
        .filter(entity::Column::Id.eq(event.id))
        .set(entity::ActiveModel {
            claimed_by: Set(Some("time-worker".into())),
            claimed_at: Set(Some(now)),
            ..Default::default()
        })
        .exec(db)
        .await?;
    db.execute_unprepared("INSERT INTO outbox_delivery_checkpoints (event_id, route_key) SELECT id, 'time-route' FROM sys_events").await?;
    for stamp in ["'2099-01-01 00:00:00+00:00'", "'invalid-time'"] {
        let sql = format!(
            "INSERT INTO outbox_dispatch_attempts (id, event_id, claim_token, started_at, state) SELECT id, id, claimed_by, {stamp}, 'open' FROM sys_events"
        );
        assert!(db.execute_unprepared(&sql).await.is_err(), "{sql}");
    }
    assert_eq!(db.execute_unprepared("INSERT INTO outbox_dispatch_attempts (id, event_id, claim_token, started_at, state) SELECT id, id, claimed_by, claimed_at, 'open' FROM sys_events").await?.rows_affected(), 1);
    db.execute_unprepared("UPDATE outbox_delivery_checkpoints SET local_required = false")
        .await?;
    for stamp in ["'2099-01-01 00:00:00+00:00'", "'invalid-time'"] {
        let sql = format!("UPDATE outbox_delivery_checkpoints SET primary_confirmed_at = {stamp}");
        assert!(db.execute_unprepared(&sql).await.is_err(), "{sql}");
    }
    // A caller cannot backdate acceptance to the intent start after expiry.
    tokio::time::sleep(std::time::Duration::from_millis(2100)).await;
    assert!(db.execute_unprepared("UPDATE outbox_delivery_checkpoints SET primary_confirmed_at = (SELECT started_at FROM outbox_dispatch_attempts)").await.is_err());
    let row = db.query_one_raw(Statement::from_string(db.get_database_backend(),
        "SELECT COUNT(*) AS count FROM outbox_delivery_checkpoints WHERE primary_confirmed_at IS NOT NULL",
    )).await?.expect("checkpoint count");
    assert_eq!(row.try_get::<i64>("", "count")?, 0);
    // Expiration must not prevent atomic closure of the old attempt.
    let txn = db.begin().await?;
    txn.execute_unprepared("UPDATE sys_events SET claimed_by = NULL, claimed_at = NULL")
        .await?;
    assert!(txn.execute_unprepared("UPDATE outbox_dispatch_attempts SET state = 'not_started', finished_at = '2099-01-01 00:00:00+00:00'").await.is_err());
    txn.rollback().await?;
    let txn = db.begin().await?;
    txn.execute_unprepared("UPDATE sys_events SET claimed_by = NULL, claimed_at = NULL")
        .await?;
    let finish = match db.get_database_backend() {
        DatabaseBackend::Postgres => "clock_timestamp()",
        DatabaseBackend::Sqlite => "strftime('%Y-%m-%dT%H:%M:%f+00:00','now')",
        _ => unreachable!(),
    };
    assert_eq!(
        txn.execute_unprepared(&format!(
            "UPDATE outbox_dispatch_attempts SET state = 'not_started', finished_at = {finish}"
        ))
        .await?
        .rows_affected(),
        1
    );
    txn.commit().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_delivery_time_rejects_future_and_expired_evidence() -> TestResult<()> {
    let db = setup_sqlite_db().await?;
    assert_delivery_time_integrity(&db).await
}

#[tokio::test]
async fn postgres_delivery_time_rejects_future_and_expired_evidence() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }
    assert_delivery_time_integrity(&db).await
}

async fn assert_attempt_accounting_integrity(db: &DatabaseConnection) -> TestResult<()> {
    RelayConfig::default()
        .verify_execution_admission(db)
        .await?;
    let event = seed_event(db).await?;
    let now = rustok_outbox_storage::database_now(db).await?;
    entity::Entity::update_many()
        .filter(entity::Column::Id.eq(event.id))
        .set(entity::ActiveModel {
            claimed_by: Set(Some("accounting-worker".into())),
            claimed_at: Set(Some(now)),
            ..Default::default()
        })
        .exec(db)
        .await?;
    db.execute_unprepared("INSERT INTO outbox_delivery_checkpoints (event_id, route_key) SELECT id, 'accounting-route' FROM sys_events").await?;
    db.execute_unprepared("INSERT INTO outbox_dispatch_attempts (id, event_id, claim_token, started_at, state) SELECT id, id, claimed_by, claimed_at, 'open' FROM sys_events").await?;
    let before = entity::Entity::find_by_id(event.id)
        .one(db)
        .await?
        .expect("event");
    let (stamp, deadline) = match db.get_database_backend() {
        DatabaseBackend::Postgres => (
            "clock_timestamp()",
            "date_trunc('milliseconds', statement_timestamp()) + interval '1 second'",
        ),
        DatabaseBackend::Sqlite => (
            "strftime('%Y-%m-%dT%H:%M:%f+00:00','now')",
            "strftime('%Y-%m-%dT%H:%M:%f+00:00','now','+1 second')",
        ),
        _ => unreachable!(),
    };
    let release = "UPDATE sys_events SET claimed_by = NULL, claimed_at = NULL";
    let retry = format!(
        "UPDATE sys_events SET claimed_by = NULL, claimed_at = NULL, retry_count = retry_count + 1, last_error = 'retry', next_attempt_at = {deadline}"
    );
    // An autocommit parent-only release or charged retry must not persist.
    for sql in [release, retry.as_str()] {
        assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
        assert_eq!(
            entity::Entity::find_by_id(event.id).one(db).await?.as_ref(),
            Some(&before)
        );
    }
    for (parent, wrong) in [(release, "uncertain"), (retry.as_str(), "not_started")] {
        let txn = db.begin().await?;
        txn.execute_unprepared(parent).await?;
        assert!(
            txn.execute_unprepared(&format!(
                "UPDATE outbox_dispatch_attempts SET state = '{wrong}', finished_at = {stamp}"
            ))
            .await
            .is_err()
        );
        txn.rollback().await?;
        assert_eq!(
            entity::Entity::find_by_id(event.id).one(db).await?.as_ref(),
            Some(&before)
        );
    }
    let txn = db.begin().await?;
    txn.execute_unprepared(&retry).await?;
    txn.execute_unprepared(&format!(
        "UPDATE outbox_dispatch_attempts SET state = 'uncertain', finished_at = {stamp}"
    ))
    .await?;
    txn.commit().await?;
    let row = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT expected_state FROM outbox_attempt_settlements",
        ))
        .await?
        .expect("settlement");
    assert_eq!(row.try_get::<String>("", "expected_state")?, "uncertain");
    let event_after = entity::Entity::find_by_id(event.id)
        .one(db)
        .await?
        .expect("event");
    assert_eq!(event_after.retry_count, 1);
    assert!(event_after.claimed_by.is_none());
    for sql in [
        "UPDATE outbox_attempt_settlements SET expected_state = 'not_started'",
        "DELETE FROM outbox_attempt_settlements",
        "INSERT INTO outbox_attempt_settlements SELECT * FROM outbox_attempt_settlements",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
    }
    if db.get_database_backend() == DatabaseBackend::Sqlite {
        assert!(db.execute_unprepared("INSERT OR REPLACE INTO outbox_attempt_settlements SELECT * FROM outbox_attempt_settlements").await.is_err());
    }
    Ok(())
}

#[tokio::test]
async fn sqlite_attempt_accounting_matches_parent_transition() -> TestResult<()> {
    let db = setup_sqlite_db().await?;
    assert_attempt_accounting_integrity(&db).await
}

#[tokio::test]
async fn postgres_attempt_accounting_matches_parent_transition() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }
    assert_attempt_accounting_integrity(&db).await
}

async fn assert_checkpoint_outcome_integrity(db: &DatabaseConnection) -> TestResult<()> {
    RelayConfig {
        backoff_base: std::time::Duration::from_millis(100),
        backoff_max: std::time::Duration::from_millis(100),
        ..Default::default()
    }
    .verify_execution_admission(db)
    .await?;
    let event = seed_event(db).await?;
    let now = rustok_outbox_storage::database_now(db).await?;
    entity::Entity::update_many()
        .filter(entity::Column::Id.eq(event.id))
        .set(entity::ActiveModel {
            claimed_by: Set(Some("outcome-worker".into())),
            claimed_at: Set(Some(now)),
            ..Default::default()
        })
        .exec(db)
        .await?;
    db.execute_unprepared("INSERT INTO outbox_delivery_checkpoints (event_id, route_key) SELECT id, 'outcome-route' FROM sys_events").await?;
    db.execute_unprepared("INSERT INTO outbox_dispatch_attempts (id, event_id, claim_token, started_at, state) SELECT id, id, claimed_by, claimed_at, 'open' FROM sys_events").await?;
    db.execute_unprepared("UPDATE outbox_delivery_checkpoints SET local_required = false")
        .await?;
    // Separate the timestamps so an earlier valid completion cannot cover
    // the later committed primary confirmation.
    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    let stamp = match db.get_database_backend() {
        DatabaseBackend::Postgres => "clock_timestamp()",
        DatabaseBackend::Sqlite => "strftime('%Y-%m-%dT%H:%M:%f+00:00','now')",
        _ => unreachable!(),
    };
    db.execute_unprepared(&format!(
        "UPDATE outbox_delivery_checkpoints SET primary_confirmed_at = {stamp}"
    ))
    .await?;
    let receipt = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT attempt_id, legacy_inferred FROM outbox_primary_attempts",
        ))
        .await?
        .expect("primary attempt identity");
    assert_eq!(receipt.try_get::<Uuid>("", "attempt_id")?, event.id);
    assert!(!receipt.try_get::<bool>("", "legacy_inferred")?);
    for sql in [
        "UPDATE outbox_primary_attempts SET legacy_inferred = true",
        "DELETE FROM outbox_primary_attempts",
        "INSERT INTO outbox_primary_attempts SELECT * FROM outbox_primary_attempts",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
    }
    if db.get_database_backend() == DatabaseBackend::Sqlite {
        assert!(db.execute_unprepared("INSERT OR REPLACE INTO outbox_primary_attempts SELECT * FROM outbox_primary_attempts").await.is_err());
    }
    let before = entity::Entity::find_by_id(event.id)
        .one(db)
        .await?
        .expect("event");
    let retry_deadline = match db.get_database_backend() {
        DatabaseBackend::Postgres => {
            "date_trunc('milliseconds', statement_timestamp()) + interval '100 milliseconds'"
        }
        DatabaseBackend::Sqlite => "strftime('%Y-%m-%dT%H:%M:%f+00:00','now','+0.1 seconds')",
        _ => unreachable!(),
    };
    let release = "UPDATE sys_events SET claimed_by = NULL, claimed_at = NULL";
    let retry = format!(
        "UPDATE sys_events SET claimed_by = NULL, claimed_at = NULL, retry_count = retry_count + 1, last_error = 'local failure', next_attempt_at = {retry_deadline}"
    );
    for (parent, sql) in [
        (
            release,
            format!(
                "UPDATE outbox_dispatch_attempts SET state = 'not_started', finished_at = {stamp}"
            ),
        ),
        (
            retry.as_str(),
            "UPDATE outbox_dispatch_attempts SET state = 'uncertain', finished_at = started_at"
                .into(),
        ),
    ] {
        let txn = db.begin().await?;
        txn.execute_unprepared(parent).await?;
        let err = txn
            .execute_unprepared(&sql)
            .await
            .expect_err("checkpoint evidence must survive closure");
        assert!(
            err.to_string()
                .contains("invalidate primary confirmation evidence"),
            "{err}"
        );
        txn.rollback().await?;
        assert_eq!(
            entity::Entity::find_by_id(event.id).one(db).await?.as_ref(),
            Some(&before)
        );
    }
    let txn = db.begin().await?;
    txn.execute_unprepared(&retry).await?;
    txn.execute_unprepared(&format!(
        "UPDATE outbox_dispatch_attempts SET state = 'uncertain', finished_at = {stamp}"
    ))
    .await?;
    txn.commit().await?;
    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    // A later cancellation may reuse (but must not invalidate) the older
    // accepted interval. It does not manufacture another primary receipt.
    let now = rustok_outbox_storage::database_now(db).await?;
    entity::Entity::update_many()
        .filter(entity::Column::Id.eq(event.id))
        .set(entity::ActiveModel {
            claimed_by: Set(Some("later-worker".into())),
            claimed_at: Set(Some(now)),
            ..Default::default()
        })
        .exec(db)
        .await?;
    let id = fixture_uuid_sql(db, Uuid::new_v4());
    db.execute_unprepared(&format!("INSERT INTO outbox_dispatch_attempts (id, event_id, claim_token, started_at, state) SELECT {id}, id, claimed_by, claimed_at, 'open' FROM sys_events")).await?;
    let txn = db.begin().await?;
    txn.execute_unprepared("UPDATE sys_events SET claimed_by = NULL, claimed_at = NULL")
        .await?;
    txn.execute_unprepared(&format!("UPDATE outbox_dispatch_attempts SET state = 'not_started', finished_at = {stamp} WHERE state = 'open'")).await?;
    txn.commit().await?;
    let receipt = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT attempt_id, legacy_inferred FROM outbox_primary_attempts",
        ))
        .await?
        .expect("inherited primary attempt identity");
    assert_eq!(receipt.try_get::<Uuid>("", "attempt_id")?, event.id);
    assert!(!receipt.try_get::<bool>("", "legacy_inferred")?);
    // Reinstallation is idempotent and must not downgrade exact evidence.
    rustok_outbox::migration::create_outbox_primary_attempt_integrity(&SchemaManager::new(db))
        .await?;
    let receipt = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT attempt_id, legacy_inferred FROM outbox_primary_attempts",
        ))
        .await?
        .expect("reinstalled identity");
    assert_eq!(receipt.try_get::<Uuid>("", "attempt_id")?, event.id);
    assert!(!receipt.try_get::<bool>("", "legacy_inferred")?);
    // Simulate an upgrade from the previous schema. Unique historical
    // attribution is retained, but explicitly flagged as inferred.
    rustok_outbox::migration::drop_outbox_primary_attempt_integrity(&SchemaManager::new(db))
        .await?;
    rustok_outbox::migration::create_outbox_primary_attempt_integrity(&SchemaManager::new(db))
        .await?;
    let receipt = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT attempt_id, legacy_inferred FROM outbox_primary_attempts",
        ))
        .await?
        .expect("inferred identity");
    assert_eq!(receipt.try_get::<Uuid>("", "attempt_id")?, event.id);
    assert!(receipt.try_get::<bool>("", "legacy_inferred")?);
    Ok(())
}

#[tokio::test]
async fn sqlite_checkpoint_outcome_preserves_accepted_interval() -> TestResult<()> {
    let db = setup_sqlite_db().await?;
    assert_checkpoint_outcome_integrity(&db).await
}

#[tokio::test]
async fn postgres_checkpoint_outcome_preserves_accepted_interval() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }
    assert_checkpoint_outcome_integrity(&db).await
}

async fn assert_live_claim_integrity(db: &DatabaseConnection) -> TestResult<()> {
    RelayConfig {
        claim_ttl: std::time::Duration::from_secs(2),
        publish_timeout: std::time::Duration::from_millis(200),
        ..Default::default()
    }
    .verify_execution_admission(db)
    .await?;
    let event = seed_event(db).await?;
    let event_sql = fixture_uuid_sql(db, event.id);
    let stamp = match db.get_database_backend() {
        DatabaseBackend::Postgres => "clock_timestamp()",
        DatabaseBackend::Sqlite => "strftime('%Y-%m-%dT%H:%M:%f+00:00','now')",
        _ => unreachable!(),
    };
    let claim = |token: &str| {
        format!(
            "UPDATE sys_events SET claimed_by = '{token}', claimed_at = {stamp} WHERE id = {event_sql}"
        )
    };
    db.execute_unprepared(&claim("initial-worker")).await?;
    db.execute_unprepared(&claim("original-worker")).await?;
    db.execute_unprepared("INSERT INTO outbox_delivery_checkpoints (event_id, route_key) SELECT id, 'live-claim-route' FROM sys_events").await?;
    db.execute_unprepared("INSERT INTO outbox_dispatch_attempts (id, event_id, claim_token, started_at, state) SELECT id, id, claimed_by, claimed_at, 'open' FROM sys_events").await?;
    let before = entity::Entity::find_by_id(event.id)
        .one(db)
        .await?
        .expect("event");
    let error = db
        .execute_unprepared(&claim("premature-successor"))
        .await
        .expect_err("cannot detach live intent");
    assert!(
        error
            .to_string()
            .contains("live dispatch intent cannot rotate"),
        "{error}"
    );
    assert_eq!(
        entity::Entity::find_by_id(event.id).one(db).await?,
        Some(before)
    );

    tokio::time::sleep(std::time::Duration::from_millis(2100)).await;
    db.execute_unprepared(&claim("reclaimed-worker")).await?;
    // Older unresolved evidence does not belong to the successor.
    db.execute_unprepared(&claim("refreshed-successor")).await?;
    let row = db
        .query_one_raw(Statement::from_string(
            db.get_database_backend(),
            "SELECT claim_token, state FROM outbox_dispatch_attempts",
        ))
        .await?
        .expect("attempt");
    assert_eq!(row.try_get::<String>("", "claim_token")?, "original-worker");
    assert_eq!(row.try_get::<String>("", "state")?, "open");
    assert!(db.execute_unprepared(&format!(
        "UPDATE sys_events SET status = 'dispatched', dispatched_at = {stamp}, claimed_by = NULL, claimed_at = NULL WHERE id = {event_sql}"
    )).await.is_err());
    let txn = db.begin().await?;
    txn.execute_unprepared(&format!(
        "UPDATE sys_events SET status = 'failed', retry_count = retry_count + 1, last_error = 'interrupted', claimed_by = NULL, claimed_at = NULL WHERE id = {event_sql}"
    )).await?;
    txn.execute_unprepared(&format!(
        "UPDATE outbox_dispatch_attempts SET state = 'uncertain', finished_at = {stamp} WHERE state = 'open'"
    )).await?;
    txn.commit().await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_live_intent_claim_rotation_requires_expiry() -> TestResult<()> {
    let db = setup_sqlite_db().await?;
    assert_live_claim_integrity(&db).await
}

#[tokio::test]
async fn postgres_live_intent_claim_rotation_requires_expiry() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }
    assert_live_claim_integrity(&db).await
}

#[tokio::test]
async fn postgres_reclaimed_attempt_requires_broker_only_checkpoint() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }
    RelayConfig {
        claim_ttl: std::time::Duration::from_secs(2),
        publish_timeout: std::time::Duration::from_millis(200),
        ..Default::default()
    }
    .verify_execution_admission(&db)
    .await?;
    let event = seed_event(&db).await?;
    let attempt = Uuid::new_v4();
    db.execute_unprepared(&format!(
        "UPDATE sys_events SET claimed_by = 'original-worker', claimed_at = clock_timestamp() WHERE id = '{}'", event.id,
    )).await?;
    db.execute_unprepared(&format!(
        "INSERT INTO outbox_delivery_checkpoints (event_id, route_key) VALUES ('{}', 'raw-broker')",
        event.id,
    ))
    .await?;
    db.execute_unprepared(&format!(
        "INSERT INTO outbox_dispatch_attempts (id, event_id, claim_token, started_at, state) VALUES ('{attempt}', '{}', 'original-worker', clock_timestamp(), 'open')", event.id,
    )).await?;
    let claim = format!(
        "UPDATE sys_events SET claimed_by = 'recovery-worker', claimed_at = clock_timestamp() WHERE id = '{}'",
        event.id
    );
    let dispatch = format!(
        "UPDATE sys_events SET status = 'dispatched', dispatched_at = clock_timestamp(), claimed_by = NULL, claimed_at = NULL WHERE id = '{}'",
        event.id
    );
    // A live original intent cannot be detached, even before confirmation.
    assert!(db.execute_unprepared(&claim).await.is_err());
    // Record a primary confirmation under the original intent.
    db.execute_unprepared(&format!(
        "UPDATE outbox_delivery_checkpoints SET local_required = false WHERE event_id = '{}'",
        event.id,
    ))
    .await?;
    db.execute_unprepared(&format!(
        "UPDATE outbox_delivery_checkpoints SET primary_confirmed_at = clock_timestamp() WHERE event_id = '{}'", event.id,
    )).await?;
    assert!(db.execute_unprepared(&claim).await.is_err());
    tokio::time::sleep(std::time::Duration::from_millis(2100)).await;
    db.execute_unprepared(&claim).await?;
    let txn = db.begin().await?;
    assert_eq!(txn.execute_unprepared(&dispatch).await?.rows_affected(), 1);
    assert_eq!(txn.execute_unprepared(&format!(
        "UPDATE outbox_dispatch_attempts SET state = 'confirmed', finished_at = clock_timestamp() WHERE id = '{attempt}'",
    )).await?.rows_affected(), 1);
    txn.commit().await?;
    let after = entity::Entity::find_by_id(event.id)
        .one(&db)
        .await?
        .expect("event");
    assert_eq!(after.status, SysEventStatus::Dispatched);
    assert_eq!(after.retry_count, 0);
    Ok(())
}

#[tokio::test]
async fn postgres_trigger_schema_authority_ignores_shadow_tables() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }

    let schema = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT current_schema() AS schema_name",
        ))
        .await?
        .expect("schema")
        .try_get::<String>("", "schema_name")?;
    assert!(schema.starts_with("rustok_outbox_test_"));
    assert!(
        schema
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    );

    // Exercise the standalone installation and the migration's reversible
    // helper on the same isolated schema before the adversarial DML.
    let manager = SchemaManager::new(&db);
    rustok_outbox::migration::drop_outbox_trigger_schema_fence(&manager).await?;
    rustok_outbox::migration::create_outbox_trigger_schema_fence(&manager).await?;
    rustok_outbox::migration::create_outbox_trigger_schema_fence(&manager).await?;

    let event = seed_event(&db).await?;
    RelayConfig::default()
        .verify_execution_admission(&db)
        .await?;

    let database_url = std::env::var("RUSTOK_OUTBOX_TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))?;
    let mut options = ConnectOptions::new(database_url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let second = Database::connect(options).await?;
    second.execute_unprepared(
        "CREATE TEMP TABLE sys_events (id uuid PRIMARY KEY, status text, claimed_by text, claimed_at timestamptz)",
    ).await?;
    second
        .execute_unprepared(&format!(
            r#"SET search_path TO pg_temp, "{schema}", public"#,
        ))
        .await?;
    second.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "INSERT INTO pg_temp.sys_events VALUES ($1, 'pending', 'fake-worker', clock_timestamp())",
        [event.id.into()],
    )).await?;

    let insert = format!(
        r#"INSERT INTO "{schema}".outbox_delivery_checkpoints (event_id, route_key) VALUES ($1, 'schema-fence')"#,
    );
    let error = second
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            insert.clone(),
            [event.id.into()],
        ))
        .await
        .expect_err("a shadow claim must not authorize a real checkpoint");
    assert!(
        error
            .to_string()
            .contains("outbox route requires a pending claim"),
        "{error}"
    );

    // The real row now owns a claim, while the shadow has no rows. The
    // legitimate checkpoint must succeed despite the hostile search_path.
    second
        .execute_unprepared("DELETE FROM pg_temp.sys_events")
        .await?;
    db.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE sys_events SET claimed_by = 'real-worker', claimed_at = clock_timestamp() WHERE id = $1",
        [event.id.into()],
    )).await?;
    let inserted = second
        .execute_raw(Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            insert,
            [event.id.into()],
        ))
        .await?;
    assert_eq!(inserted.rows_affected(), 1);
    Ok(())
}

#[tokio::test]
async fn postgres_direct_child_writes_reject_late_relation_locks() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }

    let schema = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT current_schema() AS schema_name",
        ))
        .await?
        .expect("schema")
        .try_get::<String>("", "schema_name")?;
    assert!(schema.starts_with("rustok_outbox_test_"));
    assert!(
        schema
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    );
    let database_url = std::env::var("RUSTOK_OUTBOX_TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))?;
    let mut options = ConnectOptions::new(database_url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let second = Database::connect(options).await?;
    second
        .execute_unprepared(&format!(r#"SET search_path TO "{schema}""#))
        .await?;

    async fn denied(
        db: &DatabaseConnection,
        second: &DatabaseConnection,
        lock: &str,
        write: &str,
    ) -> TestResult<()> {
        let blocker = db.begin().await?;
        blocker.execute_unprepared(lock).await?;
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            second.execute_unprepared(write),
        )
        .await;
        blocker.rollback().await?;
        let error = result
            .expect("late relation acquisition must not wait")
            .expect_err("late relation acquisition must fail");
        assert!(
            error
                .to_string()
                .contains("could not obtain lock on relation"),
            "{write}: {error}"
        );
        Ok(())
    }

    let event = seed_event(&db).await?;
    let manager = SchemaManager::new(&db);
    rustok_outbox::migration::drop_outbox_relation_lock_fences(&manager).await?;
    rustok_outbox::migration::create_outbox_relation_lock_fences(&manager).await?;
    rustok_outbox::migration::create_outbox_relation_lock_fences(&manager).await?;
    RelayConfig::default()
        .verify_execution_admission(&db)
        .await?;
    db.execute_unprepared(&format!(
        "UPDATE sys_events SET claimed_by = 'raw-worker', claimed_at = clock_timestamp() WHERE id = '{}'", event.id,
    )).await?;

    let parent = "LOCK TABLE sys_events IN ACCESS EXCLUSIVE MODE";
    let checkpoint = format!(
        "INSERT INTO outbox_delivery_checkpoints (event_id, route_key) VALUES ('{}', 'raw-route')",
        event.id,
    );
    denied(&db, &second, parent, &checkpoint).await?;
    assert_eq!(
        second
            .execute_unprepared(&checkpoint)
            .await?
            .rows_affected(),
        1
    );
    let attempt = format!(
        "INSERT INTO outbox_dispatch_attempts (id, event_id, claim_token, started_at, state) VALUES ('{}', '{}', 'raw-worker', clock_timestamp(), 'open')",
        Uuid::new_v4(),
        event.id,
    );
    denied(&db, &second, parent, &attempt).await?;
    denied(
        &db,
        &second,
        "LOCK TABLE outbox_delivery_checkpoints IN ACCESS EXCLUSIVE MODE",
        &attempt,
    )
    .await?;
    assert_eq!(
        second.execute_unprepared(&attempt).await?.rows_affected(),
        1
    );
    let topology = format!(
        "UPDATE outbox_delivery_checkpoints SET local_required = false WHERE event_id = '{}'",
        event.id
    );
    denied(&db, &second, parent, &topology).await?;
    denied(
        &db,
        &second,
        "LOCK TABLE outbox_dispatch_attempts IN ACCESS EXCLUSIVE MODE",
        &topology,
    )
    .await?;
    assert_eq!(
        second.execute_unprepared(&topology).await?.rows_affected(),
        1
    );

    let consumer = OutboxConsumer::new(db.clone());
    let key = "consumer.raw-relation";
    consumer
        .register_required_event_types(key, std::slice::from_ref(&event.event_type))
        .await?;
    let ack = format!(
        "INSERT INTO sys_event_consumer_receipts (outbox_event_id, consumer_key, event_type, acknowledged_at) VALUES ('{}', '{key}', '{}', clock_timestamp())",
        event.id, event.event_type,
    );
    denied(&db, &second, parent, &ack).await?;
    denied(
        &db,
        &second,
        "LOCK TABLE sys_event_consumers IN ACCESS EXCLUSIVE MODE",
        &ack,
    )
    .await?;
    assert_eq!(second.execute_unprepared(&ack).await?.rows_affected(), 1);
    let retire = format!("DELETE FROM sys_event_consumers WHERE consumer_key = '{key}'");
    denied(
        &db,
        &second,
        "LOCK TABLE sys_event_consumer_receipts IN ACCESS EXCLUSIVE MODE",
        &retire,
    )
    .await?;
    assert_eq!(second.execute_unprepared(&retire).await?.rows_affected(), 1);

    let identity = format!(
        "INSERT INTO outbox_event_identities (event_id) VALUES ('{}')",
        event.id
    );
    denied(&db, &second, parent, &identity).await?;
    assert!(
        second.execute_unprepared(&identity).await.is_err(),
        "identity remains unique"
    );
    // The source INSERT must not wait while reserving its permanent UUID.
    let blocker = db.begin().await?;
    blocker
        .execute_unprepared("LOCK TABLE outbox_event_identities IN SHARE MODE")
        .await?;
    let result = tokio::time::timeout(std::time::Duration::from_secs(2), seed_event(&second)).await;
    blocker.rollback().await?;
    assert!(
        result
            .expect("source INSERT must not wait on identity relation")
            .is_err()
    );
    let count = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS count FROM sys_events",
        ))
        .await?
        .expect("source count")
        .try_get::<i64>("", "count")?;
    assert_eq!(count, 1, "failed reservation rolls back source INSERT");
    seed_event(&second).await?;

    // Late parent admission on invalid child deletes also fails promptly;
    // without contention the original immutability guards still reject them.
    for table in [
        "outbox_dispatch_attempts",
        "outbox_delivery_checkpoints",
        "sys_event_consumer_receipts",
    ] {
        let delete = format!("DELETE FROM {table}");
        denied(&db, &second, parent, &delete).await?;
        assert!(second.execute_unprepared(&delete).await.is_err(), "{table}");
    }
    Ok(())
}

#[tokio::test]
async fn postgres_late_owner_and_consumer_admission_reject_table_contention() -> TestResult<()> {
    use rustok_outbox::idempotency::{self, Admission, OwnerOperationScope};
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }

    let schema = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT current_schema() AS schema_name",
        ))
        .await?
        .expect("schema")
        .try_get::<String>("", "schema_name")?;
    assert!(schema.starts_with("rustok_outbox_test_"));
    assert!(
        schema
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    );
    let database_url = std::env::var("RUSTOK_OUTBOX_TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))?;
    let mut options = ConnectOptions::new(database_url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let second = Database::connect(options).await?;
    second
        .execute_unprepared(&format!(r#"SET search_path TO "{schema}""#))
        .await?;

    let event = seed_event(&db).await?;
    let consumer = OutboxConsumer::new(db.clone());
    let key = "consumer.table-fence";
    consumer
        .register_required_event_types(key, std::slice::from_ref(&event.event_type))
        .await?;
    let lease = match idempotency::admit(
        &db,
        OwnerOperationScope::Tenant(Uuid::new_v4()),
        "owner",
        "table-fence",
        "write",
        &serde_json::json!({"request": true}),
    )
    .await
    .unwrap()
    {
        Admission::Run(lease) => lease,
        _ => panic!("fresh receipt"),
    };

    for sql in [
        "LOCK TABLE sys_events IN ACCESS EXCLUSIVE MODE",
        "LOCK TABLE sys_event_consumer_receipts IN SHARE MODE",
        "LOCK TABLE outbox_temporal_clock IN ACCESS EXCLUSIVE MODE",
    ] {
        let blocker = db.begin().await?;
        blocker.execute_unprepared(sql).await?;
        let txn = second.begin().await?;
        let denied = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            OutboxConsumer::reserve_effect_in_transaction(&txn, key, event.id, &event.event_type),
        )
        .await;
        blocker.rollback().await?;
        assert!(
            denied
                .expect("late consumer ACK must not wait on a table fence")
                .is_err(),
            "{sql}"
        );
        txn.rollback().await?;
    }

    for sql in [
        "LOCK TABLE owner_operation_receipts IN SHARE MODE",
        "LOCK TABLE outbox_temporal_clock IN ACCESS EXCLUSIVE MODE",
    ] {
        let blocker = db.begin().await?;
        blocker.execute_unprepared(sql).await?;
        let txn = second.begin().await?;
        let denied = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            idempotency::lock_current(&txn, lease),
        )
        .await;
        blocker.rollback().await?;
        assert!(
            denied
                .expect("late owner receipt must not wait on a table fence")
                .is_err(),
            "{sql}"
        );
        txn.rollback().await?;
    }

    // Initial receipt admission may read through SHARE, but must not
    // wait for its later write mode while holding a temporal read fence.
    let blocker = db.begin().await?;
    blocker
        .execute_unprepared("LOCK TABLE owner_operation_receipts IN SHARE MODE")
        .await?;
    let request = serde_json::json!({"fresh": true});
    let denied = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        idempotency::admit(
            &second,
            OwnerOperationScope::Platform,
            "owner",
            "fresh-table-fence",
            "write",
            &request,
        ),
    )
    .await;
    blocker.rollback().await?;
    assert!(
        denied
            .expect("fresh receipt admission must not wait on a table fence")
            .is_err()
    );
    assert!(matches!(
        idempotency::admit(
            &second,
            OwnerOperationScope::Platform,
            "owner",
            "fresh-table-fence",
            "write",
            &request,
        )
        .await,
        Ok(Admission::Run(_))
    ));

    // A new registration must fail without waiting while the temporal
    // relation is fenced. Exact registration replay does not sample time.
    let blocker = db.begin().await?;
    blocker
        .execute_unprepared("LOCK TABLE outbox_temporal_clock IN ACCESS EXCLUSIVE MODE")
        .await?;
    let second_consumer = OutboxConsumer::new(second.clone());
    let event_types = [event.event_type.clone()];
    let denied = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        second_consumer.register_required_event_types("consumer.fresh-fence", &event_types),
    )
    .await;
    blocker.rollback().await?;
    assert!(
        denied
            .expect("consumer registration must not wait on temporal relation")
            .is_err()
    );
    second_consumer
        .register_required_event_types("consumer.fresh-fence", &event_types)
        .await?;

    let txn = second.begin().await?;
    idempotency::lock_current(&txn, lease).await.unwrap();
    assert!(
        OutboxConsumer::reserve_effect_in_transaction(&txn, key, event.id, &event.event_type)
            .await?
    );
    idempotency::complete(&txn, lease, &serde_json::json!({"ok": true}))
        .await
        .unwrap();
    txn.commit().await?;
    let duplicate = second.begin().await?;
    assert!(
        !OutboxConsumer::reserve_effect_in_transaction(
            &duplicate,
            key,
            event.id,
            &event.event_type
        )
        .await?
    );
    duplicate.rollback().await?;
    Ok(())
}

#[tokio::test]
async fn postgres_claim_and_policy_reconfiguration_refuse_relation_contention() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }

    let schema = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT current_schema() AS schema_name",
        ))
        .await?
        .expect("schema")
        .try_get::<String>("", "schema_name")?;
    assert!(schema.starts_with("rustok_outbox_test_"));
    assert!(
        schema
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    );
    let database_url = std::env::var("RUSTOK_OUTBOX_TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))?;
    let mut options = ConnectOptions::new(database_url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let second = Database::connect(options).await?;
    second
        .execute_unprepared(&format!(r#"SET search_path TO "{schema}""#))
        .await?;

    let config = RelayConfig::default();
    config.verify_execution_admission(&db).await?;
    let event = seed_event(&db).await?;
    let before = entity::Entity::find_by_id(event.id)
        .one(&db)
        .await?
        .expect("event");
    let target = Arc::new(MockTransport::default());
    let relay = OutboxRelay::new(second.clone(), target.clone()).with_config(config);
    // SHARE permits row-locking SELECT but forbids the later UPDATE.
    for sql in [
        "LOCK TABLE sys_events IN SHARE MODE",
        "LOCK TABLE sys_events IN ACCESS EXCLUSIVE MODE",
    ] {
        let blocker = db.begin().await?;
        blocker.execute_unprepared(sql).await?;
        let denied = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            relay.process_pending_once(Some(1)),
        )
        .await;
        blocker.rollback().await?;
        assert!(
            denied
                .expect("claim admission must not wait on relation contention")
                .is_err(),
            "{sql}"
        );
        assert_eq!(
            entity::Entity::find_by_id(event.id)
                .one(&db)
                .await?
                .as_ref(),
            Some(&before)
        );
    }
    let blocker = db.begin().await?;
    blocker
        .execute_unprepared("LOCK TABLE sys_events IN ACCESS EXCLUSIVE MODE")
        .await?;
    let denied = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        second.execute_unprepared(
            "UPDATE outbox_execution_policy SET max_in_flight = max_in_flight + 1 WHERE id = 1",
        ),
    )
    .await;
    blocker.rollback().await?;
    assert!(
        denied
            .expect("raw policy update must not wait on event relation")
            .is_err()
    );
    assert!(target.delivered().await.is_empty());

    assert_eq!(relay.process_pending_once(Some(1)).await?, 1);
    assert_eq!(target.delivered().await, vec![event.id]);
    Ok(())
}

#[tokio::test]
async fn postgres_dispatch_admission_refuses_child_table_contention() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }

    let schema = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT current_schema() AS schema_name",
        ))
        .await?
        .expect("schema")
        .try_get::<String>("", "schema_name")?;
    assert!(schema.starts_with("rustok_outbox_test_"));
    assert!(
        schema
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    );
    let database_url = std::env::var("RUSTOK_OUTBOX_TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))?;
    let mut options = ConnectOptions::new(database_url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let second = Database::connect(options).await?;
    second
        .execute_unprepared(&format!(r#"SET search_path TO "{schema}""#))
        .await?;

    let target = Arc::new(MockTransport::default());
    let relay = OutboxRelay::new(second.clone(), target.clone());
    for sql in [
        "LOCK TABLE outbox_dispatch_attempts IN SHARE MODE",
        "LOCK TABLE outbox_delivery_checkpoints IN SHARE MODE",
    ] {
        let event = seed_event(&db).await?;
        let blocker = db.begin().await?;
        blocker.execute_unprepared(sql).await?;
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            relay.process_pending_once(Some(1)),
        )
        .await;
        blocker.rollback().await?;
        assert!(
            result
                .expect("dispatch admission must not wait on child table locks")
                .is_err(),
            "{sql}"
        );
        assert!(target.delivered().await.is_empty());
        let row = entity::Entity::find_by_id(event.id)
            .one(&db)
            .await?
            .expect("event");
        assert_eq!(row.status, SysEventStatus::Pending);
        assert_eq!(row.retry_count, 0);
        assert!(row.claimed_by.is_some());
        for table in ["outbox_dispatch_attempts", "outbox_delivery_checkpoints"] {
            let count = db
                .query_one_raw(Statement::from_string(
                    DatabaseBackend::Postgres,
                    format!("SELECT COUNT(*) AS count FROM {table}"),
                ))
                .await?
                .expect("history count")
                .try_get::<i64>("", "count")?;
            assert_eq!(count, 0, "{table}");
        }
    }

    let fresh = seed_event(&db).await?;
    assert_eq!(relay.process_pending_once(Some(1)).await?, 1);
    assert_eq!(target.delivered().await, vec![fresh.id]);
    Ok(())
}

#[tokio::test]
async fn concurrent_consumer_ack_retries_without_waiting_for_the_source_row() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }

    let schema = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT current_schema() AS schema_name",
        ))
        .await?
        .expect("schema")
        .try_get::<String>("", "schema_name")?;
    assert!(schema.starts_with("rustok_outbox_test_"));
    assert!(
        schema
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    );
    let database_url = std::env::var("RUSTOK_OUTBOX_TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))?;
    let mut options = ConnectOptions::new(database_url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let second = Database::connect(options).await?;
    second
        .execute_unprepared(&format!(r#"SET search_path TO "{schema}""#))
        .await?;

    let envelope = seed_event(&db).await?;
    let consumer = rustok_outbox::OutboxConsumer::new(db.clone());
    let types = [envelope.event_type.clone()];
    consumer
        .register_required_event_types("consumer.first", &types)
        .await?;
    consumer
        .register_required_event_types("consumer.second", &types)
        .await?;
    let first_txn = db.begin().await?;
    assert!(
        rustok_outbox::OutboxConsumer::reserve_effect_in_transaction(
            &first_txn,
            "consumer.first",
            envelope.id,
            &envelope.event_type,
        )
        .await?
    );

    let second_txn = second.begin().await?;
    let blocked = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        rustok_outbox::OutboxConsumer::acknowledge_in_transaction(
            &second_txn,
            "consumer.second",
            envelope.id,
            &envelope.event_type,
        ),
    )
    .await
    .expect("late ACK must return without waiting on the source row");
    assert!(blocked.is_err());
    second_txn.rollback().await?;

    // The legacy transport ACK also takes the exact source NOWAIT, before
    // sampling dispatched_at. It cannot wait behind an owner effect.
    let transport = rustok_outbox::OutboxTransport::new(second.clone());
    let blocked = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        transport.acknowledge(envelope.id),
    )
    .await
    .expect("transport ACK must return without waiting on the source row");
    assert!(blocked.is_err());
    first_txn.commit().await?;

    let retry_txn = second.begin().await?;
    rustok_outbox::OutboxConsumer::acknowledge_in_transaction(
        &retry_txn,
        "consumer.second",
        envelope.id,
        &envelope.event_type,
    )
    .await?;
    retry_txn.commit().await?;
    let duplicate = second.begin().await?;
    assert!(
        !rustok_outbox::OutboxConsumer::reserve_effect_in_transaction(
            &duplicate,
            "consumer.first",
            envelope.id,
            &envelope.event_type,
        )
        .await?
    );
    duplicate.commit().await?;
    let receipts = db
        .query_one_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            "SELECT COUNT(*) AS count FROM sys_event_consumer_receipts",
        ))
        .await?
        .expect("receipt count")
        .try_get::<i64>("", "count")?;
    assert_eq!(receipts, 2);
    let pending = entity::Entity::find_by_id(envelope.id)
        .one(&db)
        .await?
        .expect("event");
    assert_eq!(pending.status, SysEventStatus::Pending);
    for sql in [
        "LOCK TABLE sys_events IN ACCESS EXCLUSIVE MODE",
        // SHARE allows SELECT FOR UPDATE's relation mode, but not UPDATE.
        "LOCK TABLE sys_events IN SHARE MODE",
        "LOCK TABLE outbox_dispatch_attempts IN ACCESS EXCLUSIVE MODE",
        "LOCK TABLE outbox_temporal_clock IN ACCESS EXCLUSIVE MODE",
    ] {
        let blocker = db.begin().await?;
        blocker.execute_unprepared(sql).await?;
        let denied = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            transport.acknowledge(envelope.id),
        )
        .await;
        blocker.rollback().await?;
        assert!(
            denied
                .expect("transport ACK must not wait on a relation fence")
                .is_err(),
            "{sql}"
        );
        assert_eq!(
            entity::Entity::find_by_id(envelope.id)
                .one(&db)
                .await?
                .as_ref(),
            Some(&pending)
        );
    }
    let after_owner = rustok_outbox_storage::database_now(&second).await?;
    transport.acknowledge(envelope.id).await?;
    let dispatched = entity::Entity::find_by_id(envelope.id)
        .one(&second)
        .await?
        .expect("event");
    assert_eq!(dispatched.status, SysEventStatus::Dispatched);
    assert!(dispatched.dispatched_at.is_some_and(|at| at >= after_owner));
    transport.acknowledge(envelope.id).await?;
    assert_eq!(
        entity::Entity::find_by_id(envelope.id)
            .one(&second)
            .await?
            .as_ref(),
        Some(&dispatched)
    );
    Ok(())
}

#[tokio::test]
async fn relay_delivers_successfully() -> TestResult<()> {
    let _guard = test_lock().lock().await;

    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    let envelope = seed_event(&db).await?;
    let transport = Arc::new(MockTransport::default());

    let relay = OutboxRelay::new(db.clone(), transport.clone()).with_config(RelayConfig {
        batch_size: 10,
        max_attempts: 3,
        ..Default::default()
    });

    let processed = relay.process_pending_once(None).await?;
    assert_eq!(processed, 1);

    let record = entity::Entity::find_by_id(envelope.id)
        .one(&db)
        .await?
        .expect("event record");
    assert_eq!(record.status, SysEventStatus::Dispatched);
    assert_eq!(record.retry_count, 0);

    let delivered = transport.delivered().await;
    assert_eq!(delivered, vec![envelope.id]);
    Ok(())
}

#[tokio::test]
async fn relay_retries_then_succeeds() -> TestResult<()> {
    let _guard = test_lock().lock().await;

    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    let envelope = seed_event(&db).await?;
    let transport = Arc::new(MockTransport::default());
    transport.fail_n_times_for(envelope.id, 1).await;

    let relay = OutboxRelay::new(db.clone(), transport.clone()).with_config(RelayConfig {
        batch_size: 10,
        max_attempts: 3,
        backoff_base: std::time::Duration::from_millis(1),
        backoff_max: std::time::Duration::from_millis(2),
        ..Default::default()
    });

    let processed_first = relay.process_pending_once(None).await?;
    assert_eq!(processed_first, 1);
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let processed_second = relay.process_pending_once(None).await?;
    assert_eq!(processed_second, 1);

    let record = entity::Entity::find_by_id(envelope.id)
        .one(&db)
        .await?
        .expect("event record");
    assert_eq!(record.status, SysEventStatus::Dispatched);
    assert_eq!(record.retry_count, 1);

    let metrics = relay.metrics();
    assert_eq!(metrics.retry_total, 1);
    assert_eq!(metrics.success_total, 1);
    Ok(())
}

#[tokio::test]
async fn relay_moves_to_dlq_on_max_retry() -> TestResult<()> {
    let _guard = test_lock().lock().await;

    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    let envelope = seed_event(&db).await?;
    let transport = Arc::new(MockTransport::default());
    transport.fail_n_times_for(envelope.id, 10).await;

    let relay = OutboxRelay::new(db.clone(), transport).with_config(RelayConfig {
        batch_size: 10,
        max_attempts: 2,
        backoff_base: std::time::Duration::from_millis(1),
        backoff_max: std::time::Duration::from_millis(1),
        ..Default::default()
    });

    let _ = relay.process_pending_once(None).await?;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let _ = relay.process_pending_once(None).await?;

    let record = entity::Entity::find_by_id(envelope.id)
        .one(&db)
        .await?
        .expect("event record");
    assert_eq!(record.status, SysEventStatus::Failed);
    assert_eq!(record.retry_count, 2);
    assert!(record.next_attempt_at.is_none());
    assert!(record.last_error.is_some());

    let metrics = relay.metrics();
    assert_eq!(metrics.dlq_total, 1);
    assert_eq!(metrics.failure_total, 2);
    Ok(())
}

async fn assert_execution_policy_integrity(db: &DatabaseConnection) -> TestResult<()> {
    db.execute_unprepared("UPDATE outbox_execution_policy SET max_in_flight = 1 WHERE id = 1")
        .await?;
    let first = seed_event(db).await?;
    let second = seed_event(db).await?;
    async fn claim(db: &DatabaseConnection, id: Uuid) -> TestResult<()> {
        let mut row: entity::ActiveModel = entity::Entity::find_by_id(id)
            .one(db)
            .await?
            .expect("event")
            .into();
        row.claimed_by = Set(Some(format!("test-worker:{}", Uuid::new_v4())));
        row.claimed_at = Set(Some(rustok_outbox_storage::database_now(db).await?));
        row.update(db).await?;
        Ok(())
    }
    assert!(claim(db, first.id).await.is_err(), "unbound policy");
    RelayConfig::default()
        .verify_execution_admission(db)
        .await?;
    db.execute_unprepared("UPDATE outbox_execution_policy SET claim_ttl_ms = 1000 WHERE id = 1")
        .await?;
    let short_lease = RelayConfig {
        claim_ttl: std::time::Duration::from_secs(1),
        publish_timeout: std::time::Duration::from_millis(100),
        ..Default::default()
    };
    short_lease.verify_execution_admission(db).await?;
    for sql in [
        "DELETE FROM outbox_execution_policy",
        "INSERT INTO outbox_execution_policy VALUES (1, 2, 60000) ON CONFLICT (id) DO NOTHING",
        "UPDATE outbox_execution_policy SET claim_ttl_ms = NULL",
        "UPDATE outbox_execution_policy SET id = 2",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
    }
    if db.get_database_backend() == DatabaseBackend::Sqlite {
        for sql in [
            "INSERT OR REPLACE INTO outbox_execution_policy VALUES (1, 2, 60000)",
            "UPDATE outbox_execution_policy SET max_in_flight = 1.5",
        ] {
            assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
        }
    } else {
        assert!(
            db.execute_unprepared("TRUNCATE outbox_execution_policy")
                .await
                .is_err()
        );
    }

    claim(db, first.id).await?;
    let claimed = entity::Entity::find_by_id(first.id)
        .one(db)
        .await?
        .expect("claimed event");
    let claimed_at = claimed.claimed_at.expect("claim timestamp");
    let mut backdated: entity::ActiveModel = claimed.into();
    backdated.claimed_at = Set(Some(claimed_at - chrono::Duration::seconds(1)));
    assert!(
        backdated.update(db).await.is_err(),
        "a live claim cannot be backdated"
    );
    assert!(claim(db, second.id).await.is_err(), "live capacity");
    assert!(
        db.execute_unprepared("UPDATE outbox_execution_policy SET max_in_flight = 2")
            .await
            .is_err()
    );
    assert!(
        db.execute_unprepared("UPDATE outbox_execution_policy SET claim_ttl_ms = 120000")
            .await
            .is_err()
    );

    // Let the first lease expire naturally; never forge a backdated claim.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    claim(db, second.id).await?;
    assert!(
        claim(db, first.id).await.is_err(),
        "second live claim occupies capacity"
    );
    assert!(
        db.execute_unprepared("UPDATE outbox_execution_policy SET max_in_flight = 2")
            .await
            .is_err()
    );
    db.execute_unprepared("UPDATE sys_events SET claimed_by = NULL, claimed_at = NULL")
        .await?;
    db.execute_unprepared(
        "UPDATE outbox_execution_policy SET max_in_flight = 2, claim_ttl_ms = 120000",
    )
    .await?;
    assert!(
        RelayConfig::default()
            .verify_execution_admission(db)
            .await
            .is_err()
    );
    RelayConfig {
        claim_ttl: std::time::Duration::from_secs(120),
        ..Default::default()
    }
    .verify_execution_admission(db)
    .await?;
    claim(db, first.id).await?;
    claim(db, second.id).await?;
    Ok(())
}

#[tokio::test]
async fn sqlite_execution_policy_integrity_rejects_reset_and_overbooking() -> TestResult<()> {
    let db = setup_sqlite_db().await?;
    assert_execution_policy_integrity(&db).await
}

#[tokio::test]
async fn postgres_execution_policy_integrity_rejects_reset_and_overbooking() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }
    assert_execution_policy_integrity(&db).await
}

#[tokio::test]
async fn relay_reclaims_stale_claims() -> TestResult<()> {
    let db = setup_sqlite_db().await?;
    let config = RelayConfig {
        claim_ttl: std::time::Duration::from_millis(5),
        publish_timeout: std::time::Duration::from_millis(1),
        ..Default::default()
    };
    config.verify_execution_admission(&db).await?;
    let envelope = seed_event(&db).await?;
    let mut claimed: entity::ActiveModel = entity::Entity::find_by_id(envelope.id)
        .one(&db)
        .await?
        .expect("event record")
        .into();
    claimed.claimed_by = Set(Some("dead-worker".to_string()));
    claimed.claimed_at = Set(Some(rustok_outbox_storage::database_now(&db).await?));
    claimed.update(&db).await?;
    tokio::time::sleep(std::time::Duration::from_millis(10)).await;

    let relay =
        OutboxRelay::new(db.clone(), Arc::new(MockTransport::default())).with_config(config);

    assert_eq!(relay.process_pending_once(None).await?, 1);
    let record = entity::Entity::find_by_id(envelope.id)
        .one(&db)
        .await?
        .expect("event record");
    assert_eq!(record.status, SysEventStatus::Dispatched);
    assert!(record.claimed_by.is_none());
    assert!(record.claimed_at.is_none());
    Ok(())
}

#[tokio::test]
async fn relay_bounds_parallel_dispatch() -> TestResult<()> {
    let db = setup_sqlite_db().await?;
    for _ in 0..4 {
        seed_event(&db).await?;
    }
    let transport = Arc::new(TrackingTransport::default());
    let relay = OutboxRelay::new(db, transport.clone()).with_config(RelayConfig {
        batch_size: 4,
        max_concurrency: 2,
        ..Default::default()
    });

    assert_eq!(relay.process_pending_once(None).await?, 4);
    assert_eq!(transport.max_active(), 2);
    Ok(())
}

struct GatedTransport {
    entered: Semaphore,
    release: Semaphore,
}

#[async_trait]
impl EventTransport for GatedTransport {
    async fn publish(&self, _envelope: EventEnvelope) -> Result<()> {
        self.entered.add_permits(1);
        self.release.acquire().await.expect("gate open").forget();
        Ok(())
    }

    fn reliability_level(&self) -> ReliabilityLevel {
        ReliabilityLevel::Outbox
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn relay_context() -> rustok_api::PortContext {
    rustok_api::PortContext::new(
        "platform",
        rustok_api::PortActor::service("outbox-test"),
        "en",
        "outbox-test",
    )
    .with_idempotency_key(format!("relay-pass:{}", Uuid::new_v4()))
    .with_deadline(std::time::Duration::from_secs(10))
}

#[tokio::test]
async fn relay_claims_only_available_slots_and_reports_each_clone_pass() -> TestResult<()> {
    let db = setup_sqlite_db().await?;
    for _ in 0..6 {
        seed_event(&db).await?;
    }
    let target = Arc::new(GatedTransport {
        entered: Semaphore::new(0),
        release: Semaphore::new(0),
    });
    let relay = OutboxRelay::new(db.clone(), target.clone()).with_config(RelayConfig {
        batch_size: 4,
        max_concurrency: 2,
        ..Default::default()
    });
    let mut denied = relay_context();
    denied.tenant_id = "tenant-1".to_owned();
    let error = OutboxRelayPort::process_pending_once(
        &relay,
        denied,
        OutboxRelayRunOnceRequest {
            max_batch_hint: Some(1),
        },
    )
    .await
    .expect_err("tenant actor cannot claim platform queue");
    assert_eq!(error.kind, rustok_api::PortErrorKind::Forbidden);
    assert_eq!(target.entered.available_permits(), 0);
    assert_eq!(
        entity::Entity::find()
            .filter(entity::Column::ClaimedBy.is_not_null())
            .count(&db)
            .await?,
        0
    );
    let clone = relay.clone();
    let first = tokio::spawn(async move {
        OutboxRelayPort::process_pending_once(
            &relay,
            relay_context(),
            OutboxRelayRunOnceRequest {
                max_batch_hint: Some(4),
            },
        )
        .await
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        target.entered.acquire_many(2),
    )
    .await?
    .expect("gate open")
    .forget();
    let second = tokio::spawn(async move {
        OutboxRelayPort::process_pending_once(
            &clone,
            relay_context(),
            OutboxRelayRunOnceRequest {
                max_batch_hint: Some(4),
            },
        )
        .await
    });
    let claimed = entity::Entity::find()
        .filter(entity::Column::ClaimedBy.is_not_null())
        .all(&db)
        .await?;
    assert_eq!(claimed.len(), 2);
    target.release.add_permits(6);
    let first = first.await??;
    let second = second.await??;
    assert_eq!(
        (
            first.claimed_count,
            first.success_total,
            first.processed_total
        ),
        (4, 4, 4)
    );
    assert_eq!(
        (
            second.claimed_count,
            second.success_total,
            second.processed_total
        ),
        (2, 2, 2)
    );
    assert_eq!(first.failure_total + second.failure_total, 0);
    Ok(())
}

async fn assert_retry_deadline_policy(db: &DatabaseConnection) -> TestResult<()> {
    let config = RelayConfig {
        max_attempts: 2,
        backoff_base: std::time::Duration::from_secs(2),
        backoff_max: std::time::Duration::from_secs(4),
        ..Default::default()
    };
    config.verify_execution_admission(db).await?;
    let event = seed_event(db).await?;
    let now = rustok_outbox_storage::database_now(db).await?;
    entity::Entity::update_many()
        .filter(entity::Column::Id.eq(event.id))
        .set(entity::ActiveModel {
            claimed_by: Set(Some("retry-limit-worker".into())),
            claimed_at: Set(Some(now)),
            ..Default::default()
        })
        .exec(db)
        .await?;
    db.execute_unprepared("INSERT INTO outbox_delivery_checkpoints (event_id, route_key) SELECT id, 'retry-limit-route' FROM sys_events").await?;
    db.execute_unprepared("INSERT INTO outbox_dispatch_attempts (id, event_id, claim_token, started_at, state) SELECT id, id, claimed_by, claimed_at, 'open' FROM sys_events").await?;
    let retry = |deadline: &str| {
        format!(
            "UPDATE sys_events SET retry_count = retry_count + 1, last_error = 'retry', next_attempt_at = {deadline}, claimed_by = NULL, claimed_at = NULL"
        )
    };
    let (early, late, valid, stamp) = match db.get_database_backend() {
        DatabaseBackend::Postgres => (
            "date_trunc('milliseconds', statement_timestamp()) + interval '1 millisecond'",
            "date_trunc('milliseconds', statement_timestamp()) + interval '3 seconds'",
            "date_trunc('milliseconds', statement_timestamp()) + interval '1500 milliseconds'",
            "clock_timestamp()",
        ),
        DatabaseBackend::Sqlite => (
            "strftime('%Y-%m-%dT%H:%M:%f+00:00','now','+0.001 seconds')",
            "strftime('%Y-%m-%dT%H:%M:%f+00:00','now','+3 seconds')",
            "strftime('%Y-%m-%dT%H:%M:%f+00:00','now','+1.5 seconds')",
            "strftime('%Y-%m-%dT%H:%M:%f+00:00','now')",
        ),
        _ => unreachable!(),
    };
    for deadline in [early, late] {
        let txn = db.begin().await?;
        assert!(
            txn.execute_unprepared(&retry(deadline)).await.is_err(),
            "{deadline}"
        );
        txn.rollback().await?;
    }
    let txn = db.begin().await?;
    txn.execute_unprepared(&retry(valid)).await?;
    txn.execute_unprepared(&format!(
        "UPDATE outbox_dispatch_attempts SET state = 'uncertain', finished_at = {stamp}"
    ))
    .await?;
    txn.commit().await?;
    // The durable due time cannot be bypassed by direct claim mutation.
    let claim = format!("UPDATE sys_events SET claimed_by = 'next-worker', claimed_at = {stamp}");
    assert!(db.execute_unprepared(&claim).await.is_err());
    // A drained policy may shrink below historical usage. The relay can
    // claim and quarantine it once due, without publishing another intent.
    db.execute_unprepared("UPDATE outbox_execution_policy SET retry_max_attempts = 1 WHERE id = 1")
        .await?;
    tokio::time::sleep(std::time::Duration::from_millis(1550)).await;
    let txn = db.begin().await?;
    txn.execute_unprepared(&claim).await?;
    let attempt = fixture_uuid_sql(db, Uuid::new_v4());
    assert!(txn.execute_unprepared(&format!("INSERT INTO outbox_dispatch_attempts (id, event_id, claim_token, started_at, state) SELECT {attempt}, id, claimed_by, claimed_at, 'open' FROM sys_events")).await.is_err());
    txn.rollback().await?;
    let target = Arc::new(MockTransport::default());
    let relay = OutboxRelay::new(db.clone(), target.clone())
        .with_config(RelayConfig {
            max_attempts: 1,
            ..config
        })
        .with_delivery_route("retry-limit-route");
    assert_eq!(relay.process_pending_once(None).await?, 1);
    assert!(target.delivered().await.is_empty());
    let row = entity::Entity::find_by_id(event.id)
        .one(db)
        .await?
        .expect("event");
    assert_eq!(row.status, SysEventStatus::Failed);
    assert!(row.next_attempt_at.is_none());

    // At max_attempts=1 a fresh event may open its first intent, but
    // settlement may only dispatch or enter DLQ, never schedule retry 1.
    let last = seed_event(db).await?;
    let last_sql = fixture_uuid_sql(db, last.id);
    let now = rustok_outbox_storage::database_now(db).await?;
    entity::Entity::update_many()
        .filter(entity::Column::Id.eq(last.id))
        .set(entity::ActiveModel {
            claimed_by: Set(Some("last-attempt-worker".into())),
            claimed_at: Set(Some(now)),
            ..Default::default()
        })
        .exec(db)
        .await?;
    db.execute_unprepared(&format!(
        "INSERT INTO outbox_delivery_checkpoints (event_id, route_key) SELECT id, 'retry-limit-route' FROM sys_events WHERE id = {last_sql}",
    )).await?;
    db.execute_unprepared(&format!(
        "INSERT INTO outbox_dispatch_attempts (id, event_id, claim_token, started_at, state) SELECT id, id, claimed_by, claimed_at, 'open' FROM sys_events WHERE id = {last_sql}",
    )).await?;
    let txn = db.begin().await?;
    let error = txn
        .execute_unprepared(&format!("{} WHERE id = {last_sql}", retry(valid)))
        .await
        .expect_err("last attempt must not schedule another retry");
    assert!(error.to_string().contains("retry budget"), "{error}");
    txn.rollback().await?;
    let txn = db.begin().await?;
    txn.execute_unprepared(&format!("UPDATE sys_events SET status = 'failed', retry_count = retry_count + 1, last_error = 'last attempt failed', claimed_by = NULL, claimed_at = NULL WHERE id = {last_sql}")).await?;
    assert_eq!(txn.execute_unprepared(&format!("UPDATE outbox_dispatch_attempts SET state = 'uncertain', finished_at = {stamp} WHERE event_id = {last_sql}")).await?.rows_affected(), 1);
    txn.commit().await?;
    let row = entity::Entity::find_by_id(last.id)
        .one(db)
        .await?
        .expect("last event");
    assert_eq!(row.retry_count, 1);
    assert_eq!(row.status, SysEventStatus::Failed);
    Ok(())
}

#[tokio::test]
async fn sqlite_retry_deadline_and_intent_budget_are_durable() -> TestResult<()> {
    assert_retry_deadline_policy(&setup_sqlite_db().await?).await
}

#[tokio::test]
async fn postgres_retry_deadline_and_intent_budget_are_durable() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }
    assert_retry_deadline_policy(&db).await
}

async fn assert_durable_retry_policy(db: &DatabaseConnection) -> TestResult<()> {
    let config = RelayConfig {
        max_attempts: 3,
        backoff_base: std::time::Duration::from_millis(10),
        backoff_max: std::time::Duration::from_millis(100),
        ..Default::default()
    };
    // An upgraded, TTL-bound schema still binds the complete retry tuple.
    db.execute_unprepared("UPDATE outbox_execution_policy SET claim_ttl_ms = 60000 WHERE id = 1")
        .await?;
    assert!(
        db.execute_unprepared("UPDATE outbox_execution_policy SET retry_max_attempts = 3")
            .await
            .is_err()
    );
    config.verify_execution_admission(db).await?;
    let event = seed_event(db).await?;
    let row = entity::Entity::find_by_id(event.id)
        .one(db)
        .await?
        .expect("event");
    for mismatch in [
        RelayConfig {
            max_attempts: 1,
            ..config.clone()
        },
        RelayConfig {
            backoff_base: std::time::Duration::from_millis(20),
            ..config.clone()
        },
        RelayConfig {
            backoff_max: std::time::Duration::from_millis(200),
            ..config.clone()
        },
    ] {
        assert!(mismatch.verify_execution_admission(db).await.is_err());
        let target = Arc::new(MockTransport::default());
        let relay = OutboxRelay::new(db.clone(), target.clone()).with_config(mismatch);
        assert!(relay.process_pending_once(None).await.is_err());
        assert!(target.delivered().await.is_empty());
        assert_eq!(
            entity::Entity::find_by_id(event.id).one(db).await?.as_ref(),
            Some(&row)
        );
    }
    let mut claimed: entity::ActiveModel = row.into();
    claimed.claimed_by = Set(Some("retry-policy-test".into()));
    claimed.claimed_at = Set(Some(rustok_outbox_storage::database_now(db).await?));
    let claimed = claimed.update(db).await?;
    for sql in [
        "UPDATE outbox_execution_policy SET retry_max_attempts = 4",
        "UPDATE outbox_execution_policy SET retry_backoff_base_ms = 11",
        "UPDATE outbox_execution_policy SET retry_backoff_max_ms = 101",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
    }
    let mut released: entity::ActiveModel = claimed.into();
    released.claimed_by = Set(None);
    released.claimed_at = Set(None);
    released.update(db).await?;
    for sql in [
        "UPDATE outbox_execution_policy SET retry_max_attempts = NULL",
        "UPDATE outbox_execution_policy SET retry_max_attempts = 0",
        "UPDATE outbox_execution_policy SET retry_backoff_base_ms = 101",
        "UPDATE outbox_execution_policy SET retry_backoff_max_ms = 315360000001",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
    }
    if db.get_database_backend() == DatabaseBackend::Sqlite {
        assert!(
            db.execute_unprepared(
                "UPDATE outbox_execution_policy SET retry_backoff_base_ms = 10.5"
            )
            .await
            .is_err()
        );
    }
    db.execute_unprepared("UPDATE outbox_execution_policy SET retry_max_attempts = 4")
        .await?;
    assert!(config.verify_execution_admission(db).await.is_err());
    let changed = RelayConfig {
        max_attempts: 4,
        ..config
    };
    changed.verify_execution_admission(db).await?;
    let relay =
        OutboxRelay::new(db.clone(), Arc::new(MockTransport::default())).with_config(changed);
    assert_eq!(relay.process_pending_once(None).await?, 1);
    Ok(())
}

#[tokio::test]
async fn sqlite_durable_retry_policy_rejects_replica_drift() -> TestResult<()> {
    assert_durable_retry_policy(&setup_sqlite_db().await?).await
}

#[tokio::test]
async fn postgres_durable_retry_policy_rejects_replica_drift() -> TestResult<()> {
    let _guard = test_lock().lock().await;
    let Some(db) = setup_db().await? else {
        return Ok(());
    };
    if db.get_database_backend() != DatabaseBackend::Postgres {
        return Ok(());
    }
    assert_durable_retry_policy(&db).await
}

#[tokio::test]
async fn independent_relays_share_durable_capacity_and_ttl() -> TestResult<()> {
    let db = setup_sqlite_db().await?;
    db.execute_unprepared("UPDATE outbox_execution_policy SET max_in_flight = 2 WHERE id = 1")
        .await?;
    for _ in 0..4 {
        seed_event(&db).await?;
    }
    let target = Arc::new(GatedTransport {
        entered: Semaphore::new(0),
        release: Semaphore::new(0),
    });
    let config = RelayConfig {
        batch_size: 4,
        max_concurrency: 2,
        ..Default::default()
    };
    let first = OutboxRelay::new(db.clone(), target.clone()).with_config(config.clone());
    let other = OutboxRelay::new(db.clone(), Arc::new(MockTransport::default()))
        .with_config(config.clone());
    let mismatched =
        OutboxRelay::new(db.clone(), Arc::new(MockTransport::default())).with_config(RelayConfig {
            claim_ttl: std::time::Duration::from_secs(120),
            ..config
        });
    let pass = tokio::spawn(async move { first.process_pending_once(None).await });
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        target.entered.acquire_many(2),
    )
    .await?
    .expect("gate open")
    .forget();
    assert_eq!(other.process_pending_once(None).await?, 0);
    assert!(mismatched.process_pending_once(None).await.is_err());
    target.release.add_permits(1);
    tokio::time::timeout(std::time::Duration::from_secs(5), target.entered.acquire())
        .await?
        .expect("sliding-window refill")
        .forget();
    let claimed = entity::Entity::find()
        .filter(entity::Column::ClaimedBy.is_not_null())
        .all(&db)
        .await?;
    assert_eq!(claimed.len(), 2);
    target.release.add_permits(3);
    assert_eq!(pass.await??, 4);
    assert_eq!(other.process_pending_once(None).await?, 0);
    Ok(())
}

#[tokio::test]
async fn relay_processes_baseline_batch_with_bounded_latency() -> TestResult<()> {
    let db = setup_sqlite_db().await?;
    for _ in 0..32 {
        seed_event(&db).await?;
    }
    let transport = Arc::new(TrackingTransport::default());
    let relay = OutboxRelay::new(db.clone(), transport.clone()).with_config(RelayConfig {
        batch_size: 32,
        max_concurrency: 8,
        ..Default::default()
    });

    let started = std::time::Instant::now();
    assert_eq!(relay.process_pending_once(None).await?, 32);
    let elapsed = started.elapsed();

    assert_eq!(transport.max_active(), 8);
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "relay baseline batch took too long: {elapsed:?}"
    );

    let remaining_pending = entity::Entity::find()
        .filter(entity::Column::Status.eq(SysEventStatus::Pending))
        .all(&db)
        .await?;
    assert!(
        remaining_pending.is_empty(),
        "baseline batch left pending events"
    );
    Ok(())
}

async fn setup_db() -> TestResult<Option<DatabaseConnection>> {
    let database_url = match std::env::var("RUSTOK_OUTBOX_TEST_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
    {
        Ok(url) => url,
        Err(_) => return Ok(None),
    };

    let mut options = ConnectOptions::new(database_url.clone());
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);

    let db = Database::connect(options).await?;

    if database_url.starts_with("postgres://") || database_url.starts_with("postgresql://") {
        let schema_name = format!("rustok_outbox_test_{}", Uuid::new_v4().simple());
        db.execute_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!(r#"CREATE SCHEMA "{schema_name}""#),
        ))
        .await?;
        db.execute_raw(Statement::from_string(
            DatabaseBackend::Postgres,
            format!(r#"SET search_path TO "{schema_name}""#),
        ))
        .await?;
    }

    let schema_manager = SchemaManager::new(&db);

    SysEventsMigration.up(&schema_manager).await?;

    Ok(Some(db))
}

async fn setup_sqlite_db() -> TestResult<DatabaseConnection> {
    let db = Database::connect("sqlite::memory:").await?;
    let schema_manager = SchemaManager::new(&db);
    SysEventsMigration.up(&schema_manager).await?;
    Ok(db)
}

async fn seed_event(db: &DatabaseConnection) -> TestResult<EventEnvelope> {
    let envelope = EventEnvelope::new(
        Uuid::new_v4(),
        None,
        DomainEvent::UserAccountRegistered {
            user_id: Uuid::new_v4(),
        },
    );

    let payload = serde_json::to_value(&envelope)?;
    let model = entity::ActiveModel {
        id: Set(envelope.id),
        tenant_id: Set(Some(envelope.tenant_id)),
        event_type: Set(envelope.event_type.clone()),
        schema_version: Set(envelope.schema_version as i16),
        payload: Set(payload),
        status: Set(SysEventStatus::Pending),
        retry_count: Set(0),
        next_attempt_at: Set(None),
        last_error: Set(None),
        claimed_by: Set(None),
        claimed_at: Set(None),
        created_at: Set(rustok_outbox_storage::database_now(db).await?),
        dispatched_at: Set(None),
    };
    entity::Entity::insert(model)
        .exec_without_returning(db)
        .await?;

    Ok(envelope)
}

fn test_lock() -> &'static Mutex<()> {
    static TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    TEST_LOCK.get_or_init(|| Mutex::new(()))
}
