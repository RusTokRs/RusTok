use chrono::{Duration, Utc};
use rustok_core::{MigrationSource, events::TransactionalEventWriter};
use rustok_events::EventEnvelope;
use rustok_events_embedded::DatabaseEventWriter;
use rustok_modules::{
    ConflictFenceSet, ControlPlaneInfrastructure, MODULE_TRANSITION_WATCHDOG_PAGE_SIZE,
    ModuleControlPlane, ModuleTransitionCheckpoint, ModuleTransitionServiceError,
    ModuleTransitionState, RetentionHoldKind, RetentionHoldRecord, RetentionHoldStore,
    RetentionTarget, SeaOrmSecurityEpochStore, TransitionCheckpointStore,
    evaluate_transition_watchdog, reap_expired_retention_holds,
};
use sea_orm::{
    ConnectOptions, ConnectionTrait, Database, DatabaseConnection, DatabaseTransaction, DbBackend,
    Statement,
};
use sea_orm_migration::SchemaManager;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use uuid::Uuid;

async fn setup_test_db() -> DatabaseConnection {
    let url = format!(
        "sqlite:file:watchdog_test_{}?mode=memory&cache=shared",
        Uuid::new_v4()
    );
    let mut options = ConnectOptions::new(url);
    options
        .max_connections(1)
        .min_connections(1)
        .sqlx_logging(false);
    let db = Database::connect(options)
        .await
        .expect("sqlite in-memory connection");

    let manager = SchemaManager::new(&db);
    for migration in rustok_outbox::OutboxModule.migrations() {
        migration
            .up(&manager)
            .await
            .expect("outbox migration should apply");
    }
    rustok_modules::migrations::install_sqlite_platform_state_fixture(&db)
        .await
        .expect("platform composition fixture");
    for migration in rustok_modules::migrations::migrations() {
        migration
            .up(&manager)
            .await
            .expect("migration should apply");
    }

    db
}

#[tokio::test]
async fn test_watchdog_expired_window_requires_intervention_and_expires_rollout_hold() {
    let db = setup_test_db().await;
    let current_epoch = SeaOrmSecurityEpochStore::current(&db)
        .await
        .expect("durable epoch seeded by migration");
    let operation_id = Uuid::new_v4();

    // 1. Seed expired observation window (10 seconds in the past)
    let expired_timeout = Utc::now() - Duration::seconds(10);
    let checkpoint = ModuleTransitionCheckpoint {
        operation_id,
        revision: 1,
        module_slug: "checkout".to_string(),
        tenant_id: None,
        predecessor_digest: Some("sha256:v1".to_string()),
        candidate_digest: "sha256:v2".to_string(),
        state: ModuleTransitionState::Observing {
            timeout_at: expired_timeout,
        },
        security_epoch: current_epoch,
        fences: ConflictFenceSet::new(vec![]),
        recovery_attempt_count: 0,
        created_at: Utc::now() - Duration::minutes(10),
        updated_at: Utc::now() - Duration::minutes(5),
    };
    TransitionCheckpointStore::save_checkpoint_for_test(&db, &checkpoint)
        .await
        .expect("save checkpoint");

    // 2. Seed a rollout retention hold tied to this operation whose window
    // has elapsed. It must stop counting as active and be deleted by the
    // bounded reaper; otherwise every unattended transition would pin the
    // predecessor bytes forever.
    let rollout_hold_id = Uuid::new_v4();
    let rollout_hold = RetentionHoldRecord {
        hold_id: rollout_hold_id,
        target: RetentionTarget::SourceCasBlob {
            digest: "sha256:v1_source".to_string(),
        },
        kind: RetentionHoldKind::ActiveRolloutWindow {
            operation_id,
            expires_at: expired_timeout,
        },
        created_at: Utc::now() - Duration::minutes(10),
    };
    RetentionHoldStore::insert_hold(&db, &rollout_hold)
        .await
        .expect("insert rollout hold");

    // 3. Seed an unrelated audit hold that must also remain untouched.
    let audit_hold_id = Uuid::new_v4();
    let audit_hold = RetentionHoldRecord {
        hold_id: audit_hold_id,
        target: RetentionTarget::DiagnosticLog { operation_id },
        kind: RetentionHoldKind::AuditTrail {
            compliance_id: "COMPLIANCE-2026-A".to_string(),
        },
        created_at: Utc::now() - Duration::minutes(10),
    };
    RetentionHoldStore::insert_hold(&db, &audit_hold)
        .await
        .expect("insert audit hold");

    // 4. Run transition watchdog evaluator. An elapsed window is not health
    // evidence, so automatic action must stop for operator intervention
    // instead of converging.
    let page = evaluate_transition_watchdog(&db, None, || true)
        .await
        .expect("load watchdog page");
    assert!(page.first_failure.is_none());
    let updated = page.updated;

    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].operation_id, operation_id);
    match &updated[0].state {
        ModuleTransitionState::InterventionRequired { failure_reason } => {
            assert!(
                failure_reason.contains("explicit finalize attestation"),
                "unexpected failure reason: {failure_reason}"
            );
            assert!(
                failure_reason.contains("serving selection was not changed"),
                "unexpected failure reason: {failure_reason}"
            );
        }
        other => panic!("expected InterventionRequired, got {other:?}"),
    }

    // 5. Verify the intervention-required state is persisted.
    let reloaded = TransitionCheckpointStore::load_checkpoint(&db, operation_id)
        .await
        .expect("load checkpoint")
        .expect("checkpoint exists");
    assert!(matches!(
        reloaded.state,
        ModuleTransitionState::InterventionRequired { .. }
    ));

    // 6. The elapsed rollout hold is no longer active, while the indefinite
    // audit hold remains active. The reaper then deletes only the elapsed
    // rollout row.
    let active_holds = RetentionHoldStore::list_active_holds(&db)
        .await
        .expect("list holds");
    assert_eq!(active_holds.len(), 1);
    assert_eq!(active_holds[0].hold_id, audit_hold_id);
    assert!(
        !active_holds
            .iter()
            .any(|hold| hold.hold_id == rollout_hold_id)
    );

    let (report, next) = reap_expired_retention_holds(&db, None)
        .await
        .expect("reap expired retention holds");
    assert!(next.is_none());
    assert_eq!(report.scanned, 2);
    assert_eq!(report.expired, 1);
    assert_eq!(report.deleted, 1);
    assert!(report.has_changes());
    let active_holds = RetentionHoldStore::list_active_holds(&db)
        .await
        .expect("list holds after reap");
    assert_eq!(active_holds.len(), 1);
    assert_eq!(active_holds[0].hold_id, audit_hold_id);
}

