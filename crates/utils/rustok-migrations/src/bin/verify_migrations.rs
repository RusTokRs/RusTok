#![allow(clippy::print_stdout)]

//! Disposable verification runner. Destructive production migration commands
//! remain unavailable in rustok-migrate.

use rustok_migrations::verification::{
    APPLIED_STEP_PREFIX, ComparisonReport, DatabaseSnapshot, bootstrap, compare,
    compare_fresh_install, observe_database,
};
use sea_orm_migration::sea_orm::{
    ConnectionTrait, Database, DatabaseConnection, DbBackend, Statement,
    entity::prelude::DateTimeWithTimeZone,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap, error::Error, fs, io::Write, path::Path, process::Stdio, time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command, time::timeout};
use url::Url;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[tokio::main]
async fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args
        .next()
        .ok_or("use fresh or compare; --help shows arguments")?;
    if command == "--help" || command == "-h" {
        println!(
            "verify-migrations fresh --admin-url-env ENV --reference-runner FILE --candidate-runner FILE --reference-root DIR --candidate-root DIR --reference-plan FILE --candidate-plan FILE --pg-dump FILE --output FILE"
        );
        println!(
            "verify-migrations compare --reference-url-env ENV --candidate-url-env ENV --reference-plan FILE --candidate-plan FILE --pg-dump FILE --output FILE --quiescent [--reference-through MIGRATION --candidate-through MIGRATION]"
        );
        return Ok(());
    }
    if command != "fresh" && command != "compare" {
        return Err("expected fresh or compare".into());
    }
    let mut options = BTreeMap::new();
    let mut quiescent = false;
    while let Some(arg) = args.next() {
        if arg == "--quiescent" {
            if quiescent {
                return Err("duplicate --quiescent".into());
            }
            quiescent = true;
        } else {
            let allowed = match command.as_str() {
                "fresh" => [
                    "--admin-url-env",
                    "--reference-runner",
                    "--candidate-runner",
                    "--reference-root",
                    "--candidate-root",
                    "--reference-plan",
                    "--candidate-plan",
                    "--pg-dump",
                    "--output",
                ]
                .as_slice(),
                _ => [
                    "--reference-url-env",
                    "--candidate-url-env",
                    "--reference-plan",
                    "--candidate-plan",
                    "--reference-through",
                    "--candidate-through",
                    "--pg-dump",
                    "--output",
                ]
                .as_slice(),
            };
            if !allowed.contains(&arg.as_str()) {
                return Err(format!("unknown argument {arg}").into());
            }
            let value = args
                .next()
                .ok_or_else(|| format!("{arg} requires a value"))?;
            if options.insert(arg.clone(), value).is_some() {
                return Err(format!("duplicate {arg}").into());
            }
        }
    }
    let get = |name: &str| {
        options
            .get(name)
            .map(String::as_str)
            .ok_or_else(|| format!("{name} is required"))
    };
    let output = Path::new(get("--output")?);
    if output.exists() {
        return Err("output already exists; choose a new report path".into());
    }
    let checkpoints = match (
        options.get("--reference-through"),
        options.get("--candidate-through"),
    ) {
        (Some(reference), Some(candidate)) => Some((reference.as_str(), candidate.as_str())),
        (None, None) => None,
        _ => {
            return Err("--reference-through and --candidate-through must be used together".into());
        }
    };
    let reference_bytes = fs::read(get("--reference-plan")?)?;
    let candidate_bytes = fs::read(get("--candidate-plan")?)?;
    let reference_plan = read_plan(
        &reference_bytes,
        checkpoints.map(|(reference, _)| reference),
    )?;
    let candidate_plan = read_plan(
        &candidate_bytes,
        checkpoints.map(|(_, candidate)| candidate),
    )?;
    let pg_dump = Path::new(get("--pg-dump")?);
    let mut provenance = BTreeMap::new();
    for name in ["--reference-runner", "--candidate-runner", "--pg-dump"] {
        if let Some(path) = options.get(name) {
            provenance.insert(
                name.trim_start_matches("--").to_string(),
                file_digest(Path::new(path))?,
            );
        }
    }
    provenance.insert(
        "reference-plan".into(),
        hex::encode(Sha256::digest(&reference_bytes)),
    );
    provenance.insert(
        "candidate-plan".into(),
        hex::encode(Sha256::digest(&candidate_bytes)),
    );
    let report = if command == "fresh" {
        let admin_url = std::env::var(get("--admin-url-env")?)
            .map_err(|_| "admin URL environment variable is missing")?;
        fresh(
            &admin_url,
            Path::new(get("--reference-runner")?),
            Path::new(get("--candidate-runner")?),
            Path::new(get("--reference-root")?),
            Path::new(get("--candidate-root")?),
            &reference_plan,
            &candidate_plan,
            pg_dump,
        )
        .await?
    } else {
        if !quiescent {
            return Err(
                "compare requires --quiescent: stop all fixture writers before observation".into(),
            );
        }
        let reference_url = std::env::var(get("--reference-url-env")?)
            .map_err(|_| "reference URL environment variable is missing")?;
        let candidate_url = std::env::var(get("--candidate-url-env")?)
            .map_err(|_| "candidate URL environment variable is missing")?;
        compare_urls(
            &reference_url,
            &candidate_url,
            &reference_plan,
            &candidate_plan,
            pg_dump,
        )
        .await?
    };
    for name in [
        "--reference-plan",
        "--candidate-plan",
        "--reference-runner",
        "--candidate-runner",
        "--pg-dump",
    ] {
        if let Some(path) = options.get(name) {
            if provenance[name.trim_start_matches("--")] != file_digest(Path::new(path))? {
                return Err(
                    format!("{name} changed during verification; evidence is stale").into(),
                );
            }
        }
    }
    let mut artifact =
        serde_json::json!({ "schema_version": 1, "report": report, "input_sha256": provenance });
    if let Some((reference, candidate)) = checkpoints {
        artifact["checkpoints"] = serde_json::json!({
            "reference": { "through": reference, "migration_count": reference_plan.len() },
            "candidate": { "through": candidate, "migration_count": candidate_plan.len() },
        });
    }
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)?;
    file.write_all(serde_json::to_string_pretty(&artifact)?.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    println!(
        "{}: report {}",
        if report.equivalent {
            "observed results match"
        } else {
            "observed results differ"
        },
        output.display()
    );
    if !report.equivalent {
        return Err("migration results differ; inspect report differences".into());
    }
    Ok(())
}

