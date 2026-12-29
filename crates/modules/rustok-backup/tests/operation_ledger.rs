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
    let first_target = physical_target(&target, "rustok_restore_claim_first").await;
    let race_target = physical_target(&target, "rustok_restore_claim_race").await;
    assert_ne!(first_target.database_oid, race_target.database_oid);
    target.close().await.unwrap();
    let binding = RecoveryOperationBinding {
        operation_id: Uuid::new_v4(),
        actor_id: Uuid::new_v4(),
        reviewed_request_sha256: "a".repeat(64),
        archive_sha256: "b".repeat(64),
        target_release_receipt_digest: format!("sha256:{}", "c".repeat(64)),
        target_database: "rustok_restore_claim_first".into(),
        target_identity: first_target,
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
    // Race distinct operation IDs against the same actual target incarnation.
    // Only the exact winner may be retried; a different archive, actor or
    // database label must never create a second operation on that incarnation.
    let mut race_left = binding.clone();
    race_left.operation_id = Uuid::new_v4();
    race_left.target_database = "rustok_restore_claim_race".into();
    race_left.target_identity = race_target;
    let mut race_right = race_left.clone();
    race_right.operation_id = Uuid::new_v4();
    race_right.actor_id = Uuid::new_v4();
    race_right.archive_sha256 = "9".repeat(64);
    let (left, right) = tokio::join!(control.begin(&race_left), other_handle.begin(&race_right));
    let (winner, loser, race_event) = match (left, right) {
        (Ok(event), Err(LedgerError::RecoveryTargetClaimed)) => (&race_left, &race_right, event),
        (Err(LedgerError::RecoveryTargetClaimed), Ok(event)) => (&race_right, &race_left, event),
        other => panic!("unexpected physical target claim race: {other:?}"),
    };
    assert_eq!(other_handle.begin(winner).await.unwrap(), race_event);
    assert!(control.status(loser.operation_id).await.unwrap().is_none());
    assert_eq!(
        control
            .status(winner.operation_id)
            .await
            .unwrap()
            .unwrap()
            .binding,
        *winner
    );
    let mut alias = binding.clone();
    alias.operation_id = Uuid::new_v4();
    alias.target_database = "rustok_restore_claim_alias".into();
    assert!(matches!(
        control.begin(&alias).await,
        Err(LedgerError::RecoveryTargetClaimed)
    ));
    assert!(control.status(alias.operation_id).await.unwrap().is_none());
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
    // A completed operation retains its claim permanently. A fresh restore
    // must provision a fresh isolated database, not reuse the target.
    let mut after_verified = binding.clone();
    after_verified.operation_id = Uuid::new_v4();
    assert!(matches!(
        control.begin(&after_verified).await,
        Err(LedgerError::RecoveryTargetClaimed)
    ));
    assert_eq!(control.begin(&binding).await.unwrap(), prepared);
    assert!(matches!(
        control.initialize_recovery_claims().await,
        Err(LedgerError::RecoveryClaimsAlreadyInitialized)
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
    // Even a raw second insert is rejected by PostgreSQL, not merely
    // by the owner method's precondition logic.
    let duplicate = direct.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO backup_control.operations(operation_id,actor_id,reviewed_request_sha256,archive_sha256,target_release_receipt_digest,target_database,target_system_identifier,target_database_oid) SELECT $1,actor_id,reviewed_request_sha256,archive_sha256,target_release_receipt_digest,target_database,target_system_identifier,target_database_oid FROM backup_control.operations WHERE operation_id=$2",
        [after_verified.operation_id.into(), binding.operation_id.into()]
    )).await.unwrap_err();
    assert!(matches!(
        duplicate.sql_err(),
        Some(sea_orm::SqlErr::UniqueConstraintViolation(_))
    ));
    assert!(
        control
            .status(after_verified.operation_id)
            .await
            .unwrap()
            .is_none()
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
    exercise_pre_claim_upgrade(&binding, &race_left).await;
}

/// Observe the actual disposable physical database identity; no fabricated OID
/// can mask an incorrect uniqueness key in the recovery control store.
async fn physical_target(
    connection: &sea_orm::DatabaseConnection,
    database: &str,
) -> RestoredDatabaseIdentity {
    assert!(
        database.starts_with("rustok_restore_claim_")
            && database
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
    );
    connection
        .execute_unprepared(&format!("CREATE DATABASE {database} TEMPLATE template0"))
        .await
        .unwrap();
    let row = connection.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT (SELECT system_identifier::text FROM pg_catalog.pg_control_system()) AS system_identifier, oid::bigint AS database_oid FROM pg_catalog.pg_database WHERE datname=$1",
        [database.to_owned().into()]
    )).await.unwrap().unwrap();
    RestoredDatabaseIdentity {
        system_identifier: row.try_get("", "system_identifier").unwrap(),
        database_oid: u32::try_from(row.try_get::<i64>("", "database_oid").unwrap()).unwrap(),
    }
}

