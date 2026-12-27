#![cfg(feature = "graphql")]

use async_graphql::{EmptyMutation, EmptySubscription, Request, Schema, Value};
use rustok_api::{AuthContext, HostAuthorityContext, Permission, with_host_authority_scope};
use rustok_backup::{BackupReader, ControlDatabaseConfig, RecoveryLedger, graphql::BackupQuery};
use rustok_backup_ports::{BackupOverviewRequest, BackupReadPort};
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

const QUERY: &str = include_str!("../contracts/graphql/overview.graphql");

fn page(after: Option<&str>) -> Request {
    Request::new(QUERY).variables(async_graphql::Variables::from_json(json!({
        "after": after,
        "limit": 1,
    })))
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
    // Retention fixture registers three additional archive catalog facts.
    assert_eq!(expected.records.len(), 5);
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
    assert_eq!(
        first["records"],
        json!([{
            "archiveSha256": record.facts.archive_sha256,
            "archiveBytes": record.facts.archive_bytes.to_string(),
            "registeredAt": record.registered_at,
            "formatVersion": record.facts.format_version,
            "postgresMajor": record.facts.postgres_major,
            "moduleCount": record.facts.module_count,
            "objectCount": record.facts.object_count,
        }])
    );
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
    let manage = HostAuthorityContext::manage(Uuid::new_v4()).unwrap();
    let mut cursor = record.facts.archive_sha256.as_str();
    for (index, expected_record) in expected.records.iter().enumerate().skip(1) {
        let response =
            with_host_authority_scope(Some(manage), schema.execute(page(Some(cursor)))).await;
        assert!(response.errors.is_empty(), "{response:?}");
        let response = response.data.into_json().unwrap();
        let page = &response["backupOverview"];
        assert_eq!(page["records"].as_array().unwrap().len(), 1);
        assert_eq!(
            page["records"][0]["archiveSha256"],
            expected_record.facts.archive_sha256
        );
        if index + 1 == expected.records.len() {
            assert!(page["nextAfter"].is_null());
        } else {
            assert_eq!(page["nextAfter"], expected_record.facts.archive_sha256);
        }
        cursor = expected_record.facts.archive_sha256.as_str();
    }
    let native = with_host_authority_scope(
        Some(read),
        BackupReader.overview(BackupOverviewRequest {
            after: None,
            limit: 1,
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        native.records[0].archive_sha256,
        record.facts.archive_sha256
    );
    assert_eq!(
        native.next_after.as_deref(),
        Some(record.facts.archive_sha256.as_str())
    );
    assert!(!native.capture_authorized && !native.restore_authorized);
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
    // The reads must not advance revisions or create/abandon an outstanding firing.
    let after = ledger.schedule_status().await.unwrap();
    assert_eq!(after.schedule, schedule.schedule);
    assert_eq!(after.outstanding, schedule.outstanding);
    assert_eq!(ledger.archives(None, 100).await.unwrap(), expected);
    let sdl = schema.sdl();
    for forbidden in [
        "actorId",
        "workerId",
        "vaultId",
        "databaseUrl",
        "systemIdentifier",
        "databaseOid",
        "restoreBackup",
    ] {
        assert!(!sdl.contains(forbidden), "{forbidden} exposed");
    }
    ledger.close().await.unwrap();
}
