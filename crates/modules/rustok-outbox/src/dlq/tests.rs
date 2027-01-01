use crate::RelayExecutionAdmission;
use crate::{
    OutboxRelay, OutboxTransport, SysEventsMigration,
    entity::{self, SysEventStatus},
};
use chrono::{DateTime, Utc};
use sea_orm::{ActiveModelTrait, Database, DatabaseConnection, DbBackend, EntityTrait, Set};
use sea_orm_migration::{MigrationTrait, SchemaManager};
use std::sync::Arc;
use uuid::Uuid;

use super::{
    DlqFilter, DlqReplayAuthority, DlqReplayRequest, list_failed_events, requeue_failed_event,
    sys_event_tenant_sql,
};
use rustok_api::{PortError, PortErrorKind};
use sea_orm::DatabaseTransaction;

struct FixtureAuthority {
    deny_commit: bool,
}

#[async_trait::async_trait]
impl DlqReplayAuthority for FixtureAuthority {
    type Transaction = DatabaseTransaction;
    async fn prepare(&self, _: &DlqReplayRequest) -> Result<(), PortError> {
        Ok(())
    }
    async fn lock(&self, _: &DatabaseTransaction) -> Result<DateTime<Utc>, PortError> {
        Ok(Utc::now() + chrono::Duration::minutes(1))
    }
    async fn check(&self, _: &DatabaseTransaction, _: DateTime<Utc>) -> Result<(), PortError> {
        if self.deny_commit {
            return Err(PortError::forbidden(
                "outbox.dlq_operator_denied",
                "Current logs:manage authority required",
            ));
        }
        Ok(())
    }
}

async fn replay_with_authority(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    actor_id: Uuid,
    client_id: Option<Uuid>,
    id: Uuid,
    key: Uuid,
    generation: i64,
    authority: FixtureAuthority,
) -> Result<(), PortError> {
    let command = DlqReplayRequest {
        tenant_id,
        actor_id,
        client_id,
        event_id: id,
        idempotency_key: key,
        generation,
    };
    let context = rustok_api::PortContext::new(
        tenant_id.to_string(),
        rustok_api::PortActor::user(actor_id.to_string()),
        "und",
        Uuid::new_v4().to_string(),
    )
    .with_idempotency_key(key.to_string())
    .with_deadline(std::time::Duration::from_secs(30));
    let receipt = rustok_outbox_ports::OutboxDlqPort::replay_dlq(
        &super::NativeOutboxDlq::new(db.clone()),
        context,
        command,
        &authority,
    )
    .await?;
    receipt.validate(&command)
}

async fn replay_with_receipt(
    db: &DatabaseConnection,
    tenant_id: Uuid,
    actor_id: Uuid,
    client_id: Option<Uuid>,
    id: Uuid,
    key: Uuid,
    generation: i64,
) -> Result<(), PortError> {
    replay_with_authority(
        db,
        tenant_id,
        actor_id,
        client_id,
        id,
        key,
        generation,
        FixtureAuthority { deny_commit: false },
    )
    .await
}

async fn seed_failed_event(
    db: &DatabaseConnection,
    tenant_id: Option<Uuid>,
    event_type: &str,
    payload: serde_json::Value,
) -> Uuid {
    let id = Uuid::new_v4();
    let now = Utc::now() - chrono::Duration::seconds(3);
    entity::ActiveModel {
        id: Set(id),
        tenant_id: Set(tenant_id),
        event_type: Set(event_type.to_string()),
        schema_version: Set(1),
        payload: Set(payload),
        status: Set(SysEventStatus::Pending),
        retry_count: Set(0),
        next_attempt_at: Set(None),
        last_error: Set(None),
        claimed_by: Set(None),
        claimed_at: Set(None),
        created_at: Set(now),
        dispatched_at: Set(None),
    }
    .insert(db)
    .await
    .expect("insert canonical pending fixture");

    // An invalid envelope is rejected before transport I/O and follows
    // the real terminal-failure transition into the DLQ.
    let relay = OutboxRelay::new(db.clone(), Arc::new(OutboxTransport::new(db.clone())));
    assert_eq!(
        relay
            .process_pending_once(Some(1))
            .await
            .expect("relay invalid fixture"),
        1
    );
    let saved = entity::Entity::find_by_id(id)
        .one(db)
        .await
        .unwrap()
        .expect("failed event");
    assert_eq!(saved.status, SysEventStatus::Failed);
    assert_eq!(saved.retry_count, 1);
    id
}

#[tokio::test]
async fn replay_does_not_clobber_a_pending_event_claim() {
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("connect sqlite");
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("create sys_events");
    crate::RelayConfig::default()
        .verify_execution_admission(&db)
        .await
        .expect("bind execution policy");

    let event_id = Uuid::new_v4();
    let tenant_id = Uuid::new_v4();
    let now = Utc::now() - chrono::Duration::seconds(3);
    entity::ActiveModel {
        id: Set(event_id),
        tenant_id: Set(Some(tenant_id)),
        event_type: Set("sample.event".to_string()),
        schema_version: Set(1),
        payload: Set(serde_json::json!({"tenant_id": tenant_id})),
        status: Set(SysEventStatus::Pending),
        retry_count: Set(0),
        next_attempt_at: Set(None),
        last_error: Set(None),
        claimed_by: Set(None),
        claimed_at: Set(None),
        created_at: Set(now),
        dispatched_at: Set(None),
    }
    .insert(&db)
    .await
    .expect("insert canonical pending event");
    crate::RelayConfig::default()
        .verify_execution_admission(&db)
        .await
        .expect("bind execution policy");
    let mut claimed: entity::ActiveModel = entity::Entity::find_by_id(event_id)
        .one(&db)
        .await
        .unwrap()
        .unwrap()
        .into();
    claimed.claimed_by = Set(Some("worker-1".to_string()));
    claimed.claimed_at = Set(Some(now));
    claimed.update(&db).await.expect("claim pending event");

    assert!(
        requeue_failed_event(&db, tenant_id, event_id, 0)
            .await
            .is_err()
    );

    let stored = entity::Entity::find_by_id(event_id)
        .one(&db)
        .await
        .expect("load event")
        .expect("event should remain");
    assert_eq!(stored.status, SysEventStatus::Pending);
    assert_eq!(stored.retry_count, 0);
    assert_eq!(stored.claimed_by.as_deref(), Some("worker-1"));
    assert!(stored.claimed_at.is_some());
}

