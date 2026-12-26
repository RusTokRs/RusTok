//! Exercise compatible restarts and incompatible release rehearsals with
//! records created and read through the real Digital Case HTTP API.
use super::*;
use serde::{Deserialize, Serialize};

const CHANNEL_MIGRATION: &str = "m20261214_000023_bind_legacy_shop_routes_to_default_channel";
const SLUG: &str = "native-update-test";
const NAME: &str = "Created on the predecessor";
const SUCCESSOR_NAME: &str = "Created on the successor";

#[derive(Serialize, Deserialize)]
struct Account {
    id: uuid::Uuid,
    email: String,
    password: String,
    name: String,
}

pub(in super::super) fn with_version_migration() -> bool {
    std::env::var_os("RUSTOK_NATIVE_STOCK_VERSION_MIGRATION").is_some()
}

fn version_migration_name() -> String {
    let name = std::env::var("RUSTOK_NATIVE_STOCK_VERSION_MIGRATION")
        .expect("version migration fixture must name its added executable migration");
    if name == "1" {
        CHANNEL_MIGRATION.to_owned()
    } else {
        assert!(
            name.starts_with('m')
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'),
            "version migration fixture needs a canonical migration identity"
        );
        name
    }
}

async fn version_applied(db: &DatabaseConnection) -> bool {
    let migration = version_migration_name();
    migration_journal(db)
        .await
        .iter()
        .any(|(name, _)| name == &migration)
}

pub(in super::super) async fn record_compatible_release_evidence(
    db: &DatabaseConnection,
    fixture: &SuccessorBootFixture,
) {
    assert!(
        !with_version_migration(),
        "incompatible rehearsal must block maintenance"
    );
    assert!(fixture.endpoint.path().starts_with("/native_boot_test_"));
    let plan = json!({
        "database": fixture.endpoint.path(),
        "artifact_digest": fixture.artifact_digest,
        "migration_journal": migration_journal(db).await,
    });
    std::fs::write(
        fixture.config.path().join("release-migration.json"),
        rustok_api::manifest_hash::canonical_json_bytes(&plan).unwrap(),
    )
    .unwrap();
}

pub(super) async fn register_predecessor_account(
    db: &DatabaseConnection,
    fixture: &SuccessorBootFixture,
    port: u16,
) {
    if with_version_migration() {
        assert!(!version_applied(db).await);
    }
    // Only the empty tenant fixture is seeded. The account itself must be
    // created by the old host, not written directly into owner tables.
    let tenant = uuid::Uuid::new_v4();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO public.tenants (id, name, slug) VALUES ($1, $2, $3)",
        [tenant.into(), "Native Update Test".into(), SLUG.into()],
    ))
    .await
    .unwrap();
    db.execute_raw(Statement::from_sql_and_values(
        DbBackend::Postgres,
        "INSERT INTO public.tenant_locales (id, tenant_id, locale, name, native_name, is_default)
         VALUES ($1, $2, 'en', 'English', 'English', true)",
        [uuid::Uuid::new_v4().into(), tenant.into()],
    ))
    .await
    .unwrap();

    let account = register(port, NAME).await;
    std::fs::write(
        fixture.config.path().join("update-account.json"),
        serde_json::to_vec(&account).unwrap(),
    )
    .unwrap();
}

async fn register(port: u16, name: &str) -> Account {
    let mut account = Account {
        id: uuid::Uuid::nil(),
        email: format!("native-{}@example.invalid", uuid::Uuid::new_v4().simple()),
        password: format!("Fixture-Aa1!{}", uuid::Uuid::new_v4().simple()),
        name: name.to_owned(),
    };
    let client = client();
    let response = client
        .post(format!("http://127.0.0.1:{port}/api/auth/register"))
        .header("x-tenant-slug", SLUG)
        .json(&json!({"email": account.email, "password": account.password, "name": account.name}))
        .send()
        .await
        .unwrap();
    let result = response_json(response, "fixture account registration").await;
    account.id = serde_json::from_value(result["user"]["id"].clone()).unwrap();
    assert!(!account.id.is_nil());
    assert_eq!(result["user"]["name"], account.name);
    load_account(
        &client,
        port,
        &account,
        result["access_token"].as_str().unwrap(),
    )
    .await;
    account
}

pub(super) async fn verify_account(fixture: &SuccessorBootFixture, port: u16) {
    let account: Account = serde_json::from_slice(
        &std::fs::read(fixture.config.path().join("update-account.json")).unwrap(),
    )
    .unwrap();
    login_and_read(port, &account).await;
}