#[tokio::test]
async fn test_watchdog_active_window_not_prematurely_converged() {
    let db = setup_test_db().await;
    let current_epoch = SeaOrmSecurityEpochStore::current(&db)
        .await
        .expect("durable epoch seeded by migration");
    let operation_id = Uuid::new_v4();

    // Observation window still active (10 minutes in the future)
    let active_timeout = Utc::now() + Duration::minutes(10);
    let checkpoint = ModuleTransitionCheckpoint {
        operation_id,
        revision: 1,
        module_slug: "payments".to_string(),
        tenant_id: None,
        predecessor_digest: Some("sha256:p1".to_string()),
        candidate_digest: "sha256:p2".to_string(),
        state: ModuleTransitionState::Observing {
            timeout_at: active_timeout,
        },
        security_epoch: current_epoch,
        fences: ConflictFenceSet::new(vec![]),
        recovery_attempt_count: 0,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    TransitionCheckpointStore::save_checkpoint_for_test(&db, &checkpoint)
        .await
        .expect("save checkpoint");

    let page = evaluate_transition_watchdog(&db, None, || true)
        .await
        .expect("load watchdog page");
    assert!(page.first_failure.is_none());
    let updated = page.updated;

    // Nothing should have changed
    assert!(updated.is_empty());

    let reloaded = TransitionCheckpointStore::load_checkpoint(&db, operation_id)
        .await
        .expect("load checkpoint")
        .expect("checkpoint exists");
    assert!(matches!(
        reloaded.state,
        ModuleTransitionState::Observing { .. }
    ));
}

#[tokio::test]
async fn test_watchdog_epoch_preemption_requires_intervention_without_claiming_recovery() {
    let db = setup_test_db().await;
    // The checkpoint starts under the epoch durable at activation time...
    let stale_epoch = SeaOrmSecurityEpochStore::current(&db)
        .await
        .expect("durable epoch seeded by migration");

    // ...then a quarantine anywhere in the platform advances the durable
    // epoch, invalidating every in-flight transition from the old epoch.
    let advanced = SeaOrmSecurityEpochStore::advance(
        &db,
        "Global security quarantine: supply-chain threat detected",
        Utc::now(),
    )
    .await
    .expect("advance durable epoch");
    assert!(advanced > stale_epoch);

    let operation_id = Uuid::new_v4();
    let checkpoint = ModuleTransitionCheckpoint {
        operation_id,
        revision: 1,
        module_slug: "auth".to_string(),
        tenant_id: None,
        predecessor_digest: Some("sha256:safe_predecessor".to_string()),
        candidate_digest: "sha256:compromised_candidate".to_string(),
        state: ModuleTransitionState::Observing {
            timeout_at: Utc::now() + Duration::minutes(5),
        },
        security_epoch: stale_epoch, // Stale!
        fences: ConflictFenceSet::new(vec![]),
        recovery_attempt_count: 0,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };
    TransitionCheckpointStore::save_checkpoint_for_test(&db, &checkpoint)
        .await
        .expect("save checkpoint");

    let irreversible = ModuleTransitionCheckpoint {
        operation_id: Uuid::new_v4(),
        module_slug: "checkout".to_string(),
        state: ModuleTransitionState::PointOfNoReturn {
            reason: "irreversible migration was admitted".to_string(),
            committed_at: Utc::now(),
        },
        fences: ConflictFenceSet::derive_point_of_no_return_fences(
            "checkout",
            None,
            &["node-a".to_string()],
        ),
        ..checkpoint
    };
    TransitionCheckpointStore::save_checkpoint_for_test(&db, &irreversible)
        .await
        .expect("save irreversible checkpoint");
    let committed = TransitionCheckpointStore::load_checkpoint(&db, irreversible.operation_id)
        .await
        .expect("read irreversible checkpoint before sweep")
        .expect("irreversible checkpoint exists");

    let page = evaluate_transition_watchdog(&db, None, || true)
        .await
        .expect("load watchdog page");
    assert!(page.first_failure.is_none());
    let updated = page.updated;

    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].operation_id, operation_id);
    match &updated[0].state {
        ModuleTransitionState::InterventionRequired { failure_reason } => {
            assert!(
                failure_reason.contains("Security epoch preemption"),
                "unexpected failure reason: {failure_reason}"
            );
            assert!(
                failure_reason.contains("serving selection was not changed"),
                "unexpected failure reason: {failure_reason}"
            );
        }
        other => panic!("expected InterventionRequired, got {other:?}"),
    }
    assert_eq!(updated[0].recovery_attempt_count, 0);
    assert_eq!(
        TransitionCheckpointStore::load_checkpoint(&db, irreversible.operation_id)
            .await
            .expect("read irreversible checkpoint after sweep"),
        Some(committed)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn watchdog_does_not_preempt_checkpoint_committed_after_epoch_advance() {
    let db = setup_test_db().await;
    let now = Utc::now();
    let older = ModuleTransitionCheckpoint {
        operation_id: Uuid::new_v4(),
        revision: 1,
        module_slug: "payments".to_string(),
        tenant_id: None,
        predecessor_digest: None,
        candidate_digest: "sha256:candidate".to_string(),
        state: ModuleTransitionState::Observing {
            timeout_at: now + Duration::minutes(10),
        },
        security_epoch: SeaOrmSecurityEpochStore::current(&db).await.unwrap(),
        fences: ConflictFenceSet::new(vec![]),
        recovery_attempt_count: 0,
        created_at: now,
        updated_at: now,
    };
    TransitionCheckpointStore::save_checkpoint_for_test(&db, &older)
        .await
        .unwrap();
    let fresh_id = Uuid::new_v4();
    let mut admission_checks = 0;
    let first = evaluate_transition_watchdog(&db, None, || {
        admission_checks += 1;
        if admission_checks == 2 {
            // Commit a valid fresh checkpoint between the watchdog reads.
            // Use the existing admission hook to force this interleaving
            // without timers or concurrent writes to the same checkpoint.
            tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current().block_on(async {
                    let security_epoch =
                        SeaOrmSecurityEpochStore::advance(&db, "quarantine fixture", now)
                            .await
                            .unwrap();
                    TransitionCheckpointStore::save_checkpoint_for_test(
                        &db,
                        &ModuleTransitionCheckpoint {
                            operation_id: fresh_id,
                            module_slug: "media".to_string(),
                            security_epoch,
                            ..older.clone()
                        },
                    )
                    .await
                    .unwrap();
                });
            });
        }
        true
    })
    .await
    .unwrap();
    assert!(first.first_failure.is_none());
    let fresh = TransitionCheckpointStore::load_checkpoint(&db, fresh_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        fresh.revision, 1,
        "an older observation must not preempt a checkpoint at the current epoch"
    );
    assert!(matches!(
        fresh.state,
        ModuleTransitionState::Observing { .. }
    ));
    assert_eq!(
        first.scanned, 1,
        "the fresh checkpoint arrived after this page"
    );
    assert_eq!(first.updated.len(), 1);
    assert_eq!(first.updated[0].operation_id, older.operation_id);
    assert!(matches!(
        first.updated[0].state,
        ModuleTransitionState::InterventionRequired { .. }
    ));

    let next = evaluate_transition_watchdog(&db, first.next_cursor, || true)
        .await
        .unwrap();
    assert!(next.first_failure.is_none());
    assert_eq!(next.scanned, 1);
    assert!(next.updated.is_empty());
}

