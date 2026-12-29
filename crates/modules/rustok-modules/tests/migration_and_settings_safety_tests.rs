use rustok_modules::{
    MigrationPreflightInput, SettingsCompatibilityGuard, UpdateMode, evaluate_migration_preflight,
};
use rustok_settings::ModuleSettingSpec;
use std::collections::HashMap;
use uuid::Uuid;

#[test]
fn test_end_to_end_additive_migration_preflight_and_settings_guard() {
    let operation_id = Uuid::new_v4();

    // 1. Evaluate preflight for an additive change
    let preflight_input = MigrationPreflightInput {
        operation_id,
        module_slug: "customer".to_string(),
        source_schema_digest:
            "sha256:0000000000000000000000000000000000000000000000000000000000000000".to_string(),
        target_schema_digest:
            "sha256:1111111111111111111111111111111111111111111111111111111111111111".to_string(),
        migration_plan_digest: "sha256:plan_additive".to_string(),
        migration_safety: rustok_core::MigrationSafetyAssessment::AdditiveSafe,
        settings_guard_installed: true,
        has_irreversible_external_effects: false,
        requires_cross_revision_data_copy: false,
    };

    let receipt = evaluate_migration_preflight(preflight_input);
    assert_eq!(receipt.mode, UpdateMode::Automatic);
    assert!(receipt.denial_reasons.is_empty());

    // 2. Install Settings Guard during active rollout window
    let mut schema_n = HashMap::new();
    schema_n.insert(
        "max_sessions".to_string(),
        ModuleSettingSpec {
            value_type: "number".to_string(),
            required: true,
            default: Some(serde_json::json!(5)),
            min: Some(1.0),
            max: Some(50.0),
            ..Default::default()
        },
    );

    let mut schema_n1 = schema_n.clone();
    schema_n1.insert(
        "enable_2fa".to_string(),
        ModuleSettingSpec {
            value_type: "boolean".to_string(),
            required: false,
            default: None,
            ..Default::default()
        },
    );

    let mut guard = SettingsCompatibilityGuard::new(
        Some(Uuid::new_v4()),
        "customer".to_string(),
        "sha256:schema_n".to_string(),
        "sha256:schema_n1".to_string(),
        Uuid::new_v4(),
    );

    // Value accepted by N and N+1
    let safe_write = serde_json::json!({ "max_sessions": 10 });
    let mut candidate_default = schema_n1.clone();
    candidate_default.get_mut("enable_2fa").unwrap().default = Some(serde_json::json!(false));
    assert!(
        guard
            .validate_and_normalize_write(&schema_n, &candidate_default, safe_write.clone())
            .is_err(),
        "a candidate-only default must not introduce a value the predecessor rejects"
    );
    let value = guard
        .validate_and_normalize_write(&schema_n, &schema_n1, safe_write)
        .expect("a value accepted by both schemas remains valid during rollout");
    assert_eq!(value["max_sessions"], 10);
    assert!(value.get("enable_2fa").is_none());

    // Value with unknown key to N (breaking backward-compatibility if reverted)
    let breaking_write = serde_json::json!({
        "max_sessions": 10,
        "enable_2fa": true
    });
    let rejected = guard.validate_and_normalize_write(&schema_n, &schema_n1, breaking_write);
    assert!(rejected.is_err());

    // 3. Close the guard upon rollback window expiration
    guard.close();
    // After closing, candidate is sole authority
    let candidate_write = serde_json::json!({
        "max_sessions": 10,
        "enable_2fa": true
    });
    let after_close = guard.validate_and_normalize_write(&schema_n, &schema_n1, candidate_write);
    assert!(after_close.is_ok());
    assert_eq!(after_close.unwrap()["enable_2fa"], true);
}

