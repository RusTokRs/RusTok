use rustok_backup::{
    BackupModule, BackupSchedule, CaptureClaim, ClaimOutcome, ControlDatabaseConfig,
    ControlDatabasePin, LedgerError, RecoveryLedger, ScheduleChange, ScheduleStatus,
};
use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
use std::{process::Command, time::Duration};
use uuid::Uuid;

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
#[ignore = "requires disposable independent Backup PostgreSQL after actual vault fixture"]
async fn schedule_revisions_and_claims_survive_restart_without_replay() {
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
    let db = Database::connect(std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let vault = db
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT vault_id FROM backup_control.vaults",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get::<Uuid>("", "vault_id")
        .unwrap();
    // Exercise the same coarse read-only health probe the registered Core
    // module uses, including a different physical placement pin.
    use rustok_core::{HealthStatus, migrations::RestoredDatabaseIdentity};
    assert!(matches!(
        BackupModule::control_health(Some(ControlDatabaseConfig::from_env().unwrap())).await,
        HealthStatus::Healthy
    ));
    let oid: u32 = std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE_OID")
        .unwrap()
        .parse()
        .unwrap();
    let wrong = ControlDatabaseConfig::new(
        std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE_URL").unwrap(),
        ControlDatabasePin {
            database: std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE").unwrap(),
            identity: RestoredDatabaseIdentity {
                system_identifier: std::env::var("RUSTOK_BACKUP_CONTROL_SYSTEM_IDENTIFIER")
                    .unwrap(),
                database_oid: if oid == 1 { 2 } else { oid - 1 },
            },
        },
    )
    .unwrap();
    assert!(matches!(
        BackupModule::control_health(Some(wrong)).await,
        HealthStatus::Degraded
    ));
    let initial: ScheduleStatus = serde_json::from_str(&cli(&["schedule-status"])).unwrap();
    assert!(initial.schedule.is_none());
    assert!(initial.due_epoch.is_none());
    assert!(!initial.capture_authorized);
    let actor = Uuid::new_v4();
    let worker = Uuid::new_v4();
    let change = ScheduleChange {
        request_id: Uuid::new_v4(),
        actor_id: actor,
        expected_revision: 0,
        enabled: true,
        first_due_epoch: initial.observed_epoch + 8,
        interval_hours: 24,
        vault_id: vault,
    };
    let invalid = ScheduleChange {
        interval_hours: 0,
        ..change.clone()
    };
    assert!(matches!(
        control.change_schedule(&invalid).await,
        Err(LedgerError::Invalid)
    ));
    let retroactive = ScheduleChange {
        first_due_epoch: initial.observed_epoch - 1,
        ..change.clone()
    };
    assert!(matches!(
        control.change_schedule(&retroactive).await,
        Err(LedgerError::Invalid)
    ));
    let scheduled: BackupSchedule = serde_json::from_str(&cli(&[
        "schedule-set",
        "--request-id",
        &change.request_id.to_string(),
        "--actor-id",
        &actor.to_string(),
        "--expected-revision",
        "0",
        "--enabled",
        "true",
        "--first-due-epoch",
        &change.first_due_epoch.to_string(),
        "--interval-hours",
        "24",
        "--vault-id",
        &vault.to_string(),
    ]))
    .unwrap();
    assert_eq!(scheduled.change, change);
    assert_eq!(scheduled.revision, 1);
    assert_eq!(control.change_schedule(&change).await.unwrap(), scheduled);
    let stale = ScheduleChange {
        request_id: Uuid::new_v4(),
        ..change.clone()
    };
    assert!(matches!(
        other.change_schedule(&stale).await,
        Err(LedgerError::Conflict)
    ));
    let conflict = ScheduleChange {
        enabled: false,
        ..change.clone()
    };
    assert!(matches!(
        other.change_schedule(&conflict).await,
        Err(LedgerError::Conflict)
    ));
    // A bounded wait uses the database time, not a synthetic caller clock.
    // This fixture permits slow startup without assuming exact scheduling latency.
    for _ in 0..110 {
        if control.schedule_status().await.unwrap().observed_epoch >= change.first_due_epoch {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(
        control.schedule_status().await.unwrap().due_epoch,
        Some(change.first_due_epoch)
    );
    let id_a = Uuid::new_v4();
    let id_b = Uuid::new_v4();
    let (a, b) = tokio::join!(
        control.claim_due(id_a, worker, 1),
        other.claim_due(id_b, worker, 1)
    );
    let claim = match (a.unwrap(), b.unwrap()) {
        (ClaimOutcome::Acquired { claim }, ClaimOutcome::Blocked { claim: blocked })
        | (ClaimOutcome::Blocked { claim: blocked }, ClaimOutcome::Acquired { claim }) => {
            assert_eq!(claim, blocked);
            claim
        }
        pair => panic!("unexpected firing results {pair:?}"),
    };
    assert!(
        matches!(claim.origin, rustok_backup::CaptureOrigin::Scheduled {revision:1,due_epoch} if due_epoch == change.first_due_epoch)
    );
    assert_eq!(claim.vault_id, vault);
    assert!(control.schedule_status().await.unwrap().due_epoch.is_none());
    control.close().await.unwrap();
    let control = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    assert_eq!(
        control.schedule_status().await.unwrap().outstanding,
        Some(claim.clone())
    );
    assert_eq!(
        control.claim_due(claim.claim_id, worker, 1).await.unwrap(),
        ClaimOutcome::Existing {
            claim: claim.clone()
        }
    );
    assert!(matches!(
        control.claim_due(claim.claim_id, Uuid::new_v4(), 1).await,
        Err(LedgerError::Conflict)
    ));
    let disabled = ScheduleChange {
        request_id: Uuid::new_v4(),
        expected_revision: 1,
        enabled: false,
        ..change.clone()
    };
    let disabled_revision = control.change_schedule(&disabled).await.unwrap();
    assert_eq!(disabled_revision.revision, 2);
    assert_eq!(
        control.claim_due(Uuid::new_v4(), worker, 2).await.unwrap(),
        ClaimOutcome::Blocked {
            claim: claim.clone()
        }
    );
    assert!(matches!(
        control.claim_due(Uuid::new_v4(), worker, 1).await,
        Err(LedgerError::Conflict)
    ));
    assert_eq!(control.change_schedule(&change).await.unwrap(), scheduled);
    let abandoned: CaptureClaim = serde_json::from_str(&cli(&[
        "capture-abandon",
        "--claim-id",
        &claim.claim_id.to_string(),
        "--actor-id",
        &actor.to_string(),
        "--confirm-no-capture-running",
    ]))
    .unwrap();
    assert_eq!(abandoned.abandoned_by, Some(actor));
    assert_eq!(
        control.abandon_claim(claim.claim_id, actor).await.unwrap(),
        abandoned
    );
    assert!(matches!(
        control.abandon_claim(claim.claim_id, Uuid::new_v4()).await,
        Err(LedgerError::Conflict)
    ));
    assert_eq!(
        control.claim_due(claim.claim_id, worker, 1).await.unwrap(),
        ClaimOutcome::Existing { claim: abandoned }
    );
    assert_eq!(
        control.claim_due(Uuid::new_v4(), worker, 2).await.unwrap(),
        ClaimOutcome::NotDue
    );
    let future = ScheduleChange {
        request_id: Uuid::new_v4(),
        expected_revision: 2,
        enabled: true,
        first_due_epoch: control.schedule_status().await.unwrap().observed_epoch + 3600,
        ..change
    };
    let competitor = ScheduleChange {
        request_id: Uuid::new_v4(),
        ..future.clone()
    };
    let (a, b) = tokio::join!(
        control.change_schedule(&future),
        other.change_schedule(&competitor)
    );
    assert!(matches!(
        (&a, &b),
        (Ok(_), Err(LedgerError::Conflict)) | (Err(LedgerError::Conflict), Ok(_))
    ));
    assert_eq!(
        control.claim_due(Uuid::new_v4(), worker, 3).await.unwrap(),
        ClaimOutcome::NotDue
    );
    assert!(
        control
            .schedule_status()
            .await
            .unwrap()
            .outstanding
            .is_none()
    );
    for sql in [
        "UPDATE backup_control.schedule_revisions SET enabled=false",
        "DELETE FROM backup_control.schedule_claims",
        "TRUNCATE backup_control.schedule_abandonments",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err());
    }
    assert!(matches!(
        control.initialize_schedule().await,
        Err(LedgerError::ScheduleAlreadyInitialized)
    ));
    control.close().await.unwrap();
    other.close().await.unwrap();
    db.close().await.unwrap();
}