#[tokio::test]
async fn watchdog_reports_one_failed_append_and_still_commits_the_other_checkpoint() {
    struct FailFirstAppend {
        attempts: AtomicUsize,
        writer: DatabaseEventWriter,
    }

    #[async_trait::async_trait]
    impl TransactionalEventWriter for FailFirstAppend {
        async fn write_event(
            &self,
            transaction: &DatabaseTransaction,
            envelope: EventEnvelope,
        ) -> rustok_core::Result<()> {
            if self.attempts.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(rustok_core::Error::External(
                    "injected outbox failure".into(),
                ));
            }
            self.writer.write_event(transaction, envelope).await
        }
    }

    let db = setup_test_db().await;
    let epoch = SeaOrmSecurityEpochStore::current(&db).await.unwrap();
    let now = Utc::now();
    let mut ids = Vec::new();
    for slug in ["checkout", "catalog"] {
        let operation_id = Uuid::new_v4();
        TransitionCheckpointStore::save_checkpoint_for_test(
            &db,
            &ModuleTransitionCheckpoint {
                operation_id,
                revision: 1,
                module_slug: slug.to_string(),
                tenant_id: None,
                predecessor_digest: Some("sha256:predecessor".to_string()),
                candidate_digest: "sha256:candidate".to_string(),
                state: ModuleTransitionState::Observing {
                    timeout_at: now - Duration::minutes(1),
                },
                security_epoch: epoch,
                fences: ConflictFenceSet::new(vec![]),
                recovery_attempt_count: 0,
                created_at: now - Duration::minutes(2),
                updated_at: now - Duration::minutes(2),
            },
        )
        .await
        .unwrap();
        ids.push(operation_id);
    }

    let writer = Arc::new(FailFirstAppend {
        attempts: AtomicUsize::new(0),
        writer: DatabaseEventWriter::new(db.clone()),
    });
    let service = ModuleControlPlane::with_infrastructure(
        db.clone(),
        ControlPlaneInfrastructure::default().with_transactional_event_writer(writer.clone()),
    )
    .transitions();
    let page = service.evaluate_watchdog(None, || true).await.unwrap();
    assert!(matches!(
        page.first_failure,
        Some(ModuleTransitionServiceError::Outbox(error)) if error.contains("injected outbox failure")
    ));
    assert_eq!(page.updated.len(), 1);
    assert!(page.next_cursor.is_none());
    assert_eq!(writer.attempts.load(Ordering::SeqCst), 2);

    let mut retained = 0;
    let mut advanced = 0;
    for operation_id in ids {
        let checkpoint = TransitionCheckpointStore::load_checkpoint(&db, operation_id)
            .await
            .unwrap()
            .unwrap();
        match (checkpoint.revision, checkpoint.state) {
            (1, ModuleTransitionState::Observing { .. }) => retained += 1,
            (2, ModuleTransitionState::InterventionRequired { .. }) => advanced += 1,
            unexpected => panic!("unexpected watchdog outcome: {unexpected:?}"),
        }
    }
    assert_eq!((retained, advanced), (1, 1));
    let events = db
        .query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT COUNT(*) AS count FROM sys_events",
        ))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(events.try_get::<i64>("", "count").unwrap(), 1);

    // The failed checkpoint is still eligible on the next sweep.
    let page = service.evaluate_watchdog(None, || true).await.unwrap();
    assert!(page.first_failure.is_none());
    assert_eq!(page.updated.len(), 1);
}