#[test]
fn tenant_condition_covers_current_and_legacy_envelope_shapes() {
    for backend in [DbBackend::Postgres, DbBackend::Sqlite] {
        let sql = sys_event_tenant_sql(backend);
        assert!(sql.starts_with('('));
        assert!(sql.ends_with(if backend == DbBackend::Sqlite {
            " = ?"
        } else {
            " = $1"
        }));
        assert!(sql.contains("tenant_id"));
        assert!(sql.contains("event"));
    }
}

#[tokio::test]
#[ignore = "requires a PostgreSQL connection via RUSTOK_MIGRATION_SMOKE_ADMIN_URL"]
async fn postgres_dlq_scope_uses_independently_typed_binds_and_atomic_requeue() {
    use sea_orm::{
        ColumnTrait, ConnectionTrait, PaginatorTrait, QueryFilter, Statement, TransactionTrait,
    };

    let url = std::env::var("RUSTOK_MIGRATION_SMOKE_ADMIN_URL")
        .expect("isolated PostgreSQL test connection");
    assert!(
        url.starts_with("postgres://") || url.starts_with("postgresql://"),
        "PostgreSQL test URL must use postgres:// or postgresql://"
    );
    let db = Database::connect(&url).await.expect("connect PostgreSQL");
    let txn = db
        .begin()
        .await
        .expect("begin isolated fixture transaction");
    // The temporary table shadows any permanent sys_events table on this
    // connection. All reads and writes below use the same transaction.
    txn.execute_unprepared(
        "CREATE TEMP TABLE sys_events (id uuid PRIMARY KEY, tenant_id uuid, \
         event_type varchar(255) NOT NULL, schema_version smallint NOT NULL, \
         payload jsonb NOT NULL, status varchar(32) NOT NULL, retry_count integer NOT NULL, replay_generation bigint NOT NULL DEFAULT 0, \
         next_attempt_at timestamptz, last_error varchar(2048), claimed_by varchar(128), \
         claimed_at timestamptz, created_at timestamptz NOT NULL, dispatched_at timestamptz) \
         ON COMMIT DROP",
    )
    .await
    .expect("create transaction-local outbox fixture");
    txn.execute_unprepared(
        "CREATE TEMP TABLE outbox_dispatch_attempts (
            id uuid PRIMARY KEY, event_id uuid NOT NULL, claim_token text NOT NULL,
            started_at timestamptz NOT NULL, finished_at timestamptz, state text NOT NULL
         ) ON COMMIT DROP;
         CREATE TEMP TABLE outbox_delivery_checkpoints (
            event_id uuid PRIMARY KEY, route_key text NOT NULL, local_required boolean,
            primary_confirmed_at timestamptz
         ) ON COMMIT DROP;
         CREATE TEMP TABLE sys_event_consumer_receipts (
            outbox_event_id uuid NOT NULL, consumer_key text NOT NULL,
            event_type text NOT NULL, acknowledged_at timestamptz NOT NULL,
            PRIMARY KEY (outbox_event_id, consumer_key)
         ) ON COMMIT DROP;
         CREATE TEMP TABLE outbox_attempt_settlements (
            attempt_id uuid PRIMARY KEY, event_id uuid NOT NULL, expected_state text NOT NULL
         ) ON COMMIT DROP;
         CREATE TEMP TABLE outbox_primary_attempts (
            event_id uuid PRIMARY KEY, attempt_id uuid NOT NULL, legacy_inferred boolean NOT NULL
         ) ON COMMIT DROP",
    )
    .await
    .expect("create transaction-local attempt fixture");

    let owner = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let mut ids = Vec::new();
    for (tenant_id, payload) in [
        (Some(owner), serde_json::json!({"tenant_id": foreign})),
        (
            None,
            serde_json::json!({"tenant_id": owner, "event": {"tenant_id": foreign}}),
        ),
        (None, serde_json::json!({"event": {"tenant_id": owner}})),
        (
            None,
            serde_json::json!({"tenant_id": null, "event": {"tenant_id": foreign}}),
        ),
        (
            None,
            serde_json::json!({"tenant_id": "invalid", "event": {"tenant_id": foreign}}),
        ),
    ] {
        let id = Uuid::new_v4();
        entity::ActiveModel {
            id: Set(id),
            tenant_id: Set(tenant_id),
            event_type: Set("sample.failed".to_string()),
            schema_version: Set(1),
            payload: Set(payload),
            status: Set(SysEventStatus::Failed),
            retry_count: Set(1),
            next_attempt_at: Set(None),
            last_error: Set(None),
            claimed_by: Set(None),
            claimed_at: Set(None),
            created_at: Set(Utc::now()),
            dispatched_at: Set(None),
        }
        .insert(&txn)
        .await
        .expect("insert fixture event");
        ids.push(id);
    }

    let scoped = |tenant_id| {
        entity::Entity::find()
            .filter(entity::Column::Status.eq(SysEventStatus::Failed))
            .filter(super::sys_event_tenant_condition(
                DbBackend::Postgres,
                tenant_id,
            ))
    };
    assert_eq!(scoped(owner).count(&txn).await.expect("owner count"), 3);
    assert_eq!(scoped(foreign).count(&txn).await.expect("foreign count"), 0);
    for id in &ids {
        assert!(requeue_failed_event(&txn, foreign, *id, 0).await.is_err());
    }
    // A genuine unresolved attempt is a terminal validation refusal.
    txn.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO outbox_dispatch_attempts (id, event_id, claim_token, started_at, state) VALUES ($1, $2, 'test-claim', clock_timestamp(), 'open')",
        [Uuid::new_v4().into(), ids[0].into()],
    )).await.unwrap();
    assert!(matches!(
        requeue_failed_event(&txn, owner, ids[0], 0).await,
        Err(error) if error.kind == PortErrorKind::Validation
    ));
    txn.execute_unprepared("DELETE FROM outbox_dispatch_attempts")
        .await
        .unwrap();
    // Suppression is not proof of an ineligible event.
    txn.execute_unprepared(
        "CREATE FUNCTION pg_temp.suppress_requeue() RETURNS trigger LANGUAGE plpgsql AS $requeue$ BEGIN RETURN NULL; END $requeue$;
         CREATE TRIGGER suppress_requeue BEFORE UPDATE ON sys_events
         FOR EACH ROW EXECUTE FUNCTION pg_temp.suppress_requeue()"
    ).await.unwrap();
    assert!(matches!(
        requeue_failed_event(&txn, owner, ids[0], 0).await,
        Err(error) if error.retryable
    ));
    txn.execute_unprepared("DROP TRIGGER suppress_requeue ON sys_events")
        .await
        .unwrap();
    // Exercise all five nonempty projections and a page boundary in
    // the transaction-local fixture. Changing content without changing
    // row counts must be detected.
    txn.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO outbox_dispatch_attempts (id, event_id, claim_token, started_at, finished_at, state) SELECT md5(i::text)::uuid, $1, i::text, clock_timestamp(), clock_timestamp(), 'uncertain' FROM generate_series(1, 257) AS series(i)",
        [ids[0].into()],
    )).await.unwrap();
    txn.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO outbox_delivery_checkpoints (event_id, route_key, local_required, primary_confirmed_at) VALUES ($1, 'fixture-route', false, clock_timestamp())",
        [ids[0].into()],
    )).await.unwrap();
    txn.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO sys_event_consumer_receipts (outbox_event_id, consumer_key, event_type, acknowledged_at) SELECT $1, i::text, 'sample.failed', clock_timestamp() FROM generate_series(1, 257) AS series(i)",
        [ids[0].into()],
    )).await.unwrap();
    txn.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO outbox_attempt_settlements (attempt_id, event_id, expected_state) SELECT id, event_id, state FROM outbox_dispatch_attempts WHERE event_id = $1",
        [ids[0].into()],
    ))
    .await
    .unwrap();
    txn.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO outbox_primary_attempts (event_id, attempt_id, legacy_inferred) VALUES ($1, md5('1')::uuid, false)",
        [ids[0].into()],
    ))
    .await
    .unwrap();
    let history = crate::replay_audit::ReplayHistorySnapshot::capture(&txn, ids[0])
        .await
        .unwrap();
    for sql in [
        "UPDATE outbox_dispatch_attempts SET state = 'not_started' WHERE claim_token = '257'",
        "UPDATE outbox_delivery_checkpoints SET route_key = 'unexpected'",
        "UPDATE sys_event_consumer_receipts SET event_type = 'unexpected' WHERE consumer_key = '99'",
        "UPDATE outbox_attempt_settlements SET expected_state = 'confirmed' WHERE attempt_id = md5('257')::uuid",
        "UPDATE outbox_primary_attempts SET legacy_inferred = true",
        "UPDATE outbox_primary_attempts SET attempt_id = md5('2')::uuid",
        "DELETE FROM outbox_attempt_settlements WHERE attempt_id = md5('257')::uuid",
        "DELETE FROM outbox_primary_attempts",
    ] {
        let nested = txn.begin().await.unwrap();
        nested.execute_unprepared(sql).await.unwrap();
        assert!(history.verify(&nested, ids[0]).await.is_err(), "{sql}");
        nested.rollback().await.unwrap();
        history.verify(&txn, ids[0]).await.unwrap();
    }
    for id in &ids[..3] {
        requeue_failed_event(&txn, owner, *id, 0)
            .await
            .expect("owner can requeue event");
    }
    assert_eq!(
        scoped(owner)
            .count(&txn)
            .await
            .expect("remaining DLQ count"),
        0
    );
    assert_eq!(
        entity::Entity::find()
            .filter(entity::Column::Status.eq(SysEventStatus::Pending))
            .count(&txn)
            .await
            .expect("requeued count"),
        3
    );
    history.verify(&txn, ids[0]).await.unwrap();
    txn.rollback().await.expect("rollback temporary fixture");
}

