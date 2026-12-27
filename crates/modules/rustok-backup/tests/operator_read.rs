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