#[tokio::test]
async fn watchdog_skips_history_and_isolates_invalid_live_checkpoint_data() {
    let db = setup_test_db().await;
    let epoch = SeaOrmSecurityEpochStore::current(&db).await.unwrap();
    let now = Utc::now();
    let mut ids = Vec::new();
    for (slug, state) in [
        (
            "catalog",
            ModuleTransitionState::Converged { finalized_at: now },
        ),
        (
            "checkout",
            ModuleTransitionState::Observing {
                timeout_at: now - Duration::minutes(1),
            },
        ),
        (
            "orders",
            ModuleTransitionState::Observing {
                timeout_at: now - Duration::minutes(1),
            },
        ),
    ] {
        let operation_id = Uuid::new_v4();
        let checkpoint = ModuleTransitionCheckpoint {
            operation_id,
            revision: 1,
            module_slug: slug.to_string(),
            tenant_id: None,
            predecessor_digest: None,
            candidate_digest: "sha256:candidate".to_string(),
            state,
            security_epoch: epoch,
            fences: ConflictFenceSet::new(vec![]),
            recovery_attempt_count: 0,
            created_at: now - Duration::minutes(2),
            updated_at: now,
        };
        TransitionCheckpointStore::save_checkpoint_for_test(&db, &checkpoint)
            .await
            .unwrap();
        ids.push(operation_id);
    }

    // SQLite fixtures intentionally contain invalid JSON. A terminal row is
    // not automatic work, even if its other fields are no longer readable.
    for (sql, operation_id) in [
        (
            "UPDATE module_transition_checkpoints SET fences = '{' WHERE operation_id = ?1",
            ids[0],
        ),
        (
            "UPDATE module_transition_checkpoints SET state = '{' WHERE operation_id = ?1",
            ids[1],
        ),
    ] {
        let changed = db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                sql,
                [operation_id.into()],
            ))
            .await
            .unwrap();
        assert_eq!(changed.rows_affected(), 1);
    }

    let page = evaluate_transition_watchdog(&db, None, || true)
        .await
        .unwrap();
    assert!(page.first_failure.is_some());
    assert_eq!(page.updated.len(), 1);
    let healthy = TransitionCheckpointStore::load_checkpoint(&db, ids[2])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(healthy.revision, 2);
    assert!(matches!(
        healthy.state,
        ModuleTransitionState::InterventionRequired { .. }
    ));
    assert!(
        TransitionCheckpointStore::load_checkpoint(&db, ids[1])
            .await
            .is_err()
    );

    // Removing the bad live fixture leaves only records that the watchdog
    // must ignore. The operator/store reader has not hidden malformed history.
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Sqlite,
        "DELETE FROM module_transition_checkpoints WHERE operation_id = ?1",
        [ids[1].into()],
    ))
    .await
    .unwrap();
    let page = evaluate_transition_watchdog(&db, None, || true)
        .await
        .unwrap();
    assert!(page.first_failure.is_none());
    assert_eq!(page.scanned, 0);
    assert!(
        TransitionCheckpointStore::load_checkpoint(&db, ids[0])
            .await
            .is_err()
    );
}

