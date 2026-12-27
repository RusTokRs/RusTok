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
    let schema = Arc::new(Schema::build(BackupQuery, EmptyMutation, EmptySubscription).finish());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = Router::new()
        .route("/api/graphql", post(graphql))
        .with_state(schema);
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