async fn exercise_pre_claim_upgrade(
    binding: &RecoveryOperationBinding,
    distinct_target: &RecoveryOperationBinding,
) {
    // A second dedicated disposable control database models an older
    // installation without weakening the main integration fixture.
    const DATABASE: &str = "rustok_backup_control_claim_upgrade_ci";
    let admin =
        Database::connect("postgresql://postgres:backup-fixture-only@127.0.0.1:5434/postgres")
            .await
            .unwrap();
    admin.execute_unprepared("CREATE DATABASE rustok_backup_control_claim_upgrade_ci OWNER backup_control_operator TEMPLATE template0").await.unwrap();
    admin
        .execute_unprepared(
            "REVOKE CONNECT ON DATABASE rustok_backup_control_claim_upgrade_ci FROM PUBLIC",
        )
        .await
        .unwrap();
    let row = admin.query_one_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "SELECT (SELECT system_identifier::text FROM pg_catalog.pg_control_system()) AS system_identifier, oid::bigint AS database_oid FROM pg_catalog.pg_database WHERE datname=$1",
        [DATABASE.into()],
    )).await.unwrap().unwrap();
    let pin = ControlDatabasePin {
        database: DATABASE.into(),
        identity: RestoredDatabaseIdentity {
            system_identifier: row.try_get("", "system_identifier").unwrap(),
            database_oid: u32::try_from(row.try_get::<i64>("", "database_oid").unwrap()).unwrap(),
        },
    };
    admin.close().await.unwrap();
    let url = format!(
        "postgresql://backup_control_operator:backup-fixture-only@127.0.0.1:5434/{DATABASE}"
    );
    let config = || ControlDatabaseConfig::new(url.clone(), pin.clone()).unwrap();
    let ledger = RecoveryLedger::initialize(config()).await.unwrap();
    let original = ledger.begin(binding).await.unwrap();
    let direct = Database::connect(url.as_str()).await.unwrap();
    direct.execute_unprepared("ALTER TABLE backup_control.operations DROP CONSTRAINT recovery_target_incarnation_unique").await.unwrap();
    let mut competing = binding.clone();
    competing.operation_id = Uuid::new_v4();
    assert!(matches!(
        ledger.begin(&competing).await,
        Err(LedgerError::RecoveryClaimsNotInitialized)
    ));
    assert!(matches!(
        ledger.status(binding.operation_id).await,
        Err(LedgerError::RecoveryClaimsNotInitialized)
    ));
    assert!(matches!(
        ledger.record_migrated(binding, &"d".repeat(64)).await,
        Err(LedgerError::RecoveryClaimsNotInitialized)
    ));
    // Same-named but wrongly keyed constraint cannot masquerade as admission.
    direct.execute_unprepared("ALTER TABLE backup_control.operations ADD CONSTRAINT recovery_target_incarnation_unique UNIQUE (archive_sha256, target_database_oid)").await.unwrap();
    assert!(matches!(
        ledger.begin(binding).await,
        Err(LedgerError::RecoveryClaimsNotInitialized)
    ));
    direct.execute_unprepared("ALTER TABLE backup_control.operations DROP CONSTRAINT recovery_target_incarnation_unique").await.unwrap();
    let upgrade_cli = |arguments: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_rustok-backup-control"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("RUSTOK_BACKUP_CONTROL_DATABASE_URL", &url)
            .env("RUSTOK_BACKUP_CONTROL_DATABASE", &pin.database)
            .env(
                "RUSTOK_BACKUP_CONTROL_SYSTEM_IDENTIFIER",
                &pin.identity.system_identifier,
            )
            .env(
                "RUSTOK_BACKUP_CONTROL_DATABASE_OID",
                pin.identity.database_oid.to_string(),
            )
            .args(arguments)
            .output()
            .unwrap()
    };
    assert!(!upgrade_cli(&["init-recovery-claims"]).status.success());
    assert!(matches!(
        ledger.status(binding.operation_id).await,
        Err(LedgerError::RecoveryClaimsNotInitialized)
    ));
    let upgrade = upgrade_cli(&["init-recovery-claims", "--confirm"]);
    assert!(
        upgrade.status.success(),
        "{}",
        String::from_utf8_lossy(&upgrade.stderr)
    );
    let restored = ledger.status(binding.operation_id).await.unwrap().unwrap();
    assert_eq!(restored.binding, *binding);
    assert_eq!(restored.events, vec![original.clone()]);
    assert_eq!(ledger.begin(binding).await.unwrap(), original);
    assert!(matches!(
        ledger.begin(&competing).await,
        Err(LedgerError::RecoveryTargetClaimed)
    ));

    // A pre-existing empty claim cannot silently become a fresh Reviewed
    // operation: both status and all append methods must fail closed.
    direct.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO backup_control.operations(operation_id,actor_id,reviewed_request_sha256,archive_sha256,target_release_receipt_digest,target_database,target_system_identifier,target_database_oid) VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",
        [distinct_target.operation_id.into(), distinct_target.actor_id.into(),
         distinct_target.reviewed_request_sha256.clone().into(), distinct_target.archive_sha256.clone().into(),
         distinct_target.target_release_receipt_digest.clone().into(), distinct_target.target_database.clone().into(),
         distinct_target.target_identity.system_identifier.clone().into(), i64::from(distinct_target.target_identity.database_oid).into()]
    )).await.unwrap();
    assert!(matches!(
        ledger.status(distinct_target.operation_id).await,
        Err(LedgerError::Conflict)
    ));
    assert!(matches!(
        ledger.begin(distinct_target).await,
        Err(LedgerError::Conflict)
    ));
    assert!(matches!(
        ledger
            .record_migrated(distinct_target, &"d".repeat(64))
            .await,
        Err(LedgerError::Conflict)
    ));
    assert!(matches!(
        ledger
            .record_verified(distinct_target, &"d".repeat(64), &"e".repeat(64))
            .await,
        Err(LedgerError::Conflict)
    ));
    let row = direct
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT count(*) AS events FROM backup_control.events WHERE operation_id=$1",
            [distinct_target.operation_id.into()],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<i64>("", "events").unwrap(), 0);

    // Even if a damaged history presents a syntactically valid preceding
    // Migrated digest, replay and Verified must check the original Reviewed
    // digest before making or returning any positive checkpoint.
    direct.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO backup_control.events(operation_id,phase,evidence_sha256) VALUES ($1,1,$2)",
        [distinct_target.operation_id.into(), "0".repeat(64).into()]
    )).await.unwrap();
    assert!(matches!(
        ledger.status(distinct_target.operation_id).await,
        Err(LedgerError::Conflict)
    ));

    assert!(matches!(
        ledger.begin(distinct_target).await,
        Err(LedgerError::Conflict)
    ));
    assert!(matches!(
        ledger
            .record_migrated(distinct_target, &"d".repeat(64))
            .await,
        Err(LedgerError::Conflict)
    ));
    direct.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO backup_control.events(operation_id,phase,evidence_sha256) VALUES ($1,2,$2)",
        [distinct_target.operation_id.into(), "d".repeat(64).into()]
    )).await.unwrap();
    assert!(matches!(
        ledger
            .record_migrated(distinct_target, &"d".repeat(64))
            .await,
        Err(LedgerError::Conflict)
    ));
    assert!(matches!(
        ledger
            .record_verified(distinct_target, &"d".repeat(64), &"e".repeat(64))
            .await,
        Err(LedgerError::Conflict)
    ));
    let row = direct
        .query_one_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            "SELECT count(*) AS events FROM backup_control.events WHERE operation_id=$1",
            [distinct_target.operation_id.into()],
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.try_get::<i64>("", "events").unwrap(), 2);
    // A contradictory history has no effect on the independent valid
    // operation or its original timestamp.
    assert_eq!(ledger.begin(binding).await.unwrap(), original);

    // Construct an ambiguous historical ledger only inside this disposable
    // old-schema fixture. Migration must fail and preserve both operations.
    direct.execute_unprepared("ALTER TABLE backup_control.operations DROP CONSTRAINT recovery_target_incarnation_unique").await.unwrap();
    direct.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO backup_control.operations(operation_id,actor_id,reviewed_request_sha256,archive_sha256,target_release_receipt_digest,target_database,target_system_identifier,target_database_oid) SELECT $1,actor_id,reviewed_request_sha256,archive_sha256,target_release_receipt_digest,target_database,target_system_identifier,target_database_oid FROM backup_control.operations WHERE operation_id=$2",
        [competing.operation_id.into(), binding.operation_id.into()]
    )).await.unwrap();
    direct.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO backup_control.events(operation_id,phase,evidence_sha256) VALUES ($1,1,$2)",
        [competing.operation_id.into(), binding.reviewed_request_sha256.clone().into()]
    )).await.unwrap();
    assert!(matches!(
        ledger.initialize_recovery_claims().await,
        Err(LedgerError::Conflict)
    ));
    assert!(
        !upgrade_cli(&["init-recovery-claims", "--confirm"])
            .status
            .success()
    );
    let row = direct.query_one_raw(Statement::from_string(DbBackend::Postgres,
        "SELECT (SELECT count(*) FROM backup_control.operations) AS operations, (SELECT count(*) FROM backup_control.events) AS events"
    )).await.unwrap().unwrap();
    assert_eq!(row.try_get::<i64>("", "operations").unwrap(), 3);
    assert_eq!(row.try_get::<i64>("", "events").unwrap(), 4);
    assert!(matches!(
        ledger.status(binding.operation_id).await,
        Err(LedgerError::RecoveryClaimsNotInitialized)
    ));
    direct.close().await.unwrap();
    ledger.close().await.unwrap();
}