fn read_plan(bytes: &[u8], through: Option<&str>) -> Result<Vec<String>> {
    let value: serde_json::Value = serde_json::from_slice(bytes)?;
    if value.get("schema_version").and_then(|v| v.as_u64()) != Some(1) {
        return Err("unsupported migration plan version".into());
    }
    let mut migrations: Vec<String> = serde_json::from_value(
        value
            .get("migrations")
            .ok_or("plan migrations missing")?
            .clone(),
    )?;
    rustok_migrations::verification::validate_journal(&migrations, &migrations)?;
    if let Some(through) = through {
        let index = migrations
            .iter()
            .position(|migration| migration == through)
            .ok_or_else(|| format!("checkpoint migration {through:?} is missing from its plan"))?;
        migrations.truncate(index + 1);
    }
    Ok(migrations)
}

async fn compare_urls(
    reference_url: &str,
    candidate_url: &str,
    reference_plan: &[String],
    candidate_plan: &[String],
    pg_dump: &Path,
) -> Result<ComparisonReport> {
    let reference = Database::connect(reference_url)
        .await
        .map_err(|_| "cannot connect to reference fixture")?;
    let candidate = Database::connect(candidate_url)
        .await
        .map_err(|_| "cannot connect to candidate fixture")?;
    let result = async {
        let original = observe_database(&reference, reference_url, pg_dump).await?;
        let proposed = observe_database(&candidate, candidate_url, pg_dump).await?;
        Ok(compare(
            &original,
            &proposed,
            reference_plan,
            candidate_plan,
        )?)
    }
    .await;
    let close_reference = reference.close().await;
    let close_candidate = candidate.close().await;
    close_reference?;
    close_candidate?;
    result
}