pub(super) async fn verify_source_after_denied_update(fixture: &SuccessorBootFixture, port: u16) {
    verify_account(fixture, port).await;
    let written = register(port, "Created after rejected maintenance").await;
    login_and_read(port, &written).await;
}

async fn login_and_read(port: u16, account: &Account) {
    let client = client();
    let response = client
        .post(format!("http://127.0.0.1:{port}/api/auth/login"))
        .header("x-tenant-slug", SLUG)
        .json(&json!({"email": account.email, "password": account.password}))
        .send()
        .await
        .unwrap();
    let result = response_json(response, "successor login").await;
    load_account(
        &client,
        port,
        account,
        result["access_token"].as_str().unwrap(),
    )
    .await;
}

/// Exercise the exact retained predecessor on a restored, disposable
/// database *before* asking the maintenance signer to authorize stop.
pub(super) async fn rehearse_before_maintenance(
    db: &DatabaseConnection,
    fixture: &SuccessorBootFixture,
    rehearsal: &rustok_test_utils::postgres_fixture::PostgresDatabase,
    predecessor: &Path,
    backup: &Path,
) -> (Value, String, String, bool) {
    assert!(fixture.endpoint.path().starts_with("/native_boot_test_"));
    let endpoint = url::Url::parse(rehearsal.url()).unwrap();
    assert!(endpoint.path().starts_with("/native_boot_test_rehearsal_"));
    assert!(
        fixture.endpoint != endpoint,
        "rehearsal must not target the source database"
    );
    let source_journal = migration_journal(db).await;
    let pg_dump = PathBuf::from(std::env::var_os("RUSTOK_NATIVE_STOCK_TEST_PG_DUMP").unwrap());
    let mut command = Command::new(pg_dump.with_file_name("pg_restore"));
    command
        .env_clear()
        .args(["--exit-on-error", "--dbname", endpoint.as_str()])
        .arg(backup)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let restore = rehearsal.spawn_child(&mut command).unwrap();
    let restore = tokio::time::timeout(
        Duration::from_secs(180),
        restore.wait_with_output_bounded(1024 * 1024),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        restore.status.success(),
        "isolated rehearsal restore failed"
    );
    let clone = rehearsal.connection();
    assert_eq!(
        migration_journal(&clone).await,
        source_journal,
        "restored rehearsal must preserve the exact original journal"
    );
    let target = clone.query_one_raw(Statement::from_string(
        DbBackend::Postgres,
        "SELECT c.system_identifier::text, d.oid::bigint AS database_oid, d.datname::text AS database_name,
            pg_catalog.host(pg_catalog.inet_server_addr()) AS server_address, pg_catalog.inet_server_port() AS server_port
         FROM pg_catalog.pg_control_system() AS c
         JOIN pg_catalog.pg_database AS d ON d.datname = pg_catalog.current_database()",
    )).await.unwrap().unwrap();
    let target = json!({
        "system_identifier": target.try_get::<String>("", "system_identifier").unwrap(),
        "database_oid": target.try_get::<i64>("", "database_oid").unwrap(),
        "database_name": target.try_get::<String>("", "database_name").unwrap(),
        "server_address": target.try_get::<String>("", "server_address").unwrap(),
        "server_port": target.try_get::<i32>("", "server_port").unwrap(),
    });
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    if with_version_migration() {
        assert!(!version_applied(&clone).await);
        let migrator = spawn_fixture_host(fixture, rehearsal, &fixture.binary, port, true);
        wait_for_fixture_ready(port, &migrator).await;
        stop_fixture_host(migrator).await;
        assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
        assert!(version_applied(&clone).await);
        assert!(
            !version_applied(db).await,
            "migration leaked out of the rehearsal"
        );
    }
    let journal = migration_journal(&clone).await;
    if with_version_migration() {
        let migration = version_migration_name();
        assert_eq!(
            journal.len(),
            source_journal.len() + 1,
            "the fixture must exercise exactly one new executable migration"
        );
        assert_eq!(
            journal
                .iter()
                .filter(|(name, _)| name != &migration)
                .cloned()
                .collect::<Vec<_>>(),
            source_journal,
            "the successor must not rewrite or remove prior migration rows"
        );
    } else {
        assert_eq!(journal, source_journal);
    }
    let journal_digest =
        digest(&rustok_api::manifest_hash::canonical_json_bytes(&journal).unwrap());
    let old = spawn_fixture_host(fixture, rehearsal, predecessor, port, false);
    let (compatible, read_write) = if with_version_migration() {
        let control = old.take_stdin().await.unwrap();
        let output = tokio::time::timeout(
            Duration::from_secs(12),
            old.wait_with_output_bounded(4 * 1024 * 1024),
        )
        .await
        .expect("the unmodified old build must reject the expanded journal")
        .unwrap();
        drop(control);
        // Managed hosts deliberately redact the underlying schema error.
        // The same executable already served the source journal successfully;
        // the exact single added row plus this typed startup stage proves
        // refusal at schema readiness, not a random crash or missing config.
        let stage = rustok_runtime::ManagedCoreStartupStage::SchemaReadiness;
        let failure = rustok_runtime::ManagedCoreStartupFailure { stage };
        assert_eq!(
            output.status.code(),
            Some(i32::from(stage.exit_code())),
            "the retained host must fail at schema readiness"
        );
        assert!(String::from_utf8_lossy(&output.stderr).contains(&failure.to_string()));
        assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
        (
            false,
            json!({
                "result": "incompatible_migration_inventory",
                "startup_stage": stage.label(),
                "exit_code": stage.exit_code(),
            }),
        )
    } else {
        wait_for_fixture_ready(port, &old).await;
        verify_account(fixture, port).await;
        let written = register(port, "Created on isolated rollback rehearsal").await;
        login_and_read(port, &written).await;
        stop_fixture_host(old).await;
        (
            true,
            json!({"rehearsal_record_id": written.id, "login_and_read_after_write": true}),
        )
    };
    assert_eq!(
        migration_journal(&clone).await,
        journal,
        "the old build must not edit the journal"
    );
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    assert_eq!(
        migration_journal(db).await,
        source_journal,
        "isolated rehearsal must not change the live source journal"
    );
    // The group keeps both stores until native owner settlement, not just
    // until this rehearsal's host has exited.
    let evidence = digest(&rustok_api::manifest_hash::canonical_json_bytes(&read_write).unwrap());
    (target, journal_digest, evidence, compatible)
}