#[tokio::test]
async fn dlq_total_counts_matches_beyond_bounded_page() {
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("connect sqlite");
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("create sys_events");
    let tenant_id = Uuid::new_v4();
    for _ in 0..3 {
        seed_failed_event(
            &db,
            Some(tenant_id),
            "sample.failed",
            serde_json::json!({"tenant_id": tenant_id}),
        )
        .await;
    }

    let owner = super::NativeOutboxDlq::new(db.clone());
    let context = rustok_api::PortContext::new(
        tenant_id.to_string(),
        rustok_api::PortActor::user(Uuid::new_v4().to_string()),
        "und",
        "dlq-list",
    )
    .with_deadline(std::time::Duration::from_secs(5));
    let request = rustok_outbox_ports::DlqListRequest {
        tenant_id,
        filter: DlqFilter {
            event_type: Some("  sample.failed  ".into()),
            created_after: None,
            limit: 2,
        }
        .normalized(),
    };
    let page = rustok_outbox_ports::OutboxDlqPort::list_failed_events(
        &owner,
        context.clone(),
        request.clone(),
    )
    .await
    .expect("selected owner page");
    page.validate(&request).unwrap();
    let mut foreign_request = request;
    foreign_request.tenant_id = Uuid::new_v4();
    assert_eq!(
        rustok_outbox_ports::OutboxDlqPort::list_failed_events(&owner, context, foreign_request)
            .await
            .unwrap_err()
            .kind,
        PortErrorKind::Forbidden
    );
    assert_eq!(page.total, 3);
    assert_eq!(page.items.len(), 2);
    assert!(page.items.iter().all(|row| row.replay_generation == 0));
    assert!(
        list_failed_events(
            &db,
            Uuid::nil(),
            DlqFilter {
                event_type: None,
                created_after: None,
                limit: 1,
            }
        )
        .await
        .is_err()
    );
    let foreign = list_failed_events(
        &db,
        Uuid::new_v4(),
        DlqFilter {
            event_type: None,
            created_after: None,
            limit: 200,
        },
    )
    .await
    .unwrap();
    assert_eq!(foreign.total, 0);
    assert!(foreign.items.is_empty());
}