#[allow(clippy::too_many_arguments)]
async fn fresh(
    admin_url: &str,
    reference_runner: &Path,
    candidate_runner: &Path,
    reference_root: &Path,
    candidate_root: &Path,
    reference_plan: &[String],
    candidate_plan: &[String],
    pg_dump: &Path,
) -> Result<ComparisonReport> {
    let admin = Database::connect(admin_url)
        .await
        .map_err(|_| "cannot connect to verification administrator")?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let role = format!("rustok_verify_{id}");
    let name = format!("rustok_fixture_{id}");
    let result = async {
        // Recreate both identities between executions. The role name is stable
        // for comparing ownership and ACLs, but its settings, grants and
        // credentials start clean on each side. The candidate DB does not exist
        // while the original chain runs.
        let (original, original_window) = observe_fresh(
            &admin,
            admin_url,
            &role,
            &name,
            reference_runner,
            reference_root,
            reference_plan,
            pg_dump,
        )
        .await?;
        let (proposed, proposed_window) = observe_fresh(
            &admin,
            admin_url,
            &role,
            &name,
            candidate_runner,
            candidate_root,
            candidate_plan,
            pg_dump,
        )
        .await?;
        Ok(compare_fresh_install(
            (&original, &original_window),
            (&proposed, &proposed_window),
            reference_plan,
            candidate_plan,
        )?)
    }
    .await;
    let close = admin.close().await;
    match (result, close) {
        (result, Err(error)) => {
            Err(format!("verification result: {result:?}; administrator close: {error}").into())
        }
        (result, Ok(())) => result,
    }
}

#[allow(clippy::too_many_arguments)]
async fn observe_fresh(
    admin: &DatabaseConnection,
    admin_url: &str,
    role: &str,
    name: &str,
    runner: &Path,
    root: &Path,
    plan: &[String],
    pg_dump: &Path,
) -> Result<(DatabaseSnapshot, bootstrap::InstallWindow)> {
    let password = uuid::Uuid::new_v4().simple().to_string();
    let url = fixture_url(admin_url, role, &password, name)?;
    // All interpolated identifiers and the password are generated UUIDs.
    admin.execute_unprepared(&format!("CREATE ROLE {role} LOGIN PASSWORD '{password}' NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS")).await?;
    let mut created_database = false;
    let result = async {
        admin
            .execute_unprepared(&format!(
                "CREATE DATABASE {name} OWNER {role} TEMPLATE template0 ENCODING 'UTF8'"
            ))
            .await?;
        created_database = true;
        admin
            .execute_unprepared(&format!("REVOKE CONNECT ON DATABASE {name} FROM PUBLIC"))
            .await?;
        let start = database_clock(admin).await?;
        run_migrator(runner, root, &url, plan).await?;
        let window = bootstrap::InstallWindow::new(start, database_clock(admin).await?)?;
        let db = Database::connect(&url)
            .await
            .map_err(|_| "cannot connect to migrated fixture")?;
        let snapshot = observe_database(&db, &url, pg_dump).await;
        db.close().await?;
        Ok((snapshot?, window))
    }
    .await;
    let cleanup = cleanup(admin, created_database.then_some(name), role).await;
    match (result, cleanup) {
        (result, Ok(())) => result,
        (result, Err(error)) => Err(format!(
            "verification error: {:?}; cleanup failed: {error}",
            result.err()
        )
        .into()),
    }
}

async fn database_clock(admin: &DatabaseConnection) -> Result<DateTimeWithTimeZone> {
    let row = admin
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            "SELECT pg_catalog.clock_timestamp() AS now",
        ))
        .await?
        .ok_or("PostgreSQL clock result is missing")?;
    Ok(row.try_get("", "now")?)
}

async fn cleanup(admin: &DatabaseConnection, database: Option<&str>, role: &str) -> Result<()> {
    let mut failures = Vec::new();
    if let Some(name) = database
        && let Err(error) = admin
            .execute_unprepared(&format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))
            .await
    {
        failures.push(format!("{name}: {error}"));
    }
    if let Err(error) = admin
        .execute_unprepared(&format!("DROP ROLE IF EXISTS {role}"))
        .await
    {
        failures.push(format!("{role}: {error}"));
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; ").into())
    }
}

fn fixture_url(admin_url: &str, role: &str, password: &str, database: &str) -> Result<String> {
    let mut url = Url::parse(admin_url).map_err(|_| "administrator URL is invalid")?;
    if !matches!(url.scheme(), "postgres" | "postgresql") {
        return Err("PostgreSQL URL is required".into());
    }
    // Query credentials/options could override the substituted fixture identity.
    if url.query().is_some() || url.fragment().is_some() {
        return Err("verification admin URL must not contain query options or a fragment".into());
    }
    url.set_username(role)
        .map_err(|_| "cannot set fixture role")?;
    url.set_password(Some(password))
        .map_err(|_| "cannot set fixture password")?;
    url.set_path(&format!("/{database}"));
    Ok(url.into())
}