fn spawn_fixture_host(
    fixture: &SuccessorBootFixture,
    database: &rustok_test_utils::postgres_fixture::PostgresDatabase,
    binary: &Path,
    port: u16,
    migrate: bool,
) -> rustok_test_utils::postgres_fixture::PostgresChild {
    let mut command = fixture.runtime_command_for(binary);
    command
        .arg("native-managed")
        .env("RUSTOK_PORT", port.to_string())
        .env("DATABASE_URL", database.url())
        .env(
            "DATABASE_AUTO_MIGRATE",
            if migrate { "true" } else { "false" },
        );
    database.spawn_child(&mut command).unwrap()
}

async fn wait_for_fixture_ready(
    port: u16,
    child: &rustok_test_utils::postgres_fixture::PostgresChild,
) {
    let http = client();
    let url = format!("http://127.0.0.1:{port}/health/ready");
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            assert!(
                child.try_wait().await.unwrap().is_none(),
                "rehearsal host exited before readiness"
            );
            if let Ok(reply) = http.get(&url).send().await
                && reply.status().is_success()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
    })
    .await
    .unwrap();
}

async fn stop_fixture_host(child: rustok_test_utils::postgres_fixture::PostgresChild) {
    drop(child.take_stdin().await.unwrap());
    let output = tokio::time::timeout(
        Duration::from_secs(15),
        child.wait_with_output_bounded(4 * 1024 * 1024),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(output.status.success());
}

#[derive(Serialize, Deserialize)]
struct PredecessorBaseline {
    artifact_digest: String,
    readiness: String,
}

pub(super) async fn record_predecessor_baseline(
    fixture: &SuccessorBootFixture,
    port: u16,
    artifact_digest: &str,
) {
    let baseline = PredecessorBaseline {
        artifact_digest: artifact_digest.to_owned(),
        readiness: serving_readiness(port).await,
    };
    std::fs::write(
        fixture.config.path().join("retained-predecessor.json"),
        serde_json::to_vec(&baseline).unwrap(),
    )
    .unwrap();
}

async fn serving_readiness(port: u16) -> String {
    let response = client()
        .get(format!("http://127.0.0.1:{port}/health/ready"))
        .send()
        .await
        .unwrap();
    let body = response_json(response, "retained predecessor readiness").await;
    let status = body["status"].as_str().unwrap();
    assert!(
        matches!(status, "ok" | "degraded"),
        "unexpected readiness: {body}"
    );
    status.to_owned()
}

/// Capture live data after cutover; check it against the same physical test
/// database after the supervisor has stopped the successor and closed ingress.
pub(super) struct RetainedPredecessorProbe {
    successor_account: Account,
    journal: Vec<(String, i64)>,
}

impl RetainedPredecessorProbe {
    pub(super) async fn capture(db: &DatabaseConnection, port: u16) -> Self {
        assert!(
            !with_version_migration(),
            "the expanded journal fails maintenance"
        );
        Self {
            successor_account: register(port, SUCCESSOR_NAME).await,
            journal: migration_journal(db).await,
        }
    }

    /// Verify data on the actual retained managed PID after Recovery
    /// activation, without starting a second ordinary host.
    pub(super) async fn verify_active_recovery(
        &self,
        db: &DatabaseConnection,
        fixture: &SuccessorBootFixture,
        port: u16,
    ) {
        assert_eq!(migration_journal(db).await, self.journal);
        verify_account(fixture, port).await;
        login_and_read(port, &self.successor_account).await;
        let recovered = register(port, "Created on the managed Recovery").await;
        login_and_read(port, &recovered).await;
        assert_eq!(migration_journal(db).await, self.journal);
    }

    pub(super) async fn verify_after_shutdown(
        self,
        db: &DatabaseConnection,
        fixture: &SuccessorBootFixture,
        predecessor: &Path,
        old_ingress_port: u16,
    ) {
        assert_eq!(fixture.endpoint.host_str(), Some("127.0.0.1"));
        assert!(fixture.endpoint.path().starts_with("/native_boot_test_"));
        let baseline: PredecessorBaseline = serde_json::from_slice(
            &std::fs::read(fixture.config.path().join("retained-predecessor.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(file_digest(predecessor), baseline.artifact_digest);
        assert_ne!(baseline.artifact_digest, fixture.artifact_digest);
        assert_eq!(migration_journal(db).await, self.journal);
        let activation = load_rollout_state(db, false).await.unwrap();
        let release = load_release_state(db, false).await.unwrap();
        let observed = load_rollout(db, activation.observed_id.unwrap(), false)
            .await
            .unwrap();
        assert_eq!(
            observed.status,
            ModuleStaticDistributionRolloutStatus::Converged
        );

        // This is not owner-controlled recovery: only the disposable test
        // starts the predecessor, and the owner must not observe a cutover.
        let old = spawn_fixture_host(fixture, &fixture.database, predecessor, fixture.port, false);
        wait_for_fixture_ready(fixture.port, &old).await;
        let readiness = serving_readiness(fixture.port).await;
        assert_eq!(
            readiness, baseline.readiness,
            "predecessor readiness changed after cutover"
        );
        verify_account(fixture, fixture.port).await;
        login_and_read(fixture.port, &self.successor_account).await;
        let recovered = register(fixture.port, "Created after predecessor restart").await;
        login_and_read(fixture.port, &recovered).await;
        assert!(
            TcpStream::connect(("127.0.0.1", old_ingress_port))
                .await
                .is_err()
        );
        stop_fixture_host(old).await;
        assert!(
            TcpStream::connect(("127.0.0.1", fixture.port))
                .await
                .is_err()
        );
        assert_eq!(migration_journal(db).await, self.journal);
        assert_eq!(load_rollout_state(db, false).await.unwrap(), activation);
        assert_eq!(load_release_state(db, false).await.unwrap(), release);
        emit_stock_evidence(format_args!(
            "PASS: retained artifact returned {readiness}, read both versions' accounts, wrote a new account and left journal and owner state unchanged"
        ));
    }
}

pub(super) async fn migration_journal(db: &DatabaseConnection) -> Vec<(String, i64)> {
    rustok_core::migrations::observe_postgres_migration_journal(db)
        .await
        .unwrap()
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()
        .unwrap()
}

async fn load_account(client: &reqwest::Client, port: u16, expected: &Account, token: &str) {
    let response = client
        .get(format!("http://127.0.0.1:{port}/api/auth/me"))
        .header("x-tenant-slug", SLUG)
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    let user = response_json(response, "account read").await;
    assert_eq!(user["id"], serde_json::to_value(expected.id).unwrap());
    assert_eq!(user["email"], expected.email);
    assert_eq!(user["name"], expected.name);
}

async fn response_json(response: reqwest::Response, operation: &str) -> Value {
    let status = response.status();
    if !status.is_success() {
        let body: Value = response.json().await.unwrap_or(Value::Null);
        panic!(
            "{operation} failed with {status}: {:?}",
            body.get("message")
        );
    }
    response.json().await.unwrap()
}
