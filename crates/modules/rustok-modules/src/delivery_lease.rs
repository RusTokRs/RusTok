//! Shared durable delivery lease recovery and completion fencing.

use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbErr, Statement};
use uuid::Uuid;

use crate::ModuleBindingIdempotency;
use crate::backend::SupportedBackend;
use crate::data::retry_available_at_expression;

#[derive(Clone, Copy)]
pub(crate) enum DeliveryQueue {
    Event,
    Schedule,
}

impl DeliveryQueue {
    fn table(self) -> &'static str {
        match self {
            Self::Event => "module_artifact_event_deliveries",
            Self::Schedule => "module_artifact_schedule_deliveries",
        }
    }
}

/// Capture the exact claimed binding's retry declaration in the claim
/// transaction. An expired lease is an uncertain execution, not an ordinary
/// pre-dispatch failure. Legacy / unknown claims have no retry authority.
pub(crate) async fn record_retry_authority(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    queue: DeliveryQueue,
    tenant_id: Uuid,
    delivery_id: Uuid,
    token: Uuid,
    idempotency: ModuleBindingIdempotency,
) -> Result<bool, DbErr> {
    Ok(tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("UPDATE {} SET lease_retry_allowed = {} WHERE tenant_id = {} AND delivery_id = {} AND status = 'running' AND claim_token = {}",
            queue.table(), backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4)),
        vec![(idempotency != ModuleBindingIdempotency::None).into(), backend.uuid_value(tenant_id), backend.uuid_value(delivery_id), backend.uuid_value(token)],
    )).await?.rows_affected() == 1)
}

pub(crate) async fn expire_claims(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    queue: DeliveryQueue,
    tenant_id: Uuid,
    max_attempts: u32,
    retry_base_seconds: u32,
    retry_max_seconds: u32,
) -> Result<(), DbErr> {
    let terminal = format!(
        "NOT lease_retry_allowed OR attempt >= {}",
        backend.placeholder(1)
    );
    tx.execute_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "UPDATE {} SET status = CASE WHEN {terminal} THEN 'dead_letter' ELSE 'pending' END, \
             available_at = CASE WHEN {terminal} THEN available_at ELSE {} END, \
             claimed_by = NULL, claimed_until = NULL, claim_token = NULL, \
             last_error_code = CASE WHEN NOT lease_retry_allowed THEN 'lease_expired_execution_uncertain' ELSE 'lease_expired' END, \
             dead_lettered_at = CASE WHEN {terminal} THEN {} ELSE NULL END \
             WHERE tenant_id = {} AND status = 'running' AND claimed_until <= {}",
            queue.table(), retry_available_at_expression(backend, 3, 4), backend.lease_now_sql(),
            backend.placeholder(2), backend.lease_now_sql(),
        ),
        vec![i64::from(max_attempts).into(), backend.uuid_value(tenant_id), i64::from(retry_base_seconds).into(), i64::from(retry_max_seconds).into()],
    )).await?;
    Ok(())
}

/// A worker may have been delayed after claim (or the host may have replayed
/// an old work item). Refuse to begin execution with a known lost claim.
/// This observation does not fence external effects after the check.
pub(crate) async fn is_live(
    db: &DatabaseConnection,
    queue: DeliveryQueue,
    tenant_id: Uuid,
    delivery_id: Uuid,
    worker_id: &str,
    token: Uuid,
    attempt: u32,
) -> Result<bool, DbErr> {
    let tx = crate::backend::begin_fenced_transaction(db).await?;
    let backend = SupportedBackend::new(tx.get_database_backend())?;
    crate::backend::set_tenant_scope(&tx, tenant_id).await?;
    let found = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(), format!(
            "SELECT delivery_id FROM {} WHERE tenant_id = {} AND delivery_id = {} AND status = 'running' AND claimed_by = {} AND claim_token = {} AND attempt = {} AND claimed_until > {}",
            queue.table(), backend.placeholder(1), backend.placeholder(2), backend.placeholder(3), backend.placeholder(4), backend.placeholder(5), backend.lease_now_sql(),
        ), vec![backend.uuid_value(tenant_id), backend.uuid_value(delivery_id), worker_id.to_owned().into(), backend.uuid_value(token), i64::from(attempt).into()],
    )).await?.is_some();
    tx.commit().await?;
    Ok(found)
}