fn file_digest(path: &Path) -> Result<String> {
    use std::io::Read;
    let mut file = fs::File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(hex::encode(digest.finalize()))
}

fn verify_step_trace(output: &[u8], plan: &[String]) -> Result<()> {
    let output = std::str::from_utf8(output)?;
    let confirmed = output
        .lines()
        .filter_map(|line| line.strip_prefix(APPLIED_STEP_PREFIX));
    if !confirmed.eq(plan.iter().map(String::as_str)) {
        return Err("runner step confirmations are missing or out of order; rebuild both runners with stepwise verification support".into());
    }
    Ok(())
}

async fn run_migrator(
    binary: &Path,
    source_root: &Path,
    database_url: &str,
    plan: &[String],
) -> Result<()> {
    const MAX_TRACE_BYTES: u64 = 1024 * 1024;
    for operation in ["up", "status"] {
        let mut command = Command::new(binary);
        command
            .arg(operation)
            .current_dir(source_root)
            .env_clear()
            .env("DATABASE_URL", database_url)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        for key in [
            "PATH",
            "SystemRoot",
            "WINDIR",
            "TEMP",
            "TMP",
            "LD_LIBRARY_PATH",
            "DYLD_LIBRARY_PATH",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let mut child = command.spawn()?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or("runner stdout is missing")?
            .take(MAX_TRACE_BYTES + 1);
        let mut output = Vec::new();
        let completed = timeout(Duration::from_secs(300), async {
            if stdout.read_to_end(&mut output).await? as u64 > MAX_TRACE_BYTES {
                return Err("migration runner output exceeded its limit".into());
            }
            if !child.wait().await?.success() {
                return Err(format!("migration runner {operation} failed").into());
            }
            Ok::<_, Box<dyn Error>>(())
        })
        .await;
        match completed {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                child.kill().await?;
                return Err(error);
            }
            Err(_) => {
                child.kill().await?;
                return Err(format!("migration runner {operation} exceeded five minutes").into());
            }
        }
        if operation == "up" {
            verify_step_trace(&output, plan)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_uses_inclusive_prefix_of_validated_plan() -> Result<()> {
        let plan = br#"{"schema_version":1,"migrations":["first","second","third"]}"#;
        assert_eq!(read_plan(plan, Some("second"))?, ["first", "second"]);
        assert_eq!(read_plan(plan, None)?, ["first", "second", "third"]);
        assert_eq!(read_plan(plan, Some("first"))?, ["first"]);
        assert!(read_plan(plan, Some("unknown")).is_err());
        assert!(read_plan(plan, Some("")).is_err());

        let invalid = br#"{"schema_version":1,"migrations":["first","repeat","repeat"]}"#;
        assert!(read_plan(invalid, Some("first")).is_err());
        Ok(())
    }

    #[test]
    fn rejects_missing_duplicate_and_reordered_confirmations() {
        let plan = vec!["first".into(), "second".into()];
        assert!(
            verify_step_trace(
                b"confirmed migration: first\r\nconfirmed migration: second\r\n",
                &plan
            )
            .is_ok()
        );
        for output in [
            "all migrations are applied\n",
            "confirmed migration: first\n",
            "confirmed migration: second\nconfirmed migration: first\n",
            "confirmed migration: first\nconfirmed migration: first\nconfirmed migration: second\n",
        ] {
            assert!(verify_step_trace(output.as_bytes(), &plan).is_err());
        }
    }
    #[test]
    fn fixture_connection_cannot_inherit_admin_options() {
        assert!(
            fixture_url(
                "postgres://admin:secret@localhost/db?user=admin",
                "fixture",
                "pw",
                "test"
            )
            .is_err()
        );
        assert_eq!(
            fixture_url(
                "postgres://admin:secret@localhost:55439/postgres",
                "fixture",
                "pw",
                "test"
            )
            .unwrap(),
            "postgres://fixture:pw@localhost:55439/test"
        );
    }

    #[tokio::test]
    #[ignore = "requires isolated loopback PostgreSQL 16, rustc and the explicit verifier test environment"]
    async fn fresh_runner_compares_and_cleans_up_after_success_difference_and_error() -> Result<()>
    {
        let admin_url = std::env::var("RUSTOK_MIGRATION_VERIFY_TEST_ADMIN_URL")?;
        let pg_dump =
            std::path::PathBuf::from(std::env::var("RUSTOK_MIGRATION_VERIFY_TEST_PG_DUMP")?);
        let psql = pg_dump.with_file_name(format!("psql{}", std::env::consts::EXE_SUFFIX));
        let temp = std::env::temp_dir().canonicalize()?;
        let directory = temp.join(format!(
            "rustok-runner-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir(&directory)?;
        let test = async {
            // This std-only fixture intentionally accepts just the generated
            // ASCII loopback fixture URL. Product URL parsing stays in url.
            let source = format!(r#"
const PSQL: &str = {psql:?};
fn main() {{
    assert!(std::env::var_os("RUSTOK_MIGRATION_VERIFY_TEST_ADMIN_URL").is_none());
    assert!(std::path::Path::new("fixture-marker.txt").is_file());
    if std::env::args().nth(1).as_deref() == Some("status") {{ return; }}
    let url = std::env::var("DATABASE_URL").unwrap();
    let rest = url.strip_prefix("postgres://").or_else(|| url.strip_prefix("postgresql://")).unwrap();
    let (identity, address) = rest.split_once('@').unwrap();
    let (user, password) = identity.split_once(':').unwrap();
    assert!(user.starts_with("rustok_verify_"));
    let (host_port, db) = address.split_once('/').unwrap();
    let (host, port) = host_port.split_once(':').unwrap();
    let binary = std::env::args().next().unwrap();
    let version = if binary.contains("candidate") {{ "baseline" }} else {{ "original" }};
    let value = if binary.contains("bad") {{ 2 }} else {{ 1 }};
    let role_change = if binary.contains("role-change") {{ "ALTER ROLE CURRENT_USER SET work_mem = '8MB';" }} else {{ "" }};
    let clock = if binary.contains("stale-clock") {{ "TIMESTAMPTZ '2000-01-01T00:00:00Z'" }} else {{ "CURRENT_TIMESTAMP" }};
    let sql = format!("CREATE TABLE seaql_migrations (version varchar(255) PRIMARY KEY, applied_at bigint NOT NULL); INSERT INTO seaql_migrations VALUES ('{{version}}', 1); CREATE TABLE records (value integer); INSERT INTO records VALUES ({{value}}); CREATE TABLE module_static_distribution_state (state_id text PRIMARY KEY, revision bigint, current_build_id uuid, updated_at timestamptz NOT NULL); INSERT INTO module_static_distribution_state VALUES ('current', 0, NULL, {{clock}}); {{role_change}}");
    let status = std::process::Command::new(PSQL).args(["-X", "--no-password", "-v", "ON_ERROR_STOP=1", "-c", &sql])
        .env("PGHOST", host).env("PGPORT", port).env("PGDATABASE", db).env("PGUSER", user).env("PGPASSWORD", password).status().unwrap();
    assert!(status.success());
    if !binary.contains("no-trace") {{ println!("confirmed migration: {{version}}"); }}
}}
"#, psql=psql.to_str().ok_or("psql path is not UTF-8")?);
            let source_path = directory.join("runner.rs");
            fs::write(&source_path, source)?;
            fs::write(directory.join("fixture-marker.txt"), "source root")?;
            let original = directory.join(format!("original{}", std::env::consts::EXE_SUFFIX));
            let candidate = directory.join(format!("candidate{}", std::env::consts::EXE_SUFFIX));
            let bad = directory.join(format!("candidate-bad{}", std::env::consts::EXE_SUFFIX));
            let stale_clock = directory.join(format!("candidate-stale-clock{}", std::env::consts::EXE_SUFFIX));
            let changed_role = directory.join(format!("original-role-change{}", std::env::consts::EXE_SUFFIX));
            let no_trace = directory.join(format!("original-no-trace{}", std::env::consts::EXE_SUFFIX));
            if !std::process::Command::new("rustc").arg("--edition=2024").arg(&source_path).arg("-o").arg(&original).status()?.success() { return Err("fixture runner did not compile".into()); }
            fs::copy(&original, &candidate)?;
            fs::copy(&original, &bad)?;
            fs::copy(&original, &stale_clock)?;
            fs::copy(&original, &changed_role)?;
            fs::copy(&original, &no_trace)?;
            let reference_plan = vec!["original".into()];
            let candidate_plan = vec!["baseline".into()];
            let admin = Database::connect(&admin_url).await?;
            async fn resources(admin: &DatabaseConnection) -> Result<Vec<String>> {
                let rows = admin.query_all_raw(sea_orm_migration::sea_orm::Statement::from_string(sea_orm_migration::sea_orm::DbBackend::Postgres,
                    "SELECT rolname AS name FROM pg_roles WHERE rolname LIKE 'rustok_verify_%' UNION ALL SELECT datname FROM pg_database WHERE datname LIKE 'rustok_fixture_%' ORDER BY name")).await?;
                Ok(rows.into_iter().map(|row| row.try_get("", "name")).collect::<std::result::Result<_,_>>()?)
            }
            let before = resources(&admin).await?;
            let run = async {
                let report = fresh(&admin_url, &original, &candidate, &directory, &directory, &reference_plan, &candidate_plan, &pg_dump).await?;
                assert!(report.equivalent, "{:?}", report.differences);
                let bootstrap = report.bootstrap.ok_or("fresh bootstrap evidence is missing")?;
                assert!(bootstrap.tables.iter().any(|table| table.table == "module_static_distribution_state" && table.clock_only_difference));
                assert_eq!(resources(&admin).await?, before);
                let report = fresh(&admin_url, &changed_role, &candidate, &directory, &directory, &reference_plan, &candidate_plan, &pg_dump).await?;
                assert!(!report.equivalent, "candidate inherited the original role settings");
                assert_eq!(resources(&admin).await?, before);
                let report = fresh(&admin_url, &original, &bad, &directory, &directory, &reference_plan, &candidate_plan, &pg_dump).await?;
                assert_eq!(report.differences, ["table \"public\".\"records\""]);
                assert_eq!(resources(&admin).await?, before);
                let report = fresh(&admin_url, &original, &stale_clock, &directory, &directory, &reference_plan, &candidate_plan, &pg_dump).await?;
                assert!(!report.equivalent);
                let bootstrap = report.bootstrap.ok_or("fresh bootstrap evidence is missing")?;
                assert!(bootstrap.tables.iter().any(|table| table.table == "module_static_distribution_state" && table.candidate == bootstrap::BootstrapCheck::TimestampOutsideInstall && !table.clock_only_difference));
                assert_eq!(resources(&admin).await?, before);
                assert!(fresh(&admin_url, &no_trace, &candidate, &directory, &directory, &reference_plan, &candidate_plan, &pg_dump).await.is_err());
                assert_eq!(resources(&admin).await?, before);
                assert!(fresh(&admin_url, &directory.join("missing-runner"), &candidate, &directory, &directory, &reference_plan, &candidate_plan, &pg_dump).await.is_err());
                assert_eq!(resources(&admin).await?, before);

                let id = uuid::Uuid::new_v4().simple().to_string();
                let existing_role = format!("rustok_verify_{id}");
                let unused_role = format!("rustok_verify_{id}_new");
                let existing_db = format!("rustok_fixture_{id}");
                admin.execute_unprepared(&format!("CREATE ROLE {existing_role}")).await?;
                let mut created_database = false;
                let collision: Result<()> = async {
                    admin.execute_unprepared(&format!("CREATE DATABASE {existing_db}")).await?;
                    created_database = true;
                    let expected = resources(&admin).await?;
                    for role in [&existing_role, &unused_role] {
                        if observe_fresh(&admin, &admin_url, role, &existing_db, &original, &directory, &reference_plan, &pg_dump).await.is_ok()
                            || resources(&admin).await? != expected
                        {
                            return Err("fixture name collision altered a pre-existing database or role".into());
                        }
                    }
                    Ok(())
                }.await;
                cleanup(&admin, created_database.then_some(existing_db.as_str()), &existing_role).await?;
                collision?;
                assert_eq!(resources(&admin).await?, before);
                Ok(())
            }.await;
            admin.close().await?;
            run
        }.await;
        if directory.canonicalize()?.parent() != Some(temp.as_path()) {
            return Err("fixture cleanup escaped temp".into());
        }
        fs::remove_dir_all(&directory)?;
        test
    }
}