#[tokio::test]
async fn dlq_scope_prefers_canonical_tenant_and_replay_is_atomic() {
    use super::sys_event_tenant_condition;
    use sea_orm::{ColumnTrait, PaginatorTrait, QueryFilter};

    let db = Database::connect("sqlite::memory:")
        .await
        .expect("connect sqlite");
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("create sys_events");

    let owning_tenant = Uuid::new_v4();
    let foreign_tenant = Uuid::new_v4();
    // An unbackfilled row must prefer its canonical JSON tenant over legacy data.
    let event_id = seed_failed_event(
        &db,
        None,
        "sample.failed",
        serde_json::json!({
            "tenant_id": owning_tenant,
            "event": {"tenant_id": foreign_tenant}
        }),
    )
    .await;

    let count_for = |tenant_id| {
        entity::Entity::find()
            .filter(entity::Column::Status.eq(SysEventStatus::Failed))
            .filter(sys_event_tenant_condition(DbBackend::Sqlite, tenant_id))
    };
    assert_eq!(count_for(owning_tenant).count(&db).await.unwrap(), 1);
    assert_eq!(count_for(foreign_tenant).count(&db).await.unwrap(), 0);

    // The foreign tenant cannot turn a failed event into a pending one
    // even when the caller knows the event UUID.
    assert!(
        requeue_failed_event(&db, foreign_tenant, event_id, 0)
            .await
            .is_err()
    );
    assert_eq!(
        entity::Entity::find_by_id(event_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .status,
        SysEventStatus::Failed
    );

    replay_with_receipt(
        &db,
        owning_tenant,
        Uuid::new_v4(),
        None,
        event_id,
        Uuid::new_v4(),
        0,
    )
    .await
    .expect("canonical tenant can requeue its own failed event");
    assert_eq!(
        entity::Entity::find_by_id(event_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .status,
        SysEventStatus::Pending
    );
}

#[tokio::test]
async fn suppressed_requeue_is_retryable_and_does_not_poison_receipt() {
    use sea_orm::{ConnectionTrait, Statement};
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("connect sqlite");
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("create sys_events");
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let key = Uuid::new_v4();
    let id = seed_failed_event(
        &db,
        Some(tenant),
        "sample.failed",
        serde_json::json!({"tenant_id": tenant}),
    )
    .await;
    let before = entity::Entity::find_by_id(id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    db.execute_unprepared(
        "CREATE TRIGGER suppress_requeue BEFORE UPDATE OF status ON sys_events
         WHEN OLD.status = 'failed' AND NEW.status = 'pending'
         BEGIN SELECT RAISE(IGNORE); END",
    )
    .await
    .unwrap();
    for _ in 0..2 {
        let error = replay_with_receipt(&db, tenant, actor, None, id, key, 0)
            .await
            .unwrap_err();
        assert!(
            error.retryable,
            "suppressed write must not become a terminal refusal"
        );
        assert_eq!(error.code, "outbox.dlq_replay_unavailable");
        assert_eq!(
            entity::Entity::find_by_id(id)
                .one(&db)
                .await
                .unwrap()
                .as_ref(),
            Some(&before)
        );
        let generation = db
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT replay_generation FROM sys_events",
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<i64>("", "replay_generation")
            .unwrap();
        assert_eq!(generation, 0);
        let audit = db
            .query_all_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT * FROM outbox_dlq_replay_audit",
            ))
            .await
            .unwrap();
        assert!(audit.is_empty());
    }
    db.execute_unprepared("DROP TRIGGER suppress_requeue")
        .await
        .unwrap();
    replay_with_receipt(&db, tenant, actor, None, id, key, 0)
        .await
        .unwrap();
    replay_with_receipt(&db, tenant, actor, None, id, key, 0)
        .await
        .unwrap();
    assert_eq!(
        entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .status,
        SysEventStatus::Pending
    );
    let generation = db
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT replay_generation FROM sys_events",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<i64>("", "replay_generation")
        .unwrap();
    assert_eq!(generation, 1);
    let audit = db
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT * FROM outbox_dlq_replay_audit",
        ))
        .await
        .unwrap();
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].try_get::<i64>("", "replay_generation").unwrap(), 0);
}

