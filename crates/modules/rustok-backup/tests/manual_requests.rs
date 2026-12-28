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

#[tokio::test]
#[ignore = "requires disposable independent PostgreSQL after the manual request fixture"]
async fn manual_and_scheduled_claims_share_one_exclusive_execution_gate() {
    use rustok_backup::{CaptureOrigin, ClaimOutcome, ScheduleChange};
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_ROUNDTRIP_CI").as_deref(),
        Ok("1")
    );
    let left = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    let right = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    assert!(!left.manual_claims_enabled().await.unwrap());
    let init = std::process::Command::new(env!("CARGO_BIN_EXE_rustok-backup-control"))
        .args(["init-manual-claims", "--confirm"])
        .output()
        .unwrap();
    assert!(init.status.success(), "manual claim schema initialization");
    assert!(left.manual_claims_enabled().await.unwrap());
    assert!(matches!(
        left.initialize_manual_claims().await,
        Err(LedgerError::ManualClaimsAlreadyInitialized)
    ));

    let initial = left.schedule_status().await.unwrap();
    let current = initial.schedule.as_ref().unwrap();
    let actor = Uuid::new_v4();
    let vault_id = current.change.vault_id;
    let change = ScheduleChange {
        request_id: Uuid::new_v4(),
        actor_id: actor,
        expected_revision: current.revision,
        enabled: true,
        first_due_epoch: initial.observed_epoch + 4,
        interval_hours: 24,
        vault_id,
    };
    let schedule = left.change_schedule(&change).await.unwrap();
    let request = ManualCaptureIntent {
        request_id: Uuid::new_v4(),
        actor_id: actor,
        vault_id,
    };
    assert_eq!(
        right.request_manual_capture(&request).await.unwrap().state,
        ManualCaptureState::Pending
    );
    for _ in 0..100 {
        if left.schedule_status().await.unwrap().due_epoch.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(
        left.schedule_status().await.unwrap().due_epoch,
        Some(change.first_due_epoch)
    );
    let scheduled_id = Uuid::new_v4();
    let manual_id = Uuid::new_v4();
    let scheduled_worker = Uuid::new_v4();
    let manual_worker = Uuid::new_v4();
    let (a, b) = tokio::join!(
        left.claim_due(scheduled_id, scheduled_worker, schedule.revision),
        right.claim_manual_capture(manual_id, manual_worker, request.request_id, vault_id)
    );
    let winner = match (a.unwrap(), b.unwrap()) {
        (ClaimOutcome::Acquired { claim }, ClaimOutcome::Blocked { claim: blocked })
        | (ClaimOutcome::Blocked { claim: blocked }, ClaimOutcome::Acquired { claim }) => {
            assert_eq!(claim, blocked);
            claim
        }
        other => panic!("expected exactly one capture claim, got {other:?}"),
    };
    assert_eq!(
        left.schedule_status().await.unwrap().outstanding,
        Some(winner.clone())
    );
    assert!(left.schedule_status().await.unwrap().due_epoch.is_none());
    let manual = if matches!(winner.origin, CaptureOrigin::Manual { .. }) {
        assert_eq!(
            winner.origin,
            CaptureOrigin::Manual {
                request_id: request.request_id
            }
        );
        winner
    } else {
        assert_eq!(
            winner.origin,
            CaptureOrigin::Scheduled {
                revision: schedule.revision,
                due_epoch: change.first_due_epoch
            }
        );
        left.abandon_claim(winner.claim_id, actor).await.unwrap();
        let ClaimOutcome::Acquired { claim } = right
            .claim_manual_capture(manual_id, manual_worker, request.request_id, vault_id)
            .await
            .unwrap()
        else {
            panic!("pending manual intent was not acquired after schedule abandonment")
        };
        claim
    };
    assert_eq!(manual.claim_id, manual_id);
    assert_eq!(
        manual.origin,
        CaptureOrigin::Manual {
            request_id: request.request_id
        }
    );
    let status = left
        .manual_capture_status(request.request_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.state, ManualCaptureState::Claimed);
    assert_eq!(status.claim_id, Some(manual_id));
    assert!(status.claimed_epoch.is_some());
    assert_eq!(left.pending_manual_capture().await.unwrap(), None);
    assert!(matches!(
        left.cancel_manual_capture(request.request_id, actor).await,
        Err(LedgerError::Conflict)
    ));
    assert_eq!(
        right
            .claim_manual_capture(manual_id, manual_worker, request.request_id, vault_id)
            .await
            .unwrap(),
        ClaimOutcome::Existing {
            claim: manual.clone()
        }
    );
    assert!(matches!(
        right
            .claim_manual_capture(manual_id, Uuid::new_v4(), request.request_id, vault_id)
            .await,
        Err(LedgerError::Conflict)
    ));
    assert!(matches!(
        right
            .claim_manual_capture(Uuid::new_v4(), manual_worker, request.request_id, vault_id)
            .await,
        Err(LedgerError::Conflict)
    ));
    assert_eq!(
        left.claim_due(Uuid::new_v4(), scheduled_worker, schedule.revision)
            .await
            .unwrap(),
        ClaimOutcome::Blocked {
            claim: manual.clone()
        }
    );
    left.abandon_claim(manual_id, actor).await.unwrap();
    assert_eq!(
        left.manual_capture_status(request.request_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        ManualCaptureState::Abandoned
    );
    assert!(matches!(
        right
            .claim_manual_capture(Uuid::new_v4(), manual_worker, request.request_id, vault_id)
            .await,
        Err(LedgerError::Conflict)
    ));
    assert!(left.schedule_status().await.unwrap().outstanding.is_none());
    // A manual attempt cannot consume an unclaimed schedule slot.
    if left.schedule_status().await.unwrap().due_epoch.is_some() {
        let ClaimOutcome::Acquired { claim } = left
            .claim_due(Uuid::new_v4(), scheduled_worker, schedule.revision)
            .await
            .unwrap()
        else {
            panic!("manual claim consumed the scheduled slot")
        };
        assert_eq!(
            claim.origin,
            CaptureOrigin::Scheduled {
                revision: schedule.revision,
                due_epoch: change.first_due_epoch
            }
        );
        left.abandon_claim(claim.claim_id, actor).await.unwrap();
    }
    let disabled = ScheduleChange {
        request_id: Uuid::new_v4(),
        expected_revision: schedule.revision,
        enabled: false,
        ..change
    };
    left.change_schedule(&disabled).await.unwrap();
    assert!(left.schedule_status().await.unwrap().outstanding.is_none());
    left.close().await.unwrap();
    right.close().await.unwrap();
}
