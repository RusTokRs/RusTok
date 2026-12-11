use std::sync::Arc;

use rustok_core::{MigrationSource, events::SqlEventIntakeSource};
use rustok_events_module::OutboxIntakeSource;
use rustok_notifications::api::{
    NotificationSourceEventRef, NotificationSourceSlug, NotificationTypeKey,
};
use rustok_notifications::entities::source_inbox;
use rustok_notifications::{
    MAX_NOTIFICATION_OUTBOX_INTAKE_BATCH_SIZE, NotificationError, NotificationEventIntake,
    NotificationIntakeSource, NotificationOutboxEnvelopeDecoder, NotificationOutboxEnvelopeRecord,
    NotificationOutboxIntakeOutcome, NotificationOutboxIntakeReceiptPort,
    NotificationOutboxIntakeWorker, NotificationResult, NotificationsModule,
};
use sea_orm::{
    ColumnTrait, ConnectOptions, ConnectionTrait, Database, DatabaseConnection, EntityTrait,
    PaginatorTrait, QueryFilter,
};
use sea_orm_migration::SchemaManager;
use serde::Deserialize;
use uuid::Uuid;

const EVENT_TYPE: &str = "forum.topic.created";
const SOURCE: &str = "forum";

#[derive(Debug, Deserialize)]
struct FakeEnvelopePayload {
    tenant_id: Option<Uuid>,
    source_event_id: Option<Uuid>,
    source_revision: Option<u64>,
    permanent_invalid: Option<bool>,
    retryable: Option<bool>,
    decoded_event_type: Option<String>,
    previous_source_id: Option<Uuid>,
}

#[derive(Debug, Default)]
struct FakeDecoder;

impl NotificationOutboxEnvelopeDecoder for FakeDecoder {
    fn decode(
        &self,
        envelope: &NotificationOutboxEnvelopeRecord,
    ) -> NotificationResult<NotificationSourceEventRef> {
        let payload: FakeEnvelopePayload = serde_json::from_value(envelope.payload.clone())?;
        if payload.retryable.unwrap_or(false) {
            return Err(NotificationError::SourceUnavailable);
        }
        if payload.permanent_invalid.unwrap_or(false) {
            return Err(NotificationError::InvalidEvent);
        }
        NotificationSourceEventRef::new(
            payload.tenant_id.ok_or(NotificationError::InvalidEvent)?,
            payload
                .source_event_id
                .ok_or(NotificationError::InvalidEvent)?,
            NotificationSourceSlug::new(SOURCE).map_err(|_| NotificationError::InvalidEvent)?,
            NotificationTypeKey::new(
                payload
                    .decoded_event_type
                    .unwrap_or_else(|| envelope.event_type.clone()),
            )
            .map_err(|_| NotificationError::InvalidEvent)?,
            payload
                .source_revision
                .ok_or(NotificationError::InvalidEvent)?,
        )
        .map_err(|_| NotificationError::InvalidEvent)
    }

    fn decode_source(
        &self,
        envelope: &NotificationOutboxEnvelopeRecord,
    ) -> NotificationResult<NotificationIntakeSource> {
        let source = NotificationIntakeSource::from(self.decode(envelope)?);
        let payload: FakeEnvelopePayload = serde_json::from_value(envelope.payload.clone())?;
        match payload.previous_source_id {
            Some(id) => source.with_previous_id(id),
            None => Ok(source),
        }
    }
}

#[derive(Debug)]
struct TestOutboxReceiptPort {
    fail: bool,
}

#[async_trait::async_trait]
impl NotificationOutboxIntakeReceiptPort for TestOutboxReceiptPort {
    async fn acknowledge_in_transaction(
        &self,
        transaction: &sea_orm::DatabaseTransaction,
        consumer_key: &str,
        outbox_event_id: Uuid,
        event_type: &str,
    ) -> NotificationResult<()> {
        if self.fail {
            return Err(NotificationError::Database(sea_orm::DbErr::Custom(
                "simulated outbox acknowledgement failure".to_string(),
            )));
        }
        transaction
            .execute_unprepared(&format!(
                "INSERT OR IGNORE INTO test_outbox_consumer_receipts \
                 (outbox_event_id, consumer_key, event_type) \
                 VALUES ('{outbox_event_id}', '{consumer_key}', '{event_type}')"
            ))
            .await?;
        Ok(())
    }
}