#[tokio::test]
async fn replay_authority_denial_at_commit_rolls_back_and_fences_retained_outcomes() {
    use sea_orm::{ConnectionTrait, Statement};
    let db = Database::connect("sqlite::memory:").await.unwrap();
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let id = seed_failed_event(
        &db,
        Some(tenant),
        "sample.failed",
        serde_json::json!({"tenant_id": tenant}),
    )
    .await;
    let key = Uuid::new_v4();
    let before = entity::Entity::find_by_id(id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let denied = || FixtureAuthority { deny_commit: true };
    let error = replay_with_authority(&db, tenant, actor, None, id, key, 0, denied())
        .await
        .unwrap_err();
    assert_eq!(error.code, "outbox.dlq_operator_denied");
    assert_eq!(
        entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .as_ref(),
        Some(&before)
    );
    assert!(
        db.query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT * FROM outbox_dlq_replay_audit"
        ))
        .await
        .unwrap()
        .is_empty()
    );
    replay_with_receipt(&db, tenant, actor, None, id, key, 0)
        .await
        .unwrap();
    let error = replay_with_authority(&db, tenant, actor, None, id, key, 0, denied())
        .await
        .unwrap_err();
    assert_eq!(
        error.code, "outbox.dlq_operator_denied",
        "retained success cannot bypass authorization"
    );

    let refusal_key = Uuid::new_v4();
    let error = replay_with_authority(&db, tenant, actor, None, id, refusal_key, 1, denied())
        .await
        .unwrap_err();
    assert_eq!(error.code, "outbox.dlq_operator_denied");
    let refused = replay_with_receipt(&db, tenant, actor, None, id, refusal_key, 1)
        .await
        .unwrap_err();
    assert_eq!(refused.code, "outbox.dlq_replay_not_failed");
    let error = replay_with_authority(&db, tenant, actor, None, id, refusal_key, 1, denied())
        .await
        .unwrap_err();
    assert_eq!(
        error.code, "outbox.dlq_operator_denied",
        "retained refusal cannot bypass authorization"
    );
    assert_eq!(
        db.query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT * FROM outbox_dlq_replay_audit"
        ))
        .await
        .unwrap()
        .len(),
        1
    );
}

#[tokio::test]
async fn replay_rolls_back_history_changes_during_requeue_and_receipt_settlement() {
    use crate::OutboxConsumer;
    use sea_orm::{ConnectionTrait, Statement, TransactionTrait};
    let db = Database::connect("sqlite::memory:").await.unwrap();
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let id = seed_failed_event(
        &db,
        Some(tenant),
        "sample.failed",
        serde_json::json!({"tenant_id": tenant}),
    )
    .await;
    let key = Uuid::new_v4();
    let consumer = OutboxConsumer::new(db.clone());
    for key in ["existing.consumer", "unexpected.consumer"] {
        consumer
            .register_required_event_types(key, &["sample.failed".to_string()])
            .await
            .unwrap();
    }
    consumer
        .acknowledge_existing("existing.consumer", id)
        .await
        .unwrap();
    let before = entity::Entity::find_by_id(id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    let read_history = db.begin().await.unwrap();
    let history = crate::replay_audit::ReplayHistorySnapshot::capture(&read_history, id)
        .await
        .unwrap();
    read_history.commit().await.unwrap();

    // Both fault injections use a legal consumer receipt INSERT, without
    // dropping the built-in immutability or source ownership guards.
    for sql in [
        "CREATE TRIGGER unexpected_ack AFTER UPDATE OF status ON sys_events
         WHEN OLD.status = 'failed' AND NEW.status = 'pending'
         BEGIN
           INSERT INTO sys_event_consumer_receipts (outbox_event_id, consumer_key, event_type, acknowledged_at)
           VALUES (NEW.id, 'unexpected.consumer', NEW.event_type, CURRENT_TIMESTAMP);
         END",
        "CREATE TRIGGER unexpected_ack AFTER UPDATE OF status ON owner_operation_receipts
         WHEN NEW.status = 'completed' AND NEW.owner_slug = 'outbox' AND NEW.operation = 'dlq-replay'
         BEGIN
           INSERT INTO sys_event_consumer_receipts (outbox_event_id, consumer_key, event_type, acknowledged_at)
           SELECT id, 'unexpected.consumer', event_type, CURRENT_TIMESTAMP FROM sys_events;
         END",
    ] {
        db.execute_unprepared(sql).await.unwrap();
        let error = replay_with_receipt(&db, tenant, actor, None, id, key, 0).await.unwrap_err();
        assert!(error.retryable);
        assert_eq!(entity::Entity::find_by_id(id).one(&db).await.unwrap().as_ref(), Some(&before));
        let verify = db.begin().await.unwrap();
        history.verify(&verify, id).await.unwrap();
        let generation = verify.query_one_raw(Statement::from_string(
            DbBackend::Sqlite, "SELECT replay_generation FROM sys_events",
        )).await.unwrap().unwrap().try_get::<i64>("", "replay_generation").unwrap();
        assert_eq!(generation, 0);
        let audit = verify.query_all_raw(Statement::from_string(
            DbBackend::Sqlite, "SELECT * FROM outbox_dlq_replay_audit",
        )).await.unwrap();
        assert!(audit.is_empty());
        verify.commit().await.unwrap();
        db.execute_unprepared("DROP TRIGGER unexpected_ack").await.unwrap();
    }
    replay_with_receipt(&db, tenant, actor, None, id, key, 0)
        .await
        .unwrap();
    let verify = db.begin().await.unwrap();
    history.verify(&verify, id).await.unwrap();
    let generation = verify
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT replay_generation FROM sys_events",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<i64>("", "replay_generation")
        .unwrap();
    assert_eq!(generation, 1);
    assert_eq!(
        verify
            .query_all_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT * FROM outbox_dlq_replay_audit",
            ))
            .await
            .unwrap()
            .len(),
        1
    );
    verify.commit().await.unwrap();
}

