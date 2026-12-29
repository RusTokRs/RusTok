use std::{path::Path, sync::Arc};

use async_graphql::{EmptyMutation, EmptySubscription, Request, Schema};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect},
    routing::post,
};
use rustok_api::{HostAuthorityContext, with_host_authority_scope};
use rustok_backup::{ControlDatabaseConfig, RecoveryLedger, graphql::BackupQuery};
use rustok_backup_ports::BackupOverview;
use serde_json::json;
use tokio::{net::TcpListener, process::Command};
use uuid::Uuid;

const TOKEN: &str = "fixture-only-operator-read-token-not-production";
type FixtureSchema = Schema<BackupQuery, EmptyMutation, EmptySubscription>;

// This test fixture deliberately mounts the actual owner GraphQL root under a
// known synthetic ingress credential. Production credential middleware is
// tested separately by the server; this fixture never mints actual authority.
async fn graphql(
    State(schema): State<Arc<FixtureSchema>>,
    headers: HeaderMap,
    Json(request): Json<Request>,
) -> impl IntoResponse {
    if headers
        .get("x-rustok-host-token")
        .and_then(|v| v.to_str().ok())
        != Some(TOKEN)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let authority = HostAuthorityContext::read(Uuid::new_v4()).unwrap();
    Json(with_host_authority_scope(Some(authority), schema.execute(request)).await).into_response()
}

async fn cli(
    binary: &Path,
    endpoint: &str,
    token: &str,
    after: Option<&str>,
) -> std::process::Output {
    let mut cmd = Command::new(binary);
    cmd.kill_on_drop(true)
        .env_clear()
        .env("RUSTOK_BACKUP_HOST_TOKEN", token)
        // An explicit remote command must not initialize the local runtime.
        .env(
            "DATABASE_URL",
            "postgresql://invalid@127.0.0.1:1/unreachable",
        )
        .env("RUSTOK_SETTINGS_JSON", "deliberately-not-json")
        .args(["backup", "overview", "--endpoint", endpoint, "--limit", "1"]);
    if let Some(cursor) = after {
        cmd.args(["--after", cursor]);
    }
    tokio::time::timeout(std::time::Duration::from_secs(20), cmd.output())
        .await
        .expect("bounded client subprocess")
        .expect("stock CLI executable")
}