/// Acquire the PostgreSQL row lock before evaluating a completion's expiry.
/// An UPDATE can evaluate its WHERE clause before waiting on a row that was
/// merely locked (not changed) by another transaction. A wall-clock predicate
/// in that UPDATE alone therefore does not prove the lease was live after the
/// wait. This lock has no lease predicate; the following guarded UPDATE runs
/// only after it is held and rechecks token, status, owner, attempt and time.
/// SQLite acquires its write lock before evaluating the guarded UPDATE.
pub(crate) async fn lock_for_completion(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    queue: DeliveryQueue,
    tenant_id: Uuid,
    delivery_id: Uuid,
) -> Result<bool, DbErr> {
    if backend == SupportedBackend::Sqlite {
        return Ok(true);
    }
    let table = queue.table();
    Ok(tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT delivery_id FROM {table} WHERE tenant_id = $1 AND delivery_id = $2 FOR UPDATE"),
        vec![backend.uuid_value(tenant_id), backend.uuid_value(delivery_id)],
    )).await?.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ArtifactEventDeliveryCompletion, ArtifactEventDeliveryConfig, ArtifactEventDeliveryError,
        ArtifactEventDeliveryOutcome, ArtifactScheduleDeliveryConfig,
        ArtifactScheduleDeliveryError, ArtifactScheduleDeliveryOutcome,
        SeaOrmArtifactEventDeliveryQueue, SeaOrmArtifactScheduleDeliveryQueue,
    };
    use sea_orm::{ConnectOptions, Database, DbBackend, TransactionTrait};

    async fn connection(url: &str) -> sea_orm::DatabaseConnection {
        let mut options = ConnectOptions::new(url);
        options
            .max_connections(1)
            .min_connections(1)
            .sqlx_logging(false);
        Database::connect(options).await.unwrap()
    }

    #[tokio::test]
    async fn real_queues_only_reclaim_expired_claims_with_retry_authority() {
        use crate::installation_selection::test_support::ProjectionFixture;
        use crate::{
            ArtifactEventDeliveryRequest, ArtifactEventDeliverySource,
            ArtifactScheduleDeliveryRequest, ModuleArtifactDescriptor,
        };

        let fixture = ProjectionFixture::new().await;
        fixture.install_delivery_schema().await;
        let row = fixture
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "SELECT descriptor FROM module_artifact_installations WHERE installation_id=?1",
                vec![fixture.platform.to_string().into()],
            ))
            .await
            .unwrap()
            .unwrap();
        let mut descriptor: ModuleArtifactDescriptor =
            serde_json::from_str(&row.try_get::<String>("", "descriptor").unwrap()).unwrap();
        for binding in &mut descriptor.bindings {
            binding.idempotency = ModuleBindingIdempotency::None;
        }
        fixture
            .db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "UPDATE module_artifact_installations SET descriptor=?1 WHERE installation_id=?2",
                vec![
                    serde_json::to_string(&descriptor).unwrap().into(),
                    fixture.platform.to_string().into(),
                ],
            ))
            .await
            .unwrap();

        let event = SeaOrmArtifactEventDeliveryQueue::new(
            fixture.db.clone(),
            ArtifactEventDeliveryConfig::default(),
        )
        .unwrap();
        let schedule = SeaOrmArtifactScheduleDeliveryQueue::new(
            fixture.db.clone(),
            ArtifactScheduleDeliveryConfig::default(),
        )
        .unwrap();
        let mut ids = Vec::new();
        for installation_id in [fixture.platform, fixture.other] {
            let event_id = event
                .enqueue(ArtifactEventDeliveryRequest {
                    tenant_id: fixture.tenant,
                    installation_id,
                    binding_id: "event_handler".into(),
                    source: ArtifactEventDeliverySource {
                        event_id: Uuid::new_v4(),
                        event_type: "sample.event".into(),
                        schema_version: 1,
                        payload: serde_json::json!({}),
                    },
                })
                .await
                .unwrap()
                .delivery_id;
            let schedule_id = schedule
                .enqueue(ArtifactScheduleDeliveryRequest {
                    tenant_id: fixture.tenant,
                    installation_id,
                    binding_id: "schedule_handler".into(),
                    scheduled_for: chrono::DateTime::parse_from_rfc3339("2020-01-01T00:00:00Z")
                        .unwrap()
                        .with_timezone(&chrono::Utc),
                })
                .await
                .unwrap()
                .delivery_id;
            ids.push((event_id, schedule_id));
        }

        for _ in 0..2 {
            event
                .claim_next(fixture.tenant, "worker")
                .await
                .unwrap()
                .unwrap();
            schedule
                .claim_next(fixture.tenant, "worker")
                .await
                .unwrap()
                .unwrap();
        }
        for (table, non_retryable, retryable) in [
            (DeliveryQueue::Event.table(), ids[0].0, ids[1].0),
            (DeliveryQueue::Schedule.table(), ids[0].1, ids[1].1),
        ] {
            for (id, allowed) in [(non_retryable, false), (retryable, true)] {
                let row = fixture
                    .db
                    .query_one_raw(Statement::from_sql_and_values(
                        DbBackend::Sqlite,
                        format!("SELECT lease_retry_allowed FROM {table} WHERE delivery_id=?1"),
                        vec![id.to_string().into()],
                    ))
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    row.try_get::<bool>("", "lease_retry_allowed").unwrap(),
                    allowed
                );
            }
            fixture
                .db
                .execute_unprepared(&format!(
                    "UPDATE {table} SET claimed_until='2000-01-01T00:00:00.000+00:00'"
                ))
                .await
                .unwrap();
        }
        assert!(
            event
                .claim_next(fixture.tenant, "worker")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            schedule
                .claim_next(fixture.tenant, "worker")
                .await
                .unwrap()
                .is_none()
        );
        for (table, non_retryable, retryable) in [
            (DeliveryQueue::Event.table(), ids[0].0, ids[1].0),
            (DeliveryQueue::Schedule.table(), ids[0].1, ids[1].1),
        ] {
            for (id, status, code) in [
                (
                    non_retryable,
                    "dead_letter",
                    "lease_expired_execution_uncertain",
                ),
                (retryable, "pending", "lease_expired"),
            ] {
                let row = fixture.db.query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Sqlite, format!("SELECT status, attempt, last_error_code, claim_token FROM {table} WHERE delivery_id=?1"),
                    vec![id.to_string().into()],
                )).await.unwrap().unwrap();
                assert_eq!(row.try_get::<String>("", "status").unwrap(), status);
                assert_eq!(row.try_get::<i64>("", "attempt").unwrap(), 1);
                assert_eq!(row.try_get::<String>("", "last_error_code").unwrap(), code);
                assert_eq!(
                    row.try_get::<Option<String>>("", "claim_token").unwrap(),
                    None
                );
            }
            fixture.db.execute_unprepared(&format!("UPDATE {table} SET available_at='2000-01-01T00:00:00.000+00:00' WHERE status='pending'")).await.unwrap();
        }
        assert_eq!(
            event
                .claim_next(fixture.tenant, "worker")
                .await
                .unwrap()
                .unwrap()
                .delivery_id,
            ids[1].0
        );
        assert_eq!(
            schedule
                .claim_next(fixture.tenant, "worker")
                .await
                .unwrap()
                .unwrap()
                .delivery_id,
            ids[1].1
        );
        assert!(
            event
                .claim_next(fixture.tenant, "worker")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            schedule
                .claim_next(fixture.tenant, "worker")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    #[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema privileges"]
    async fn postgres_expired_claim_recovery_respects_migrated_retry_authority() {
        use sea_orm_migration::SchemaManager;
        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap();
        let db = connection(&url).await;
        let schema = format!("delivery_expiry_test_{}", Uuid::new_v4().simple());
        db.execute_unprepared(&format!(
            "CREATE SCHEMA {schema}; SET search_path TO {schema};"
        ))
        .await
        .unwrap();
        let tenant = Uuid::new_v4();
        let legacy = Uuid::new_v4();
        let allowed = Uuid::new_v4();
        let exhausted = Uuid::new_v4();
        let token = Uuid::new_v4();
        for kind in [DeliveryQueue::Event, DeliveryQueue::Schedule] {
            let table = kind.table();
            db.execute_unprepared(&format!("CREATE TABLE {table} (delivery_id UUID PRIMARY KEY, tenant_id UUID, status TEXT, attempt INTEGER, claimed_by TEXT, claimed_until TIMESTAMPTZ, claim_token UUID, available_at TIMESTAMPTZ, last_error_code TEXT, dead_lettered_at TIMESTAMPTZ)")).await.unwrap();
            for (id, attempt) in [(legacy, 1_i32), (allowed, 99), (exhausted, 100)] {
                db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                    format!("INSERT INTO {table} (delivery_id,tenant_id,status,attempt,claimed_by,claimed_until,claim_token,available_at) VALUES ($1,$2,'running',$3,'worker',clock_timestamp()-interval '1 minute',$4,clock_timestamp()-interval '2 minutes')"),
                    vec![id.into(),tenant.into(),attempt.into(),token.into()]
                )).await.unwrap();
            }
        }
        crate::migrations::migrations()
            .into_iter()
            .find(|migration| {
                migration
                    .name()
                    .contains("000341_delivery_lease_retry_authority")
            })
            .unwrap()
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        for kind in [DeliveryQueue::Event, DeliveryQueue::Schedule] {
            let tx = crate::backend::begin_fenced_transaction(&db).await.unwrap();
            for id in [allowed, exhausted] {
                assert!(
                    record_retry_authority(
                        &tx,
                        SupportedBackend::Postgres,
                        kind,
                        tenant,
                        id,
                        token,
                        ModuleBindingIdempotency::Required
                    )
                    .await
                    .unwrap()
                );
            }
            expire_claims(
                &tx,
                SupportedBackend::Postgres,
                kind,
                tenant,
                100,
                86_400,
                86_400,
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
            for (id, status, code) in [
                (legacy, "dead_letter", "lease_expired_execution_uncertain"),
                (allowed, "pending", "lease_expired"),
                (exhausted, "dead_letter", "lease_expired"),
            ] {
                let row = db.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                    format!("SELECT status,last_error_code,claim_token,available_at > clock_timestamp() AS delayed FROM {} WHERE delivery_id=$1", kind.table()),
                    vec![id.into()])).await.unwrap().unwrap();
                assert_eq!(row.try_get::<String>("", "status").unwrap(), status);
                assert_eq!(row.try_get::<String>("", "last_error_code").unwrap(), code);
                assert_eq!(
                    row.try_get::<Option<Uuid>>("", "claim_token").unwrap(),
                    None
                );
                assert_eq!(row.try_get::<bool>("", "delayed").unwrap(), id == allowed);
            }
        }
        db.execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }

    // Separate single-connection pools allow session-local search_path while
    // exercising the actual queue completion APIs. A panic can leave an
    // isolated schema behind, so use only a disposable test database.
    #[tokio::test]
    #[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema privileges"]
    async fn postgres_completion_rechecks_expiry_after_row_lock_wait() {
        let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").expect("test database URL");
        let locker = connection(&url).await;
        let worker = connection(&url).await;
        let monitor = connection(&url).await;
        let schema = format!("delivery_lock_test_{}", Uuid::new_v4().simple());
        locker.execute_unprepared(&format!(
            "CREATE SCHEMA {schema}; SET search_path TO {schema}; \
             CREATE TABLE module_artifact_event_deliveries (delivery_id UUID PRIMARY KEY, tenant_id UUID, status TEXT, attempt INTEGER, claimed_by TEXT, claimed_until TIMESTAMPTZ, claim_token UUID, available_at TIMESTAMPTZ, last_error_code TEXT, completed_at TIMESTAMPTZ, dead_lettered_at TIMESTAMPTZ, cancelled_at TIMESTAMPTZ); \
             CREATE TABLE module_artifact_schedule_deliveries (LIKE module_artifact_event_deliveries INCLUDING ALL)"
        )).await.unwrap();
        worker
            .execute_unprepared(&format!("SET search_path TO {schema}"))
            .await
            .unwrap();
        let pid: i32 = worker
            .query_one_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT pg_backend_pid() AS pid".to_string(),
            ))
            .await
            .unwrap()
            .unwrap()
            .try_get("", "pid")
            .unwrap();
        let event_queue = SeaOrmArtifactEventDeliveryQueue::new(
            worker.clone(),
            ArtifactEventDeliveryConfig::default(),
        )
        .unwrap();
        let schedule_queue = SeaOrmArtifactScheduleDeliveryQueue::new(
            worker.clone(),
            ArtifactScheduleDeliveryConfig::default(),
        )
        .unwrap();
        for kind in [DeliveryQueue::Event, DeliveryQueue::Schedule] {
            let table = match kind {
                DeliveryQueue::Event => "module_artifact_event_deliveries",
                DeliveryQueue::Schedule => "module_artifact_schedule_deliveries",
            };
            let tenant = Uuid::new_v4();
            let delivery = Uuid::new_v4();
            let token = Uuid::new_v4();
            locker.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                format!("INSERT INTO {table} (tenant_id,delivery_id,status,attempt,claimed_by,claimed_until,claim_token,available_at) VALUES ($1,$2,'running',1,'worker',clock_timestamp() + interval '2 seconds',$3,clock_timestamp())"),
                vec![tenant.into(), delivery.into(), token.into()])).await.unwrap();
            let tx = locker.begin().await.unwrap();
            tx.query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                format!("SELECT delivery_id FROM {table} WHERE delivery_id=$1 FOR UPDATE"),
                vec![delivery.into()],
            ))
            .await
            .unwrap();
            let event = event_queue.clone();
            let schedule = schedule_queue.clone();
            let task = tokio::spawn(async move {
                match kind {
                    DeliveryQueue::Event => {
                        let result = event
                            .complete(
                                tenant,
                                "worker",
                                ArtifactEventDeliveryCompletion {
                                    delivery_id: delivery,
                                    attempt: 1,
                                    claim_token: token,
                                    outcome: ArtifactEventDeliveryOutcome::Succeeded,
                                },
                            )
                            .await;
                        (
                            matches!(&result, Err(ArtifactEventDeliveryError::ClaimLost)),
                            format!("{result:?}"),
                        )
                    }
                    DeliveryQueue::Schedule => {
                        let result = schedule
                            .complete(
                                tenant,
                                "worker",
                                delivery,
                                1,
                                token,
                                ArtifactScheduleDeliveryOutcome::Held {
                                    error_code: "policy_denied".into(),
                                },
                            )
                            .await;
                        (
                            matches!(&result, Err(ArtifactScheduleDeliveryError::ClaimLost)),
                            format!("{result:?}"),
                        )
                    }
                }
            });
            let mut blocked = false;
            for _ in 0..100 {
                let row = monitor.query_one_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                    "SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid=$1 AND wait_event_type='Lock') AS blocked", vec![pid.into()])).await.unwrap().unwrap();
                if row.try_get::<bool>("", "blocked").unwrap() {
                    blocked = true;
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            assert!(blocked, "completion did not wait for the row lock");
            tokio::time::sleep(std::time::Duration::from_millis(2200)).await;
            tx.commit().await.unwrap();
            let (lost, result) = task.await.unwrap();
            assert!(lost, "expired completion unexpectedly returned {result}");
            let row = locker
                .query_one_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    format!("SELECT status,attempt,claim_token FROM {table} WHERE delivery_id=$1"),
                    vec![delivery.into()],
                ))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(row.try_get::<String>("", "status").unwrap(), "running");
            assert_eq!(row.try_get::<i32>("", "attempt").unwrap(), 1);
            assert_eq!(row.try_get::<Uuid>("", "claim_token").unwrap(), token);
        }
        locker
            .execute_unprepared(&format!("DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
    }
}