#[tokio::test]
async fn watchdog_pages_past_unchanged_and_invalid_checkpoints() {
    let db = setup_test_db().await;
    let epoch = SeaOrmSecurityEpochStore::current(&db).await.unwrap();
    let now = Utc::now();
    let expired = Uuid::new_v4();
    let malformed = Uuid::new_v4();
    for index in 0..=MODULE_TRANSITION_WATCHDOG_PAGE_SIZE {
        let is_last = index == MODULE_TRANSITION_WATCHDOG_PAGE_SIZE;
        let checkpoint = ModuleTransitionCheckpoint {
            operation_id: if is_last {
                expired
            } else if index + 1 == MODULE_TRANSITION_WATCHDOG_PAGE_SIZE {
                malformed
            } else {
                Uuid::new_v4()
            },
            revision: 1,
            module_slug: "checkout".to_string(),
            tenant_id: None,
            predecessor_digest: None,
            candidate_digest: "sha256:candidate".to_string(),
            state: ModuleTransitionState::Observing {
                timeout_at: if is_last {
                    now - Duration::minutes(1)
                } else {
                    now + Duration::minutes(30)
                },
            },
            security_epoch: epoch,
            fences: ConflictFenceSet::new(vec![]),
            recovery_attempt_count: 0,
            created_at: now - Duration::minutes(2),
            updated_at: now,
        };
        TransitionCheckpointStore::save_checkpoint_for_test(&db, &checkpoint)
            .await
            .unwrap();
    }
    // The last row on page one is readable as a rowid, but not as a UUID.
    let changed = db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "UPDATE module_transition_checkpoints SET operation_id = X'00' WHERE operation_id = ?1",
            [malformed.into()],
        ))
        .await
        .unwrap();
    assert_eq!(changed.rows_affected(), 1);

    let first = evaluate_transition_watchdog(&db, None, || true)
        .await
        .unwrap();
    assert_eq!(first.scanned, MODULE_TRANSITION_WATCHDOG_PAGE_SIZE);
    assert!(first.first_failure.is_some());
    assert!(first.updated.is_empty());
    assert!(first.next_cursor.is_some());

    let second = evaluate_transition_watchdog(&db, first.next_cursor, || true)
        .await
        .unwrap();
    assert_eq!(second.scanned, 1);
    assert!(second.first_failure.is_none());
    assert!(second.next_cursor.is_none());
    assert_eq!(second.updated.len(), 1);
    assert_eq!(second.updated[0].operation_id, expired);
    assert_eq!(second.updated[0].revision, 2);
}