#[tokio::test]
async fn terminal_intake_receipt_and_outbox_ack_commit_atomically() {
    let db = setup().await;
    let tenant_id = Uuid::new_v4();
    insert_tenant(&db, tenant_id).await;
    let accepted_id = Uuid::new_v4();
    let source_event_id = Uuid::new_v4();
    insert_outbox_event(
        &db,
        accepted_id,
        1,
        serde_json::json!({
            "tenant_id": tenant_id,
            "source_event_id": source_event_id,
            "source_revision": 1,
        }),
        1,
    )
    .await;
    let worker = intake_worker(db.clone(), 8)
        .expect("worker")
        .with_receipt_port(
            "test.notifications",
            Arc::new(TestOutboxReceiptPort { fail: false }),
        )
        .expect("receipt port");
    let accepted = worker
        .process_outbox_event(accepted_id)
        .await
        .expect("accepted receipt and outbox acknowledgement commit together");
    assert!(matches!(
        accepted,
        NotificationOutboxIntakeOutcome::Accepted(_)
    ));
    let ack_count: i64 = db
        .query_one_raw(sea_orm::Statement::from_string(
            db.get_database_backend(),
            "SELECT COUNT(*) AS count FROM test_outbox_consumer_receipts".to_string(),
        ))
        .await
        .expect("ack query")
        .expect("ack row")
        .try_get("", "count")
        .expect("ack count");
    assert_eq!(ack_count, 1);

    let rejected_id = Uuid::new_v4();
    insert_outbox_event(
        &db,
        rejected_id,
        1,
        serde_json::json!({"permanent_invalid": true}),
        2,
    )
    .await;
    let failing_worker = intake_worker(db.clone(), 8)
        .expect("worker")
        .with_receipt_port(
            "test.notifications",
            Arc::new(TestOutboxReceiptPort { fail: true }),
        )
        .expect("receipt port");
    let error = failing_worker
        .process_outbox_event(rejected_id)
        .await
        .expect_err("ack failure must roll back the permanent rejection");
    assert!(error.is_retryable());
    assert_eq!(
        db.query_one_raw(sea_orm::Statement::from_string(
            db.get_database_backend(),
            "SELECT COUNT(*) AS count FROM notification_outbox_intake_rejections".to_string(),
        ))
        .await
        .expect("rejection query")
        .expect("rejection row")
        .try_get::<i64>("", "count")
        .expect("rejection count"),
        0,
        "the notification rejection must not commit without its Outbox acknowledgement"
    );
}

