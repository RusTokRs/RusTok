#![cfg(feature = "graphql")]

use async_graphql::{EmptyMutation, EmptySubscription, Request, Schema, Value};
use rustok_api::{AuthContext, HostAuthorityContext, Permission, with_host_authority_scope};
use rustok_backup::{
    ArchiveRecord, BackupReader, ControlDatabaseConfig, RecoveryLedger, graphql::BackupQuery,
};
use rustok_backup_ports::{BackupArchiveSummary, BackupOverviewRequest, BackupReadPort};
use sea_orm::{ConnectionTrait, Database, TransactionTrait};
use serde_json::json;
use uuid::Uuid;

fn tenant_admin() -> AuthContext {
    AuthContext {
        user_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        tenant_id: Uuid::new_v4(),
        permissions: Permission::CATALOG.to_vec(),
        client_id: None,
        scopes: vec![],
        grant_type: "password".into(),
    }
}

fn assert_error(response: async_graphql::Response, code: &str) {
    assert_eq!(response.errors.len(), 1, "{response:?}");
    assert_eq!(
        response.errors[0]
            .extensions
            .as_ref()
            .and_then(|ext| ext.get("code")),
        Some(&Value::String(code.into()))
    );
    assert_eq!(response.data, Value::Null);
}

// Actual registered native module declarations at the transport boundary.
// No caller-controlled module list or tenant policy participates in review.
struct ReviewFixtureModule {
    slug: &'static str,
    version: &'static str,
    kind: rustok_core::ModuleKind,
}

impl rustok_core::MigrationSource for ReviewFixtureModule {
    fn migrations(&self) -> Vec<Box<dyn sea_orm_migration::MigrationTrait>> {
        Vec::new()
    }
}

#[async_trait::async_trait]
impl rustok_core::RusToKModule for ReviewFixtureModule {
    fn slug(&self) -> &'static str {
        self.slug
    }
    fn name(&self) -> &'static str {
        self.slug
    }
    fn description(&self) -> &'static str {
        "disposable native registration"
    }
    fn version(&self) -> &'static str {
        self.version
    }
    fn kind(&self) -> rustok_core::ModuleKind {
        self.kind
    }
}

const REVIEW: &str = include_str!("../contracts/graphql/restore-review.graphql");

fn review(sha: &str) -> Request {
    Request::new(REVIEW).variables(async_graphql::Variables::from_json(
        json!({"archiveSha256": sha}),
    ))
}

const QUERY: &str = include_str!("../contracts/graphql/overview.graphql");

fn page(after: Option<&str>) -> Request {
    Request::new(QUERY).variables(async_graphql::Variables::from_json(json!({
        "after": after,
        "limit": 1,
    })))
}

fn summary(record: &ArchiveRecord) -> BackupArchiveSummary {
    BackupArchiveSummary {
        archive_sha256: record.facts.archive_sha256.clone(),
        archive_bytes: record.facts.archive_bytes.to_string(),
        registered_at: record.registered_at.clone(),
        format_version: record.facts.format_version,
        postgres_major: record.facts.postgres_major,
        module_count: record.facts.module_count,
        object_count: record.facts.object_count,
    }
}

fn graphql_summary(record: &ArchiveRecord) -> serde_json::Value {
    json!({
        "archiveSha256": record.facts.archive_sha256,
        "archiveBytes": record.facts.archive_bytes.to_string(),
        "registeredAt": record.registered_at,
        "formatVersion": record.facts.format_version,
        "postgresMajor": record.facts.postgres_major,
        "moduleCount": record.facts.module_count,
        "objectCount": record.facts.object_count,
    })
}