#[tokio::test]
async fn replay_audit_requires_the_exact_live_receipt_request() {
    use crate::{
        idempotency::{self, Admission, Lease, OwnerOperationScope},
        replay_audit,
    };
    use sea_orm::{ConnectionTrait, Statement, TransactionTrait};
    let db = Database::connect("sqlite::memory:").await.unwrap();
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let client = Uuid::new_v4();
    let id = seed_failed_event(
        &db,
        Some(tenant),
        "sample.failed",
        serde_json::json!({"tenant_id": tenant}),
    )
    .await;
    let request = replay_audit::request(id, actor, Some(client), 0);
    // Preserve the deployed request identity and serialization.
    assert_eq!(
        request,
        serde_json::json!({"event_id": id, "actor_id": actor, "client_id": client, "replay_generation": 0})
    );
    let Admission::Run(lease) = idempotency::admit(
        &db,
        OwnerOperationScope::Tenant(tenant),
        "outbox",
        "audit-binding-test",
        "dlq-replay",
        &request,
    )
    .await
    .unwrap() else {
        panic!("fresh receipt")
    };
    let txn = db.begin().await.unwrap();
    idempotency::lock_current(&txn, lease).await.unwrap();
    requeue_failed_event(&txn, tenant, id, 0).await.unwrap();
    let exact = replay_audit::ReplayAuditIdentity {
        operation_id: lease.operation_id,
        tenant_id: tenant,
        actor_id: actor,
        client_id: Some(client),
        event_id: id,
        generation: 0,
    };
    for wrong in [
        replay_audit::ReplayAuditIdentity {
            actor_id: Uuid::new_v4(),
            ..exact
        },
        replay_audit::ReplayAuditIdentity {
            client_id: None,
            ..exact
        },
        replay_audit::ReplayAuditIdentity {
            client_id: Some(Uuid::new_v4()),
            ..exact
        },
        replay_audit::ReplayAuditIdentity {
            event_id: Uuid::new_v4(),
            ..exact
        },
        replay_audit::ReplayAuditIdentity {
            generation: 1,
            ..exact
        },
        replay_audit::ReplayAuditIdentity {
            tenant_id: Uuid::new_v4(),
            ..exact
        },
        replay_audit::ReplayAuditIdentity {
            operation_id: Uuid::new_v4(),
            ..exact
        },
    ] {
        assert!(
            replay_audit::append(&txn, lease, wrong).await.is_err(),
            "{wrong:?}"
        );
    }
    let stale = Lease {
        operation_id: lease.operation_id,
        token: Uuid::new_v4(),
    };
    assert!(replay_audit::append(&txn, stale, exact).await.is_err());
    let rows = txn
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT * FROM outbox_dlq_replay_audit",
        ))
        .await
        .unwrap();
    assert!(rows.is_empty());
    // A privileged raw INSERT with otherwise matching authority cannot
    // manufacture an audit timestamp before its parents or in the future.
    for timestamp in [0_i64, i64::MAX] {
        let sql = format!(
            "INSERT INTO outbox_dlq_replay_audit
             (operation_id,event_id,tenant_id,actor_id,client_id,replay_generation,recorded_at_ms)
             VALUES ('{}','{}','{}','{}','{}',0,{timestamp})",
            lease.operation_id, id, tenant, actor, client,
        );
        assert!(txn.execute_unprepared(&sql).await.is_err());
    }
    let record = replay_audit::append(&txn, lease, exact).await.unwrap();
    idempotency::complete(
        &txn,
        lease,
        &serde_json::json!({"id": id, "status": "requeued"}),
    )
    .await
    .unwrap();
    replay_audit::verify(&txn, &record).await.unwrap();
    txn.commit().await.unwrap();
    let rows = db
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT * FROM outbox_dlq_replay_audit",
        ))
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].try_get::<String>("", "actor_id").unwrap(),
        actor.to_string()
    );
}

#[tokio::test]
async fn replay_audit_failure_rolls_back_requeue_and_allows_same_key_retry() {
    use sea_orm::{ConnectionTrait, Statement};
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("connect sqlite");
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("create sys_events");
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let client = Uuid::new_v4();
    let key = Uuid::new_v4();
    let id = seed_failed_event(
        &db,
        Some(tenant),
        "sample.failed",
        serde_json::json!({"tenant_id": tenant}),
    )
    .await;
    let before = entity::Entity::find_by_id(id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    db.execute_unprepared(
        "CREATE TRIGGER suppress_replay_audit BEFORE INSERT ON outbox_dlq_replay_audit
         BEGIN SELECT RAISE(IGNORE); END",
    )
    .await
    .unwrap();
    assert!(
        replay_with_receipt(&db, tenant, actor, Some(client), id, key, 0)
            .await
            .is_err()
    );
    assert_eq!(
        entity::Entity::find_by_id(id).one(&db).await.unwrap(),
        Some(before)
    );
    db.execute_unprepared("DROP TRIGGER suppress_replay_audit")
        .await
        .unwrap();
    replay_with_receipt(&db, tenant, actor, Some(client), id, key, 0)
        .await
        .unwrap();
    replay_with_receipt(&db, tenant, actor, Some(client), id, key, 0)
        .await
        .unwrap();
    let rows = db
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT * FROM outbox_dlq_replay_audit",
        ))
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].try_get::<String>("", "event_id").unwrap(),
        id.to_string()
    );
    assert_eq!(
        rows[0].try_get::<String>("", "tenant_id").unwrap(),
        tenant.to_string()
    );
    assert_eq!(
        rows[0].try_get::<String>("", "actor_id").unwrap(),
        actor.to_string()
    );
    assert_eq!(
        rows[0].try_get::<String>("", "client_id").unwrap(),
        client.to_string()
    );
    assert_eq!(rows[0].try_get::<i64>("", "replay_generation").unwrap(), 0);
    for sql in [
        "UPDATE outbox_dlq_replay_audit SET replay_generation = 99",
        "DELETE FROM outbox_dlq_replay_audit",
        "INSERT OR REPLACE INTO outbox_dlq_replay_audit SELECT * FROM outbox_dlq_replay_audit",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
    }
    let relay = OutboxRelay::new(db.clone(), Arc::new(OutboxTransport::new(db.clone())));
    assert_eq!(relay.process_pending_once(Some(1)).await.unwrap(), 1);
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let report = crate::OutboxRetention::new(db.clone())
        .with_config(crate::OutboxRetentionConfig {
            failed_retention: Some(chrono::Duration::milliseconds(1)),
            receipt_retention: Some(chrono::Duration::milliseconds(1)),
            ..Default::default()
        })
        .prune_once()
        .await
        .unwrap();
    assert_eq!(report.pruned_failed, 1);
    assert_eq!(report.pruned_receipts, 1);
    assert!(
        entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .is_none()
    );
    let rows = db
        .query_all_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT * FROM outbox_dlq_replay_audit",
        ))
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].try_get::<String>("", "event_id").unwrap(),
        id.to_string()
    );
    assert_eq!(
        rows[0].try_get::<String>("", "actor_id").unwrap(),
        actor.to_string()
    );
}