#[test]
fn test_destructive_migration_strictly_denies_automatic_mode() {
    let operation_id = Uuid::new_v4();

    let preflight_input = MigrationPreflightInput {
        operation_id,
        module_slug: "billing".to_string(),
        source_schema_digest: "sha256:source".to_string(),
        target_schema_digest: "sha256:target".to_string(),
        migration_plan_digest: "sha256:plan_destructive".to_string(),
        migration_safety: rustok_core::MigrationSafetyAssessment::MaintenanceRequired {
            reasons: vec![
                "Destructive operation: Drop table 'legacy_invoices'".to_string(),
                "Non-concurrent index creation on 'accounts'".to_string(),
            ],
            locks_table: true,
            is_destructive: true,
        },
        settings_guard_installed: false,
        has_irreversible_external_effects: false,
        requires_cross_revision_data_copy: false,
    };

    let receipt = evaluate_migration_preflight(preflight_input);
    assert_eq!(receipt.mode, UpdateMode::Maintenance);
    assert_eq!(receipt.denial_reasons.len(), 3);
    assert!(receipt.denial_reasons[0].contains("Drop table"));
}

#[test]
fn test_settings_guard_from_observing_checkpoint() {
    use chrono::{Duration, Utc};
    use rustok_modules::{
        ConflictFenceSet, GlobalSecurityEpoch, ModuleTransitionCheckpoint, ModuleTransitionState,
    };

    let operation_id = Uuid::new_v4();
    let tenant_id = Some(Uuid::new_v4());

    let observing_checkpoint = ModuleTransitionCheckpoint {
        operation_id,
        revision: 1,
        module_slug: "customer".to_string(),
        tenant_id,
        predecessor_digest: Some("sha256:source_pred".to_string()),
        candidate_digest: "sha256:cand_001".to_string(),
        state: ModuleTransitionState::Observing {
            timeout_at: Utc::now() + Duration::seconds(300),
        },
        security_epoch: GlobalSecurityEpoch::INITIAL,
        fences: ConflictFenceSet::new(Vec::new()),
        recovery_attempt_count: 0,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };

    let guard = SettingsCompatibilityGuard::from_observing_checkpoint(
        &observing_checkpoint,
        "sha256:schema_pred".to_string(),
        "sha256:schema_cand".to_string(),
    );
    assert!(guard.is_some());
    let guard = guard.unwrap();
    assert_eq!(guard.rollback_window_id, operation_id);
    assert_eq!(guard.module_slug, "customer");
    assert_eq!(guard.state, rustok_modules::SettingsGuardState::Active);

    // Converged checkpoint does not generate an active observing guard
    let converged_checkpoint = ModuleTransitionCheckpoint {
        state: ModuleTransitionState::Converged {
            finalized_at: Utc::now(),
        },
        ..observing_checkpoint
    };
    let no_guard = SettingsCompatibilityGuard::from_observing_checkpoint(
        &converged_checkpoint,
        "sha256:schema_pred".to_string(),
        "sha256:schema_cand".to_string(),
    );
    assert!(no_guard.is_none());
}

#[tokio::test]
async fn sqlite_direct_write_rollback_preserves_permanent_allocations_and_evidence() {
    let db = sea_orm::Database::connect("sqlite::memory:").await.unwrap();
    exercise_direct_write_rollback(db).await.unwrap();
}

#[tokio::test]
#[ignore = "requires disposable RUSTOK_MODULES_TEST_DATABASE_URL with CREATE DATABASE privileges"]
async fn postgres_direct_write_rollback_preserves_permanent_allocations_and_evidence() {
    use rustok_test_utils::{
        postgres_fixture::with_postgres_database, unique_postgres_database_name,
    };
    let url = std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap();
    let name = unique_postgres_database_name("direct_write_rollback");
    with_postgres_database(&url, &name, |fixture| async move {
        exercise_direct_write_rollback(fixture.connection()).await
    })
    .await
    .unwrap();
}