#[tokio::test]
#[ignore = "requires the disposable real independent control database and archive catalog CI fixture"]
async fn operator_graphql_reads_catalog_and_schedule_without_tenant_or_execution_authority() {
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_ROUNDTRIP_CI").as_deref(),
        Ok("1")
    );
    let schema = Schema::build(BackupQuery, EmptyMutation, EmptySubscription).finish();
    let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    let expected = ledger.archives(None, 100).await.unwrap();
    // Roundtrip registers two real archives, then the retention rehearsal
    // appends three immutable history-only rows. They remain catalog facts,
    // not physical copies or execution authority. Do not delete them or
    // assume the earlier two-row snapshot still describes this fixture.
    assert!(expected.next_after.is_none());
    assert_eq!(expected.records.len(), 5);
    for fixture in ["1".repeat(64), "2".repeat(64), "3".repeat(64)] {
        assert!(
            expected
                .records
                .iter()
                .any(|record| record.facts.archive_sha256 == fixture)
        );
    }
    let schedule = ledger.schedule_status().await.unwrap();
    for request in [
        page(None),
        page(None).data(tenant_admin()),
        // Neither context injection nor tenant permission catalog replaces
        // canonical authenticated request scope.
        page(None).data(HostAuthorityContext::manage(Uuid::new_v4()).unwrap()),
    ] {
        assert_error(schema.execute(request).await, "PERMISSION_DENIED");
    }
    let read = HostAuthorityContext::read(Uuid::new_v4()).unwrap();
    // A real independent connection holds the worker's schedule lock while
    // the authenticated read runs. The overview must use a read-only snapshot,
    // not block on or take the privileged claim gate.
    let other = Database::connect(std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let fence = other.begin().await.unwrap();
    fence.execute_unprepared("SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtext('rustok-backup-schedule'),1)").await.unwrap();
    let first = with_host_authority_scope(Some(read), schema.execute(page(None))).await;
    fence.rollback().await.unwrap();
    other.close().await.unwrap();
    assert!(first.errors.is_empty(), "{first:?}");
    let first = first.data.into_json().unwrap();
    let first = &first["backupOverview"];
    let record = &expected.records[0];
    assert_eq!(first["records"], json!([graphql_summary(record)]));
    assert_eq!(first["captureAuthorized"], false);
    assert_eq!(first["restoreAuthorized"], false);
    assert_eq!(first["nextAfter"], record.facts.archive_sha256);
    let configured = schedule.schedule.as_ref().unwrap();
    assert_eq!(
        first["schedule"],
        json!({
            "revision": configured.revision.to_string(),
            "enabled": configured.change.enabled,
            "firstDueEpoch": configured.change.first_due_epoch.to_string(),
            "intervalHours": configured.change.interval_hours,
        })
    );
    // Traverse every page of the actual accumulated catalog, checking both
    // public transports against the same stable ordered owner snapshot.
    let manage = HostAuthorityContext::manage(Uuid::new_v4()).unwrap();
    let mut after = None;
    for (index, record) in expected.records.iter().enumerate() {
        let next =
            (index + 1 < expected.records.len()).then_some(record.facts.archive_sha256.as_str());
        let graphql = with_host_authority_scope(Some(manage), schema.execute(page(after))).await;
        assert!(graphql.errors.is_empty(), "{graphql:?}");
        let graphql = graphql.data.into_json().unwrap();
        let overview = &graphql["backupOverview"];
        assert_eq!(overview["records"], json!([graphql_summary(record)]));
        assert_eq!(overview["nextAfter"], json!(next));
        assert_eq!(overview["captureAuthorized"], false);
        assert_eq!(overview["restoreAuthorized"], false);
        assert_eq!(overview["schedule"], first["schedule"]);

        let native = with_host_authority_scope(
            Some(read),
            BackupReader.overview(BackupOverviewRequest {
                after: after.map(str::to_owned),
                limit: 1,
            }),
        )
        .await
        .unwrap();
        assert_eq!(native.records, vec![summary(record)]);
        assert_eq!(native.next_after.as_deref(), next);
        assert!(!native.capture_authorized && !native.restore_authorized);
        after = Some(record.facts.archive_sha256.as_str());
    }
    // An exclusive cursor at the final digest must return a genuinely empty
    // page, not repeat the last record or advertise a phantom continuation.
    let tail = with_host_authority_scope(Some(read), schema.execute(page(after))).await;
    assert!(tail.errors.is_empty(), "{tail:?}");
    let tail = tail.data.into_json().unwrap();
    assert_eq!(tail["backupOverview"]["records"], json!([]));
    assert!(tail["backupOverview"]["nextAfter"].is_null());
    let native_tail = with_host_authority_scope(
        Some(read),
        BackupReader.overview(BackupOverviewRequest {
            after: after.map(str::to_owned),
            limit: 1,
        }),
    )
    .await
    .unwrap();
    assert!(native_tail.records.is_empty() && native_tail.next_after.is_none());
    assert!(!native_tail.capture_authorized && !native_tail.restore_authorized);
    assert_error(
        with_host_authority_scope(
            Some(read),
            schema.execute("{ backupOverview(limit: 101) { nextAfter } }"),
        )
        .await,
        "BAD_USER_INPUT",
    );
    assert_error(
        with_host_authority_scope(
            Some(read),
            schema.execute("{ backupOverview(after: \"invalid\") { nextAfter } }"),
        )
        .await,
        "BAD_USER_INPUT",
    );
    // Exact selected archive passport versus the request's trusted native
    // registry (the same ModuleRegistry object supplied by the server).
    // Extra registered owners do not block membership; no source build
    // identity, tenant grant, DDL, or restore authority is inferred.
    use rustok_backup_ports::{BackupRestoreReviewPort, BackupRestoreVersionRelation};
    use rustok_core::{ModuleKind, ModuleRegistry};
    let archive = expected
        .records
        .iter()
        .find(|r| {
            !["1".repeat(64), "2".repeat(64), "3".repeat(64)].contains(&r.facts.archive_sha256)
        })
        .unwrap();
    let sha = &archive.facts.archive_sha256;
    let passport = ledger.archive_passport(sha).await.unwrap().unwrap();
    let base = ModuleRegistry::new()
        .register(rustok_backup::BackupModule)
        .register(ReviewFixtureModule {
            slug: "fixture_base",
            version: "0.2.0",
            kind: ModuleKind::Core,
        })
        .register(ReviewFixtureModule {
            slug: "fixture_extra",
            version: "0.1.0",
            kind: ModuleKind::Optional,
        });
    for request in [
        review(sha),
        review(sha).data(tenant_admin()).data(base.clone()),
        review(sha)
            .data(HostAuthorityContext::manage(Uuid::new_v4()).unwrap())
            .data(base.clone()),
    ] {
        assert_error(schema.execute(request).await, "PERMISSION_DENIED");
    }
    assert_error(
        with_host_authority_scope(
            Some(read),
            schema.execute(review("invalid").data(base.clone())),
        )
        .await,
        "BAD_USER_INPUT",
    );
    assert_error(
        with_host_authority_scope(Some(read), schema.execute(review(sha))).await,
        rustok_api::graphql::ErrorCode::InternalError.as_str(),
    );
    assert_error(
        with_host_authority_scope(
            Some(read),
            schema.execute(review(sha).data(ModuleRegistry::new())),
        )
        .await,
        rustok_api::graphql::ErrorCode::InternalError.as_str(),
    );
    assert_error(
        with_host_authority_scope(
            Some(read),
            schema.execute(review(&"0".repeat(64)).data(base.clone())),
        )
        .await,
        "NOT_FOUND",
    );
    let no_passport = with_host_authority_scope(
        Some(read),
        schema.execute(review(&"1".repeat(64)).data(base.clone())),
    )
    .await;
    assert_error(no_passport, "CONFLICT");
    let inspected =
        with_host_authority_scope(Some(read), schema.execute(review(sha).data(base.clone()))).await;
    assert!(inspected.errors.is_empty(), "{inspected:?}");
    let inspected = inspected.data.into_json().unwrap();
    let value = &inspected["backupRestoreReview"];
    assert_eq!(value["archiveSha256"], *sha);
    assert_eq!(
        value["migrationJournalSha256"],
        passport.migration_journal_sha256
    );
    assert_eq!(
        value["sourceCompositionSha256"],
        passport.composition_sha256
    );
    assert_eq!(value["migrationCount"], passport.migration_count);
    assert_eq!(value["membershipComplete"], false);
    assert_eq!(value["restoreAuthorized"], false);
    assert_eq!(value["migrationCompatibilityVerified"], false);
    use rustok_backup_ports::{BackupRestoreReviewError, graphql::decode_restore_review};
    assert!(
        !decode_restore_review(value.clone(), sha)
            .unwrap()
            .membership_complete
    );
    for (field, wrong) in [
        ("archiveSha256", json!("0".repeat(64))),
        ("membershipComplete", json!(true)),
        ("restoreAuthorized", json!(true)),
        ("migrationCompatibilityVerified", json!(true)),
    ] {
        let mut bad = value.clone();
        bad[field] = wrong;
        assert_eq!(
            decode_restore_review(bad, sha),
            Err(BackupRestoreReviewError::Unavailable)
        );
    }
    let mut missing_field = value.clone();
    missing_field["modules"][1]
        .as_object_mut()
        .unwrap()
        .remove("targetAlwaysOn");
    assert_eq!(
        decode_restore_review(missing_field, sha),
        Err(BackupRestoreReviewError::Unavailable)
    );
    let mut wrong_version = value.clone();
    wrong_version["modules"][2]["versionRelation"] = json!("EQUAL");
    assert_eq!(
        decode_restore_review(wrong_version, sha),
        Err(BackupRestoreReviewError::Unavailable)
    );
    let mut unknown = value.clone();
    unknown["modules"][2]["sourceRegistryVersion"] = serde_json::Value::Null;
    unknown["modules"][2]["sourceDeclaredVersion"] = json!("0.2.0");
    unknown["modules"][2]["versionRelation"] = json!("UNKNOWN_SOURCE");
    assert_eq!(
        decode_restore_review(unknown, sha).unwrap().modules[2].version_relation,
        BackupRestoreVersionRelation::UnknownSource
    );
    let rows = value["modules"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| row["slug"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["backup", "business_plus", "fixture_base", "fixture_extra"]
    );
    assert_eq!(rows[0]["sourceAlwaysOn"], serde_json::Value::Null);
    assert_eq!(rows[0]["targetAlwaysOn"], true);
    assert_eq!(rows[1]["sourceAlwaysOn"], false);
    assert_eq!(rows[1]["sourceDefaultEnabled"], true);
    assert_eq!(rows[1]["targetAlwaysOn"], serde_json::Value::Null);
    assert_eq!(rows[1]["versionRelation"], "NOT_COMPARABLE");
    assert_eq!(rows[2]["sourceRegistryVersion"], "0.1.0");
    assert_eq!(rows[2]["targetRegistryVersion"], "0.2.0");
    assert_eq!(rows[2]["versionRelation"], "DIFFERENT");
    assert_eq!(rows[3]["sourceAlwaysOn"], serde_json::Value::Null);
    assert_eq!(rows[3]["targetAlwaysOn"], false);
    let complete = base.clone().register(ReviewFixtureModule {
        slug: "business_plus",
        version: "0.1.0",
        kind: ModuleKind::Optional,
    });
    let native = with_host_authority_scope(
        Some(manage),
        rustok_backup::BackupRestoreReader::new(complete.clone()).review_restore(sha.clone()),
    )
    .await
    .unwrap();
    assert!(native.membership_complete);
    assert!(!native.restore_authorized && !native.migration_compatibility_verified);
    assert_eq!(
        native.modules[1].version_relation,
        BackupRestoreVersionRelation::Equal
    );
    let complete_response =
        with_host_authority_scope(Some(manage), schema.execute(review(sha).data(complete))).await;
    assert!(complete_response.errors.is_empty(), "{complete_response:?}");
    let complete_json = complete_response.data.into_json().unwrap();
    assert_eq!(
        decode_restore_review(complete_json["backupRestoreReview"].clone(), sha).unwrap(),
        native
    );
    assert_eq!(
        complete_json["backupRestoreReview"]["membershipComplete"],
        true
    );
    assert_eq!(
        complete_json["backupRestoreReview"]["modules"][1]["versionRelation"],
        "EQUAL"
    );
    let core_missing = with_host_authority_scope(
        Some(read),
        schema
            .execute(review(sha).data(ModuleRegistry::new().register(rustok_backup::BackupModule))),
    )
    .await;
    assert!(core_missing.errors.is_empty(), "{core_missing:?}");
    let core_missing = core_missing.data.into_json().unwrap();
    assert_eq!(
        core_missing["backupRestoreReview"]["modules"][2]["sourceAlwaysOn"],
        true
    );
    assert_eq!(
        core_missing["backupRestoreReview"]["modules"][2]["targetAlwaysOn"],
        serde_json::Value::Null
    );
    assert_eq!(
        core_missing["backupRestoreReview"]["membershipComplete"],
        false
    );
    // Exact read of the independent recovery history created by the earlier
    // PostgreSQL retention fixture. No target identity or actor is exposed.
    use rustok_backup_ports::{
        BackupRecoveryPhase, BackupRecoveryStatusError, BackupRecoveryStatusPort,
        graphql::decode_recovery_status,
    };
    let operation_id = Uuid::from_u128(0xbacc_0000_0000_0000_0000_0000_0000_0001);
    let recovery_request = |id: Uuid| {
        Request::new(include_str!("../contracts/graphql/recovery-status.graphql")).variables(
            async_graphql::Variables::from_json(json!({"operationId":id})),
        )
    };
    for request in [
        recovery_request(operation_id),
        recovery_request(operation_id).data(tenant_admin()),
        recovery_request(operation_id).data(HostAuthorityContext::manage(Uuid::new_v4()).unwrap()),
    ] {
        assert_error(schema.execute(request).await, "PERMISSION_DENIED");
    }
    let operation = ledger.status(operation_id).await.unwrap().unwrap();
    let recovery =
        with_host_authority_scope(Some(read), BackupReader.recovery_status(operation_id))
            .await
            .unwrap();
    assert_eq!(recovery.archive_sha256, operation.binding.archive_sha256);
    assert_eq!(recovery.checkpoints.len(), 3);
    for (checkpoint, phase) in recovery.checkpoints.iter().zip([
        BackupRecoveryPhase::Reviewed,
        BackupRecoveryPhase::Migrated,
        BackupRecoveryPhase::Verified,
    ]) {
        assert_eq!(checkpoint.phase, phase);
    }
    for (checkpoint, original) in recovery.checkpoints.iter().zip(&operation.events) {
        assert_eq!(checkpoint.recorded_at, original.recorded_at);
        assert_eq!(checkpoint.evidence_sha256, original.evidence_sha256);
    }
    assert!(!recovery.restore_authorized && !recovery.serving_authorized);
    let actual =
        with_host_authority_scope(Some(manage), schema.execute(recovery_request(operation_id)))
            .await;
    assert!(actual.errors.is_empty(), "{actual:?}");
    let wire = actual.data.into_json().unwrap()["backupRecoveryStatus"].clone();
    assert_eq!(
        decode_recovery_status(wire.clone(), operation_id).unwrap(),
        recovery
    );
    // A proper Reviewed-only or Reviewed/Migrated prefix is a legitimate
    // observation, not an assertion that an executing worker is alive.
    for count in [1, 2] {
        let mut prefix = wire.clone();
        prefix["checkpoints"]
            .as_array_mut()
            .unwrap()
            .truncate(count);
        assert_eq!(
            decode_recovery_status(prefix, operation_id)
                .unwrap()
                .checkpoints
                .len(),
            count
        );
    }
    let mut bad = wire.clone();
    bad["operationId"] = json!(Uuid::new_v4());
    let mut authorized = wire.clone();
    authorized["servingAuthorized"] = json!(true);
    let mut unordered = wire.clone();
    unordered["checkpoints"].as_array_mut().unwrap().swap(0, 1);
    let mut empty = wire.clone();
    empty["checkpoints"] = json!([]);
    let mut private = wire.clone();
    private["targetDatabase"] = json!("forbidden");
    let mut missing = wire.clone();
    missing.as_object_mut().unwrap().remove("restoreAuthorized");
    let mut restore_authorized = wire.clone();
    restore_authorized["restoreAuthorized"] = json!(true);
    let mut wrong_digest = wire.clone();
    wrong_digest["checkpoints"][0]["evidenceSha256"] = json!("invalid");
    let mut wrong_time = wire.clone();
    wrong_time["checkpoints"][0]["recordedAt"] = json!("2026-12-29 15:23:00Z");
    for invalid in [
        bad,
        authorized,
        unordered,
        empty,
        private,
        missing,
        restore_authorized,
        wrong_digest,
        wrong_time,
    ] {
        assert_eq!(
            decode_recovery_status(invalid, operation_id),
            Err(BackupRecoveryStatusError::Unavailable)
        );
    }
    assert_error(
        with_host_authority_scope(Some(read), schema.execute(recovery_request(Uuid::nil()))).await,
        "BAD_USER_INPUT",
    );
    assert_error(
        with_host_authority_scope(Some(read), schema.execute(recovery_request(Uuid::new_v4())))
            .await,
        "NOT_FOUND",
    );
    assert_eq!(
        ledger.status(operation_id).await.unwrap().unwrap(),
        operation
    );

    // The reads must not advance revisions or create/abandon an outstanding firing.
    let after = ledger.schedule_status().await.unwrap();
    assert_eq!(after.schedule, schedule.schedule);
    assert_eq!(after.outstanding, schedule.outstanding);
    assert_eq!(ledger.archives(None, 100).await.unwrap(), expected);
    let sdl = schema.sdl();
    for forbidden in [
        "actorId",
        "workerId",
        "databaseUrl",
        "systemIdentifier",
        "databaseOid",
        "targetDatabase",
        "targetReleaseReceiptDigest",
        "restoreBackup",
    ] {
        assert!(!sdl.contains(forbidden), "{forbidden} exposed");
    }
    ledger.close().await.unwrap();
}

const SETTINGS: &str = include_str!("../contracts/graphql/schedule-settings.graphql");
const CHANGE: &str = include_str!("../contracts/graphql/change-schedule.graphql");

#[tokio::test]
#[ignore = "requires disposable independent control database after the schedule fixture"]
async fn operator_graphql_changes_only_reviewed_schedule_revision() {
    use rustok_backup::{BackupScheduleManager, graphql::BackupMutation};
    use rustok_backup_ports::{BackupScheduleChangeRequest, BackupSchedulePort};

    assert_eq!(
        std::env::var("RUSTOK_BACKUP_ROUNDTRIP_CI").as_deref(),
        Ok("1")
    );
    let schema = Schema::build(BackupQuery, BackupMutation, EmptySubscription).finish();
    let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    let initial = ledger.schedule_status().await.unwrap();
    let archives = ledger.archives(None, 100).await.unwrap();
    let current = initial.schedule.as_ref().unwrap();
    let actor = Uuid::new_v4();
    let manage = HostAuthorityContext::manage(actor).unwrap();
    let other = HostAuthorityContext::manage(Uuid::new_v4()).unwrap();
    let read = HostAuthorityContext::read(Uuid::new_v4()).unwrap();
    let request = BackupScheduleChangeRequest {
        request_id: Uuid::new_v4(),
        expected_revision: current.revision.to_string(),
        enabled: true,
        first_due_epoch: (initial.observed_epoch + 7200).to_string(),
        interval_hours: 12,
        vault_id: current.change.vault_id,
    };
    let mutation = |request: &BackupScheduleChangeRequest| {
        Request::new(CHANGE).variables(async_graphql::Variables::from_json(json!({"input": {
            "requestId": request.request_id,
            "expectedRevision": request.expected_revision,
            "enabled": request.enabled,
            "firstDueEpoch": request.first_due_epoch,
            "intervalHours": request.interval_hours,
            "vaultId": request.vault_id
        }})))
    };
    for request in [
        mutation(&request),
        mutation(&request).data(tenant_admin()),
        mutation(&request).data(manage),
    ] {
        assert_error(schema.execute(request).await, "PERMISSION_DENIED");
    }
    assert_error(
        with_host_authority_scope(Some(read), schema.execute(mutation(&request))).await,
        "PERMISSION_DENIED",
    );
    assert_error(
        with_host_authority_scope(Some(read), schema.execute(SETTINGS)).await,
        "PERMISSION_DENIED",
    );
    assert_eq!(
        ledger.schedule_status().await.unwrap().schedule,
        initial.schedule
    );

    let settings = with_host_authority_scope(Some(manage), schema.execute(SETTINGS)).await;
    assert!(settings.errors.is_empty(), "{settings:?}");
    let settings = settings.data.into_json().unwrap();
    let settings = &settings["backupScheduleSettings"];
    assert_eq!(
        settings["schedule"]["revision"],
        current.revision.to_string()
    );
    assert_eq!(
        settings["schedule"]["vaultId"],
        json!(current.change.vault_id)
    );
    assert!(
        settings["enrolledVaultIds"]
            .as_array()
            .unwrap()
            .contains(&json!(current.change.vault_id))
    );
    assert_eq!(settings["captureAuthorized"], false);
    assert_eq!(settings["restoreAuthorized"], false);
    let native = with_host_authority_scope(Some(manage), BackupScheduleManager.settings())
        .await
        .unwrap();
    assert_eq!(
        settings["enrolledVaultIds"],
        json!(native.enrolled_vault_ids)
    );

    for invalid in [
        BackupScheduleChangeRequest {
            expected_revision: "00".into(),
            ..request.clone()
        },
        BackupScheduleChangeRequest {
            first_due_epoch: initial.observed_epoch.to_string(),
            ..request.clone()
        },
        BackupScheduleChangeRequest {
            vault_id: Uuid::new_v4(),
            ..request.clone()
        },
    ] {
        assert_error(
            with_host_authority_scope(Some(manage), schema.execute(mutation(&invalid))).await,
            "BAD_USER_INPUT",
        );
    }
    assert_eq!(
        ledger.schedule_status().await.unwrap().schedule,
        initial.schedule
    );

    let result = with_host_authority_scope(Some(manage), schema.execute(mutation(&request))).await;
    assert!(result.errors.is_empty(), "{result:?}");
    let result = result.data.into_json().unwrap();
    let receipt = &result["backupChangeSchedule"];
    let next_revision = current.revision + 1;
    assert_eq!(
        receipt,
        &json!({
            "requestId": request.request_id,
            "schedule": {
                "revision": next_revision.to_string(),
                "enabled": true,
                "firstDueEpoch": request.first_due_epoch,
                "intervalHours": request.interval_hours,
                "vaultId": request.vault_id
            },
            "captureAuthorized": false,
            "restoreAuthorized": false
        })
    );
    let accepted = ledger.schedule_status().await.unwrap();
    assert_eq!(accepted.schedule.as_ref().unwrap().change.actor_id, actor);
    assert_eq!(accepted.schedule.as_ref().unwrap().revision, next_revision);
    assert_eq!(accepted.outstanding, initial.outstanding);

    let native_replay = with_host_authority_scope(
        Some(manage),
        BackupScheduleManager.change_schedule(request.clone()),
    )
    .await
    .unwrap();
    assert_eq!(native_replay.request_id, request.request_id);
    assert_eq!(native_replay.schedule.revision, next_revision.to_string());
    assert!(!native_replay.capture_authorized && !native_replay.restore_authorized);
    assert_error(
        with_host_authority_scope(Some(other), schema.execute(mutation(&request))).await,
        "CONFLICT",
    );
    for invalid in [
        BackupScheduleChangeRequest {
            enabled: false,
            ..request.clone()
        },
        BackupScheduleChangeRequest {
            request_id: Uuid::new_v4(),
            ..request.clone()
        },
    ] {
        assert_error(
            with_host_authority_scope(Some(manage), schema.execute(mutation(&invalid))).await,
            "CONFLICT",
        );
    }

    // Concurrent independent changes from one observed revision: one winner.
    let disable = BackupScheduleChangeRequest {
        request_id: Uuid::new_v4(),
        expected_revision: next_revision.to_string(),
        enabled: false,
        ..request.clone()
    };
    let competitor = BackupScheduleChangeRequest {
        request_id: Uuid::new_v4(),
        ..disable.clone()
    };
    let (left, right) = tokio::join!(
        with_host_authority_scope(Some(manage), schema.execute(mutation(&disable))),
        with_host_authority_scope(Some(other), schema.execute(mutation(&competitor))),
    );
    assert_ne!(left.errors.is_empty(), right.errors.is_empty());
    let (winner, refused) = if left.errors.is_empty() {
        (disable, right)
    } else {
        (competitor, left)
    };
    assert_error(refused, "CONFLICT");
    // The earlier exact request still returns its historical receipt, not the
    // new configuration or a new attempt; read back the winner separately.
    let replay = with_host_authority_scope(Some(manage), schema.execute(mutation(&request))).await;
    assert!(replay.errors.is_empty(), "{replay:?}");
    assert_eq!(replay.data.into_json().unwrap(), result);
    let final_state = ledger.schedule_status().await.unwrap();
    let final_schedule = final_state.schedule.as_ref().unwrap();
    assert_eq!(final_schedule.revision, next_revision + 1);
    assert_eq!(final_schedule.change.request_id, winner.request_id);
    assert!(!final_schedule.change.enabled);
    assert_eq!(final_state.outstanding, initial.outstanding);
    assert!(final_state.due_epoch.is_none());
    assert_eq!(ledger.archives(None, 100).await.unwrap(), archives);

    let sdl = schema.sdl();
    for field in [
        "actorId",
        "workerId",
        "databaseUrl",
        "systemIdentifier",
        "databaseOid",
        "rootDevice",
        "rootInode",
        "restoreBackup",
        "claimDue",
    ] {
        assert!(!sdl.contains(field), "{field} exposed");
    }
    ledger.close().await.unwrap();
}

const MANUAL_SETTINGS: &str = include_str!("../contracts/graphql/manual-capture-settings.graphql");
const MANUAL_STATUS: &str = include_str!("../contracts/graphql/manual-capture-status.graphql");
const MANUAL_REQUEST: &str = include_str!("../contracts/graphql/manual-capture-request.graphql");
const MANUAL_CANCEL: &str = include_str!("../contracts/graphql/manual-capture-cancel.graphql");

fn manual_request(request_id: Uuid, vault_id: Uuid) -> Request {
    Request::new(MANUAL_REQUEST).variables(async_graphql::Variables::from_json(json!({
        "input": {"requestId": request_id, "vaultId": vault_id}
    })))
}

fn exact_manual(operation: &str, request_id: Uuid) -> Request {
    Request::new(operation).variables(async_graphql::Variables::from_json(
        json!({"requestId":request_id}),
    ))
}

#[tokio::test]
#[ignore = "requires disposable control database before the manual claim schema is initialized"]
async fn operator_graphql_refuses_uninstalled_manual_claim_schema() {
    use rustok_backup::graphql::BackupMutation;
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_ROUNDTRIP_CI").as_deref(),
        Ok("1")
    );
    let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    assert!(!ledger.manual_claims_enabled().await.unwrap());
    let initial = ledger.schedule_status().await.unwrap();
    let vault = initial.schedule.as_ref().unwrap().change.vault_id;
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_MANUAL_VAULT_ID").unwrap(),
        vault.to_string()
    );
    let request_id = Uuid::new_v4();
    let schema = Schema::build(BackupQuery, BackupMutation, EmptySubscription).finish();
    let manage = HostAuthorityContext::manage(Uuid::new_v4()).unwrap();
    for request in [
        Request::new(MANUAL_SETTINGS),
        manual_request(request_id, vault),
    ] {
        assert_error(
            with_host_authority_scope(Some(manage), schema.execute(request)).await,
            "INTERNAL_ERROR",
        );
    }
    assert!(
        ledger
            .manual_capture_status(request_id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        ledger.schedule_status().await.unwrap().schedule,
        initial.schedule
    );
    ledger.close().await.unwrap();
}

