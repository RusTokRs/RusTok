use rustok_backup::{
    ControlDatabaseConfig, ControlDatabasePin, LedgerError, RecoveryLedger,
    RecoveryOperationBinding, RecoveryPhase,
};
use rustok_core::migrations::RestoredDatabaseIdentity;
use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
use uuid::Uuid;

#[tokio::test]
#[ignore = "requires disposable independent Backup control PostgreSQL"]
async fn operation_ledger_refuses_conflicts_and_persists_exact_retries() {
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_ROUNDTRIP_CI").as_deref(),
        Ok("1")
    );
    let control = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    let other_handle = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    let target =
        Database::connect("postgresql://postgres:backup-fixture-only@127.0.0.1:5433/postgres")
            .await
            .unwrap();
    let row = target.query_one_raw(Statement::from_string(DbBackend::Postgres,
        "SELECT system_identifier::text AS system_identifier FROM pg_catalog.pg_control_system()")).await.unwrap().unwrap();
    let target_system: String = row.try_get("", "system_identifier").unwrap();
    target.close().await.unwrap();
    let binding = RecoveryOperationBinding {
        operation_id: Uuid::new_v4(),
        actor_id: Uuid::new_v4(),
        reviewed_request_sha256: "a".repeat(64),
        archive_sha256: "b".repeat(64),
        target_release_receipt_digest: format!("sha256:{}", "c".repeat(64)),
        target_database: "rustok_restore_test".into(),
        target_identity: RestoredDatabaseIdentity {
            system_identifier: target_system,
            database_oid: 123,
        },
    };
    assert!(
        control
            .status(binding.operation_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        control.record_migrated(&binding, &"d".repeat(64)).await,
        Err(LedgerError::Missing)
    ));
    let (left, right) = tokio::join!(control.begin(&binding), other_handle.begin(&binding));
    let prepared = left.unwrap();
    assert_eq!(prepared, right.unwrap());
    let mut wrong = binding.clone();
    wrong.archive_sha256 = "f".repeat(64);
    assert!(matches!(
        control.begin(&wrong).await,
        Err(LedgerError::Conflict)
    ));
    assert!(matches!(
        control
            .record_verified(&binding, &"d".repeat(64), &"e".repeat(64))
            .await,
        Err(LedgerError::Prerequisite)
    ));
    let left_digest = "d".repeat(64);
    let right_digest = "f".repeat(64);
    let (left, right) = tokio::join!(
        control.record_migrated(&binding, &left_digest),
        other_handle.record_migrated(&binding, &right_digest)
    );
    let (completed, evidence) = match (left, right) {
        (Ok(event), Err(LedgerError::Conflict)) => (event, "d".repeat(64)),
        (Err(LedgerError::Conflict), Ok(event)) => (event, "f".repeat(64)),
        other => panic!("unexpected concurrent result: {other:?}"),
    };
    assert_eq!(completed.phase, RecoveryPhase::Migrated);
    let verified = control
        .record_verified(&binding, &evidence, &"e".repeat(64))
        .await
        .unwrap();
    assert_eq!(
        control
            .record_verified(&binding, &evidence, &"e".repeat(64))
            .await
            .unwrap(),
        verified
    );
    assert!(matches!(
        control
            .record_verified(&binding, &evidence, &"0".repeat(64))
            .await,
        Err(LedgerError::Conflict)
    ));
    let mut wrong_cluster = binding.clone();
    wrong_cluster.operation_id = Uuid::new_v4();
    wrong_cluster.target_identity.system_identifier =
        std::env::var("RUSTOK_BACKUP_CONTROL_SYSTEM_IDENTIFIER").unwrap();
    assert!(matches!(
        control.begin(&wrong_cluster).await,
        Err(LedgerError::Placement)
    ));
    let url = std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE_URL").unwrap();
    let wrong_pin = ControlDatabasePin {
        database: std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE").unwrap(),
        identity: RestoredDatabaseIdentity {
            system_identifier: std::env::var("RUSTOK_BACKUP_CONTROL_SYSTEM_IDENTIFIER").unwrap(),
            database_oid: std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE_OID")
                .unwrap()
                .parse::<u32>()
                .unwrap()
                + 1,
        },
    };
    assert!(matches!(
        RecoveryLedger::connect(ControlDatabaseConfig::new(url.clone(), wrong_pin).unwrap()).await,
        Err(LedgerError::Placement)
    ));
    assert!(matches!(
        RecoveryLedger::initialize(ControlDatabaseConfig::from_env().unwrap()).await,
        Err(LedgerError::AlreadyInitialized)
    ));
    let direct = Database::connect(url).await.unwrap();
    assert!(
        direct
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "UPDATE backup_control.events SET evidence_sha256=$1 WHERE operation_id=$2",
                ["0".repeat(64).into(), binding.operation_id.into()]
            ))
            .await
            .is_err()
    );
    direct.close().await.unwrap();
    control.close().await.unwrap();
    other_handle.close().await.unwrap();
    let reopened = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    let operation = reopened
        .status(binding.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(operation.binding, binding);
    assert_eq!(operation.events, vec![prepared, completed, verified]);
    assert!(!operation.serving_authorized);
    reopened.close().await.unwrap();
}
