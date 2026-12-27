//! Physical PostgreSQL + Local Storage backup primitive evidence on two
//! independent disposable CI clusters. No production installation is used.

use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::Instant,
};

const SOURCE: u16 = 5432;
const TARGET: u16 = 5433;
const FIXTURE_PASSWORD: &str = "backup-fixture-only";
const BINARY: &str = env!("CARGO_BIN_EXE_rustok-backup-archive");

fn command(program: &str, port: u16, user: &str, database: &str) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").expect("CI PATH"))
        .env("LC_ALL", "C")
        .env("PGHOST", "127.0.0.1")
        .env("PGPORT", port.to_string())
        .env("PGUSER", user)
        .env("PGPASSWORD", FIXTURE_PASSWORD)
        .env("PGDATABASE", database)
        .stdin(Stdio::null());
    command
}

fn success(output: Output, operation: &str) -> String {
    assert!(
        output.status.success(),
        "{operation} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn sql(port: u16, user: &str, database: &str, statement: &str) -> String {
    success(
        command("psql", port, user, database)
            .args([
                "-XAtq",
                "--no-password",
                "--set=ON_ERROR_STOP=1",
                "--command",
                statement,
            ])
            .output()
            .unwrap(),
        "fixture SQL",
    )
    .trim()
    .to_owned()
}

fn archive_args(port: u16, user: &str, database: &str, args: &[&str]) -> Output {
    command(BINARY, port, user, database)
        .args(args)
        .output()
        .unwrap()
}

fn path(path: &Path) -> &str {
    path.to_str().expect("CI fixture paths are UTF-8")
}

fn digest(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

#[derive(serde::Serialize)]
struct FixtureSourceFile<'a> {
    path: &'a str,
    mode: &'a str,
    sha256: String,
}

// The producer-shaped fixtures exercise the consumer boundary only. No
// actual RusTok runtime registry or source report is being authenticated.
fn identity_fixture(dir: &Path, target: bool) {
    fs::create_dir_all(dir).unwrap();
    let registry = if target {
        serde_json::json!([
            {"moduleSlug":"fixture_base","version":"0.2.0","kind":"core"},
            {"moduleSlug":"fixture_extra","version":"0.1.0","kind":"optional"},
            {"moduleSlug":"fixture_media","version":"0.1.0","kind":"optional"}
        ])
    } else {
        serde_json::json!([
            {"moduleSlug":"fixture_base","version":"0.1.0","kind":"core"},
            {"moduleSlug":"fixture_blog","version":"0.1.0","kind":"optional","description":"private-description"},
            {"moduleSlug":"fixture_media","version":"0.1.0","kind":"optional"}
        ])
    };
    let pages = serde_json::json!([{"rows":registry,"snapshot":format!("sha256:{}", (if target {"b"} else {"a"}).repeat(64)),"totalCount":3}]);
    fs::write(
        dir.join("module-registry.json"),
        serde_json::to_vec(&pages).unwrap(),
    )
    .unwrap();
    let mut declarations = vec![
        serde_json::json!({"migration":"m_fixture_first","owner":{"kind":"module","slug":"fixture_base"},"after":[],"safety":null,"use_transaction":null}),
        serde_json::json!({"migration":"m_fixture_second","owner":{"kind":"module","slug":if target {"fixture_extra"} else {"fixture_media"}},"after":[],"safety":null,"use_transaction":null}),
    ];
    if target {
        declarations.push(serde_json::json!({"migration":"m_fixture_new","owner":{"kind":"module","slug":"fixture_base"},"after":[],"safety":null,"use_transaction":null}));
    }
    let names = declarations
        .iter()
        .map(|item| item["migration"].as_str().unwrap())
        .collect::<Vec<_>>();
    let plan = serde_json::to_vec(
        &serde_json::json!({"schema_version":1,"migrations":names,"entries":declarations}),
    )
    .unwrap();
    fs::write(dir.join("migration-plan.json"), &plan).unwrap();
    let mut bound = Vec::new();
    for (index, declaration) in declarations.iter().enumerate() {
        let files = vec![FixtureSourceFile {
            path: "private/migration.rs",
            mode: "100644",
            sha256: digest(if target && index == 0 {
                b"revised"
            } else {
                b"historical"
            }),
        }];
        let source_digest = digest(&serde_json::to_vec(&files).unwrap());
        bound.push(serde_json::json!({"declaration":declaration,"source":{"migration":declaration["migration"],
            "sha256":source_digest,"files":files,"checked_local_sources":["private/migration.rs"]}}));
    }
    fs::write(dir.join("migration-source-report.json"), serde_json::to_vec(&serde_json::json!({
        "schema_version":1,"scope":"local-executable-inventory-source-inputs","inventory_sha256":digest(&plan),"entries":bound
    })).unwrap()).unwrap();
}

fn database_count() -> String {
    sql(
        TARGET,
        "postgres",
        "postgres",
        "SELECT count(*) FROM pg_database WHERE datname LIKE 'rustok_restore_%'",
    )
}

fn restored_database(output: &str) -> String {
    let database = output
        .lines()
        .find_map(|line| line.strip_prefix("Database: "))
        .expect("isolated database result");
    assert!(database.starts_with("rustok_restore_"));
    assert!(
        database
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    );
    database.to_owned()
}

#[test]
#[ignore = "requires two independent job-local PostgreSQL 16 clusters and client tools"]
fn isolated_postgres_and_local_storage_roundtrip() {
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_ROUNDTRIP_CI").ok().as_deref(),
        Some("1")
    );
    assert_eq!(std::env::var("CI").ok().as_deref(), Some("true"));
    // Explicit fixture-only loopback endpoints and credentials. Verify the
    // two clusters are genuinely different before creating any test data.
    let source_id = sql(
        SOURCE,
        "postgres",
        "postgres",
        "SELECT system_identifier FROM pg_control_system()",
    );
    let target_id = sql(
        TARGET,
        "postgres",
        "postgres",
        "SELECT system_identifier FROM pg_control_system()",
    );
    assert!(!source_id.is_empty() && !target_id.is_empty() && source_id != target_id);
    for port in [SOURCE, TARGET] {
        assert_eq!(
            sql(
                port,
                "postgres",
                "postgres",
                "SELECT current_setting('server_version_num')::integer / 10000"
            ),
            "16"
        );
    }
    assert_eq!(database_count(), "0");

    sql(
        SOURCE,
        "postgres",
        "postgres",
        "CREATE ROLE backup_source LOGIN NOSUPERUSER PASSWORD 'backup-fixture-only'",
    );
    sql(
        SOURCE,
        "postgres",
        "postgres",
        "CREATE DATABASE backup_source OWNER backup_source TEMPLATE template0",
    );
    sql(
        TARGET,
        "postgres",
        "postgres",
        "CREATE ROLE restore_operator LOGIN NOSUPERUSER CREATEDB PASSWORD 'backup-fixture-only'",
    );
    sql(
        TARGET,
        "postgres",
        "postgres",
        "CREATE ROLE unauthorized_reader LOGIN NOSUPERUSER PASSWORD 'backup-fixture-only'",
    );
    assert_eq!(
        sql(TARGET, "unauthorized_reader", "postgres", "SELECT 1"),
        "1"
    );
    sql(
        TARGET,
        "postgres",
        "postgres",
        "CREATE DATABASE retained_fixture TEMPLATE template0",
    );
    sql(
        TARGET,
        "postgres",
        "retained_fixture",
        "CREATE TABLE marker (value text); INSERT INTO marker VALUES ('untouched')",
    );

    let root = tempfile::tempdir().unwrap();
    let staging = root.path().join("source-staging");
    let restore_parent = root.path().join("isolated-restore");
    fs::create_dir_all(staging.join("objects")).unwrap();
    fs::create_dir(&restore_parent).unwrap();
    fs::write(
        staging.join("modules.toml"),
        br#"
schema=2
[build.admin]
public_url="https://source.invalid"
[modules]
fixture_base={crate="rustok-fixture-base",required=true,version="0.1.0"}
fixture_media={crate="rustok-fixture-media",version="0.1.0",path="/private/source/path"}
fixture_blog={crate="rustok-fixture-blog",version="0.1.0",depends_on=["fixture_base"]}
[settings]
default_enabled=["fixture_media"]
"#,
    )
    .unwrap();

    // Synthetic owner data and permanent object references, including an empty
    // payload and a payload crossing the Local Storage multipart boundary.
    let data = [
        b"first tenant fixture".to_vec(),
        Vec::new(),
        (0..(8 * 1024 * 1024 + 17))
            .map(|i| (i % 251) as u8)
            .collect(),
    ];
    let keys = [
        "tenant_a/media/item.bin",
        "tenant_a/media/empty.bin",
        "tenant_b/media/large.bin",
    ];
    let hashes = data.iter().map(|bytes| digest(bytes)).collect::<Vec<_>>();
    let mut inventory = Vec::new();
    for (i, (key, bytes)) in keys.iter().zip(&data).enumerate() {
        fs::write(staging.join(format!("objects/{i:08}")), bytes).unwrap();
        inventory.push(serde_json::json!({"store":"media","key":key,"source_version":null}));
    }
    fs::write(
        staging.join("capture.json"),
        serde_json::to_vec(&serde_json::json!({
            "postgres_major":16,
            "objects":inventory,
        }))
        .unwrap(),
    )
    .unwrap();

    sql(
        SOURCE,
        "backup_source",
        "backup_source",
        "
      CREATE TABLE tenants (id integer PRIMARY KEY);
      INSERT INTO tenants VALUES (1),(2);
      CREATE TABLE stored_object (
        tenant integer NOT NULL REFERENCES tenants(id), key text PRIMARY KEY,
        digest text NOT NULL, bytes bigint NOT NULL CHECK (bytes>=0)
      );
      CREATE TABLE receipt (
        id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
        tenant integer NOT NULL REFERENCES tenants(id), request_id text NOT NULL UNIQUE
      );
      INSERT INTO receipt (tenant,request_id) VALUES (1,'before-a'),(2,'before-b');
      ALTER TABLE stored_object ENABLE ROW LEVEL SECURITY;
      CREATE POLICY tenant_boundary ON stored_object USING (tenant = 1);
    ",
    );
    for (i, ((key, bytes), hash)) in keys.iter().zip(&data).zip(&hashes).enumerate() {
        let tenant = if i < 2 { 1 } else { 2 };
        sql(
            SOURCE,
            "backup_source",
            "backup_source",
            &format!(
                "INSERT INTO stored_object VALUES ({tenant},'{key}','{hash}',{})",
                bytes.len()
            ),
        );
    }

    // A missing journal cannot produce an archive advertised as a RusTok recovery point.
    let missing = root.path().join("missing-journal.tar");
    assert!(
        !archive_args(
            SOURCE,
            "backup_source",
            "backup_source",
            &[
                "capture",
                "--writers-drained",
                path(&staging),
                path(&missing)
            ]
        )
        .status
        .success()
    );
    assert!(!missing.exists());
    sql(SOURCE, "backup_source", "backup_source",
        "CREATE TABLE public.seaql_migrations (version varchar(255) PRIMARY KEY, applied_at bigint NOT NULL);
        INSERT INTO public.seaql_migrations VALUES ('m_fixture_second', 20), ('m_fixture_first', 10)");
    let observed = success(
        archive_args(
            SOURCE,
            "backup_source",
            "backup_source",
            &["observe-migration-journal"],
        ),
        "observe source journal",
    );
    let observed: rustok_backup_archive::MigrationJournal =
        serde_json::from_str(&observed).unwrap();
    assert_eq!(
        observed
            .entries
            .iter()
            .map(|entry| (entry.version.as_str(), entry.applied_at))
            .collect::<Vec<_>>(),
        [("m_fixture_first", 10), ("m_fixture_second", 20)]
    );

    identity_fixture(&staging, false);

    // The fixture performs no writes during the operator-drained capture.
    let archive = root.path().join("backup.tar");
    let capture_started = Instant::now();
    success(
        archive_args(
            SOURCE,
            "backup_source",
            "backup_source",
            &[
                "capture",
                "--writers-drained",
                path(&staging),
                path(&archive),
            ],
        ),
        "real PostgreSQL capture",
    );
    let capture_ms = capture_started.elapsed().as_millis();
    let manifest = rustok_backup_archive::verify(fs::File::open(&archive).unwrap()).unwrap();
    assert_eq!(manifest.postgres_major, 16);
    assert_eq!(manifest.source_release, None);
    assert_eq!(manifest.migration_journal, observed);
    let identity = manifest.identity_evidence.as_ref().unwrap();
    assert_eq!(identity.module_registry.as_ref().unwrap().modules.len(), 3);
    assert_eq!(
        identity.applied_migrations.as_ref().unwrap().entries.len(),
        2
    );
    let projected = serde_json::to_string(identity).unwrap();
    assert!(
        !projected.contains("private-description") && !projected.contains("private/migration.rs")
    );
    assert_eq!(
        manifest
            .composition
            .modules
            .iter()
            .map(|m| m.slug.as_str())
            .collect::<Vec<_>>(),
        ["fixture_base", "fixture_blog", "fixture_media"]
    );
    let composition = serde_json::to_string(&manifest.composition).unwrap();
    assert!(
        !composition.contains("source.invalid") && !composition.contains("/private/source/path")
    );
    assert_eq!(manifest.objects.len(), data.len());
    for (i, object) in manifest.objects.iter().enumerate() {
        assert_eq!(object.key, keys[i]);
        assert_eq!(object.payload.sha256, hashes[i]);
        assert_eq!(object.payload.bytes, data[i].len() as u64);
    }
    success(
        archive_args(
            SOURCE,
            "backup_source",
            "backup_source",
            &["verify", path(&archive)],
        ),
        "standalone archive verification",
    );

    // Preview the target composition before restoring any bytes. An absent
    // source owner is required even when disabled by default; a compiled but
    // default-disabled module is only a candidate for later operator review.
    let target_manifest = root.path().join("target-modules.toml");
    fs::write(
        &target_manifest,
        br#"
schema=2
[modules]
fixture_base={crate="rustok-fixture-base",required=true,version="0.1.0"}
fixture_media={crate="rustok-fixture-media",version="0.1.0"}
fixture_extra={crate="rustok-fixture-extra"}
[settings]
default_enabled=[]
"#,
    )
    .unwrap();
    let preview = success(
        archive_args(
            TARGET,
            "restore_operator",
            "postgres",
            &["preview-restore", path(&archive), path(&target_manifest)],
        ),
        "read-only composition preview",
    );
    let preview: serde_json::Value = serde_json::from_str(&preview).unwrap();
    assert_eq!(
        preview["missing_modules"],
        serde_json::json!(["fixture_blog"])
    );
    assert_eq!(
        preview["enablement_candidates"],
        serde_json::json!(["fixture_media"])
    );
    assert_eq!(
        preview["additional_target_modules"],
        serde_json::json!(["fixture_extra"])
    );
    assert_eq!(preview["membership_complete"], false);
    assert_eq!(preview["restore_authorized"], false);
    assert_eq!(
        preview["source_migration_journal"],
        serde_json::to_value(&observed).unwrap()
    );
    assert!(preview["migration_name_preview"].is_null());
    let target_inventory = root.path().join("target-migration-plan.json");
    fs::write(&target_inventory, br#"{"schema_version":1,"migrations":["m_fixture_first","m_fixture_second","m_fixture_new"],"entries":[{"migration":"m_fixture_first"},{"migration":"m_fixture_second"},{"migration":"m_fixture_new"}]}"#).unwrap();
    let preview_newer = success(
        archive_args(
            TARGET,
            "restore_operator",
            "postgres",
            &[
                "preview-restore",
                path(&archive),
                path(&target_manifest),
                path(&target_inventory),
            ],
        ),
        "preview declared newer migration inventory",
    );
    let preview_newer: serde_json::Value = serde_json::from_str(&preview_newer).unwrap();
    assert_eq!(
        preview_newer["migration_name_preview"]["target_not_applied"],
        serde_json::json!(["m_fixture_new"])
    );
    assert_eq!(
        preview_newer["migration_name_preview"]["journal_membership_complete"],
        true
    );
    assert_eq!(
        preview_newer["migration_name_preview"]["migration_authorized"],
        false
    );
    assert_eq!(preview_newer["restore_authorized"], false);
    let target_evidence = root.path().join("target-evidence");
    identity_fixture(&target_evidence, true);
    let identity_plan_path = target_evidence.join("migration-plan.json");
    let identity_preview = success(
        archive_args(
            TARGET,
            "restore_operator",
            "postgres",
            &[
                "preview-restore",
                path(&archive),
                path(&target_manifest),
                path(&identity_plan_path),
                path(&target_evidence),
            ],
        ),
        "preview source and target owner/version evidence",
    );
    let identity_preview: serde_json::Value = serde_json::from_str(&identity_preview).unwrap();
    assert_eq!(
        identity_preview["identity_preview"]["changed_module_versions"],
        serde_json::json!([{"slug":"fixture_base","source_version":"0.1.0","target_version":"0.2.0"}])
    );
    assert_eq!(
        identity_preview["identity_preview"]["migration_local_source_changes"],
        serde_json::json!(["m_fixture_first"])
    );
    assert_eq!(
        identity_preview["identity_preview"]["migration_owner_changes"],
        serde_json::json!(["m_fixture_second"])
    );
    assert_eq!(
        identity_preview["identity_preview"]["restore_authorized"],
        false
    );
    assert_eq!(identity_preview["restore_authorized"], false);
    assert_eq!(
        identity_preview["forward_review"]["candidate_available"],
        false
    );
    for blocker in [
        "missing_source_modules",
        "migration_owner_changed",
        "migration_source_changed",
    ] {
        assert!(
            identity_preview["forward_review"]["blockers"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!(blocker))
        );
    }
    assert_eq!(database_count(), "0");

    // Changes after the recovery point must not appear in the restored copy
    // or be lost from the original source.
    sql(
        SOURCE,
        "backup_source",
        "backup_source",
        "INSERT INTO receipt (tenant,request_id) VALUES (1,'after-backup'); INSERT INTO public.seaql_migrations VALUES ('m_fixture_after_capture', 30)",
    );
    fs::write(staging.join("objects/00000000"), b"after backup payload").unwrap();
    let before = digest(&fs::read(&archive).unwrap());
    assert!(
        !archive_args(
            SOURCE,
            "backup_source",
            "backup_source",
            &[
                "capture",
                "--writers-drained",
                path(&staging),
                path(&archive)
            ]
        )
        .status
        .success()
    );
    assert_eq!(digest(&fs::read(&archive).unwrap()), before);

    // Corrupt actual dump bytes in a separate copy. The restore command must
    // reject them before it creates a target database.
    let corrupt = root.path().join("corrupt.tar");
    fs::copy(&archive, &corrupt).unwrap();
    let mut changed = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&corrupt)
        .unwrap();
    changed.seek(SeekFrom::Start(512 + 20)).unwrap();
    let mut byte = [0];
    changed.read_exact(&mut byte).unwrap();
    changed.seek(SeekFrom::Start(512 + 20)).unwrap();
    changed.write_all(&[byte[0] ^ 1]).unwrap();
    drop(changed);
    assert!(
        !archive_args(
            TARGET,
            "restore_operator",
            "postgres",
            &["verify", path(&corrupt)]
        )
        .status
        .success()
    );
    assert!(
        !archive_args(
            TARGET,
            "restore_operator",
            "postgres",
            &[
                "restore-db",
                "--isolated-target",
                "--trusted-archive",
                path(&corrupt),
                path(&restore_parent)
            ]
        )
        .status
        .success()
    );
    assert_eq!(database_count(), "0");
    assert!(
        !archive_args(
            TARGET,
            "restore_operator",
            "postgres",
            &["restore-db", path(&archive), path(&restore_parent)]
        )
        .status
        .success()
    );
    assert_eq!(database_count(), "0");

    let restore_started = Instant::now();
    let result = success(
        archive_args(
            TARGET,
            "restore_operator",
            "postgres",
            &[
                "restore-db",
                "--isolated-target",
                "--trusted-archive",
                path(&archive),
                path(&restore_parent),
            ],
        ),
        "real PostgreSQL restore",
    );
    let db = restored_database(&result);
    assert_eq!(database_count(), "1");
    let local = success(
        archive_args(
            TARGET,
            "restore_operator",
            "postgres",
            &[
                "restore-local-storage",
                path(&archive),
                path(&restore_parent),
            ],
        ),
        "real Local Storage restore",
    );
    let local = PathBuf::from(local.trim());
    assert!(local.starts_with(&restore_parent));
    let restore_ms = restore_started.elapsed().as_millis();
    let archive_sha = digest(&fs::read(&archive).unwrap());
    let check_storage = |sha: &str, location: &Path| {
        archive_args(
            TARGET,
            "restore_operator",
            "postgres",
            &[
                "verify-local-storage",
                "--writers-drained",
                "--archive-sha256",
                sha,
                path(&archive),
                path(location),
            ],
        )
    };
    let verified: serde_json::Value = serde_json::from_str(&success(
        check_storage(&archive_sha, &local),
        "independent Storage observation",
    ))
    .unwrap();
    assert_eq!(verified["archive_sha256"], archive_sha);
    assert_eq!(verified["object_count"], 3);
    assert_eq!(
        verified["object_bytes"],
        data.iter().map(|x| x.len() as u64).sum::<u64>()
    );
    assert_eq!(verified["archive_objects_match"], true);
    assert_eq!(verified["owner_references_verified"], false);
    assert_eq!(verified["serving_authorized"], false);

    let missing_root = restore_parent.join("missing-storage-root");
    assert!(!check_storage(&archive_sha, &missing_root).status.success());
    assert!(!missing_root.exists());
    assert!(
        !archive_args(
            TARGET,
            "restore_operator",
            "postgres",
            &[
                "verify-local-storage",
                "--archive-sha256",
                &archive_sha,
                path(&archive),
                path(&local)
            ]
        )
        .status
        .success()
    );
    assert!(!check_storage(&"0".repeat(64), &local).status.success());
    let extra = local.join(".unexpected.tmp");
    fs::write(&extra, b"extra").unwrap();
    assert!(!check_storage(&archive_sha, &local).status.success());
    assert_eq!(fs::read(&extra).unwrap(), b"extra");
    fs::remove_file(&extra).unwrap();
    let extra_dir = local.join("unexpected-dir");
    fs::create_dir(&extra_dir).unwrap();
    assert!(!check_storage(&archive_sha, &local).status.success());
    fs::remove_dir(&extra_dir).unwrap();
    let changed = local.join(keys[0]);
    let original = fs::read(&changed).unwrap();
    let mut drift = original.clone();
    drift[0] ^= 1;
    fs::write(&changed, &drift).unwrap();
    assert!(!check_storage(&archive_sha, &local).status.success());
    assert_eq!(fs::read(&changed).unwrap(), drift);
    fs::remove_file(&changed).unwrap();
    assert!(!check_storage(&archive_sha, &local).status.success());
    assert!(!changed.exists());
    let elsewhere = root.path().join("external-object");
    fs::write(&elsewhere, &original).unwrap();
    #[cfg(unix)]
    {
        let alias = restore_parent.join("storage-root-alias");
        std::os::unix::fs::symlink(&local, &alias).unwrap();
        assert!(!check_storage(&archive_sha, &alias).status.success());
        fs::remove_file(alias).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &changed).unwrap();
        assert!(!check_storage(&archive_sha, &local).status.success());
        fs::remove_file(&changed).unwrap();
        fs::hard_link(&elsewhere, &changed).unwrap();
        assert!(!check_storage(&archive_sha, &local).status.success());
        fs::remove_file(&changed).unwrap();
    }
    assert_eq!(fs::read(&elsewhere).unwrap(), original);
    fs::write(&changed, &original).unwrap();
    let verified_again: serde_json::Value = serde_json::from_str(&success(
        check_storage(&archive_sha, &local),
        "repeat independent Storage observation",
    ))
    .unwrap();
    assert_eq!(verified_again, verified);

    let rows = sql(
        TARGET,
        "restore_operator",
        &db,
        "SELECT key || '|' || digest || '|' || bytes FROM stored_object ORDER BY key",
    );
    let mut expected = keys
        .iter()
        .zip(&data)
        .zip(&hashes)
        .map(|((key, bytes), hash)| format!("{key}|{hash}|{}", bytes.len()))
        .collect::<Vec<_>>();
    expected.sort();
    assert_eq!(rows, expected.join("\n"));
    for (i, key) in keys.iter().enumerate() {
        let observed = fs::read(local.join(key)).unwrap();
        assert_eq!(digest(&observed), hashes[i]);
        assert_eq!(observed, data[i]);
    }
    assert_eq!(
        sql(
            TARGET,
            "restore_operator",
            &db,
            "SELECT count(*) FROM receipt"
        ),
        "2"
    );
    assert_eq!(
        sql(
            TARGET,
            "restore_operator",
            &db,
            "SELECT count(*) FROM receipt WHERE request_id='after-backup'"
        ),
        "0"
    );
    assert_eq!(
        sql(
            TARGET,
            "restore_operator",
            &db,
            "SELECT relrowsecurity FROM pg_class WHERE relname='stored_object'"
        ),
        "t"
    );
    assert_eq!(
        sql(
            TARGET,
            "restore_operator",
            &db,
            "SELECT count(*) FROM pg_policies WHERE tablename='stored_object' AND policyname='tenant_boundary'"
        ),
        "1"
    );
    assert_eq!(
        sql(
            TARGET,
            "restore_operator",
            &db,
            "SELECT count(*) FROM pg_constraint WHERE conrelid='stored_object'::regclass AND contype='f'"
        ),
        "1"
    );
    assert_eq!(
        sql(
            TARGET,
            "restore_operator",
            &db,
            "INSERT INTO receipt (tenant,request_id) VALUES (1,'target-only') RETURNING id"
        ),
        "3"
    );
    let refused = command("psql", TARGET, "unauthorized_reader", &db)
        .args(["-XAtq", "--no-password", "--command", "SELECT 1"])
        .output()
        .unwrap();
    assert!(
        !refused.status.success(),
        "PUBLIC must not gain CONNECT on restored database"
    );
    assert!(String::from_utf8_lossy(&refused.stderr).contains("permission denied"));
    assert_eq!(
        sql(TARGET, "unauthorized_reader", "postgres", "SELECT 1"),
        "1"
    );

    // Repeat import with the same archive: fresh independent database and
    // unchanged first restore. It never overwrites or drops a live database.
    let repeat = success(
        archive_args(
            TARGET,
            "restore_operator",
            "postgres",
            &[
                "restore-db",
                "--isolated-target",
                "--trusted-archive",
                path(&archive),
                path(&restore_parent),
            ],
        ),
        "repeat isolated restore",
    );
    let repeat_db = restored_database(&repeat);
    assert_ne!(db, repeat_db);
    assert_eq!(database_count(), "2");
    assert_eq!(
        sql(
            TARGET,
            "restore_operator",
            &repeat_db,
            "SELECT count(*) FROM receipt"
        ),
        "2"
    );
    assert_eq!(
        sql(
            TARGET,
            "restore_operator",
            &db,
            "SELECT count(*) FROM receipt WHERE request_id='target-only'"
        ),
        "1"
    );
    assert_eq!(
        sql(
            SOURCE,
            "backup_source",
            "backup_source",
            "SELECT count(*) FROM receipt WHERE request_id='after-backup'"
        ),
        "1"
    );
    assert_eq!(
        fs::read(staging.join("objects/00000000")).unwrap(),
        b"after backup payload"
    );
    assert_eq!(
        sql(
            TARGET,
            "postgres",
            "retained_fixture",
            "SELECT value FROM marker"
        ),
        "untouched"
    );

    // Both independently restored databases have the capture-point journal,
    // not the later migration on the source.
    for database in [&db, &repeat_db] {
        assert_eq!(
            sql(
                TARGET,
                "restore_operator",
                database,
                "SELECT version || '|' || applied_at FROM public.seaql_migrations ORDER BY version COLLATE \"C\""
            ),
            "m_fixture_first|10\nm_fixture_second|20"
        );
    }
    assert_eq!(
        sql(
            SOURCE,
            "backup_source",
            "backup_source",
            "SELECT count(*) FROM public.seaql_migrations"
        ),
        "3"
    );

    // A structurally valid archive can have genuine bytes and a forged or
    // mismatched journal claim. Isolated DB import must not report success.
    let mismatch_staging =
        rustok_backup_archive::stage_restore(fs::File::open(&archive).unwrap(), &restore_parent)
            .unwrap();
    fs::copy(
        staging.join("capture.json"),
        mismatch_staging.join("capture.json"),
    )
    .unwrap();
    fs::copy(
        staging.join("modules.toml"),
        mismatch_staging.join("modules.toml"),
    )
    .unwrap();
    let mut entries = observed.entries.clone();
    entries[0].applied_at = 99;
    let mismatch_journal = rustok_backup_archive::MigrationJournal::new(entries).unwrap();
    fs::write(
        mismatch_staging.join("migration-journal.json"),
        serde_json::to_vec(&mismatch_journal).unwrap(),
    )
    .unwrap();
    let mismatch_archive = root.path().join("journal-mismatch.tar");
    rustok_backup_archive::pack(&mismatch_staging, &mismatch_archive).unwrap();
    let mismatch = archive_args(
        TARGET,
        "restore_operator",
        "postgres",
        &[
            "restore-db",
            "--isolated-target",
            "--trusted-archive",
            path(&mismatch_archive),
            path(&restore_parent),
        ],
    );
    assert!(!mismatch.status.success());
    assert!(
        String::from_utf8_lossy(&mismatch.stderr)
            .contains("migration journal mismatch in isolated database")
    );
    assert!(mismatch.stdout.is_empty());
    assert_eq!(database_count(), "3"); // failed target remains for manual inspection, never selected
    assert_eq!(
        sql(
            TARGET,
            "restore_operator",
            &db,
            "SELECT count(*) FROM public.seaql_migrations"
        ),
        "2"
    );

    println!(
        "backup-roundtrip: {}",
        serde_json::json!({
            "scope": "disposable-two-cluster-postgres-local-storage-primitive",
            "postgres_major": 16,
            "distinct_database_clusters": true,
            "objects": manifest.objects.len(),
            "database_payload_bytes": manifest.database.bytes,
            "archive_bytes": fs::metadata(&archive).unwrap().len(),
            "object_bytes": manifest.objects.iter().map(|o| o.payload.bytes).sum::<u64>(),
            "capture_ms": capture_ms,
            "isolated_restore_ms": restore_ms,
            "post_capture_source_rows_preserved": 1,
            "post_capture_rows_in_restored_copy": 0,
            "restored_databases": 2,
            "corrupt_archive_refused_before_db_creation": true,
            "arbitrary_existing_target_unused": true,
            "existing_archive_not_overwritten": true,
            "public_connect_refused": true,
            "foreign_key_and_rls_policy_preserved": true,
            "database_storage_reference_hashes_match": true,
            "independent_storage_exact_bytes_and_tree_verified": true,
            "independent_storage_drift_extra_missing_links_refused_without_repair": true,
            "declared_module_inventory_verified": true,
            "missing_default_disabled_and_extra_module_diagnostics": true,
            "composition_preview_authorized_no_restore": true,
            "source_build_label_optional": true,
            "missing_source_journal_refused": true,
            "journal_entries": manifest.migration_journal.entries.len(),
            "both_restored_journals_match_capture": true,
            "post_capture_migration_excluded": true,
            "mismatched_journal_refused_after_isolated_import": true,
            "newer_migration_names_preview_no_authority": true,
            "staged_identity_evidence_projected_without_private_fields": true,
            "module_version_owner_and_local_source_drift_reported": true,
        })
    );
}