#[tokio::test]
async fn decoder_cannot_acknowledge_a_different_event_type() {
    let db = setup().await;
    let tenant_id = Uuid::new_v4();
    insert_tenant(&db, tenant_id).await;
    let event_id = Uuid::new_v4();
    insert_outbox_event(
        &db,
        event_id,
        1,
        serde_json::json!({
            "tenant_id": tenant_id, "source_event_id": Uuid::new_v4(),
            "source_revision": 1, "decoded_event_type": "forum.topic.replied"
        }),
        1,
    )
    .await;
    let worker = intake_worker(db.clone(), 8)
        .unwrap()
        .with_receipt_port(
            "test.notifications",
            Arc::new(TestOutboxReceiptPort { fail: false }),
        )
        .unwrap();
    let error = worker.process_outbox_event(event_id).await.unwrap_err();
    assert_eq!(error.stable_code(), "NOTIFICATION_SOURCE_IDENTITY_CONFLICT");
    assert_eq!(source_inbox::Entity::find().count(&db).await.unwrap(), 0);
    for table in [
        "notification_outbox_intake_receipts",
        "notification_outbox_intake_rejections",
        "test_outbox_consumer_receipts",
    ] {
        let count = db
            .query_one_raw(sea_orm::Statement::from_string(
                db.get_database_backend(),
                format!("SELECT COUNT(*) AS count FROM {table}"),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get::<i64>("", "count")
            .unwrap();
        assert_eq!(count, 0);
    }
}

#[tokio::test]
async fn terminal_outcome_replay_is_serialized_and_conflicting_legacy_pair_fails_closed() {
    let db = setup().await;
    let tenant_id = Uuid::new_v4();
    insert_tenant(&db, tenant_id).await;
    let event_id = Uuid::new_v4();
    insert_outbox_event(
        &db,
        event_id,
        1,
        serde_json::json!({
            "tenant_id": tenant_id, "source_event_id": Uuid::new_v4(), "source_revision": 1
        }),
        1,
    )
    .await;
    let worker = intake_worker(db.clone(), 8).unwrap();
    let (first, second) = tokio::join!(
        worker.process_outbox_event(event_id),
        worker.process_outbox_event(event_id),
    );
    let first = first.unwrap();
    let second = second.unwrap();
    assert_ne!(first.replayed(), second.replayed());
    let (
        NotificationOutboxIntakeOutcome::Accepted(first),
        NotificationOutboxIntakeOutcome::Accepted(second),
    ) = (first, second)
    else {
        panic!("both workers must replay the same acceptance")
    };
    assert_eq!(first.source_inbox_id, second.source_inbox_id);
    assert_eq!(source_inbox::Entity::find().count(&db).await.unwrap(), 1);
    // Emulate contradictory state from a pre-fence deployment.
    db.execute_unprepared(
        "DROP TRIGGER notification_outbox_intake_rejection_terminal_guard_insert",
    )
    .await
    .unwrap();
    db.execute_unprepared(&format!(
        "INSERT INTO notification_outbox_intake_rejections (outbox_event_id,event_type,schema_version,error_code,created_at) VALUES (X'{}','{EVENT_TYPE}',1,'NOTIFICATION_SOURCE_EVENT_INVALID','2026-07-23T12:00:00Z')",
        event_id.simple()
    )).await.unwrap();
    let error = worker.process_outbox_event(event_id).await.unwrap_err();
    assert_eq!(error.stable_code(), "NOTIFICATION_SOURCE_IDENTITY_CONFLICT");
}

#[tokio::test]
async fn delivered_events_share_owner_receipts_without_an_outbox_table() {
    let db = setup().await;
    let tenant_id = Uuid::new_v4();
    insert_tenant(&db, tenant_id).await;
    let worker = intake_worker(db.clone(), 8).unwrap();
    let intake = NotificationEventIntake::new(db.clone());
    let event_id = Uuid::new_v4();
    let source_event_id = Uuid::new_v4();
    let payload = serde_json::json!({
        "tenant_id": tenant_id, "source_event_id": source_event_id, "source_revision": 1,
    });
    let decoded = || {
        FakeDecoder.decode(&NotificationOutboxEnvelopeRecord {
            outbox_event_id: event_id,
            event_type: EVENT_TYPE.to_owned(),
            schema_version: 1,
            payload: payload.clone(),
        })
    };
    insert_outbox_event(&db, event_id, 1, payload.clone(), 1).await;
    let first = worker.process_outbox_event(event_id).await.unwrap();
    db.execute_unprepared("DROP TABLE sys_events")
        .await
        .unwrap();
    let replay = intake
        .process_event(event_id, EVENT_TYPE, 1, decoded())
        .await
        .unwrap();
    assert!(matches!(
        (first, replay),
        (NotificationOutboxIntakeOutcome::Accepted(first), NotificationOutboxIntakeOutcome::Accepted(replay))
            if !first.replayed && replay.replayed && first.source_inbox_id == replay.source_inbox_id
    ));

    let rejected_id = Uuid::new_v4();
    let retry = intake
        .process_event(
            rejected_id,
            EVENT_TYPE,
            1,
            Err(NotificationError::SourceUnavailable),
        )
        .await;
    assert!(matches!(retry, Err(NotificationError::SourceUnavailable)));
    for replayed in [false, true] {
        let result = intake
            .process_event(
                rejected_id,
                EVENT_TYPE,
                1,
                Err(NotificationError::InvalidEvent),
            )
            .await
            .unwrap();
        assert!(
            matches!(result, NotificationOutboxIntakeOutcome::Rejected(rejection)
            if rejection.replayed == replayed && rejection.error_code == "NOTIFICATION_SOURCE_EVENT_INVALID")
        );
    }
    assert_eq!(source_inbox::Entity::find().count(&db).await.unwrap(), 1);
}

#[tokio::test]
async fn changed_source_key_reuses_exact_historical_receipts_and_accepts_new_revisions() {
    let db = setup().await;
    let tenant = Uuid::new_v4();
    insert_tenant(&db, tenant).await;
    let worker = intake_worker(db.clone(), 8).unwrap();
    let intake = NotificationEventIntake::new(db.clone());
    let old_key = Uuid::new_v4();
    let old_delivery = Uuid::new_v4();
    let current_first_key = Uuid::new_v4();
    let current_second_key = Uuid::new_v4();
    let current_third_key = Uuid::new_v4();
    let event_ref = |id, revision| {
        NotificationSourceEventRef::new(
            tenant,
            id,
            NotificationSourceSlug::new(SOURCE).unwrap(),
            NotificationTypeKey::new(EVENT_TYPE).unwrap(),
            revision,
        )
        .unwrap()
    };
    let source = |id, revision| {
        NotificationIntakeSource::from(event_ref(id, revision)).with_previous_id(old_key)
    };
    let accepted = |outcome| match outcome {
        NotificationOutboxIntakeOutcome::Accepted(receipt) => receipt,
        other => panic!("expected intake acceptance, got {other:?}"),
    };

    let historical = accepted(
        intake
            .process_event(old_delivery, EVENT_TYPE, 1, Ok(event_ref(old_key, 41)))
            .await
            .unwrap(),
    );
    let outbox_delivery = Uuid::new_v4();
    insert_outbox_event(
        &db,
        outbox_delivery,
        1,
        serde_json::json!({
            "tenant_id": tenant, "source_event_id": current_first_key,
            "source_revision": 41, "previous_source_id": old_key,
        }),
        1,
    )
    .await;
    let outbox_receipt = accepted(worker.process_outbox_event(outbox_delivery).await.unwrap());
    assert_eq!(outbox_receipt.source_inbox_id, historical.source_inbox_id);

    let second_delivery = Uuid::new_v4();
    insert_outbox_event(
        &db,
        second_delivery,
        1,
        serde_json::json!({
            "tenant_id": tenant, "source_event_id": current_second_key,
            "source_revision": 42, "previous_source_id": old_key,
        }),
        2,
    )
    .await;
    let second = accepted(worker.process_outbox_event(second_delivery).await.unwrap());
    assert_ne!(second.source_inbox_id, historical.source_inbox_id);

    db.execute_unprepared("DROP TABLE sys_events")
        .await
        .unwrap();
    for delivery in [old_delivery, outbox_delivery, Uuid::new_v4()] {
        let receipt = accepted(
            intake
                .process_source_event(delivery, EVENT_TYPE, 1, source(current_first_key, 41))
                .await
                .unwrap(),
        );
        assert_eq!(receipt.source_inbox_id, historical.source_inbox_id);
    }

    let second_replay = accepted(
        intake
            .process_source_event(
                second_delivery,
                EVENT_TYPE,
                1,
                source(current_second_key, 42),
            )
            .await
            .unwrap(),
    );
    assert!(second_replay.replayed);
    assert_eq!(second_replay.source_inbox_id, second.source_inbox_id);
    let third = accepted(
        intake
            .process_source_event(Uuid::new_v4(), EVENT_TYPE, 1, source(current_third_key, 43))
            .await
            .unwrap(),
    );
    assert_ne!(third.source_inbox_id, second.source_inbox_id);
    let error = intake
        .process_source_event(old_delivery, EVENT_TYPE, 1, source(current_second_key, 42))
        .await
        .unwrap_err();
    assert!(matches!(error, NotificationError::SourceIdentityConflict));
    for (receipt, expected) in [
        (historical, old_key),
        (second, current_second_key),
        (third, current_third_key),
    ] {
        let inbox = source_inbox::Entity::find_by_id(receipt.source_inbox_id)
            .one(&db)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(inbox.source_event_id, expected);
    }
    assert_eq!(source_inbox::Entity::find().count(&db).await.unwrap(), 3);
}

#[tokio::test]
async fn accepted_and_permanent_invalid_envelopes_leave_no_head_of_line_blocker() {
    let db = setup().await;
    let tenant_id = Uuid::new_v4();
    insert_tenant(&db, tenant_id).await;

    let permanent_id = Uuid::new_v4();
    insert_outbox_event(
        &db,
        permanent_id,
        1,
        serde_json::json!({"permanent_invalid": true}),
        0,
    )
    .await;

    let mut valid = Vec::new();
    for sequence in 1..=33 {
        let outbox_event_id = Uuid::new_v4();
        let source_event_id = Uuid::new_v4();
        insert_outbox_event(
            &db,
            outbox_event_id,
            1,
            serde_json::json!({
                "tenant_id": tenant_id,
                "source_event_id": source_event_id,
                "source_revision": sequence,
            }),
            sequence,
        )
        .await;
        valid.push((outbox_event_id, source_event_id, sequence));
    }

    let worker = intake_worker(db.clone(), 32).expect("bounded intake worker should compose");
    let first = worker
        .process_next_batch()
        .await
        .expect("first intake page should process");
    assert_eq!(first.selected, 32);
    assert_eq!(first.accepted, 31);
    assert_eq!(first.rejected, 1);
    assert!(first.failures.is_empty());

    let second = worker
        .process_next_batch()
        .await
        .expect("second intake page should process");
    assert_eq!(second.selected, 2);
    assert_eq!(second.accepted, 2);
    assert_eq!(second.rejected, 0);
    assert!(second.failures.is_empty());
    assert!(
        worker
            .pending_outbox_event_ids()
            .await
            .expect("terminal intake outcomes should be excluded")
            .is_empty()
    );

    assert_eq!(
        source_inbox::Entity::find()
            .filter(source_inbox::Column::TenantId.eq(tenant_id))
            .count(&db)
            .await
            .expect("source inbox count should succeed"),
        33
    );

    let (accepted_outbox_id, accepted_source_id, accepted_revision) = valid[0];
    let accepted_row = source_inbox::Entity::find()
        .filter(source_inbox::Column::TenantId.eq(tenant_id))
        .filter(source_inbox::Column::SourceEventId.eq(accepted_source_id))
        .one(&db)
        .await
        .expect("accepted source inbox query should succeed")
        .expect("accepted source inbox row should exist");
    assert_eq!(accepted_row.event_type, EVENT_TYPE);
    assert_eq!(accepted_row.source_revision, accepted_revision as i64);
    assert_ne!(accepted_outbox_id, accepted_row.source_event_id);

    let replay = worker
        .process_outbox_event(accepted_outbox_id)
        .await
        .expect("accepted outbox event should replay its receipt");
    let NotificationOutboxIntakeOutcome::Accepted(replay) = replay else {
        panic!("accepted event replayed as rejection");
    };
    assert!(replay.replayed);
    assert_eq!(replay.source_inbox_id, accepted_row.id);

    db.execute_unprepared(&format!(
        "UPDATE sys_events SET payload = '{{\"permanent_invalid\":true}}' WHERE id = X'{}'",
        accepted_outbox_id.simple()
    ))
    .await
    .expect("accepted outbox payload should mutate for conflict evidence");
    let changed_replay = worker
        .process_outbox_event(accepted_outbox_id)
        .await
        .expect_err("changed accepted envelope must fail semantic replay");
    assert_eq!(
        changed_replay.stable_code(),
        "NOTIFICATION_SOURCE_IDENTITY_CONFLICT"
    );

    let rejection = worker
        .process_outbox_event(permanent_id)
        .await
        .expect("permanent invalid event should replay quarantine");
    let NotificationOutboxIntakeOutcome::Rejected(rejection) = rejection else {
        panic!("permanent invalid event replayed as acceptance");
    };
    assert!(rejection.replayed);
    assert_eq!(rejection.error_code, "NOTIFICATION_SOURCE_EVENT_INVALID");

    let retryable_id = Uuid::new_v4();
    insert_outbox_event(
        &db,
        retryable_id,
        1,
        serde_json::json!({"retryable": true}),
        100,
    )
    .await;
    let retryable = worker
        .process_outbox_event(retryable_id)
        .await
        .expect_err("retryable decoder failure must not become terminal");
    assert!(retryable.is_retryable());
    assert_eq!(
        worker
            .pending_outbox_event_ids()
            .await
            .expect("retryable event remains claimable"),
        vec![retryable_id]
    );

    let oversized = intake_worker(db, MAX_NOTIFICATION_OUTBOX_INTAKE_BATCH_SIZE + 1)
        .expect_err("intake batches above the hard maximum must fail");
    assert_eq!(oversized.stable_code(), "NOTIFICATION_VALIDATION_ERROR");
}

#[tokio::test]
async fn retryable_prefix_does_not_starve_later_pages_and_is_revisited() {
    let db = setup().await;
    let tenant_id = Uuid::new_v4();
    insert_tenant(&db, tenant_id).await;

    let first = Uuid::from_u128(1);
    let second = Uuid::from_u128(2);
    let third = Uuid::from_u128(3);
    let fourth = Uuid::from_u128(4);
    for id in [first, second] {
        insert_outbox_event(&db, id, 1, serde_json::json!({"retryable": true}), 1).await;
    }
    // The third row shares the failed prefix's timestamp. The exclusive
    // tie-breaker must find it even when the full first page remains pending.
    for (id, sequence) in [(third, 1), (fourth, 2)] {
        insert_outbox_event(
            &db,
            id,
            1,
            serde_json::json!({
                "tenant_id": tenant_id,
                "source_event_id": Uuid::new_v4(),
                "source_revision": 1,
            }),
            sequence,
        )
        .await;
    }
    let worker = intake_worker(db.clone(), 2).expect("worker");
    let page = worker
        .pending_outbox_page_after(None)
        .await
        .expect("first page");
    assert_eq!(page.event_ids, vec![first, second]);
    for id in page.event_ids {
        assert!(
            worker
                .process_outbox_event(id)
                .await
                .expect_err("retryable")
                .is_retryable()
        );
    }
    let page = worker
        .pending_outbox_page_after(page.next_cursor.as_ref())
        .await
        .expect("next page");
    assert_eq!(page.event_ids, vec![third, fourth]);
    for id in page.event_ids {
        assert!(matches!(
            worker.process_outbox_event(id).await.expect("accepted"),
            NotificationOutboxIntakeOutcome::Accepted(_)
        ));
    }
    // A completed cursor row need not survive retention for the next scan.
    db.execute_unprepared(&format!(
        "DELETE FROM sys_events WHERE id = X'{}'",
        fourth.simple()
    ))
    .await
    .expect("remove cursor row");
    let end = worker
        .pending_outbox_page_after(page.next_cursor.as_ref())
        .await
        .expect("end of scan");
    assert!(end.event_ids.is_empty());
    assert!(end.next_cursor.is_none());
    let wrapped = worker.pending_outbox_page_after(None).await.expect("wrap");
    assert_eq!(wrapped.event_ids, vec![first, second]);
    assert_eq!(
        source_inbox::Entity::find()
            .filter(source_inbox::Column::TenantId.eq(tenant_id))
            .count(&db)
            .await
            .expect("accepted source count"),
        2
    );
}

#[tokio::test]
async fn events_source_filters_claims_and_checks_page_bounds() {
    let db = setup().await;
    let claimed = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    insert_outbox_event(&db, foreign, 1, serde_json::json!({}), 1).await;
    insert_outbox_event(&db, claimed, 1, serde_json::json!({}), 2).await;
    db.execute_unprepared(&format!(
        "UPDATE sys_events SET event_type = 'foreign.event' WHERE id = X'{}'",
        foreign.simple(),
    ))
    .await
    .unwrap();

    let source = OutboxIntakeSource::new(db);
    let page = source
        .pending_page(vec![EVENT_TYPE.to_owned()], Vec::new(), None, 1)
        .await
        .unwrap();
    assert_eq!(page.event_ids, vec![claimed]);
    let end = source
        .pending_page(
            vec![EVENT_TYPE.to_owned()],
            Vec::new(),
            page.next_cursor.as_ref(),
            1,
        )
        .await
        .unwrap();
    assert!(end.event_ids.is_empty());
    assert!(end.next_cursor.is_none());

    for limit in [0, MAX_NOTIFICATION_OUTBOX_INTAKE_BATCH_SIZE + 1] {
        assert!(
            source
                .pending_page(Vec::new(), Vec::new(), None, limit)
                .await
                .is_err()
        );
    }
}

fn intake_worker(
    db: DatabaseConnection,
    batch_size: usize,
) -> NotificationResult<NotificationOutboxIntakeWorker> {
    let source = Arc::new(OutboxIntakeSource::new(db.clone()));
    NotificationOutboxIntakeWorker::new(db, source, Arc::new(FakeDecoder), batch_size)
}

async fn setup() -> DatabaseConnection {
    let url = format!(
        "sqlite:file:notification_outbox_intake_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options)
        .await
        .expect("outbox intake sqlite database should connect");
    db.execute_unprepared("PRAGMA foreign_keys = ON")
        .await
        .expect("foreign keys should enable");
    db.execute_unprepared(
        r#"
        CREATE TABLE tenants (id BLOB PRIMARY KEY NOT NULL);
        CREATE TABLE users (
            id BLOB PRIMARY KEY NOT NULL,
            tenant_id BLOB NOT NULL,
            FOREIGN KEY (tenant_id) REFERENCES tenants(id) ON DELETE CASCADE,
            UNIQUE (tenant_id, id)
        );
        CREATE TABLE sys_events (
            id BLOB PRIMARY KEY NOT NULL,
            event_type TEXT NOT NULL,
            schema_version INTEGER NOT NULL,
            payload TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
        CREATE TABLE test_outbox_consumer_receipts (
            outbox_event_id TEXT NOT NULL,
            consumer_key TEXT NOT NULL,
            event_type TEXT NOT NULL,
            PRIMARY KEY (outbox_event_id, consumer_key)
        );
        "#,
    )
    .await
    .expect("platform and outbox fixtures should apply");
    let manager = SchemaManager::new(&db);
    for migration in NotificationsModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("notification migration should apply");
    }
    db
}

async fn insert_tenant(db: &DatabaseConnection, tenant_id: Uuid) {
    db.execute_unprepared(&format!(
        "INSERT INTO tenants (id) VALUES (X'{}')",
        tenant_id.simple()
    ))
    .await
    .expect("tenant fixture should persist");
}

async fn insert_outbox_event(
    db: &DatabaseConnection,
    outbox_event_id: Uuid,
    schema_version: i16,
    payload: serde_json::Value,
    sequence: u32,
) {
    let payload = payload.to_string().replace('\'', "''");
    let minute = (sequence / 60) % 60;
    let second = sequence % 60;
    db.execute_unprepared(&format!(
        "INSERT INTO sys_events (id, event_type, schema_version, payload, created_at) VALUES (X'{}', '{EVENT_TYPE}', {schema_version}, '{payload}', '2026-07-23T12:{minute:02}:{second:02}Z')",
        outbox_event_id.simple()
    ))
    .await
    .expect("outbox fixture should persist");
}
