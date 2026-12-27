use rustok_backup::{
    ControlDatabaseConfig, LedgerError, ManualCaptureIntent, ManualCaptureRequest,
    ManualCaptureState, RecoveryLedger,
};
use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
use uuid::Uuid;

#[tokio::test]
#[ignore = "requires the disposable independent Backup control database and schedule fixture"]
async fn manual_request_is_immutable_expires_and_never_changes_schedule() {
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_ROUNDTRIP_CI").as_deref(),
        Ok("1")
    );
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE").as_deref(),
        Ok("rustok_backup_control_ci")
    );
    let init = std::process::Command::new(env!("CARGO_BIN_EXE_rustok-backup-control"))
        .args(["init-manual-requests", "--confirm"])
        .output()
        .unwrap();
    assert!(init.status.success(), "manual schema initialization");
    let left = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    let right = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    assert!(matches!(
        left.initialize_manual_requests().await,
        Err(LedgerError::ManualRequestsAlreadyInitialized)
    ));
    let schedule = left.schedule_status().await.unwrap();
    let vault_id = schedule.schedule.as_ref().unwrap().change.vault_id;
    let archives = left.archives(None, 100).await.unwrap();
    assert_eq!(left.pending_manual_capture().await.unwrap(), None);
    let request = ManualCaptureIntent {
        request_id: Uuid::new_v4(),
        actor_id: Uuid::new_v4(),
        vault_id,
    };
    for invalid in [
        ManualCaptureIntent {
            request_id: Uuid::nil(),
            ..request.clone()
        },
        ManualCaptureIntent {
            actor_id: Uuid::nil(),
            ..request.clone()
        },
        ManualCaptureIntent {
            vault_id: Uuid::nil(),
            ..request.clone()
        },
        ManualCaptureIntent {
            vault_id: Uuid::new_v4(),
            ..request.clone()
        },
    ] {
        assert!(matches!(
            left.request_manual_capture(&invalid).await,
            Err(LedgerError::Invalid)
        ));
    }
    assert_eq!(left.pending_manual_capture().await.unwrap(), None);

    // Two independent writers contend for the sole pending intent, not a
    // schedule revision. Exactly one wins, and the loser may retry only its
    // original request after explicit cancellation/expiry of the winner.
    let other = ManualCaptureIntent {
        request_id: Uuid::new_v4(),
        actor_id: Uuid::new_v4(),
        ..request.clone()
    };
    let (a, b) = tokio::join!(
        left.request_manual_capture(&request),
        right.request_manual_capture(&other)
    );
    let (accepted, rejected) = match (a, b) {
        (Ok(accepted), Err(LedgerError::Conflict)) => (accepted, other),
        (Err(LedgerError::Conflict), Ok(accepted)) => (accepted, request),
        pair => panic!("unexpected concurrent intent results {pair:?}"),
    };
    assert_eq!(accepted.state, ManualCaptureState::Pending);
    assert_eq!(accepted.expires_epoch - accepted.accepted_epoch, 300);
    assert!(!accepted.capture_authorized && accepted.resolved_epoch.is_none());
    assert_eq!(
        left.pending_manual_capture().await.unwrap(),
        Some(accepted.clone())
    );
    assert_eq!(
        right
            .request_manual_capture(&accepted.intent)
            .await
            .unwrap(),
        accepted
    );
    assert!(matches!(
        right
            .request_manual_capture(&ManualCaptureIntent {
                actor_id: Uuid::new_v4(),
                ..accepted.intent.clone()
            })
            .await,
        Err(LedgerError::Conflict)
    ));
    assert_eq!(
        left.manual_capture_status(rejected.request_id)
            .await
            .unwrap(),
        None
    );
    left.close().await.unwrap();
    let left = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    let read = std::process::Command::new(env!("CARGO_BIN_EXE_rustok-backup-control"))
        .args([
            "manual-request-status",
            "--request-id",
            &accepted.intent.request_id.to_string(),
        ])
        .output()
        .unwrap();
    assert!(read.status.success());
    assert_eq!(
        serde_json::from_slice::<ManualCaptureRequest>(&read.stdout).unwrap(),
        accepted
    );
    let canceller = Uuid::new_v4();
    let cancelled = right
        .cancel_manual_capture(accepted.intent.request_id, canceller)
        .await
        .unwrap();
    assert_eq!(cancelled.state, ManualCaptureState::Cancelled);
    assert_eq!(cancelled.cancelled_by, Some(canceller));
    assert_eq!(cancelled.accepted_epoch, accepted.accepted_epoch);
    assert_eq!(cancelled.expires_epoch, accepted.expires_epoch);
    assert_eq!(
        left.cancel_manual_capture(accepted.intent.request_id, canceller)
            .await
            .unwrap(),
        cancelled
    );
    assert!(matches!(
        left.cancel_manual_capture(accepted.intent.request_id, Uuid::new_v4())
            .await,
        Err(LedgerError::Conflict)
    ));
    assert_eq!(
        left.request_manual_capture(&accepted.intent).await.unwrap(),
        cancelled
    );
    assert_eq!(left.pending_manual_capture().await.unwrap(), None);
    let second = left.request_manual_capture(&rejected).await.unwrap();
    assert_eq!(second.intent, rejected);
    assert_eq!(second.state, ManualCaptureState::Pending);
    left.cancel_manual_capture(second.intent.request_id, canceller)
        .await
        .unwrap();

    // SQL-seed only an already elapsed historical request in this disposable
    // fixture, rather than sleeping five minutes. The ordinary owner path
    // never accepts caller timestamps. Verify actual database-clock expiry
    // and the immutable terminal resolution, not an in-memory fake clock.
    let historical = ManualCaptureIntent {
        request_id: Uuid::new_v4(),
        actor_id: Uuid::new_v4(),
        vault_id,
    };
    let db = Database::connect(std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE_URL").unwrap())
        .await
        .unwrap();
    db.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
        "INSERT INTO backup_control.manual_capture_requests(request_id,actor_id,vault_id,accepted_epoch,expires_epoch) SELECT $1,$2,$3,seconds-301,seconds-1 FROM (SELECT floor(extract(epoch FROM pg_catalog.clock_timestamp()))::bigint AS seconds) clock",
        [historical.request_id.into(),historical.actor_id.into(),historical.vault_id.into()]
    )).await.unwrap();
    let observed = left
        .manual_capture_status(historical.request_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(observed.state, ManualCaptureState::Expired);
    assert!(observed.resolved_epoch.is_none());
    assert_eq!(right.pending_manual_capture().await.unwrap(), None);
    let expired = left
        .manual_capture_status(historical.request_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(expired.state, ManualCaptureState::Expired);
    assert!(expired.resolved_epoch.unwrap() >= expired.expires_epoch);
    assert_eq!(expired.cancelled_by, None);
    assert_eq!(
        right.request_manual_capture(&historical).await.unwrap(),
        expired
    );
    assert!(matches!(
        right
            .cancel_manual_capture(historical.request_id, canceller)
            .await,
        Err(LedgerError::Conflict)
    ));
    let current = ManualCaptureIntent {
        request_id: Uuid::new_v4(),
        ..historical.clone()
    };
    let current = left.request_manual_capture(&current).await.unwrap();
    assert_eq!(current.state, ManualCaptureState::Pending);
    left.cancel_manual_capture(current.intent.request_id, canceller)
        .await
        .unwrap();

    for sql in [
        "UPDATE backup_control.manual_capture_requests SET expires_epoch=expires_epoch+1",
        "DELETE FROM backup_control.manual_capture_requests",
        "TRUNCATE backup_control.manual_capture_resolutions",
    ] {
        assert!(db.execute_unprepared(sql).await.is_err());
    }
    let terminal = left.schedule_status().await.unwrap();
    assert_eq!(terminal.schedule, schedule.schedule);
    assert_eq!(terminal.outstanding, schedule.outstanding);
    assert_eq!(left.archives(None, 100).await.unwrap(), archives);
    assert_eq!(left.pending_manual_capture().await.unwrap(), None);
    db.close().await.unwrap();
    left.close().await.unwrap();
    right.close().await.unwrap();
}