#[tokio::test]
async fn stopped_watchdog_does_not_load_a_page() {
    // No module tables: loading the epoch or candidates would fail.
    let db = Database::connect("sqlite::memory:").await.unwrap();
    let page = evaluate_transition_watchdog(&db, None, || false)
        .await
        .unwrap();
    assert_eq!(page.scanned, 0);
    assert!(page.updated.is_empty());
    assert!(page.first_failure.is_none());
}

#[tokio::test]
async fn watchdog_stops_admission_after_the_in_flight_checkpoint_commits() {
    struct StopOnAppend {
        stopping: Arc<AtomicBool>,
        writer: DatabaseEventWriter,
    }

    #[async_trait::async_trait]
    impl TransactionalEventWriter for StopOnAppend {
        async fn write_event(
            &self,
            transaction: &DatabaseTransaction,
            envelope: EventEnvelope,
        ) -> rustok_core::Result<()> {
            self.writer.write_event(transaction, envelope).await?;
            self.stopping.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    let db = setup_test_db().await;
    let now = Utc::now();
    let epoch = SeaOrmSecurityEpochStore::current(&db).await.unwrap();
    let operation_ids = [Uuid::new_v4(), Uuid::new_v4()];
    for operation_id in operation_ids {
        TransitionCheckpointStore::save_checkpoint_for_test(
            &db,
            &ModuleTransitionCheckpoint {
                operation_id,
                revision: 1,
                module_slug: "checkout".to_string(),
                tenant_id: None,
                predecessor_digest: None,
                candidate_digest: "sha256:candidate".to_string(),
                state: ModuleTransitionState::Observing {
                    timeout_at: now - Duration::minutes(1),
                },
                security_epoch: epoch,
                fences: ConflictFenceSet::new(vec![]),
                recovery_attempt_count: 0,
                created_at: now - Duration::minutes(2),
                updated_at: now - Duration::minutes(2),
            },
        )
        .await
        .unwrap();
    }

    let stopping = Arc::new(AtomicBool::new(false));
    let infrastructure = ControlPlaneInfrastructure::default().with_transactional_event_writer(
        Arc::new(StopOnAppend {
            stopping: stopping.clone(),
            writer: DatabaseEventWriter::new(db.clone()),
        }),
    );
    let page = ModuleControlPlane::with_infrastructure(db.clone(), infrastructure)
        .transitions()
        .evaluate_watchdog(None, || !stopping.load(Ordering::SeqCst))
        .await
        .unwrap();
    assert!(stopping.load(Ordering::SeqCst));
    assert!(page.first_failure.is_none());
    assert_eq!(page.scanned, 1);
    assert_eq!(page.updated.len(), 1);

    for operation_id in operation_ids {
        let checkpoint = TransitionCheckpointStore::load_checkpoint(&db, operation_id)
            .await
            .unwrap()
            .unwrap();
        let expected_revision = if operation_id == page.updated[0].operation_id {
            2
        } else {
            1
        };
        assert_eq!(checkpoint.revision, expected_revision);
    }

    let resumed = evaluate_transition_watchdog(&db, page.next_cursor, || true)
        .await
        .unwrap();
    assert!(resumed.first_failure.is_none());
    assert_eq!(resumed.updated.len(), 1);
    assert_ne!(
        resumed.updated[0].operation_id,
        page.updated[0].operation_id
    );
}