#[tokio::test]
#[ignore = "requires disposable independent control database after the schedule and manual claim fixtures"]
async fn operator_graphql_admits_only_exact_manual_capture_intents() {
    use rustok_backup::{
        BackupManualCaptureManager, ClaimOutcome, ManualCaptureState, graphql::BackupMutation,
    };
    use rustok_backup_ports::{BackupManualCapturePort, BackupManualCaptureRequest};
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_ROUNDTRIP_CI").as_deref(),
        Ok("1")
    );
    let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    assert!(ledger.manual_claims_enabled().await.unwrap());
    let initial = ledger.schedule_status().await.unwrap();
    let archives = ledger.archives(None, 100).await.unwrap();
    assert!(!initial.schedule.as_ref().unwrap().change.enabled);
    assert!(initial.outstanding.is_none());
    let vault = initial.schedule.as_ref().unwrap().change.vault_id;
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_MANUAL_VAULT_ID").unwrap(),
        vault.to_string()
    );
    let schema = Schema::build(BackupQuery, BackupMutation, EmptySubscription).finish();
    let actor = Uuid::new_v4();
    let manage = HostAuthorityContext::manage(actor).unwrap();
    let other = HostAuthorityContext::manage(Uuid::new_v4()).unwrap();
    let read = HostAuthorityContext::read(Uuid::new_v4()).unwrap();
    let request_id = Uuid::new_v4();
    for request in [
        Request::new(MANUAL_SETTINGS),
        manual_request(request_id, vault).data(tenant_admin()),
        manual_request(request_id, vault).data(manage),
        exact_manual(MANUAL_STATUS, request_id),
        exact_manual(MANUAL_CANCEL, request_id),
    ] {
        assert_error(schema.execute(request).await, "PERMISSION_DENIED");
    }
    for request in [
        Request::new(MANUAL_SETTINGS),
        manual_request(request_id, vault),
        exact_manual(MANUAL_STATUS, request_id),
        exact_manual(MANUAL_CANCEL, request_id),
    ] {
        assert_error(
            with_host_authority_scope(Some(read), schema.execute(request)).await,
            "PERMISSION_DENIED",
        );
    }
    for request in [
        manual_request(Uuid::nil(), vault),
        manual_request(request_id, Uuid::new_v4()),
        exact_manual(MANUAL_STATUS, Uuid::nil()),
        exact_manual(MANUAL_CANCEL, Uuid::nil()),
    ] {
        assert_error(
            with_host_authority_scope(Some(manage), schema.execute(request)).await,
            "BAD_USER_INPUT",
        );
    }
    assert!(
        ledger
            .manual_capture_status(request_id)
            .await
            .unwrap()
            .is_none()
    );

    let settings = with_host_authority_scope(Some(manage), schema.execute(MANUAL_SETTINGS)).await;
    assert!(settings.errors.is_empty(), "{settings:?}");
    assert_eq!(
        settings.data.into_json().unwrap()["backupManualCaptureSettings"],
        json!({
            "vaultId": vault, "captureAuthorized":false, "restoreAuthorized":false
        })
    );
    assert_error(
        with_host_authority_scope(
            Some(manage),
            schema.execute(exact_manual(MANUAL_STATUS, request_id)),
        )
        .await,
        "NOT_FOUND",
    );
    assert_error(
        with_host_authority_scope(
            Some(manage),
            schema.execute(exact_manual(MANUAL_CANCEL, request_id)),
        )
        .await,
        "NOT_FOUND",
    );

    let result = with_host_authority_scope(
        Some(manage),
        schema.execute(manual_request(request_id, vault)),
    )
    .await;
    assert!(result.errors.is_empty(), "{result:?}");
    let result = result.data.into_json().unwrap();
    let receipt = &result["backupRequestCapture"];
    let record = ledger
        .manual_capture_status(request_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(record.intent.actor_id, actor);
    assert_eq!(record.state, ManualCaptureState::Pending);
    assert_eq!(record.expires_epoch - record.accepted_epoch, 300);
    assert_eq!(
        receipt,
        &json!({
            "requestId":request_id,"vaultId":vault,"state":"PENDING",
            "acceptedEpoch":record.accepted_epoch.to_string(),"expiresEpoch":record.expires_epoch.to_string(),
            "resolvedEpoch":null,"claimId":null,"claimedEpoch":null,"archiveSha256":null,
            "captureAuthorized":false,"restoreAuthorized":false
        })
    );
    let native = with_host_authority_scope(
        Some(manage),
        BackupManualCaptureManager.request_capture(BackupManualCaptureRequest {
            request_id,
            vault_id: vault,
        }),
    )
    .await
    .unwrap();
    assert_eq!(native.request_id, request_id);
    assert_eq!(native.expires_epoch, record.expires_epoch.to_string());
    assert_eq!(native.state, ManualCaptureState::Pending);
    let replay = with_host_authority_scope(
        Some(manage),
        schema.execute(manual_request(request_id, vault)),
    )
    .await;
    assert!(replay.errors.is_empty(), "{replay:?}");
    assert_eq!(replay.data.into_json().unwrap(), result);
    assert_error(
        with_host_authority_scope(
            Some(other),
            schema.execute(manual_request(request_id, vault)),
        )
        .await,
        "CONFLICT",
    );
    assert_error(
        with_host_authority_scope(
            Some(manage),
            schema.execute(manual_request(Uuid::new_v4(), vault)),
        )
        .await,
        "CONFLICT",
    );
    let observed = with_host_authority_scope(
        Some(manage),
        schema.execute(exact_manual(MANUAL_STATUS, request_id)),
    )
    .await;
    assert!(observed.errors.is_empty(), "{observed:?}");
    assert_eq!(
        &observed.data.into_json().unwrap()["backupManualCaptureStatus"],
        receipt
    );

    let cancelled = with_host_authority_scope(
        Some(manage),
        schema.execute(exact_manual(MANUAL_CANCEL, request_id)),
    )
    .await;
    assert!(cancelled.errors.is_empty(), "{cancelled:?}");
    let cancelled = cancelled.data.into_json().unwrap();
    assert_eq!(cancelled["backupCancelCapture"]["state"], "CANCELLED");
    let cancellation = ledger
        .manual_capture_status(request_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cancellation.cancelled_by, Some(actor));
    assert_eq!(cancellation.intent, record.intent);
    assert_eq!(cancellation.expires_epoch, record.expires_epoch);
    let repeat_cancel = with_host_authority_scope(
        Some(manage),
        schema.execute(exact_manual(MANUAL_CANCEL, request_id)),
    )
    .await;
    assert!(repeat_cancel.errors.is_empty(), "{repeat_cancel:?}");
    assert_eq!(repeat_cancel.data.into_json().unwrap(), cancelled);
    assert_error(
        with_host_authority_scope(
            Some(other),
            schema.execute(exact_manual(MANUAL_CANCEL, request_id)),
        )
        .await,
        "CONFLICT",
    );
    let terminal_replay = with_host_authority_scope(
        Some(manage),
        schema.execute(manual_request(request_id, vault)),
    )
    .await;
    assert!(terminal_replay.errors.is_empty(), "{terminal_replay:?}");
    assert_eq!(
        terminal_replay.data.into_json().unwrap()["backupRequestCapture"],
        cancelled["backupCancelCapture"]
    );

    // Only the independent worker can acquire a claim. Connected cancellation
    // refuses it and the exact status shows the claim, never execution authority.
    let second = Uuid::new_v4();
    let accepted =
        with_host_authority_scope(Some(manage), schema.execute(manual_request(second, vault)))
            .await;
    assert!(accepted.errors.is_empty(), "{accepted:?}");
    assert!(
        ledger
            .schedule_status()
            .await
            .unwrap()
            .outstanding
            .is_none()
    );
    let claim_id = Uuid::new_v4();
    let outcome = ledger
        .claim_manual_capture(claim_id, Uuid::new_v4(), second, vault)
        .await
        .unwrap();
    assert!(matches!(outcome, ClaimOutcome::Acquired { .. }));
    assert_error(
        with_host_authority_scope(
            Some(manage),
            schema.execute(exact_manual(MANUAL_CANCEL, second)),
        )
        .await,
        "CONFLICT",
    );
    let claimed = with_host_authority_scope(
        Some(manage),
        BackupManualCaptureManager.capture_status(second),
    )
    .await
    .unwrap();
    assert_eq!(claimed.state, ManualCaptureState::Claimed);
    assert_eq!(claimed.claim_id, Some(claim_id));
    assert!(claimed.archive_sha256.is_none());
    assert!(!claimed.capture_authorized && !claimed.restore_authorized);
    ledger.abandon_claim(claim_id, actor).await.unwrap();
    let abandoned = with_host_authority_scope(
        Some(manage),
        schema.execute(exact_manual(MANUAL_STATUS, second)),
    )
    .await;
    assert!(abandoned.errors.is_empty(), "{abandoned:?}");
    assert_eq!(
        abandoned.data.into_json().unwrap()["backupManualCaptureStatus"]["state"],
        "ABANDONED"
    );

    let final_state = ledger.schedule_status().await.unwrap();
    assert_eq!(final_state.schedule, initial.schedule);
    assert_eq!(final_state.outstanding, initial.outstanding);
    assert_eq!(final_state.due_epoch, initial.due_epoch);
    assert_eq!(ledger.archives(None, 100).await.unwrap(), archives);
    assert!(ledger.pending_manual_capture().await.unwrap().is_none());
    let sdl = schema.sdl();
    for forbidden in [
        "actorId",
        "workerId",
        "databaseUrl",
        "systemIdentifier",
        "databaseOid",
        "rootDevice",
        "rootInode",
        "restoreBackup",
        "claimDue",
    ] {
        assert!(!sdl.contains(forbidden), "{forbidden} exposed");
    }
    ledger.close().await.unwrap();
}