async fn exercise_direct_write_rollback(
    db: sea_orm::DatabaseConnection,
) -> Result<(), sea_orm::DbErr> {
    use sea_orm::{ConnectionTrait, DbBackend, IsolationLevel, Statement, TransactionTrait};
    use sea_orm_migration::SchemaManager;

    let backend = db.get_database_backend();
    let postgres = backend == DbBackend::Postgres;
    let (id, time) = if postgres {
        ("UUID", "TIMESTAMPTZ")
    } else {
        ("TEXT", "TEXT")
    };
    let migration = |suffix: &str| {
        rustok_modules::migrations::migrations()
            .into_iter()
            .find(|m| m.name().ends_with(suffix))
            .expect("actual migration in owner inventory")
    };
    // Use the actual permanent allocation ledger and preceding restore-only
    // guard. Fixture only the referenced projection columns, as in the
    // direct reconciliation migration's focused owner tests.
    let tx = db.begin().await?;
    migration("000229_reserve_private_object_keys")
        .up(&SchemaManager::new(&tx))
        .await?;
    tx.commit().await?;
    db.execute_unprepared(&format!(
        "ALTER TABLE module_artifact_data_physical_keys ADD COLUMN retired_at {time};
         CREATE TABLE module_artifact_data_namespaces (tenant_id {id},data_owner_id {id},namespace_instance_id {id});
         CREATE TABLE module_artifact_data_objects (tenant_id {id},storage_key TEXT);
         CREATE TABLE module_artifact_data_object_operations (tenant_id {id},storage_key TEXT);
         CREATE TABLE module_artifact_data_object_upload_chunks (tenant_id {id},storage_key TEXT);
         CREATE TABLE module_artifact_data_object_gc_candidates (tenant_id {id},storage_key TEXT);
         CREATE TABLE module_artifact_data_snapshot_objects (tenant_id {id},source_storage_key TEXT,snapshot_storage_key TEXT);
         CREATE TABLE module_artifact_data_snapshot_copy_intents (tenant_id {id},data_owner_id {id},namespace_instance_id {id},intent_id {id},snapshot_id {id},operation_id {id},operation_kind TEXT,operation_request_digest TEXT,status TEXT,source_storage_key TEXT,target_storage_key TEXT);
         CREATE TABLE module_artifact_data_snapshot_holds (tenant_id {id},snapshot_id {id},holder_kind TEXT,holder_id {id},data_owner_id {id},namespace_instance_id {id},request_digest TEXT,drain_cancel_id {id},released_at {time});
         CREATE TABLE module_artifact_data_snapshot_put_effects (tenant_id {id},intent_id {id},returned_at {time},reconciled_at {time});
         CREATE TABLE module_artifact_data_object_copy_operations (tenant_id {id},source_storage_key TEXT,target_storage_key TEXT);
         CREATE TABLE module_artifact_data_restore_delete_effects (storage_key TEXT);
         CREATE TABLE module_artifact_data_restore_version_attempts (storage_key TEXT)"
    )).await?;
    let tx = db.begin().await?;
    migration("000310_abandoned_restore_keys")
        .up(&SchemaManager::new(&tx))
        .await?;
    tx.commit().await?;

    let tenant = Uuid::new_v4();
    let owner = Uuid::new_v4();
    let instance = Uuid::new_v4();
    let direct = format!(
        "module-artifact-data/objects/tenants/{tenant}/owners/{owner}/instances/{instance}/fixture.object"
    );
    let restore_a = "restore-before-rollback";
    let restore_b = "restore-after-rollback";
    db.execute_unprepared(&format!(
        "INSERT INTO module_artifact_data_namespaces VALUES('{tenant}','{owner}','{instance}');
         INSERT INTO module_artifact_data_physical_keys (storage_key,tenant_id,data_owner_id,namespace_instance_id,state)
         VALUES ('{direct}','{tenant}','{owner}','{instance}','reserved'),
                ('{restore_a}','{tenant}','{owner}','{instance}','reserved'),
                ('{restore_b}','{tenant}','{owner}','{instance}','reserved')"
    )).await?;
    // The existing restore-only guard must still allow a valid drained restore
    // reservation and must never allow that abandoned identity to publish.
    for key in [restore_a, restore_b] {
        let snapshot = Uuid::new_v4();
        let op = Uuid::new_v4();
        let intent = Uuid::new_v4();
        let drain = Uuid::new_v4();
        db.execute_unprepared(&format!(
            "INSERT INTO module_artifact_data_snapshot_holds
             VALUES ('{tenant}','{snapshot}','restore','{op}','{owner}','{instance}','request','{drain}',NULL);
             INSERT INTO module_artifact_data_snapshot_copy_intents
             VALUES ('{tenant}','{owner}','{instance}','{intent}','{snapshot}','{op}','restore','request','intent','source-{key}','{key}')"
        )).await?;
    }
    db.execute_unprepared(&format!(
        "UPDATE module_artifact_data_physical_keys SET abandoned_at=CURRENT_TIMESTAMP WHERE storage_key='{restore_a}'"
    )).await?;

    let latest = migration("000364_direct_write_reconciliation");
    let tx = db.begin().await?;
    latest.up(&SchemaManager::new(&tx)).await?;
    tx.commit().await?;
    if postgres {
        // A stale repeatable-read snapshot cannot prove global absence.
        let stale = db
            .begin_with_config(Some(IsolationLevel::RepeatableRead), None)
            .await?;
        assert!(latest.down(&SchemaManager::new(&stale)).await.is_err());
        stale.rollback().await?;
        // A concurrent writer prevents acquiring the rollback fence.
        let writer = db.begin().await?;
        writer.execute_unprepared(
            "LOCK TABLE module_artifact_data_direct_write_reconciliations IN ROW EXCLUSIVE MODE",
        ).await?;
        let contender = db.begin().await?;
        assert!(latest.down(&SchemaManager::new(&contender)).await.is_err());
        contender.rollback().await?;
        writer.rollback().await?;
    }
    let tx = db.begin().await?;
    latest.down(&SchemaManager::new(&tx)).await?;
    tx.commit().await?;
    assert!(
        !SchemaManager::new(&db)
            .has_table("module_artifact_data_direct_write_reconciliations")
            .await?
    );
    // No direct reconciliation history means the new schema can be removed,
    // but normal permanent keys and both generations of restore work remain.
    db.execute_unprepared(&format!(
        "UPDATE module_artifact_data_physical_keys SET abandoned_at=CURRENT_TIMESTAMP WHERE storage_key='{restore_b}'"
    )).await?;
    for key in [restore_a, restore_b] {
        assert!(db.execute_unprepared(&format!(
            "UPDATE module_artifact_data_physical_keys SET state='published' WHERE storage_key='{key}'"
        )).await.is_err());
    }
    assert!(db.execute_unprepared(&format!(
        "UPDATE module_artifact_data_physical_keys SET abandoned_at=CURRENT_TIMESTAMP WHERE storage_key='{direct}'"
    )).await.is_err());
    let row = db.query_one_raw(Statement::from_string(backend,
        "SELECT COUNT(*) AS n FROM module_artifact_data_physical_keys WHERE state='reserved' AND abandoned_at IS NOT NULL"
    )).await?.unwrap();
    assert_eq!(row.try_get::<i64>("", "n")?, 2);

    let tx = db.begin().await?;
    latest.up(&SchemaManager::new(&tx)).await?;
    tx.commit().await?;
    let evidence = Uuid::new_v4();
    let attestor = Uuid::new_v4();
    let digest = format!("sha256:{}", "a".repeat(64));
    let tx = db.begin().await?;
    tx.execute_unprepared(&format!(
        "INSERT INTO module_artifact_data_direct_write_reconciliations
         VALUES ('{direct}','{tenant}','{owner}','{instance}','{evidence}','{digest}','{attestor}','never_dispatched',CURRENT_TIMESTAMP);
         UPDATE module_artifact_data_physical_keys SET abandoned_at=(SELECT recorded_at FROM module_artifact_data_direct_write_reconciliations WHERE storage_key='{direct}') WHERE storage_key='{direct}'"
    )).await?;
    tx.commit().await?;
    let tx = db.begin().await?;
    let denied = latest
        .down(&SchemaManager::new(&tx))
        .await
        .expect_err("immutable evidence prevents rollback");
    assert!(
        denied.to_string().contains("cannot be reopened safely"),
        "{denied}"
    );
    tx.rollback().await?;
    assert!(
        SchemaManager::new(&db)
            .has_table("module_artifact_data_direct_write_reconciliations")
            .await?
    );
    let row = db
        .query_one_raw(Statement::from_string(
            backend,
            "SELECT COUNT(*) AS n FROM module_artifact_data_direct_write_reconciliations",
        ))
        .await?
        .unwrap();
    assert_eq!(row.try_get::<i64>("", "n")?, 1);
    assert!(db.execute_unprepared(&format!(
        "UPDATE module_artifact_data_physical_keys SET state='published' WHERE storage_key='{direct}'"
    )).await.is_err());
    assert!(
        db.execute_unprepared("DELETE FROM module_artifact_data_direct_write_reconciliations")
            .await
            .is_err()
    );
    Ok(())
}