#[tokio::test]
#[ignore = "requires stock Core CLI and independent PostgreSQL CI fixture"]
async fn stock_cli_reads_real_operator_catalog_and_refuses_invalid_credentials_and_redirects() {
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_ROUNDTRIP_CI").as_deref(),
        Ok("1")
    );
    let binary = std::env::var("RUSTOK_BACKUP_CLI_BIN").unwrap();
    let binary = Path::new(&binary);
    assert!(binary.is_absolute() && binary.is_file());
    let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    let expected = ledger.archives(None, 100).await.unwrap();
    assert_eq!(expected.records.len(), 5);
    let schedule = ledger.schedule_status().await.unwrap();
    let registry = rustok_core::ModuleRegistry::new().register(rustok_backup::BackupModule);
    let schema = Arc::new(
        Schema::build(BackupQuery, EmptyMutation, EmptySubscription)
            .data(registry.clone())
            .finish(),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/api/graphql", post(graphql))
        .with_state(schema.clone());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let endpoint = format!("http://{address}/api/graphql");

    let mut after = None;
    for (index, record) in expected.records.iter().enumerate() {
        let out = cli(binary, &endpoint, TOKEN, after.as_deref()).await;
        assert!(
            out.status.success(),
            "stock CLI failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(!text.contains(TOKEN));
        let page: BackupOverview = serde_json::from_str(&text).unwrap();
        assert_eq!(page.records.len(), 1);
        assert_eq!(page.records[0].archive_sha256, record.facts.archive_sha256);
        assert_eq!(
            page.records[0].archive_bytes,
            record.facts.archive_bytes.to_string()
        );
        assert_eq!(page.records[0].registered_at, record.registered_at);
        let expected_schedule = schedule.schedule.as_ref().unwrap();
        assert_eq!(
            page.schedule.as_ref().unwrap().revision,
            expected_schedule.revision.to_string()
        );
        assert!(!page.capture_authorized && !page.restore_authorized);
        assert_eq!(
            page.next_after.is_none(),
            index + 1 == expected.records.len()
        );
        if let Some(cursor) = &page.next_after {
            assert_eq!(cursor, &record.facts.archive_sha256);
        }
        after = page.next_after;
    }

    // The actual owner root reads the verified passport and the trusted
    // native registry behind this HTTP endpoint. No local database is opened.
    use rustok_backup_ports::{BackupRestoreReview, BackupRestoreReviewPort};
    let archive = expected
        .records
        .iter()
        .find(|record| {
            !["1".repeat(64), "2".repeat(64), "3".repeat(64)].contains(&record.facts.archive_sha256)
        })
        .unwrap();
    let sha = &archive.facts.archive_sha256;
    let expected_review = with_host_authority_scope(
        HostAuthorityContext::read(Uuid::new_v4()),
        rustok_backup::BackupRestoreReader::new(registry).review_restore(sha.clone()),
    )
    .await
    .unwrap();
    let reviewed: BackupRestoreReview = decoded(
        operator_cli(
            binary,
            &endpoint,
            TOKEN,
            "restore-review",
            &["--archive-sha256", sha],
        )
        .await,
    );
    assert_eq!(reviewed, expected_review);
    assert!(
        !reviewed.membership_complete
            && !reviewed.migration_compatibility_verified
            && !reviewed.restore_authorized
    );
    for slug in ["business_plus", "fixture_base"] {
        let row = reviewed
            .modules
            .iter()
            .find(|row| row.slug == slug)
            .unwrap();
        assert!(row.source_always_on.is_some() && row.target_always_on.is_none());
    }
    let extra = reviewed
        .modules
        .iter()
        .find(|row| row.slug == "backup")
        .unwrap();
    assert_eq!(extra.target_always_on, Some(true));
    assert!(extra.source_always_on.is_none());
    refused(
        operator_cli(
            binary,
            &endpoint,
            "wrong-fixture-token",
            "restore-review",
            &["--archive-sha256", sha],
        )
        .await,
        "Host-global authority required",
    );
    refused(
        operator_cli(
            binary,
            &endpoint,
            TOKEN,
            "restore-review",
            &["--archive-sha256", &"0".repeat(64)],
        )
        .await,
        "Backup archive not found",
    );
    refused(
        operator_cli(
            binary,
            &endpoint,
            TOKEN,
            "restore-review",
            &["--archive-sha256", &"1".repeat(64)],
        )
        .await,
        "Verified archive passport missing",
    );
    let invalid = operator_cli(
        binary,
        &endpoint,
        "",
        "restore-review",
        &["--archive-sha256", "not-a-digest"],
    )
    .await;
    refused(invalid, "Expected --archive-sha256 archive digest");

    // Status uses the real independent ledger through the same owner and
    // stock HTTP transport, even with intentionally invalid local settings.
    use rustok_backup_ports::{BackupRecoveryStatus, BackupRecoveryStatusPort};
    let operation_id = Uuid::from_u128(0xbacc_0000_0000_0000_0000_0000_0000_0001);
    let operation_option = operation_id.to_string();
    let native = with_host_authority_scope(
        HostAuthorityContext::read(Uuid::new_v4()),
        rustok_backup::BackupReader.recovery_status(operation_id),
    )
    .await
    .unwrap();
    let status: BackupRecoveryStatus = decoded(
        operator_cli(
            binary,
            &endpoint,
            TOKEN,
            "recovery-status",
            &["--operation-id", &operation_option],
        )
        .await,
    );
    assert_eq!(status, native);
    assert_eq!(status.checkpoints.len(), 3);
    assert!(!status.restore_authorized && !status.serving_authorized);
    refused(
        operator_cli(
            binary,
            &endpoint,
            "wrong-fixture-token",
            "recovery-status",
            &["--operation-id", &operation_option],
        )
        .await,
        "Host-global authority required",
    );
    refused(
        operator_cli(
            binary,
            &endpoint,
            TOKEN,
            "recovery-status",
            &["--operation-id", &Uuid::new_v4().to_string()],
        )
        .await,
        "Backup recovery operation not found",
    );
    refused(
        operator_cli(
            binary,
            &endpoint,
            "",
            "recovery-status",
            &["--operation-id", "invalid"],
        )
        .await,
        "A canonical nonzero --operation-id UUID is required",
    );

    // Verify the stock command also refuses a successful HTTP envelope that
    // redirects the selected digest or falsely grants restore authority.
    let raw = with_host_authority_scope(
        HostAuthorityContext::read(Uuid::new_v4()),
        schema.execute(
            Request::new(include_str!(
                "../../contracts/graphql/restore-review.graphql"
            ))
            .variables(async_graphql::Variables::from_json(
                json!({"archiveSha256":sha}),
            )),
        ),
    )
    .await;
    assert!(raw.errors.is_empty());
    let original = raw.data.into_json().unwrap();
    let mut redirected = original.clone();
    redirected["backupRestoreReview"]["archiveSha256"] = json!("f".repeat(64));
    let mut authorized = original.clone();
    authorized["backupRestoreReview"]["restoreAuthorized"] = json!(true);
    let mut incomplete = original;
    incomplete["backupRestoreReview"]["modules"][0]
        .as_object_mut()
        .unwrap()
        .remove("sourceAlwaysOn");
    let bad_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bad_address = bad_listener.local_addr().unwrap();
    let raw_status = with_host_authority_scope(
        HostAuthorityContext::read(Uuid::new_v4()),
        schema.execute(
            Request::new(include_str!(
                "../../contracts/graphql/recovery-status.graphql"
            ))
            .variables(async_graphql::Variables::from_json(
                json!({"operationId":operation_id}),
            )),
        ),
    )
    .await;
    assert!(raw_status.errors.is_empty());
    let original_status = raw_status.data.into_json().unwrap();
    let mut wrong_id = original_status.clone();
    wrong_id["backupRecoveryStatus"]["operationId"] = json!(Uuid::new_v4());
    let mut false_authority = original_status;
    false_authority["backupRecoveryStatus"]["servingAuthorized"] = json!(true);
    let replies = Arc::new(vec![
        redirected,
        authorized,
        incomplete,
        wrong_id,
        false_authority,
    ]);
    let bad_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let bad_count = bad_calls.clone();
    let bad_task = tokio::spawn(async move {
        let router = Router::new().route(
            "/api/graphql",
            post(move || {
                let replies = replies.clone();
                let count = bad_count.clone();
                async move {
                    let position = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Json(json!({"data":replies[position]}))
                }
            }),
        );
        axum::serve(bad_listener, router).await.unwrap();
    });
    for _ in 0..3 {
        refused(
            operator_cli(
                binary,
                &format!("http://{bad_address}/api/graphql"),
                TOKEN,
                "restore-review",
                &["--archive-sha256", sha],
            )
            .await,
            "Independent Backup control or native registry is unavailable",
        );
    }
    for _ in 0..2 {
        refused(
            operator_cli(
                binary,
                &format!("http://{bad_address}/api/graphql"),
                TOKEN,
                "recovery-status",
                &["--operation-id", &operation_option],
            )
            .await,
            "Independent Backup recovery history is unavailable or inconsistent",
        );
    }
    assert_eq!(bad_calls.load(std::sync::atomic::Ordering::SeqCst), 5);
    bad_task.abort();

    let refused = cli(binary, &endpoint, "wrong-fixture-token-value", None).await;
    assert!(!refused.status.success());
    assert!(refused.stdout.is_empty());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("Host-global authority required"));
    assert!(!String::from_utf8_lossy(&refused.stderr).contains("wrong-fixture-token-value"));

    // Redirect must not send the sensitive header to another endpoint.
    let redirected = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redirected_address = redirected.local_addr().unwrap();
    let requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = requests.clone();
    let redirected_task = tokio::spawn(async move {
        let target = Router::new().route(
            "/api/graphql",
            post(move || {
                let count = count.clone();
                async move {
                    count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Json(json!({"data":null}))
                }
            }),
        );
        axum::serve(redirected, target).await.unwrap();
    });
    let redirector = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redirector_address = redirector.local_addr().unwrap();
    let target_url = format!("http://{redirected_address}/api/graphql");
    let redirector_task = tokio::spawn(async move {
        let router = Router::new().route(
            "/api/graphql",
            post(move || {
                let target = target_url.clone();
                async move { Redirect::temporary(&target) }
            }),
        );
        axum::serve(redirector, router).await.unwrap();
    });
    let refused = cli(
        binary,
        &format!("http://{redirector_address}/api/graphql"),
        TOKEN,
        None,
    )
    .await;
    assert!(!refused.status.success());
    assert!(refused.stdout.is_empty());
    let denied_mutation = operator_cli(
        binary,
        &format!("http://{redirector_address}/api/graphql"),
        MANAGE_TOKEN,
        "create",
        &[
            "--request-id",
            &Uuid::new_v4().to_string(),
            "--vault-id",
            &Uuid::new_v4().to_string(),
        ],
    )
    .await;
    assert!(!denied_mutation.status.success() && denied_mutation.stdout.is_empty());
    let redirected_review = operator_cli(
        binary,
        &format!("http://{redirector_address}/api/graphql"),
        TOKEN,
        "restore-review",
        &["--archive-sha256", sha],
    )
    .await;
    assert!(!redirected_review.status.success() && redirected_review.stdout.is_empty());
    assert_eq!(requests.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(ledger.archives(None, 100).await.unwrap(), expected);
    assert_eq!(
        ledger.schedule_status().await.unwrap().schedule,
        schedule.schedule
    );
    assert_eq!(
        ledger.schedule_status().await.unwrap().outstanding,
        schedule.outstanding
    );
    ledger.close().await.unwrap();
    task.abort();
    redirected_task.abort();
    redirector_task.abort();
}

use rustok_backup::{ManualCaptureState, graphql::BackupMutation};
use rustok_backup_ports::{
    BackupManualCaptureSettings, BackupManualCaptureStatus, BackupScheduleReceipt,
    BackupScheduleSettings,
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const MANAGE_TOKEN: &str = "fixture-only-operator-manage-token-not-production";
const OTHER_TOKEN: &str = "fixture-only-other-manage-token-not-production";
type ManageSchema = Schema<BackupQuery, BackupMutation, EmptySubscription>;

struct ManageFixture {
    schema: ManageSchema,
    manage: HostAuthorityContext,
    other: HostAuthorityContext,
    read: HostAuthorityContext,
    requests: AtomicUsize,
    lose_create_reply: AtomicBool,
}

async fn managed_graphql(
    State(fixture): State<Arc<ManageFixture>>,
    headers: HeaderMap,
    Json(request): Json<Request>,
) -> impl IntoResponse {
    fixture.requests.fetch_add(1, Ordering::SeqCst);
    let authority = match headers
        .get("x-rustok-host-token")
        .and_then(|v| v.to_str().ok())
    {
        Some(TOKEN) => fixture.read,
        Some(MANAGE_TOKEN) => fixture.manage,
        Some(OTHER_TOKEN) => fixture.other,
        _ => return StatusCode::FORBIDDEN.into_response(),
    };
    let create = request.query.trim()
        == include_str!("../../contracts/graphql/manual-capture-request.graphql").trim();
    let response =
        with_host_authority_scope(Some(authority), fixture.schema.execute(request)).await;
    if create && fixture.lose_create_reply.swap(false, Ordering::SeqCst) {
        assert!(response.errors.is_empty(), "admitted request expected");
        // Only the actual committed response is lost; the owner isn't mocked.
        return StatusCode::BAD_GATEWAY.into_response();
    }
    Json(response).into_response()
}

async fn managed_fixture(actor: Uuid) -> (Arc<ManageFixture>, String, tokio::task::JoinHandle<()>) {
    let fixture = Arc::new(ManageFixture {
        schema: Schema::build(BackupQuery, BackupMutation, EmptySubscription).finish(),
        manage: HostAuthorityContext::manage(actor).unwrap(),
        other: HostAuthorityContext::manage(Uuid::new_v4()).unwrap(),
        read: HostAuthorityContext::read(Uuid::new_v4()).unwrap(),
        requests: AtomicUsize::new(0),
        lose_create_reply: AtomicBool::new(false),
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/api/graphql", post(managed_graphql))
        .with_state(fixture.clone());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (fixture, format!("http://{address}/api/graphql"), task)
}

async fn operator_cli(
    binary: &Path,
    endpoint: &str,
    token: &str,
    name: &str,
    args: &[&str],
) -> std::process::Output {
    let mut cmd = Command::new(binary);
    cmd.kill_on_drop(true)
        .env_clear()
        .env("RUSTOK_BACKUP_HOST_TOKEN", token)
        .env(
            "DATABASE_URL",
            "postgresql://invalid@127.0.0.1:1/unreachable",
        )
        .env("RUSTOK_BACKUP_CONTROL_DATABASE_URL", "unusable-control-db")
        .env("RUSTOK_SETTINGS_JSON", "deliberately-not-json")
        // An explicit connected target is not allowed to inherit an unrelated proxy.
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .args(["backup", name, "--endpoint", endpoint])
        .args(args);
    let result = tokio::time::timeout(std::time::Duration::from_secs(45), cmd.output())
        .await
        .expect("bounded subprocess")
        .expect("stock CLI executable");
    for credential in [TOKEN, MANAGE_TOKEN, OTHER_TOKEN] {
        assert!(!String::from_utf8_lossy(&result.stdout).contains(credential));
        assert!(!String::from_utf8_lossy(&result.stderr).contains(credential));
    }
    result
}

fn decoded<T: serde::de::DeserializeOwned>(output: std::process::Output) -> T {
    assert!(
        output.status.success(),
        "stock CLI failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
fn refused(output: std::process::Output, reason: &str) {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains(reason), "unexpected error: {error}");
    assert!(!error.contains("unusable-control-db"));
}

#[tokio::test]
#[ignore = "requires stock Core CLI and disposable manual-enabled control database"]
async fn stock_cli_manages_schedule_and_exact_manual_requests_without_local_database() {
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_ROUNDTRIP_CI").as_deref(),
        Ok("1")
    );
    let binary = std::env::var("RUSTOK_BACKUP_CLI_BIN").unwrap();
    let binary = Path::new(&binary);
    assert!(binary.is_absolute() && binary.is_file());
    let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    let initial = ledger.schedule_status().await.unwrap();
    let catalog = ledger.archives(None, 100).await.unwrap();
    assert!(initial.outstanding.is_none() && !initial.schedule.as_ref().unwrap().change.enabled);
    let vault = initial.schedule.as_ref().unwrap().change.vault_id;
    let vault_text = vault.to_string();
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_MANUAL_VAULT_ID").unwrap(),
        vault_text
    );
    let actor = Uuid::new_v4();
    let (fixture, endpoint, task) = managed_fixture(actor).await;
    for name in ["manual-settings", "schedule-settings"] {
        refused(
            operator_cli(binary, &endpoint, TOKEN, name, &[]).await,
            "Host-global manage authority required",
        );
    }
    let settings: BackupManualCaptureSettings =
        decoded(operator_cli(binary, &endpoint, MANAGE_TOKEN, "manual-settings", &[]).await);
    assert_eq!(settings.vault_id, vault);
    assert!(!settings.capture_authorized && !settings.restore_authorized);
    let schedule: BackupScheduleSettings =
        decoded(operator_cli(binary, &endpoint, MANAGE_TOKEN, "schedule-settings", &[]).await);
    let old = schedule.schedule.unwrap();
    assert_eq!(
        old.revision,
        initial.schedule.as_ref().unwrap().revision.to_string()
    );
    assert!(schedule.enrolled_vault_ids.contains(&vault));
    let schedule_id = Uuid::new_v4().to_string();
    let due = (initial.observed_epoch + 10800).to_string();
    let change = [
        "--request-id",
        &schedule_id,
        "--expected-revision",
        &old.revision,
        "--enabled",
        "false",
        "--first-due-epoch",
        &due,
        "--interval-hours",
        "48",
        "--vault-id",
        &vault_text,
    ];
    refused(
        operator_cli(binary, &endpoint, TOKEN, "schedule-set", &change).await,
        "Host-global manage authority required",
    );
    let changed: BackupScheduleReceipt =
        decoded(operator_cli(binary, &endpoint, MANAGE_TOKEN, "schedule-set", &change).await);
    assert_eq!(changed.request_id.to_string(), schedule_id);
    assert_eq!(
        changed.schedule.revision,
        (old.revision.parse::<i64>().unwrap() + 1).to_string()
    );
    assert_eq!(changed.schedule.first_due_epoch, due);
    assert!(!changed.schedule.enabled);
    assert_eq!(changed.schedule.interval_hours, 48);
    assert!(!changed.capture_authorized && !changed.restore_authorized);
    assert_eq!(
        decoded::<BackupScheduleReceipt>(
            operator_cli(binary, &endpoint, MANAGE_TOKEN, "schedule-set", &change).await
        ),
        changed
    );
    refused(
        operator_cli(binary, &endpoint, OTHER_TOKEN, "schedule-set", &change).await,
        "conflicts",
    );
    let reviewed = ledger.schedule_status().await.unwrap();
    assert_eq!(reviewed.schedule.as_ref().unwrap().change.actor_id, actor);

    let id = Uuid::new_v4();
    let id_text = id.to_string();
    let create = ["--request-id", &id_text, "--vault-id", &vault_text];
    let exact = ["--request-id", &id_text];
    refused(
        operator_cli(binary, &endpoint, TOKEN, "create", &create).await,
        "Host-global manage authority required",
    );
    refused(
        operator_cli(binary, &endpoint, "wrong-fixture-token", "create", &create).await,
        "Host-global manage authority required",
    );
    assert!(ledger.manual_capture_status(id).await.unwrap().is_none());

    let before = fixture.requests.load(Ordering::SeqCst);
    fixture.lose_create_reply.store(true, Ordering::SeqCst);
    refused(
        operator_cli(binary, &endpoint, MANAGE_TOKEN, "create", &create).await,
        "observe the exact request before retry",
    );
    assert_eq!(
        fixture.requests.load(Ordering::SeqCst),
        before + 1,
        "no automatic transport retry"
    );
    let admitted = ledger.manual_capture_status(id).await.unwrap().unwrap();
    assert_eq!(admitted.intent.actor_id, actor);
    assert_eq!(admitted.intent.vault_id, vault);
    assert_eq!(admitted.state, ManualCaptureState::Pending);
    assert_eq!(admitted.expires_epoch - admitted.accepted_epoch, 300);
    let observed: BackupManualCaptureStatus =
        decoded(operator_cli(binary, &endpoint, MANAGE_TOKEN, "status", &exact).await);
    assert_eq!(observed.request_id, id);
    assert_eq!(observed.vault_id, vault);
    assert_eq!(observed.accepted_epoch, admitted.accepted_epoch.to_string());
    assert_eq!(observed.expires_epoch, admitted.expires_epoch.to_string());
    assert_eq!(observed.state, ManualCaptureState::Pending);
    assert!(observed.claim_id.is_none() && observed.archive_sha256.is_none());
    assert!(!observed.capture_authorized && !observed.restore_authorized);
    assert_eq!(
        decoded::<BackupManualCaptureStatus>(
            operator_cli(binary, &endpoint, MANAGE_TOKEN, "create", &create).await
        ),
        observed
    );
    refused(
        operator_cli(binary, &endpoint, OTHER_TOKEN, "create", &create).await,
        "conflicts",
    );
    let different = Uuid::new_v4().to_string();
    refused(
        operator_cli(
            binary,
            &endpoint,
            MANAGE_TOKEN,
            "create",
            &["--request-id", &different, "--vault-id", &vault_text],
        )
        .await,
        "conflicts",
    );
    refused(
        operator_cli(
            binary,
            &endpoint,
            MANAGE_TOKEN,
            "status",
            &["--request-id", &different],
        )
        .await,
        "not found",
    );
    refused(
        operator_cli(binary, &endpoint, TOKEN, "status", &exact).await,
        "Host-global manage authority required",
    );
    refused(
        operator_cli(binary, &endpoint, TOKEN, "cancel", &exact).await,
        "Host-global manage authority required",
    );
    let cancelled: BackupManualCaptureStatus =
        decoded(operator_cli(binary, &endpoint, MANAGE_TOKEN, "cancel", &exact).await);
    assert_eq!(cancelled.state, ManualCaptureState::Cancelled);
    assert_eq!(cancelled.accepted_epoch, observed.accepted_epoch);
    assert_eq!(cancelled.expires_epoch, observed.expires_epoch);
    assert_eq!(
        decoded::<BackupManualCaptureStatus>(
            operator_cli(binary, &endpoint, MANAGE_TOKEN, "create", &create).await
        ),
        cancelled
    );
    assert_eq!(
        decoded::<BackupManualCaptureStatus>(
            operator_cli(binary, &endpoint, MANAGE_TOKEN, "cancel", &exact).await
        ),
        cancelled
    );
    refused(
        operator_cli(binary, &endpoint, OTHER_TOKEN, "cancel", &exact).await,
        "conflicts",
    );
    assert_eq!(
        ledger
            .manual_capture_status(id)
            .await
            .unwrap()
            .unwrap()
            .cancelled_by,
        Some(actor)
    );
    let final_state = ledger.schedule_status().await.unwrap();
    assert_eq!(final_state.schedule, reviewed.schedule);
    assert_eq!(final_state.outstanding, initial.outstanding);
    assert_eq!(final_state.due_epoch, reviewed.due_epoch);
    assert_eq!(ledger.archives(None, 100).await.unwrap(), catalog);
    assert!(ledger.pending_manual_capture().await.unwrap().is_none());
    ledger.close().await.unwrap();
    task.abort();
}

#[tokio::test]
#[ignore = "requires stock Core CLI and actual published manual archive from physical roundtrip"]
async fn stock_cli_observes_exact_published_manual_backup_without_admission_enabled() {
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_ROUNDTRIP_CI").as_deref(),
        Ok("1")
    );
    let binary = std::env::var("RUSTOK_BACKUP_CLI_BIN").unwrap();
    let binary = Path::new(&binary);
    let id: Uuid = std::env::var("RUSTOK_BACKUP_CLI_PUBLISHED_ID")
        .unwrap()
        .parse()
        .unwrap();
    assert!(std::env::var("RUSTOK_BACKUP_MANUAL_VAULT_ID").is_err());
    let ledger = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    let record = ledger.manual_capture_status(id).await.unwrap().unwrap();
    assert_eq!(record.state, ManualCaptureState::Published);
    let (_, endpoint, task) = managed_fixture(Uuid::new_v4()).await;
    let id_text = id.to_string();
    let exact = ["--request-id", &id_text];
    let status: BackupManualCaptureStatus =
        decoded(operator_cli(binary, &endpoint, MANAGE_TOKEN, "status", &exact).await);
    assert_eq!(status.request_id, id);
    assert_eq!(status.state, ManualCaptureState::Published);
    assert_eq!(status.vault_id, record.intent.vault_id);
    assert_eq!(status.archive_sha256, record.archive_sha256);
    assert_eq!(status.claim_id, record.claim_id);
    assert!(!status.capture_authorized && !status.restore_authorized);
    refused(
        operator_cli(binary, &endpoint, MANAGE_TOKEN, "manual-settings", &[]).await,
        "unavailable",
    );
    refused(
        operator_cli(binary, &endpoint, MANAGE_TOKEN, "cancel", &exact).await,
        "conflicts",
    );
    assert_eq!(
        ledger.manual_capture_status(id).await.unwrap(),
        Some(record)
    );
    ledger.close().await.unwrap();
    task.abort();
}