#[tokio::test]
#[ignore = "requires disposable physical manual capture and publication fixture"]
async fn operator_graphql_observes_actual_manual_publication_without_authority() {
    use rustok_backup::{ManualCaptureState, graphql::BackupMutation};
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_ROUNDTRIP_CI").as_deref(),
        Ok("1")
    );
    let db = Database::connect(std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE_URL").unwrap())
        .await
        .unwrap();
    let rows = db.query_all_raw(sea_orm::Statement::from_string(sea_orm::DbBackend::Postgres,
        "SELECT c.manual_request_id,p.archive_sha256 FROM backup_control.schedule_claims c JOIN backup_control.schedule_publications p USING(claim_id) WHERE c.manual_request_id IS NOT NULL"
    )).await.unwrap();
    assert_eq!(rows.len(), 1);
    let id: Uuid = rows[0].try_get("", "manual_request_id").unwrap();
    let digest: String = rows[0].try_get("", "archive_sha256").unwrap();
    let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    let original = ledger.manual_capture_status(id).await.unwrap().unwrap();
    assert_eq!(original.state, ManualCaptureState::Published);
    assert_eq!(original.archive_sha256.as_deref(), Some(digest.as_str()));
    let schema = Schema::build(BackupQuery, BackupMutation, EmptySubscription).finish();
    let manage = HostAuthorityContext::manage(original.intent.actor_id).unwrap();
    let observed = with_host_authority_scope(
        Some(manage),
        schema.execute(exact_manual(MANUAL_STATUS, id)),
    )
    .await;
    assert!(observed.errors.is_empty(), "{observed:?}");
    let observed = observed.data.into_json().unwrap();
    assert_eq!(
        observed["backupManualCaptureStatus"],
        json!({
            "requestId": id, "vaultId":original.intent.vault_id,
            "acceptedEpoch":original.accepted_epoch.to_string(),"expiresEpoch":original.expires_epoch.to_string(),
            "state":"PUBLISHED","resolvedEpoch":null,
            "claimId":original.claim_id,"claimedEpoch":original.claimed_epoch.unwrap().to_string(),
            "archiveSha256":digest,"captureAuthorized":false,"restoreAuthorized":false
        })
    );
    assert_error(
        with_host_authority_scope(
            Some(manage),
            schema.execute(exact_manual(MANUAL_CANCEL, id)),
        )
        .await,
        "CONFLICT",
    );
    assert_eq!(
        ledger.manual_capture_status(id).await.unwrap(),
        Some(original)
    );
    ledger.close().await.unwrap();
    db.close().await.unwrap();
}