#[tokio::test]
async fn retained_replay_receipt_does_not_requeue_a_later_dlq_cycle() {
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("connect sqlite");
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("create sys_events");
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let key = Uuid::new_v4();
    let id = seed_failed_event(
        &db,
        Some(tenant),
        "sample.failed",
        serde_json::json!({"tenant_id": tenant}),
    )
    .await;
    replay_with_receipt(&db, tenant, actor, None, id, key, 0)
        .await
        .unwrap();
    let relay = OutboxRelay::new(db.clone(), Arc::new(OutboxTransport::new(db.clone())));
    assert_eq!(relay.process_pending_once(Some(1)).await.unwrap(), 1);
    let failed = entity::Entity::find_by_id(id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(failed.status, SysEventStatus::Failed);
    replay_with_receipt(&db, tenant, actor, None, id, key, 0)
        .await
        .unwrap();
    assert_eq!(
        entity::Entity::find_by_id(id).one(&db).await.unwrap(),
        Some(failed)
    );
    assert!(
        replay_with_receipt(&db, tenant, actor, None, Uuid::new_v4(), key, 0)
            .await
            .is_err()
    );
    // A fresh key has no retained receipt: the old generation must
    // independently reject it, including after receipt retention.
    let stale = replay_with_receipt(&db, tenant, actor, None, id, Uuid::new_v4(), 0)
        .await
        .unwrap_err();
    assert_eq!(stale.kind, rustok_api::PortErrorKind::Conflict);
    replay_with_receipt(&db, tenant, actor, None, id, Uuid::new_v4(), 1)
        .await
        .unwrap();
    assert_eq!(
        entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .status,
        SysEventStatus::Pending
    );
}

#[tokio::test]
async fn retained_success_requires_permanent_replay_audit() {
    use sea_orm::ConnectionTrait;
    let db = Database::connect("sqlite::memory:").await.unwrap();
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .unwrap();
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let key = Uuid::new_v4();
    let client = Some(Uuid::new_v4());
    let id = seed_failed_event(
        &db,
        Some(tenant),
        "sample.failed",
        serde_json::json!({"tenant_id": tenant}),
    )
    .await;
    replay_with_receipt(&db, tenant, actor, client, id, key, 0)
        .await
        .unwrap();
    replay_with_receipt(&db, tenant, actor, client, id, key, 0)
        .await
        .unwrap();
    let before = entity::Entity::find_by_id(id).one(&db).await.unwrap();

    // Explicit privileged corruption injection must bypass the new FK
    // as well as the original immutable audit guard.
    crate::migration::drop_outbox_replay_audit_obligation(&SchemaManager::new(&db))
        .await
        .unwrap();
    db.execute_unprepared("DROP TRIGGER outbox_dlq_replay_audit_no_delete")
        .await
        .unwrap();
    db.execute_unprepared("DELETE FROM outbox_dlq_replay_audit")
        .await
        .unwrap();
    let error = replay_with_receipt(&db, tenant, actor, client, id, key, 0)
        .await
        .expect_err("retained success requires its audit");
    assert_eq!(error.code, "outbox.dlq_replay_unavailable");
    assert_eq!(
        entity::Entity::find_by_id(id).one(&db).await.unwrap(),
        before
    );
}

#[tokio::test]
async fn replay_refusal_is_retained_after_event_fails_again() {
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("connect sqlite");
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("create sys_events");
    let tenant = Uuid::new_v4();
    let actor = Uuid::new_v4();
    let id = seed_failed_event(
        &db,
        Some(tenant),
        "sample.failed",
        serde_json::json!({"tenant_id": tenant}),
    )
    .await;
    replay_with_receipt(&db, tenant, actor, None, id, Uuid::new_v4(), 0)
        .await
        .unwrap();
    let key = Uuid::new_v4();
    let first = replay_with_receipt(&db, tenant, actor, None, id, key, 1)
        .await
        .unwrap_err();
    assert_eq!(first.kind, rustok_api::PortErrorKind::Validation);
    let relay = OutboxRelay::new(db.clone(), Arc::new(OutboxTransport::new(db.clone())));
    assert_eq!(relay.process_pending_once(Some(1)).await.unwrap(), 1);
    let again = replay_with_receipt(&db, tenant, actor, None, id, key, 1)
        .await
        .unwrap_err();
    assert_eq!(again.code, first.code);
    assert_eq!(
        entity::Entity::find_by_id(id)
            .one(&db)
            .await
            .unwrap()
            .unwrap()
            .status,
        SysEventStatus::Failed
    );
}

#[tokio::test]
async fn replay_generation_rejects_direct_reset_and_unfenced_state_edge() {
    use sea_orm::ConnectionTrait;
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("connect sqlite");
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("create sys_events");
    let tenant = Uuid::new_v4();
    let id = seed_failed_event(
        &db,
        Some(tenant),
        "sample.failed",
        serde_json::json!({"tenant_id": tenant}),
    )
    .await;
    for sql in [
        "UPDATE sys_events SET replay_generation = 1",
        "UPDATE sys_events SET status = 'pending', retry_count = 0, last_error = NULL",
        "UPDATE sys_events SET status = 'pending', retry_count = 0, last_error = NULL, replay_generation = 2",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err(), "{sql}");
    }
    replay_with_receipt(&db, tenant, Uuid::new_v4(), None, id, Uuid::new_v4(), 0)
        .await
        .unwrap();
    assert!(
        db.execute_unprepared("UPDATE sys_events SET replay_generation = 0")
            .await
            .is_err()
    );
    let row = db
        .query_one_raw(sea_orm::Statement::from_string(
            DbBackend::Sqlite,
            "SELECT replay_generation FROM sys_events",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<i64>("", "replay_generation").unwrap(), 1);
}

#[tokio::test]
async fn replay_readback_mismatch_rolls_back_on_plain_connection() {
    use sea_orm::ConnectionTrait;
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("connect sqlite");
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("create sys_events");
    let tenant_id = Uuid::new_v4();
    let id = seed_failed_event(
        &db,
        Some(tenant_id),
        "sample.failed",
        serde_json::json!({"tenant_id": tenant_id}),
    )
    .await;
    let before = entity::Entity::find_by_id(id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    // Isolate full-row readback from schema enforcement.
    db.execute_unprepared("DROP TRIGGER outbox_event_envelope_guard")
        .await
        .unwrap();
    db.execute_unprepared(
        "CREATE TRIGGER rewrite_replay AFTER UPDATE OF status ON sys_events
         WHEN OLD.status = 'failed' AND NEW.status = 'pending'
         BEGIN UPDATE sys_events SET event_type = 'unexpected.rewrite' WHERE id = NEW.id; END",
    )
    .await
    .unwrap();
    assert!(requeue_failed_event(&db, tenant_id, id, 0).await.is_err());
    assert_eq!(
        entity::Entity::find_by_id(id).one(&db).await.unwrap(),
        Some(before)
    );
    db.execute_unprepared("DROP TRIGGER rewrite_replay")
        .await
        .unwrap();
    replay_with_receipt(&db, tenant_id, Uuid::new_v4(), None, id, Uuid::new_v4(), 0)
        .await
        .unwrap();
    let saved = entity::Entity::find_by_id(id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.event_type, "sample.failed");
    assert_eq!(saved.status, SysEventStatus::Pending);
}

#[tokio::test]
async fn concurrent_dlq_replay_has_exactly_one_winner() {
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("connect sqlite");
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("create sys_events");
    let tenant_id = Uuid::new_v4();
    let id = seed_failed_event(
        &db,
        Some(tenant_id),
        "sample.failed",
        serde_json::json!({"tenant_id": tenant_id}),
    )
    .await;

    let (first, second) = tokio::join!(
        replay_with_receipt(&db, tenant_id, Uuid::new_v4(), None, id, Uuid::new_v4(), 0),
        replay_with_receipt(&db, tenant_id, Uuid::new_v4(), None, id, Uuid::new_v4(), 0),
    );
    assert_ne!(first.is_ok(), second.is_ok(), "only one replay may win");
    let saved = entity::Entity::find_by_id(id)
        .one(&db)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.status, SysEventStatus::Pending);
    assert_eq!(saved.retry_count, 0);
    assert!(saved.last_error.is_none());
    assert!(saved.claimed_by.is_none());
    assert!(saved.claimed_at.is_none());
}

#[tokio::test]
async fn dlq_legacy_tenant_fallback_requires_missing_canonical_key() {
    use super::sys_event_tenant_condition;
    use sea_orm::{PaginatorTrait, QueryFilter};

    let db = Database::connect("sqlite::memory:")
        .await
        .expect("connect sqlite");
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("create sys_events");

    let tenant_id = Uuid::new_v4();
    let id = seed_failed_event(
        &db,
        None,
        "legacy.failed",
        serde_json::json!({"event": {"tenant_id": tenant_id}}),
    )
    .await;
    assert_eq!(
        entity::Entity::find()
            .filter(sys_event_tenant_condition(DbBackend::Sqlite, tenant_id))
            .count(&db)
            .await
            .unwrap(),
        1
    );
    replay_with_receipt(&db, tenant_id, Uuid::new_v4(), None, id, Uuid::new_v4(), 0)
        .await
        .expect("legacy tenant fallback should remain usable");
}

#[tokio::test]
async fn requeue_nonexistent_event_fails() {
    let db = Database::connect("sqlite::memory:")
        .await
        .expect("connect sqlite");
    SysEventsMigration
        .up(&SchemaManager::new(&db))
        .await
        .expect("create sys_events");

    let non_existent_id = Uuid::new_v4();
    let result = requeue_failed_event(&db, Uuid::new_v4(), non_existent_id, 0).await;
    assert!(result.is_err());
}
