use rustok_backup::{
    ArchiveHold, ControlDatabaseConfig, HoldPage, HoldReason, HoldRequest, LedgerError,
    RecoveryLedger, RecoveryOperationBinding, RetentionEntry, RetentionPolicy, RetentionReview,
};
use rustok_core::migrations::RestoredDatabaseIdentity;
use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
use std::process::Command;
use uuid::Uuid;

fn entry<'a>(review: &'a RetentionReview, sha: &str) -> &'a RetentionEntry {
    review
        .entries
        .iter()
        .find(|e| e.archive_sha256 == sha)
        .unwrap()
}
fn cli(args: &[&str]) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_rustok-backup-control"))
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "control CLI: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}

#[tokio::test]
#[ignore = "requires disposable independent Backup control PostgreSQL after actual archive fixture"]
async fn retention_holds_and_recovery_references_guard_review() {
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_ROUNDTRIP_CI").as_deref(),
        Ok("1")
    );
    let control = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    let other = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    let catalog = control.archives(None, 100).await.unwrap();
    assert_eq!(catalog.records.len(), 2);
    let actual = &catalog.records[0].facts.archive_sha256;
    let actor = Uuid::new_v4();
    let reviewer = Uuid::new_v4();
    let actual_hold = Uuid::new_v4();
    let actor_text = actor.to_string();
    let reviewer_text = reviewer.to_string();
    let hold_text = actual_hold.to_string();
    let actual_receipt: ArchiveHold = serde_json::from_str(&cli(&[
        "hold",
        "--archive-sha256",
        actual,
        "--hold-id",
        &hold_text,
        "--actor-id",
        &actor_text,
        "--reason",
        "manual",
    ]))
    .unwrap();
    assert!(actual_receipt.release.is_none());
    let cli_status: ArchiveHold =
        serde_json::from_str(&cli(&["hold-status", "--hold-id", &hold_text])).unwrap();
    assert_eq!(actual_receipt, cli_status);
    let release: ArchiveHold = serde_json::from_str(&cli(&[
        "release-hold",
        "--archive-sha256",
        actual,
        "--hold-id",
        &hold_text,
        "--actor-id",
        &reviewer_text,
        "--confirm",
    ]))
    .unwrap();
    assert_eq!(release.release.as_ref().unwrap().actor_id, reviewer);

    // Explicit history-only fixture rows exercise registration age without
    // waiting days or modifying immutable existing records. These are not
    // physical copies or capture provenance and never authorize deletion.
    let old = "1".repeat(64);
    let recovery = "2".repeat(64);
    let catalog_only = "3".repeat(64);
    let direct = Database::connect(std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE_URL").unwrap())
        .await
        .unwrap();
    for sha in [&old, &recovery, &catalog_only] {
        direct.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO backup_control.archives(archive_sha256,archive_bytes,database_bytes,format_version,postgres_major,composition_sha256,module_count,object_count,registered_at) VALUES($1,1000,100,3,16,$2,1,0,pg_catalog.transaction_timestamp()-INTERVAL '10 days')",
            [sha.to_string().into(),"a".repeat(64).into()])).await.unwrap();
    }
    for sha in [&old, &recovery] {
        let result = direct.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
            "INSERT INTO backup_control.archive_copies(archive_sha256,vault_id) SELECT $1,vault_id FROM backup_control.vaults",
            [sha.to_string().into()])).await.unwrap();
        assert_eq!(result.rows_affected(), 1);
    }
    let target =
        Database::connect("postgresql://postgres:backup-fixture-only@127.0.0.1:5433/postgres")
            .await
            .unwrap();
    target
        .execute_unprepared("CREATE DATABASE rustok_restore_retention_fixture TEMPLATE template0")
        .await
        .unwrap();
    let row = target.query_one_raw(Statement::from_string(DbBackend::Postgres,
        "SELECT (SELECT system_identifier::text FROM pg_catalog.pg_control_system()) AS system_identifier, oid::bigint AS database_oid FROM pg_catalog.pg_database WHERE datname='rustok_restore_retention_fixture'"
    )).await.unwrap().unwrap();
    let target_system: String = row.try_get("", "system_identifier").unwrap();
    let target_oid = u32::try_from(row.try_get::<i64>("", "database_oid").unwrap()).unwrap();
    target.close().await.unwrap();
    let binding = RecoveryOperationBinding {
        // Stable disposable operation selected by subsequent operator API
        // and stock CLI assertions; never an application installation ID.
        operation_id: Uuid::from_u128(0xbacc_0000_0000_0000_0000_0000_0000_0001),
        actor_id: actor,
        reviewed_request_sha256: "4".repeat(64),
        archive_sha256: recovery.clone(),
        target_release_receipt_digest: format!("sha256:{}", "5".repeat(64)),
        target_database: "rustok_restore_retention_fixture".into(),
        target_identity: RestoredDatabaseIdentity {
            system_identifier: target_system,
            database_oid: target_oid,
        },
    };
    control.begin(&binding).await.unwrap();
    let completion = "6".repeat(64);
    control
        .record_migrated(&binding, &completion)
        .await
        .unwrap();
    control
        .record_verified(&binding, &completion, &"7".repeat(64))
        .await
        .unwrap();

    let policy = RetentionPolicy {
        keep_latest: 1,
        minimum_age_days: 1,
    };
    let initial = control.retention_review(&policy, None, 100).await.unwrap();
    assert!(!initial.deletion_authorized);
    assert!(entry(&initial, &old).review_candidate);
    assert!(
        entry(&initial, &recovery).recovery_reference
            && !entry(&initial, &recovery).review_candidate
    );
    assert!(
        !entry(&initial, &catalog_only).managed_copy_recorded
            && !entry(&initial, &catalog_only).review_candidate
    );
    assert!(entry(&initial, actual).retained_by_age);
    assert_eq!(
        initial
            .entries
            .iter()
            .filter(|e| e.retained_by_count)
            .count(),
        1
    );
    let hold = HoldRequest {
        hold_id: Uuid::new_v4(),
        archive_sha256: old.clone(),
        actor_id: actor,
        reason: HoldReason::Investigation,
    };
    let (left, right) = tokio::join!(control.hold(&hold), other.hold(&hold));
    let first = left.unwrap();
    assert_eq!(first, right.unwrap());
    let mut wrong = hold.clone();
    wrong.archive_sha256 = recovery.clone();
    assert!(matches!(
        control.hold(&wrong).await,
        Err(LedgerError::Conflict)
    ));
    let second = HoldRequest {
        hold_id: Uuid::new_v4(),
        reason: HoldReason::RecoveryDrill,
        ..hold.clone()
    };
    control.hold(&second).await.unwrap();
    let protected = control.retention_review(&policy, None, 100).await.unwrap();
    assert!(entry(&protected, &old).active_hold && !entry(&protected, &old).review_candidate);
    assert!(matches!(
        control
            .release_hold(&recovery, hold.hold_id, reviewer)
            .await,
        Err(LedgerError::Conflict)
    ));
    let (left, right) = tokio::join!(
        control.release_hold(&old, hold.hold_id, reviewer),
        other.release_hold(&old, hold.hold_id, reviewer)
    );
    let released = left.unwrap();
    assert_eq!(released, right.unwrap());
    assert_eq!(control.hold(&hold).await.unwrap(), released);
    assert!(matches!(
        control.release_hold(&old, hold.hold_id, actor).await,
        Err(LedgerError::Conflict)
    ));
    assert!(
        entry(
            &control.retention_review(&policy, None, 100).await.unwrap(),
            &old
        )
        .active_hold
    );
    control
        .release_hold(&old, second.hold_id, reviewer)
        .await
        .unwrap();
    let page = control.archive_holds(&old, None, 1).await.unwrap();
    let next = control
        .archive_holds(&old, page.next_after, 1)
        .await
        .unwrap();
    assert_eq!(page.holds.len(), 1);
    assert_eq!(next.holds.len(), 1);
    assert!(next.next_after.is_none());
    assert_ne!(page.holds[0].request.hold_id, next.holds[0].request.hold_id);
    assert!(page.holds[0].release.is_some() && next.holds[0].release.is_some());
    let stock_holds: HoldPage =
        serde_json::from_str(&cli(&["archive-holds", "--archive-sha256", &old])).unwrap();
    assert_eq!(stock_holds.holds.len(), 2);

    let released_review = control.retention_review(&policy, None, 100).await.unwrap();
    assert!(entry(&released_review, &old).review_candidate);
    let keep = RetentionPolicy {
        keep_latest: 100,
        minimum_age_days: 1,
    };
    assert!(
        entry(
            &control.retention_review(&keep, None, 100).await.unwrap(),
            &old
        )
        .retained_by_count
    );
    let invalid = RetentionPolicy {
        keep_latest: 0,
        minimum_age_days: 0,
    };
    assert!(control.retention_review(&invalid, None, 100).await.is_err());
    let mut cursor = None;
    let mut seen = Vec::new();
    loop {
        let page = control
            .retention_review(&policy, cursor.as_deref(), 1)
            .await
            .unwrap();
        assert_eq!(page.entries.len(), 1);
        seen.push(page.entries[0].archive_sha256.clone());
        cursor = page.next_after;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen.len(), released_review.entries.len());
    assert!(seen.windows(2).all(|w| w[0] < w[1]));
    let stock: RetentionReview = serde_json::from_str(&cli(&[
        "retention-preview",
        "--keep-latest",
        "1",
        "--minimum-age-days",
        "1",
    ]))
    .unwrap();
    assert_eq!(stock.entries, released_review.entries);
    assert!(!stock.deletion_authorized);
    for sql in [
        "UPDATE backup_control.archive_holds SET reason='manual'",
        "DELETE FROM backup_control.archive_hold_releases",
        "TRUNCATE backup_control.archive_hold_releases",
    ] {
        assert!(direct.execute_unprepared(sql).await.is_err());
    }
    direct.close().await.unwrap();
    assert!(matches!(
        control.initialize_retention().await,
        Err(LedgerError::RetentionAlreadyInitialized)
    ));
    control.close().await.unwrap();
    other.close().await.unwrap();
    let reopened = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    assert_eq!(
        reopened.hold_status(hold.hold_id).await.unwrap(),
        Some(released)
    );
    assert!(
        entry(
            &reopened.retention_review(&policy, None, 100).await.unwrap(),
            &old
        )
        .review_candidate
    );
    reopened.close().await.unwrap();
}
