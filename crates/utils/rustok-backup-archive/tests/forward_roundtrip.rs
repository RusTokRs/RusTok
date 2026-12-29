//! Disposable CI proof of archive -> isolated restore -> canonical bounded
//! migration execution. Synthetic owner schemas, real PostgreSQL and runner.

use rustok_core::{MigrationDependencyDescriptor, MigrationSource};
use rustok_migrations::{
    MigrationInventory, MigrationOwner, ModuleMigrationSource,
    execution::{
        CapturedMigration, ExecutionError, ExecutionPhase, RestoredDatabaseIdentity,
        RestoredExecutionPhase, RestoredHistoryCandidate, RestoredPhasePreview,
        STANDARD_SCOPE_EXECUTION_CONTRACT, StandardScopeExecutionAuthorization,
        StandardScopeExecutionPayload, StepRunner, observe_standard_scope_schema_reference,
        plan_restored_migrations, review_restored_history_candidate,
        review_standard_scope_migrations, review_standard_scope_request,
        verify_standard_scope_completion, verify_standard_scope_schema,
    },
};
use sea_orm_migration::prelude::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const SOURCE: u16 = 5432;
const TARGET: u16 = 5433;
const PASSWORD: &str = "backup-fixture-only";
const BINARY: &str = env!("CARGO_BIN_EXE_rustok-backup-archive");
const BASE: &str = "m_fixture_01_base";
const BUSINESS: &str = "m_fixture_02_business";
const BACKFILL: &str = "m_fixture_03_backfill";
const EXTRA: &str = "m_fixture_04_extra";
const EARLY_EXTRA: &str = "m_fixture_01_extra";
const SCOPE_TARGET: &str = "m20250101_000000_bind_standard_scope_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SCOPE_SOURCE: &str = "m20250101_000000_bind_standard_scope_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn body(name: &str, fail: bool) -> &'static str {
    match name {
        BASE => {
            "CREATE TABLE recovery_records (id integer PRIMARY KEY, label text NOT NULL, object_key text NOT NULL, object_sha256 text NOT NULL, object_bytes bigint NOT NULL)"
        }
        BUSINESS => {
            "CREATE TABLE business_notes (id integer PRIMARY KEY, record_id integer NOT NULL REFERENCES recovery_records(id), note text NOT NULL)"
        }
        BACKFILL if fail => {
            "ALTER TABLE recovery_records ADD COLUMN normalized_label text; UPDATE recovery_records SET normalized_label=lower(label); SELECT 1/0"
        }
        BACKFILL => {
            "ALTER TABLE recovery_records ADD COLUMN normalized_label text; UPDATE recovery_records SET normalized_label=lower(label); ALTER TABLE recovery_records ALTER COLUMN normalized_label SET NOT NULL"
        }
        EXTRA | EARLY_EXTRA => {
            "CREATE TABLE extra_preferences (id integer PRIMARY KEY, value text NOT NULL); INSERT INTO extra_preferences VALUES (1,'default')"
        }
        SCOPE_SOURCE => "SELECT 1", // historical fixture: actual fresh-install marker
        SCOPE_TARGET => "SELECT 1/0", // fresh-only sentinel must not run
        _ => panic!("unknown fixture migration"),
    }
}

struct FixtureStep {
    name: &'static str,
    fail: bool,
}

impl MigrationName for FixtureStep {
    fn name(&self) -> &str {
        self.name
    }
}

#[async_trait::async_trait]
impl MigrationTrait for FixtureStep {
    fn use_transaction(&self) -> Option<bool> {
        Some(true)
    }

    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .get_connection()
            .execute_unprepared(body(self.name, self.fail))
            .await?;
        Ok(())
    }
}

struct FixtureOwner {
    names: Vec<&'static str>,
    fail: bool,
}

impl MigrationSource for FixtureOwner {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        self.names
            .iter()
            .map(|name| {
                Box::new(FixtureStep {
                    name: *name,
                    fail: self.fail,
                }) as Box<dyn MigrationTrait>
            })
            .collect()
    }
}

struct BaseWithNewPrerequisite;

impl MigrationSource for BaseWithNewPrerequisite {
    fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
        FixtureOwner {
            names: vec![BASE, BACKFILL],
            fail: false,
        }
        .migrations()
    }

    fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
        vec![MigrationDependencyDescriptor::new(BASE, vec![EARLY_EXTRA])]
    }
}

fn inventory_with_new_prerequisite() -> MigrationInventory {
    let base = BaseWithNewPrerequisite;
    let extra = FixtureOwner {
        names: vec![EARLY_EXTRA],
        fail: false,
    };
    MigrationInventory::compose(
        vec![],
        &[
            ModuleMigrationSource::from_source("fixture_base", &base),
            ModuleMigrationSource::from_source("fixture_extra", &extra),
        ],
    )
    .unwrap()
}

fn inventory(newer: bool, fail: bool, interleaved: bool) -> MigrationInventory {
    target_inventory(newer, fail, interleaved, false)
}

fn target_inventory(
    newer: bool,
    fail: bool,
    interleaved: bool,
    exclude_business: bool,
) -> MigrationInventory {
    target_inventory_with_platform(newer, fail, interleaved, exclude_business, vec![], false)
}

fn target_inventory_with_platform(
    newer: bool,
    fail: bool,
    interleaved: bool,
    exclude_business: bool,
    platform: Vec<Box<dyn MigrationTrait>>,
    shared_business_schema: bool,
) -> MigrationInventory {
    let base = FixtureOwner {
        names: if newer {
            vec![BASE, BACKFILL]
        } else {
            vec![BASE]
        },
        fail,
    };
    let business = FixtureOwner {
        names: vec![BUSINESS],
        fail: false,
    };
    let extra = FixtureOwner {
        names: vec![if interleaved { EARLY_EXTRA } else { EXTRA }],
        fail: false,
    };
    let mut modules = vec![ModuleMigrationSource::from_source("fixture_base", &base)];
    if !exclude_business {
        modules.push(if shared_business_schema {
            ModuleMigrationSource::shared_schema("business_plus", &business)
        } else {
            ModuleMigrationSource::from_source("business_plus", &business)
        });
    }
    if newer {
        modules.push(ModuleMigrationSource::from_source("fixture_extra", &extra));
    }
    MigrationInventory::compose(platform, &modules).unwrap()
}

fn command(program: &str, port: u16, user: &str, database: &str) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap())
        .env("LC_ALL", "C")
        .env("PGHOST", "127.0.0.1")
        .env("PGPORT", port.to_string())
        .env("PGUSER", user)
        .env("PGPASSWORD", PASSWORD)
        .env("PGDATABASE", database)
        .stdin(Stdio::null());
    command
}

fn success(output: Output, label: &str) -> String {
    assert!(
        output.status.success(),
        "{label}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn sql(port: u16, user: &str, database: &str, query: &str) -> String {
    success(
        command("psql", port, user, database)
            .args([
                "-XAtq",
                "--no-password",
                "--set=ON_ERROR_STOP=1",
                "--command",
                query,
            ])
            .output()
            .unwrap(),
        "fixture query",
    )
    .trim()
    .to_owned()
}

fn url(port: u16, user: &str, database: &str) -> String {
    format!("postgresql://{user}:{PASSWORD}@127.0.0.1:{port}/{database}")
}

fn invoke(port: u16, user: &str, database: &str, args: &[&str]) -> Output {
    command(BINARY, port, user, database)
        .args(args)
        .output()
        .unwrap()
}

fn path(path: &Path) -> &str {
    path.to_str().unwrap()
}
fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[derive(serde::Serialize)]
struct FixtureSourceFile {
    path: String,
    mode: &'static str,
    sha256: String,
}

// Canonical executable inventory from the real migration owner composer;
// local source fingerprints and registry labels are fixture observations,
// not trusted runtime or production executable attestation.
fn stage_identity(dir: &Path, newer: bool, interleaved: bool) -> PathBuf {
    stage_identity_for(dir, newer, interleaved, false)
}

fn stage_identity_for(dir: &Path, newer: bool, interleaved: bool, omit_business: bool) -> PathBuf {
    let executable = target_inventory(newer, false, interleaved, omit_business);
    stage_identity_inventory(dir, newer, omit_business, executable)
}

fn stage_identity_inventory(
    dir: &Path,
    newer: bool,
    omit_business: bool,
    executable: MigrationInventory,
) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let mut modules = vec![
        json!({"moduleSlug":"business_plus","version":"0.1.0","kind":"optional"}),
        json!({"moduleSlug":"fixture_base","version":if newer {"0.2.0"} else {"0.1.0"},"kind":"core"}),
    ];
    if omit_business {
        modules.retain(|row| row["moduleSlug"] != "business_plus");
    }
    if newer {
        modules.push(json!({"moduleSlug":"fixture_extra","version":"0.1.0","kind":"optional"}));
    }
    let pages = json!([{"rows":modules,"snapshot":format!("sha256:{}", if newer {"b".repeat(64)} else {"a".repeat(64)}),"totalCount":modules.len()}]);
    fs::write(
        dir.join("module-registry.json"),
        serde_json::to_vec(&pages).unwrap(),
    )
    .unwrap();
    let plan = format!("{}\n", serde_json::to_string_pretty(&executable).unwrap()).into_bytes();
    let plan_path = dir.join("migration-plan.json");
    fs::write(&plan_path, &plan).unwrap();
    let plan: Value = serde_json::from_slice(&plan).unwrap();
    let mut bound = Vec::new();
    for declaration in plan["entries"].as_array().unwrap() {
        let name = declaration["migration"].as_str().unwrap();
        let source_path = format!("fixture/{name}.rs");
        let files = vec![FixtureSourceFile {
            path: source_path.clone(),
            mode: "100644",
            sha256: digest(body(name, false).as_bytes()),
        }];
        let source_digest = digest(&serde_json::to_vec(&files).unwrap());
        bound.push(json!({"declaration":declaration,"source":{"migration":name,"sha256":source_digest,"files":files,"checked_local_sources":[source_path]}}));
    }
    fs::write(
        dir.join("migration-source-report.json"),
        serde_json::to_vec(&json!({
            "schema_version":1,"scope":"local-executable-inventory-source-inputs",
            "inventory_sha256":digest(&fs::read(&plan_path).unwrap()),"entries":bound
        }))
        .unwrap(),
    )
    .unwrap();
    plan_path
}

fn create_composition(dir: &Path, newer: bool) -> PathBuf {
    let mut manifest = String::from(
        "schema=2\n[modules]\nfixture_base={crate='rustok-fixture-base', required=true}\nbusiness_plus={crate='rustok-business-plus', depends_on=['fixture_base']}\n",
    );
    if newer {
        manifest.push_str("fixture_extra={crate='rustok-fixture-extra'}\n");
    }
    manifest.push_str("[settings]\ndefault_enabled=['business_plus']\n");
    let path = dir.join("modules.toml");
    fs::write(&path, manifest).unwrap();
    path
}

#[tokio::test]
#[ignore = "requires two independent CI-only PostgreSQL 16 clusters and client tools"]
async fn older_archive_forward_migrates_on_newer_composition() {
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_ROUNDTRIP_CI").ok().as_deref(),
        Some("1")
    );
    assert_eq!(std::env::var("CI").ok().as_deref(), Some("true"));
    assert_ne!(
        sql(
            SOURCE,
            "postgres",
            "postgres",
            "SELECT system_identifier FROM pg_control_system()"
        ),
        sql(
            TARGET,
            "postgres",
            "postgres",
            "SELECT system_identifier FROM pg_control_system()"
        )
    );
    sql(
        SOURCE,
        "postgres",
        "postgres",
        "CREATE ROLE forward_backup LOGIN NOSUPERUSER PASSWORD 'backup-fixture-only'",
    );
    sql(
        SOURCE,
        "postgres",
        "postgres",
        "CREATE DATABASE forward_source OWNER forward_backup TEMPLATE template0",
    );
    sql(
        TARGET,
        "postgres",
        "postgres",
        "CREATE ROLE forward_restore LOGIN NOSUPERUSER CREATEDB PASSWORD 'backup-fixture-only'",
    );
    sql(
        TARGET,
        "postgres",
        "postgres",
        "CREATE ROLE forward_reader LOGIN NOSUPERUSER PASSWORD 'backup-fixture-only'",
    );

    // Model a least-privilege installation that restricts catalog observation:
    // PostgreSQL 16 can expose pg_control_system to PUBLIC by default. Only
    // this disposable maintenance database is configured for explicit access.
    sql(
        TARGET,
        "postgres",
        "postgres",
        "CREATE ROLE forward_unobserved LOGIN NOSUPERUSER CREATEDB PASSWORD 'backup-fixture-only'",
    );
    sql(
        TARGET,
        "postgres",
        "postgres",
        "REVOKE EXECUTE ON FUNCTION pg_catalog.pg_control_system() FROM PUBLIC; GRANT EXECUTE ON FUNCTION pg_catalog.pg_control_system() TO forward_restore",
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_unobserved",
            "postgres",
            "SELECT has_function_privilege(current_user, 'pg_catalog.pg_control_system()', 'EXECUTE')"
        ),
        "f"
    );
    let source_url = url(SOURCE, "forward_backup", "forward_source");
    let mut source_runner = StepRunner::connect(
        &source_url,
        inventory(false, false, false).into_migrations(),
    )
    .await
    .unwrap();
    assert_eq!(
        source_runner.apply_next().await.unwrap().as_deref(),
        Some(BASE)
    );
    assert_eq!(
        source_runner.apply_next().await.unwrap().as_deref(),
        Some(BUSINESS)
    );
    assert!(source_runner.apply_next().await.unwrap().is_none());
    source_runner.close().await.unwrap();

    let root = tempfile::tempdir().unwrap();
    let staging = root.path().join("staging");
    fs::create_dir_all(staging.join("objects")).unwrap();
    create_composition(&staging, false);
    stage_identity(&staging, false, false);
    let object = b"historical object";
    let hash = digest(object);
    fs::write(staging.join("objects/00000000"), object).unwrap();
    fs::write(staging.join("capture.json"),serde_json::to_vec(&json!({"postgres_major":16,"objects":[{"store":"media","key":"restore/file.bin","source_version":null}]})).unwrap()).unwrap();
    sql(
        SOURCE,
        "forward_backup",
        "forward_source",
        &format!(
            "INSERT INTO recovery_records VALUES (1,'Historical','restore/file.bin','{hash}',{}); INSERT INTO business_notes VALUES (1,1,'retain custom owner')",
            object.len()
        ),
    );
    let archive = root.path().join("old.tar");
    success(
        invoke(
            SOURCE,
            "forward_backup",
            "forward_source",
            &[
                "capture",
                "--writers-drained",
                path(&staging),
                path(&archive),
            ],
        ),
        "capture old composition",
    );
    let captured = rustok_backup_archive::verify(fs::File::open(&archive).unwrap()).unwrap();
    assert_eq!(captured.migration_journal.entries.len(), 2);
    // A legacy source whose shared schema has a data owner and real journal
    // history, but no standalone runtime module or explicit export marker.
    // Capture it independently before adding the later row.
    let schema_staging = root.path().join("schema-only-source");
    fs::create_dir_all(schema_staging.join("objects")).unwrap();
    fs::copy(
        staging.join("objects/00000000"),
        schema_staging.join("objects/00000000"),
    )
    .unwrap();
    fs::copy(
        staging.join("capture.json"),
        schema_staging.join("capture.json"),
    )
    .unwrap();
    fs::write(
        schema_staging.join("modules.toml"),
        "schema=2\n[modules]\nfixture_base={crate='rustok-fixture-base',required=true}\n",
    )
    .unwrap();
    stage_identity_inventory(&schema_staging, false, true, inventory(false, false, false));
    let schema_archive = root.path().join("legacy-shared-schema.tar");
    success(
        invoke(
            SOURCE,
            "forward_backup",
            "forward_source",
            &[
                "capture",
                "--writers-drained",
                path(&schema_staging),
                path(&schema_archive),
            ],
        ),
        "capture source with shared schema but no standalone module",
    );
    let schema_manifest =
        rustok_backup_archive::verify(fs::File::open(&schema_archive).unwrap()).unwrap();
    assert_eq!(
        schema_manifest.migration_journal,
        captured.migration_journal
    );
    assert!(
        schema_manifest
            .identity_evidence
            .as_ref()
            .unwrap()
            .applied_migrations
            .as_ref()
            .unwrap()
            .schema_only_contributors
            .is_empty()
    );
    sql(
        SOURCE,
        "forward_backup",
        "forward_source",
        "INSERT INTO business_notes VALUES (2,1,'post-capture')",
    );

    let parent = root.path().join("isolated");
    fs::create_dir(&parent).unwrap();
    let restored = success(
        invoke(
            TARGET,
            "forward_restore",
            "postgres",
            &[
                "restore-db",
                "--isolated-target",
                "--trusted-archive",
                path(&archive),
                path(&parent),
            ],
        ),
        "restore old composition",
    );
    let db = restored
        .lines()
        .find_map(|line| line.strip_prefix("Database: "))
        .unwrap()
        .to_owned();
    assert!(
        db.starts_with("rustok_restore_")
            && db.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    );
    let local = success(
        invoke(
            TARGET,
            "forward_restore",
            "postgres",
            &["restore-local-storage", path(&archive), path(&parent)],
        ),
        "restore old objects",
    );
    assert_eq!(
        fs::read(PathBuf::from(local.trim()).join("restore/file.bin")).unwrap(),
        object
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            &db,
            "SELECT note FROM business_notes"
        ),
        "retain custom owner"
    );
    let target_url = url(TARGET, "forward_restore", &db);

    let newer = root.path().join("newer");
    let target_plan = stage_identity(&newer, true, false);
    let target_modules = create_composition(&newer, true);
    let report = success(
        invoke(
            TARGET,
            "forward_restore",
            "postgres",
            &[
                "preview-restore",
                path(&archive),
                path(&target_modules),
                path(&target_plan),
                path(&newer),
            ],
        ),
        "review newer composition",
    );
    let report: Value = serde_json::from_str(&report).unwrap();
    assert_eq!(report["forward_review"]["candidate_available"], true);
    assert_eq!(report["forward_review"]["execution_authorized"], false);
    assert_eq!(report["restore_authorized"], false);
    assert_eq!(
        report["additional_target_modules"],
        json!(["fixture_extra"])
    );
    assert_eq!(
        report["identity_preview"]["changed_module_versions"],
        json!([{"slug":"fixture_base","source_version":"0.1.0","target_version":"0.2.0"}])
    );
    let phase: ExecutionPhase = serde_json::from_value(json!({
        "expected_prefix":report["migration_name_preview"]["ordered_applied_prefix"],
        "steps":report["migration_name_preview"]["target_not_applied"]
    }))
    .unwrap();
    assert_eq!(phase.expected_prefix, [BASE, BUSINESS]);
    assert_eq!(phase.steps, [BACKFILL, EXTRA]);

    // A custom module with interleaving historical migrations is not a prefix.
    // The same runner must refuse rather than invent journal rows or skip steps.
    let interleaved = root.path().join("interleaved");
    let gap_plan = stage_identity(&interleaved, true, true);
    let gap_modules = create_composition(&interleaved, true);
    let gap = success(
        invoke(
            TARGET,
            "forward_restore",
            "postgres",
            &[
                "preview-restore",
                path(&archive),
                path(&gap_modules),
                path(&gap_plan),
                path(&interleaved),
            ],
        ),
        "preview interleaved plan",
    );
    let gap: Value = serde_json::from_str(&gap).unwrap();
    assert_eq!(
        gap["migration_name_preview"]["journal_membership_complete"],
        true
    );
    assert_eq!(gap["forward_review"]["candidate_available"], false);
    assert_eq!(
        gap["forward_review"]["blockers"],
        json!(["non_prefix_history"])
    );
    assert!(matches!(
        StepRunner::connect(&target_url, inventory(true, false, true).into_migrations()).await,
        Err(ExecutionError::InvalidJournal)
    ));
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            &db,
            "SELECT count(*) FROM public.seaql_migrations"
        ),
        "2"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            &db,
            "SELECT to_regclass('public.extra_preferences') IS NULL"
        ),
        "t"
    );

    // Deliberate failure after transactional DDL/backfill: no committed step,
    // no journal advancement, and no subsequent operation in a poisoned runner.
    let mut failed = StepRunner::connect_phase(
        &target_url,
        inventory(true, true, false).into_migrations(),
        phase.clone(),
    )
    .await
    .unwrap();
    assert!(matches!(
        failed.apply_next().await,
        Err(ExecutionError::Migration { .. })
    ));
    assert!(matches!(
        failed.apply_next().await,
        Err(ExecutionError::Interrupted)
    ));
    failed.close().await.unwrap();
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            &db,
            "SELECT count(*) FROM public.seaql_migrations"
        ),
        "2"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            &db,
            "SELECT count(*) FROM information_schema.columns WHERE table_name='recovery_records' AND column_name='normalized_label'"
        ),
        "0"
    );

    // CI explicitly exercises the exact reviewed bounded phase on the
    // isolated fixture; the archive preview itself has no DDL authority.
    let mut migrated = StepRunner::connect_phase(
        &target_url,
        inventory(true, false, false).into_migrations(),
        phase.clone(),
    )
    .await
    .unwrap();
    assert_eq!(
        migrated.apply_next().await.unwrap().as_deref(),
        Some(BACKFILL)
    );
    assert_eq!(migrated.apply_next().await.unwrap().as_deref(), Some(EXTRA));
    assert!(migrated.apply_next().await.unwrap().is_none());
    migrated.close().await.unwrap();
    let mut repeated = StepRunner::connect_phase(
        &target_url,
        inventory(true, false, false).into_migrations(),
        phase,
    )
    .await
    .unwrap();
    assert!(repeated.apply_next().await.unwrap().is_none());
    repeated.close().await.unwrap();

    let journal: rustok_backup_archive::MigrationJournal = serde_json::from_str(&success(
        invoke(
            TARGET,
            "forward_restore",
            &db,
            &["observe-migration-journal"],
        ),
        "observe upgraded target",
    ))
    .unwrap();
    assert_eq!(journal.entries.len(), 4);
    assert_eq!(
        &journal.entries[..2],
        captured.migration_journal.entries.as_slice()
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            &db,
            "SELECT label || '|' || normalized_label FROM recovery_records"
        ),
        "Historical|historical"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            &db,
            "SELECT note FROM business_notes"
        ),
        "retain custom owner"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            &db,
            "SELECT value FROM extra_preferences"
        ),
        "default"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            &db,
            "SELECT count(*) FROM extra_preferences"
        ),
        "1"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            &db,
            "SELECT object_sha256 FROM recovery_records"
        ),
        hash
    );
    assert_eq!(
        sql(
            SOURCE,
            "forward_backup",
            "forward_source",
            "SELECT count(*) FROM business_notes"
        ),
        "2"
    );
    assert_eq!(
        sql(
            SOURCE,
            "forward_backup",
            "forward_source",
            "SELECT count(*) FROM public.seaql_migrations"
        ),
        "2"
    );
    assert_eq!(
        sql(
            SOURCE,
            "forward_backup",
            "forward_source",
            "SELECT to_regclass('public.extra_preferences') IS NULL"
        ),
        "t"
    );
    // A composition without Business Plus may explicitly import the
    // historical database for inspection. The excluded owner's data and
    // history remain intact; this does not run migrations or start serving.
    let partial_target = root.path().join("partial-modules.toml");
    let partial_toml = "schema=2\n[modules]\nfixture_base={crate='rustok-fixture-base',required=true}\nfixture_extra={crate='rustok-fixture-extra'}\n";
    fs::write(&partial_target, partial_toml).unwrap();
    let count = || {
        sql(
            TARGET,
            "postgres",
            "postgres",
            "SELECT count(*) FROM pg_database WHERE datname LIKE 'rustok_restore_%'",
        )
        .parse::<u32>()
        .unwrap()
    };
    // The default complete recovery path has its own reviewed import bound
    // to the exact target declaration. It can use the same sparse isolated
    // runner for a target superset without invoking any partial exception.
    assert!(
        !invoke(
            TARGET,
            "forward_restore",
            "postgres",
            &[
                "preview-full-restore",
                path(&archive),
                path(&partial_target)
            ]
        )
        .status
        .success()
    );
    let full_preview: Value = serde_json::from_str(&success(
        invoke(
            TARGET,
            "forward_restore",
            "postgres",
            &["preview-full-restore", path(&archive), path(&gap_modules)],
        ),
        "complete recovery preview",
    ))
    .unwrap();
    assert_eq!(
        full_preview["plan"]["operation"],
        "isolated_full_database_import"
    );
    assert_eq!(full_preview["plan"]["excluded_modules"], json!([]));
    assert_eq!(full_preview["plan"]["serving_authorized"], false);
    let full_ack = full_preview["acknowledgement_sha256"].as_str().unwrap();
    let before_full = count();
    // Read and review both modes before any database is provisioned. The
    // archive adapter checks the exact bytes and the linked planner separately
    // checks actual target prerequisites, retained owners and pending order.
    let archive_sha = digest(&fs::read(&archive).unwrap());
    let full_target_sha = digest(&fs::read(&gap_modules).unwrap());
    let partial_target_sha = digest(&fs::read(&partial_target).unwrap());
    let partial_evidence = root.path().join("partial-target-evidence");
    let partial_plan = stage_identity_for(&partial_evidence, true, true, true);
    let pre_import =
        |mode: &str, sha: &str, target: &Path, plan: &Path, evidence: &Path, missing: &[&str]| {
            let mut args = vec![
                "preview-restored-history",
                mode,
                "--archive-sha256",
                sha,
                path(&archive),
                path(target),
                path(plan),
                path(evidence),
            ];
            args.extend_from_slice(missing);
            // The database cannot be used, even if the adapter tried.
            invoke(
                TARGET,
                "forward_restore",
                "nonexistent_preimport_database",
                &args,
            )
        };
    // A genuinely captured historical scoped fixture, with the platform
    // marker committed by the ordinary fresh migration runner (not inserted
    // into its journal). It uses synthetic owners, not a stock distribution.
    let scoped_source_db = "forward_scoped_source";
    sql(
        SOURCE,
        "postgres",
        "postgres",
        &format!("CREATE DATABASE {scoped_source_db} OWNER forward_backup TEMPLATE template0"),
    );
    let historical_inventory = || {
        target_inventory_with_platform(
            false,
            false,
            false,
            false,
            vec![Box::new(FixtureStep {
                name: SCOPE_SOURCE,
                fail: false,
            })],
            false,
        )
    };
    let mut scoped_source_runner = StepRunner::connect(
        &url(SOURCE, "forward_backup", scoped_source_db),
        historical_inventory().into_migrations(),
    )
    .await
    .unwrap();
    while scoped_source_runner.apply_next().await.unwrap().is_some() {}
    scoped_source_runner.close().await.unwrap();
    sql(
        SOURCE,
        "forward_backup",
        scoped_source_db,
        &format!(
            "INSERT INTO recovery_records VALUES (1,'Historical','restore/file.bin','{hash}',{}); INSERT INTO business_notes VALUES (1,1,'retain custom owner')",
            object.len()
        ),
    );
    let old_scope_staging = root.path().join("old-scoped-source");
    fs::create_dir_all(old_scope_staging.join("objects")).unwrap();
    fs::copy(
        staging.join("objects/00000000"),
        old_scope_staging.join("objects/00000000"),
    )
    .unwrap();
    fs::copy(
        staging.join("capture.json"),
        old_scope_staging.join("capture.json"),
    )
    .unwrap();
    create_composition(&old_scope_staging, false);
    stage_identity_inventory(&old_scope_staging, false, false, historical_inventory());
    let old_scope_archive = root.path().join("old-scoped.tar");
    success(
        invoke(
            SOURCE,
            "forward_backup",
            scoped_source_db,
            &[
                "capture",
                "--writers-drained",
                path(&old_scope_staging),
                path(&old_scope_archive),
            ],
        ),
        "capture physical scoped fixture",
    );
    let old_scope_manifest =
        rustok_backup_archive::verify(fs::File::open(&old_scope_archive).unwrap()).unwrap();
    assert_eq!(old_scope_manifest.migration_journal.entries.len(), 3);
    let old_scope_sha = digest(&fs::read(&old_scope_archive).unwrap());
    let scoped_inventory = || {
        target_inventory_with_platform(
            true,
            false,
            true,
            false,
            vec![Box::new(FixtureStep {
                name: SCOPE_TARGET,
                fail: false,
            })],
            false,
        )
    };
    let scoped_evidence = root.path().join("scope-target");
    let scoped_plan = stage_identity_inventory(&scoped_evidence, true, false, scoped_inventory());
    let scope_pre_import =
        |mode: &str, source_archive: &Path, digest: &str, target_plan: &Path, evidence: &Path| {
            invoke(
                TARGET,
                "forward_restore",
                "nonexistent_preimport_database",
                &[
                    "preview-restored-history",
                    mode,
                    "--archive-sha256",
                    digest,
                    path(source_archive),
                    path(&gap_modules),
                    path(target_plan),
                    path(evidence),
                ],
            )
        };
    assert!(
        !scope_pre_import(
            "--full",
            &old_scope_archive,
            &old_scope_sha,
            &scoped_plan,
            &scoped_evidence
        )
        .status
        .success()
    );
    assert!(
        !scope_pre_import(
            "--standard-scope-full",
            &archive,
            &archive_sha,
            &gap_plan,
            &interleaved
        )
        .status
        .success()
    );
    let scoped_history_candidate = RestoredHistoryCandidate::read(
        success(
            scope_pre_import(
                "--standard-scope-full",
                &old_scope_archive,
                &old_scope_sha,
                &scoped_plan,
                &scoped_evidence,
            ),
            "changed Standard before import with physical historical marker",
        )
        .as_bytes(),
    )
    .unwrap();
    let review_scoped = |candidate: &RestoredHistoryCandidate| {
        review_restored_history_candidate(
            &scoped_inventory(),
            candidate,
            &old_scope_sha,
            &full_target_sha,
            &candidate.acknowledgement_sha256,
        )
    };
    let pre_scope_review = review_scoped(&scoped_history_candidate).unwrap();
    assert_eq!(
        pre_scope_review.migration_plan.pending,
        [EARLY_EXTRA, BACKFILL]
    );
    let old_scope_row = old_scope_manifest
        .migration_journal
        .entries
        .iter()
        .find(|row| row.version == SCOPE_SOURCE)
        .unwrap();
    assert_eq!(
        pre_scope_review.migration_plan.retained_source_binding,
        Some(CapturedMigration {
            version: SCOPE_SOURCE.to_owned(),
            applied_at: old_scope_row.applied_at,
            owner: MigrationOwner::Platform
        })
    );
    assert_eq!(
        pre_scope_review
            .migration_plan
            .deferred_target_binding
            .as_deref(),
        Some(SCOPE_TARGET)
    );
    assert!(pre_scope_review.excluded_modules.is_empty());
    assert!(
        !pre_scope_review.execution_authorized
            && !pre_scope_review.restore_authorized
            && !pre_scope_review.serving_authorized
    );
    let mut forged_scope = scoped_history_candidate.request.clone();
    let linked_scope_inventory = scoped_inventory();
    forged_scope.installation_binding =
        rustok_migrations::execution::assess_restored_installation_binding(
            linked_scope_inventory
                .migrations()
                .iter()
                .map(String::as_str),
            linked_scope_inventory
                .migrations()
                .iter()
                .map(String::as_str),
        )
        .unwrap();
    assert!(review_scoped(&RestoredHistoryCandidate::new(forged_scope).unwrap()).is_err());
    let mut forged_steps = scoped_history_candidate.request.clone();
    forged_steps.steps.insert(0, SCOPE_TARGET.to_owned());
    assert!(review_scoped(&RestoredHistoryCandidate::new(forged_steps).unwrap()).is_err());
    let scoped_to_unmarked = RestoredHistoryCandidate::read(
        success(
            scope_pre_import(
                "--standard-scope-full",
                &old_scope_archive,
                &old_scope_sha,
                &gap_plan,
                &interleaved,
            ),
            "scoped historical archive to unmarked target",
        )
        .as_bytes(),
    )
    .unwrap();
    let to_unmarked_review = review_restored_history_candidate(
        &inventory(true, false, true),
        &scoped_to_unmarked,
        &old_scope_sha,
        &full_target_sha,
        &scoped_to_unmarked.acknowledgement_sha256,
    )
    .unwrap();
    assert_eq!(
        to_unmarked_review.migration_plan.retained_source_binding,
        pre_scope_review.migration_plan.retained_source_binding
    );
    assert!(
        to_unmarked_review
            .migration_plan
            .deferred_target_binding
            .is_none()
    );
    assert_eq!(
        to_unmarked_review.migration_plan.pending,
        [EARLY_EXTRA, BACKFILL]
    );
    let partial_scoped_inventory = || {
        target_inventory_with_platform(
            true,
            false,
            true,
            true,
            vec![Box::new(FixtureStep {
                name: SCOPE_TARGET,
                fail: false,
            })],
            false,
        )
    };
    let partial_scope_evidence = root.path().join("partial-scope-target");
    let partial_scope_plan = stage_identity_inventory(
        &partial_scope_evidence,
        true,
        true,
        partial_scoped_inventory(),
    );
    assert!(
        !pre_import(
            "--standard-scope-full",
            &archive_sha,
            &partial_target,
            &partial_scope_plan,
            &partial_scope_evidence,
            &[]
        )
        .status
        .success()
    );
    let partial_scope = RestoredHistoryCandidate::read(
        success(
            pre_import(
                "--standard-scope-partial",
                &archive_sha,
                &partial_target,
                &partial_scope_plan,
                &partial_scope_evidence,
                &["business_plus"],
            ),
            "named partial changed Standard before import",
        )
        .as_bytes(),
    )
    .unwrap();
    let partial_scope_review = review_restored_history_candidate(
        &partial_scoped_inventory(),
        &partial_scope,
        &archive_sha,
        &partial_target_sha,
        &partial_scope.acknowledgement_sha256,
    )
    .unwrap();
    assert_eq!(partial_scope_review.excluded_modules, ["business_plus"]);
    assert_eq!(
        partial_scope_review.migration_plan.retained_excluded.len(),
        1
    );
    assert_eq!(
        partial_scope_review.migration_plan.retained_excluded[0].version,
        BUSINESS
    );
    assert_eq!(
        partial_scope_review
            .migration_plan
            .deferred_target_binding
            .as_deref(),
        Some(SCOPE_TARGET)
    );
    assert_eq!(
        partial_scope_review.migration_plan.pending,
        [EARLY_EXTRA, BACKFILL]
    );
    let unmarked_scope_candidate = RestoredHistoryCandidate::read(
        success(
            scope_pre_import(
                "--standard-scope-full",
                &archive,
                &archive_sha,
                &scoped_plan,
                &scoped_evidence,
            ),
            "changed Standard before import with unmarked historical archive",
        )
        .as_bytes(),
    )
    .unwrap();
    let unmarked_scope_review = review_restored_history_candidate(
        &scoped_inventory(),
        &unmarked_scope_candidate,
        &archive_sha,
        &full_target_sha,
        &unmarked_scope_candidate.acknowledgement_sha256,
    )
    .unwrap();
    assert_eq!(
        unmarked_scope_review.migration_plan.pending,
        [EARLY_EXTRA, BACKFILL]
    );
    assert_eq!(count(), before_full);
    let full_candidate = RestoredHistoryCandidate::read(
        success(
            pre_import(
                "--full",
                &archive_sha,
                &gap_modules,
                &gap_plan,
                &interleaved,
                &[],
            ),
            "full history candidate before import",
        )
        .as_bytes(),
    )
    .unwrap();
    assert!(
        !full_candidate.execution_authorized
            && !full_candidate.restore_authorized
            && !full_candidate.serving_authorized
    );
    assert_eq!(
        full_candidate.request.import_acknowledgement_sha256,
        full_ack
    );
    assert!(full_candidate.request.excluded_modules.is_empty());
    assert_eq!(
        full_candidate
            .request
            .target_modules
            .iter()
            .map(|m| (m.slug.as_str(), m.version.as_str(), m.always_on))
            .collect::<Vec<_>>(),
        [
            ("business_plus", "0.1.0", false),
            ("fixture_base", "0.2.0", true),
            ("fixture_extra", "0.1.0", false)
        ]
    );

    assert_eq!(full_candidate.request.steps, [EARLY_EXTRA, BACKFILL]);
    let full_history_review = review_restored_history_candidate(
        &inventory(true, false, true),
        &full_candidate,
        &archive_sha,
        &full_target_sha,
        &full_candidate.acknowledgement_sha256,
    )
    .unwrap();
    assert_eq!(
        full_history_review.migration_plan.pending,
        [EARLY_EXTRA, BACKFILL]
    );
    assert!(
        !full_history_review.execution_authorized
            && !full_history_review.restore_authorized
            && !full_history_review.serving_authorized
    );
    assert!(
        !pre_import(
            "--full",
            &"0".repeat(64),
            &gap_modules,
            &gap_plan,
            &interleaved,
            &[]
        )
        .status
        .success()
    );
    assert!(
        !pre_import(
            "--full",
            &archive_sha,
            &partial_target,
            &partial_plan,
            &partial_evidence,
            &[]
        )
        .status
        .success()
    );
    assert!(
        !pre_import(
            "--partial",
            &archive_sha,
            &partial_target,
            &partial_plan,
            &partial_evidence,
            &[]
        )
        .status
        .success()
    );
    let partial_candidate = RestoredHistoryCandidate::read(
        success(
            pre_import(
                "--partial",
                &archive_sha,
                &partial_target,
                &partial_plan,
                &partial_evidence,
                &["business_plus"],
            ),
            "named optional history candidate before import",
        )
        .as_bytes(),
    )
    .unwrap();
    let partial_history_review = review_restored_history_candidate(
        &target_inventory(true, false, true, true),
        &partial_candidate,
        &archive_sha,
        &partial_target_sha,
        &partial_candidate.acknowledgement_sha256,
    )
    .unwrap();
    assert_eq!(
        partial_history_review.migration_plan.pending,
        [EARLY_EXTRA, BACKFILL]
    );
    assert_eq!(
        partial_history_review
            .migration_plan
            .retained_excluded
            .len(),
        1
    );
    assert_eq!(
        partial_history_review.migration_plan.retained_excluded[0].version,
        BUSINESS
    );
    assert_eq!(
        partial_candidate.request.captured,
        full_candidate.request.captured
    );
    assert_eq!(partial_history_review.excluded_modules, ["business_plus"]);
    assert_eq!(
        partial_history_review.target_modules,
        partial_candidate.request.target_modules
    );
    assert_eq!(
        partial_candidate
            .request
            .target_modules
            .iter()
            .map(|module| module.slug.as_str())
            .collect::<Vec<_>>(),
        ["fixture_base", "fixture_extra"]
    );
    let mut contradictory = partial_candidate.request.clone();
    contradictory.excluded_modules.push("fixture_base".into());
    assert!(RestoredHistoryCandidate::new(contradictory).is_err());
    // The actual linked inventory still contributes EXTRA, even if a forged
    // candidate drops that target owner and computes a fresh checksum.
    let mut omitted_contributor = partial_candidate.request.clone();
    omitted_contributor
        .target_modules
        .retain(|module| module.slug != "fixture_extra");
    let omitted_contributor = RestoredHistoryCandidate::new(omitted_contributor).unwrap();
    assert!(
        review_restored_history_candidate(
            &target_inventory(true, false, true, true),
            &omitted_contributor,
            &archive_sha,
            &partial_target_sha,
            &omitted_contributor.acknowledgement_sha256,
        )
        .is_err()
    );

    assert!(
        review_restored_history_candidate(
            &inventory(true, false, true),
            &full_candidate,
            &"0".repeat(64),
            &full_target_sha,
            &full_candidate.acknowledgement_sha256
        )
        .is_err()
    );
    assert!(
        review_restored_history_candidate(
            &inventory(true, false, true),
            &full_candidate,
            &archive_sha,
            &partial_target_sha,
            &full_candidate.acknowledgement_sha256
        )
        .is_err()
    );
    assert!(
        review_restored_history_candidate(
            &inventory(true, false, false),
            &full_candidate,
            &archive_sha,
            &full_target_sha,
            &full_candidate.acknowledgement_sha256
        )
        .is_err()
    );
    let mut forged = full_candidate.clone();
    forged.restore_authorized = true;
    assert!(
        review_restored_history_candidate(
            &inventory(true, false, true),
            &forged,
            &archive_sha,
            &full_target_sha,
            &forged.acknowledgement_sha256
        )
        .is_err()
    );
    let mut altered = full_candidate.request.clone();
    altered.steps.reverse();
    let altered = RestoredHistoryCandidate::new(altered).unwrap();
    assert!(
        review_restored_history_candidate(
            &inventory(true, false, true),
            &altered,
            &archive_sha,
            &full_target_sha,
            &altered.acknowledgement_sha256
        )
        .is_err()
    );
    // Even a matched exported inventory and fresh digest cannot legitimize
    // adding a previously unapplied prerequisite to the historical base step.
    let new_prereq_dir = root.path().join("preimport-new-prerequisite");
    let new_prereq_plan = stage_identity_inventory(
        &new_prereq_dir,
        true,
        true,
        inventory_with_new_prerequisite(),
    );
    let new_prereq = RestoredHistoryCandidate::read(
        success(
            pre_import(
                "--partial",
                &archive_sha,
                &partial_target,
                &new_prereq_plan,
                &new_prereq_dir,
                &["business_plus"],
            ),
            "declared candidate with new prerequisite",
        )
        .as_bytes(),
    )
    .unwrap();
    assert!(
        review_restored_history_candidate(
            &inventory_with_new_prerequisite(),
            &new_prereq,
            &archive_sha,
            &partial_target_sha,
            &new_prereq.acknowledgement_sha256
        )
        .is_err()
    );
    assert_eq!(count(), before_full);
    let apply_full = |ack: &str, target: &Path| {
        invoke(
            TARGET,
            "forward_restore",
            "postgres",
            &[
                "restore-db-full",
                "--isolated-target",
                "--trusted-archive",
                "--acknowledge",
                ack,
                path(&archive),
                path(&parent),
                path(target),
            ],
        )
    };
    assert!(!apply_full(&"0".repeat(64), &gap_modules).status.success());
    assert!(!apply_full(full_ack, &partial_target).status.success());
    assert_eq!(count(), before_full);
    // A reviewed import lacking cluster observation cannot create a target.
    let unobserved = invoke(
        TARGET,
        "forward_unobserved",
        "postgres",
        &[
            "restore-db-full",
            "--isolated-target",
            "--trusted-archive",
            "--acknowledge",
            full_ack,
            path(&archive),
            path(&parent),
            path(&gap_modules),
        ],
    );
    assert!(!unobserved.status.success());
    assert!(
        String::from_utf8_lossy(&unobserved.stderr)
            .contains("reviewed restore requires PostgreSQL cluster catalog observation")
    );
    assert_eq!(count(), before_full);
    let full_receipt: Value = serde_json::from_str(&success(
        apply_full(full_ack, &gap_modules),
        "complete reviewed database import",
    ))
    .unwrap();
    assert_eq!(count(), before_full + 1);
    assert_eq!(full_receipt["outcome"], "isolated_full_database_import");
    assert_eq!(full_receipt["excluded_modules"], json!([]));
    assert_eq!(full_receipt["migration_authorized"], false);
    assert_eq!(full_receipt["serving_authorized"], false);
    let full_db = full_receipt["database"].as_str().unwrap();
    let full_stage = PathBuf::from(full_receipt["staging"].as_str().unwrap());
    assert_eq!(
        serde_json::from_slice::<Value>(
            &fs::read(full_stage.join("full-import-receipt.json")).unwrap()
        )
        .unwrap(),
        full_receipt
    );
    assert_eq!(
        serde_json::from_slice::<Value>(
            &fs::read(full_stage.join("full-restore-plan.json")).unwrap()
        )
        .unwrap(),
        full_preview
    );
    let prepare_full = |command: &str| {
        invoke(
            TARGET,
            "forward_restore",
            "postgres",
            &[
                command,
                path(&archive),
                path(&full_stage),
                path(&gap_modules),
                path(&gap_plan),
                path(&interleaved),
            ],
        )
    };
    assert!(!prepare_full("prepare-partial-migrations").status.success());
    let mut redirected = full_receipt.clone();
    redirected["database"] = json!(&db);
    let receipt_path = full_stage.join("full-import-receipt.json");
    fs::write(&receipt_path, serde_json::to_vec(&redirected).unwrap()).unwrap();
    assert!(!prepare_full("prepare-full-migrations").status.success());
    fs::write(&receipt_path, serde_json::to_vec(&full_receipt).unwrap()).unwrap();
    let full_request = RestoredPhasePreview::read(
        success(
            prepare_full("prepare-full-migrations"),
            "complete migration request",
        )
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(full_request.request.phase.isolated_database, full_db);
    assert!(full_request.request.phase.excluded_modules.is_empty());
    assert_eq!(full_request.request.phase.steps, [EARLY_EXTRA, BACKFILL]);
    assert_eq!(
        full_request.request.phase.captured,
        full_candidate.request.captured
    );
    assert_eq!(
        full_request.request.target_inventory_sha256,
        full_candidate.request.target_inventory_sha256
    );
    assert_eq!(
        full_request.request.phase.steps,
        full_candidate.request.steps
    );
    assert_eq!(full_request.request.import_acknowledgement_sha256, full_ack);
    let expected_identity: RestoredDatabaseIdentity =
        serde_json::from_value(full_receipt["database_identity"].clone()).unwrap();
    assert_eq!(
        expected_identity,
        full_request.request.phase.database_identity
    );
    assert_eq!(
        expected_identity.system_identifier,
        sql(
            TARGET,
            "postgres",
            "postgres",
            "SELECT system_identifier FROM pg_control_system()"
        )
    );
    assert_eq!(
        expected_identity.database_oid.to_string(),
        sql(
            TARGET,
            "forward_restore",
            full_db,
            "SELECT oid FROM pg_database WHERE datname=current_database()"
        )
    );
    let full_url = url(TARGET, "forward_restore", full_db);
    // Even a freshly re-acknowledged wrong OID is rejected on the connected
    // target, before running any migration.
    let mut wrong_incarnation = full_request.request.clone();
    wrong_incarnation.phase.database_identity.database_oid =
        expected_identity.database_oid.checked_add(1).unwrap();
    let wrong_incarnation = RestoredPhasePreview::new(wrong_incarnation).unwrap();
    assert!(matches!(
        StepRunner::connect_acknowledged_restored_phase(
            &full_url,
            inventory(true, false, true),
            wrong_incarnation.clone(),
            &wrong_incarnation.acknowledgement_sha256
        ).await,
        Err(ExecutionError::InvalidRestoredHistory(message)) if message.contains("cluster and database OID")
    ));
    // Same database name, same captured journal, non-superuser owner and no
    // PUBLIC CONNECT on a genuinely different PostgreSQL cluster.
    sql(
        SOURCE,
        "postgres",
        "postgres",
        &format!("CREATE DATABASE {full_db} TEMPLATE forward_source OWNER forward_backup"),
    );
    sql(
        SOURCE,
        "postgres",
        "postgres",
        &format!("REVOKE CONNECT ON DATABASE {full_db} FROM PUBLIC"),
    );
    assert_eq!(
        sql(
            SOURCE,
            "forward_backup",
            full_db,
            "SELECT count(*) FROM public.seaql_migrations"
        ),
        "2"
    );
    assert!(matches!(
        StepRunner::connect_acknowledged_restored_phase(
            &url(SOURCE, "forward_backup", full_db),
            inventory(true, false, true),
            full_request.clone(),
            &full_request.acknowledgement_sha256
        ).await,
        Err(ExecutionError::InvalidRestoredHistory(message)) if message.contains("cluster and database OID")
    ));
    for (port, user) in [(SOURCE, "forward_backup"), (TARGET, "forward_restore")] {
        assert_eq!(
            sql(
                port,
                user,
                full_db,
                "SELECT to_regclass('public.extra_preferences') IS NULL"
            ),
            "t"
        );
        assert_eq!(
            sql(
                port,
                user,
                full_db,
                "SELECT count(*) FROM public.seaql_migrations"
            ),
            "2"
        );
    }

    // Same reviewed full import, but a different Standard scope marker in the
    // target's actual linked synthetic inventory. Prepare a review candidate
    // from the real archive and prior import receipt; ordinary execution
    // must refuse it, and neither marker is an executable data migration.
    let candidate = RestoredPhasePreview::read(
        success(
            invoke(
                TARGET,
                "forward_restore",
                "postgres",
                &[
                    "prepare-standard-scope-review",
                    "--full",
                    path(&archive),
                    path(&full_stage),
                    path(&gap_modules),
                    path(&scoped_plan),
                    path(&scoped_evidence),
                ],
            ),
            "changed Standard scope review handoff",
        )
        .as_bytes(),
    )
    .unwrap();
    let scope_review = review_standard_scope_request(
        &scoped_inventory(),
        &candidate,
        &candidate.acknowledgement_sha256,
    )
    .unwrap();
    assert_eq!(scope_review.migration_plan.pending, [EARLY_EXTRA, BACKFILL]);
    assert_eq!(
        scope_review.migration_plan,
        unmarked_scope_review.migration_plan
    );
    assert_eq!(
        scope_review.binding,
        unmarked_scope_review.installation_binding
    );
    assert_eq!(
        candidate.request.phase.captured,
        unmarked_scope_candidate.request.captured
    );
    assert_eq!(
        candidate.request.phase.steps,
        unmarked_scope_candidate.request.steps
    );
    assert_eq!(
        candidate.request.import_acknowledgement_sha256,
        unmarked_scope_candidate
            .request
            .import_acknowledgement_sha256
    );

    assert_eq!(
        scope_review
            .migration_plan
            .deferred_target_binding
            .as_deref(),
        Some(SCOPE_TARGET)
    );
    assert!(
        scope_review
            .migration_plan
            .retained_source_binding
            .is_none()
    );
    assert!(!scope_review.execution_authorized && !scope_review.serving_authorized);
    assert!(
        StepRunner::connect_acknowledged_restored_phase(
            &full_url,
            scoped_inventory(),
            candidate.clone(),
            &candidate.acknowledgement_sha256
        )
        .await
        .is_err()
    );
    assert!(
        review_standard_scope_request(
            &inventory(true, false, true),
            &candidate,
            &candidate.acknowledgement_sha256
        )
        .is_err()
    );
    assert!(
        review_standard_scope_request(&scoped_inventory(), &candidate, &"0".repeat(64)).is_err()
    );
    let mut wrong_scope_steps = candidate.request.clone();
    wrong_scope_steps
        .phase
        .steps
        .insert(0, SCOPE_TARGET.to_owned());
    let wrong_scope_steps = RestoredPhasePreview::new(wrong_scope_steps).unwrap();
    assert!(
        review_standard_scope_request(
            &scoped_inventory(),
            &wrong_scope_steps,
            &wrong_scope_steps.acknowledgement_sha256
        )
        .is_err()
    );
    let old_marker = CapturedMigration {
        version: SCOPE_SOURCE.to_owned(),
        applied_at: 123,
        owner: MigrationOwner::Platform,
    };
    let mut old_scoped_history = candidate.request.phase.captured.clone();
    old_scoped_history.push(old_marker.clone());
    old_scoped_history.sort_by(|a, b| a.version.cmp(&b.version));
    let from_scoped =
        review_standard_scope_migrations(&scoped_inventory(), &old_scoped_history, &[]).unwrap();
    assert_eq!(
        from_scoped.migration_plan.retained_source_binding,
        Some(old_marker.clone())
    );
    assert_eq!(
        from_scoped
            .migration_plan
            .deferred_target_binding
            .as_deref(),
        Some(SCOPE_TARGET)
    );
    let to_unmarked =
        review_standard_scope_migrations(&inventory(true, false, true), &old_scoped_history, &[])
            .unwrap();
    assert_eq!(
        to_unmarked.migration_plan.retained_source_binding,
        Some(old_marker)
    );
    assert!(to_unmarked.migration_plan.deferred_target_binding.is_none());
    assert_eq!(to_unmarked.migration_plan.pending, [EARLY_EXTRA, BACKFILL]);
    // A platform marker explicitly referenced by a domain migration cannot
    // be deferred: that would bypass a prerequisite.
    struct RequiresScopeMarker;
    impl MigrationSource for RequiresScopeMarker {
        fn migrations(&self) -> Vec<Box<dyn MigrationTrait>> {
            FixtureOwner {
                names: vec![BASE, BACKFILL],
                fail: false,
            }
            .migrations()
        }
        fn migration_dependencies(&self) -> Vec<MigrationDependencyDescriptor> {
            vec![MigrationDependencyDescriptor::new(
                BACKFILL,
                vec![SCOPE_TARGET],
            )]
        }
    }
    let requires = RequiresScopeMarker;
    let business = FixtureOwner {
        names: vec![BUSINESS],
        fail: false,
    };
    let dependent_inventory = MigrationInventory::compose(
        vec![Box::new(FixtureStep {
            name: SCOPE_TARGET,
            fail: false,
        })],
        &[
            ModuleMigrationSource::from_source("fixture_base", &requires),
            ModuleMigrationSource::from_source("business_plus", &business),
        ],
    )
    .unwrap();
    assert!(
        review_standard_scope_migrations(&dependent_inventory, &old_scoped_history, &[]).is_err()
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            full_db,
            "SELECT count(*) FROM public.seaql_migrations"
        ),
        "2"
    );

    // Separate create-only reviewed target for genuine scope DDL. The
    // signed authorization is fixture-only evidence from an independent
    // key, not a production policy issuer or a serving grant.
    use base64::{Engine, engine::general_purpose::STANDARD};
    use chrono::{Duration, Utc};
    use ed25519_dalek::{Signer, SigningKey};
    let scope_receipt: Value = serde_json::from_str(&success(
        apply_full(full_ack, &gap_modules),
        "isolated Standard scope execution import",
    ))
    .unwrap();
    let scope_db = scope_receipt["database"].as_str().unwrap();
    let scope_dir = PathBuf::from(scope_receipt["staging"].as_str().unwrap());
    let scope_url = url(TARGET, "forward_restore", scope_db);
    let scope_candidate = RestoredPhasePreview::read(
        success(
            invoke(
                TARGET,
                "forward_restore",
                "postgres",
                &[
                    "prepare-standard-scope-review",
                    "--full",
                    path(&archive),
                    path(&scope_dir),
                    path(&gap_modules),
                    path(&scoped_plan),
                    path(&scoped_evidence),
                ],
            ),
            "signed scope candidate",
        )
        .as_bytes(),
    )
    .unwrap();
    // Independently replay the target owner schemas from an empty database.
    // The synthetic scope marker has no data DDL and does not belong in this
    // reference schema. The separate review still binds its exact inventory.
    let reference_db = "rustok_restore_schema_reference";
    sql(
        TARGET,
        "forward_restore",
        "postgres",
        &format!("CREATE DATABASE {reference_db} TEMPLATE template0"),
    );
    sql(
        TARGET,
        "forward_restore",
        "postgres",
        &format!("REVOKE CONNECT ON DATABASE {reference_db} FROM PUBLIC"),
    );
    let reference_url = url(TARGET, "forward_restore", reference_db);
    let mut reference_runner = StepRunner::connect(
        &reference_url,
        inventory(true, false, true).into_migrations(),
    )
    .await
    .unwrap();
    while reference_runner.apply_next().await.unwrap().is_some() {}
    reference_runner.close().await.unwrap();
    let schema_evidence = observe_standard_scope_schema_reference(
        &reference_url,
        &scoped_inventory(),
        Path::new("pg_dump"),
    )
    .await
    .unwrap();
    assert_eq!(schema_evidence.reference_database, reference_db);
    assert_ne!(
        schema_evidence.reference_database_identity,
        scope_candidate.request.phase.database_identity
    );
    assert_eq!(
        schema_evidence.target_inventory_sha256,
        scope_candidate.request.target_inventory_sha256
    );
    let signing_key = SigningKey::from_bytes(&[43; 32]);
    let trusted_key = STANDARD.encode(signing_key.verifying_key().to_bytes());
    let now = Utc::now();
    let sign = |payload: StandardScopeExecutionPayload| {
        let signature =
            signing_key.sign(&rustok_api::manifest_hash::canonical_json_bytes(&payload).unwrap());
        StandardScopeExecutionAuthorization {
            payload,
            signature: STANDARD.encode(signature.to_bytes()),
        }
    };
    let payload = StandardScopeExecutionPayload {
        contract: STANDARD_SCOPE_EXECUTION_CONTRACT.to_owned(),
        operation_id: "00000000-0000-0000-0000-000000000001".parse().unwrap(),
        actor_id: "00000000-0000-0000-0000-000000000002".parse().unwrap(),
        policy_revision: "disposable-fixture-policy".to_owned(),
        request_sha256: scope_candidate.acknowledgement_sha256.clone(),
        target_release_receipt_digest: format!("sha256:{}", "a".repeat(64)),
        source_compatibility_evidence_digest: format!("sha256:{}", "b".repeat(64)),
        target_schema_evidence_digest: schema_evidence.digest().unwrap(),
        signer_key_digest: format!("sha256:{}", digest(&signing_key.verifying_key().to_bytes())),
        issued_at: now - Duration::seconds(1),
        expires_at: now + Duration::minutes(10),
    };
    let permit = sign(payload.clone());
    use rustok_backup::{
        ControlDatabaseConfig, RecoveryLedger, RecoveryOperationBinding, RecoveryPhase,
    };
    let control = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    #[cfg(feature = "catalog-control")]
    let catalog_records = {
        let bytes = fs::read(&archive).unwrap();
        let sha = digest(&bytes);
        let register = |path: &Path, expected: &str| {
            Command::new(BINARY)
                .args(["catalog-register", "--archive-sha256", expected])
                .arg(path)
                .output()
                .unwrap()
        };
        assert!(!register(&archive, &"0".repeat(64)).status.success());
        let corrupt = root.path().join("corrupt-catalog.tar");
        fs::write(&corrupt, &bytes[..512]).unwrap();
        let corrupt_sha = digest(&bytes[..512]);
        assert!(!register(&corrupt, &corrupt_sha).status.success());
        assert!(control.archive(&corrupt_sha).await.unwrap().is_none());
        assert!(
            control
                .archives(None, 100)
                .await
                .unwrap()
                .records
                .is_empty()
        );
        let (verified_facts, expected_passport) =
            rustok_backup_archive::verified_catalog_entry(fs::File::open(&archive).unwrap(), &sha)
                .unwrap();
        assert_eq!(
            expected_passport.migration_journal_sha256,
            captured.migration_journal.entries_sha256
        );
        assert_eq!(expected_passport.migration_count, 2);
        assert_eq!(
            expected_passport
                .modules
                .iter()
                .map(|m| m.slug.as_str())
                .collect::<Vec<_>>(),
            captured
                .composition
                .modules
                .iter()
                .map(|m| m.slug.as_str())
                .collect::<Vec<_>>()
        );
        assert!(
            control
                .archive_passport(&"0".repeat(64))
                .await
                .unwrap()
                .is_none()
        );
        assert!(control.archive_passport("invalid").await.is_err());
        assert!(matches!(
            control.initialize_catalog_passports().await,
            Err(rustok_backup::LedgerError::CatalogAlreadyInitialized)
        ));
        // Simulate the previous schema only in this disposable, empty control
        // fixture; failed registration must not leave even a catalog row.
        {
            use sea_orm_migration::sea_orm::{ConnectionTrait, Database, DbBackend, Statement};
            let direct =
                Database::connect(std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE_URL").unwrap())
                    .await
                    .unwrap();
            direct
                .execute_unprepared("DROP TABLE backup_control.archive_passports")
                .await
                .unwrap();
            assert!(matches!(
                control.require_catalog_passports().await,
                Err(rustok_backup::LedgerError::Prerequisite)
            ));
            assert!(!register(&archive, &sha).status.success());
            assert!(control.archive(&sha).await.unwrap().is_none());
            direct.execute_raw(Statement::from_sql_and_values(DbBackend::Postgres,
                "INSERT INTO backup_control.archives(archive_sha256,archive_bytes,database_bytes,format_version,postgres_major,composition_sha256,module_count,object_count) VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",
                [sha.clone().into(), verified_facts.archive_bytes.into(), verified_facts.database_bytes.into(),
                    verified_facts.format_version.into(), verified_facts.postgres_major.into(),
                    verified_facts.composition_sha256.clone().into(), verified_facts.module_count.into(), verified_facts.object_count.into()])).await.unwrap();
            direct.close().await.unwrap();
        }
        let historical = control.archive(&sha).await.unwrap().unwrap();
        control.initialize_catalog_passports().await.unwrap();
        control.require_catalog_passports().await.unwrap();
        assert!(matches!(
            control.archive_passport(&sha).await,
            Err(rustok_backup::LedgerError::Prerequisite)
        ));
        let receipt: rustok_backup::ArchiveRecord = serde_json::from_str(&success(
            register(&archive, &sha),
            "catalog actual verified archive",
        ))
        .unwrap();
        assert_eq!(receipt, historical);
        assert_eq!(receipt.facts.archive_sha256, sha);
        assert_eq!(
            control.archive_passport(&sha).await.unwrap(),
            Some(expected_passport.clone())
        );
        let mut wrong = expected_passport.clone();
        wrong.migration_journal_sha256 = "b".repeat(64);
        assert!(matches!(
            control.register_archive(&receipt.facts, &wrong).await,
            Err(rustok_backup::LedgerError::Conflict)
        ));
        wrong.archive_sha256 = "0".repeat(64);
        assert!(matches!(
            control.register_archive(&receipt.facts, &wrong).await,
            Err(rustok_backup::LedgerError::Invalid)
        ));
        assert_eq!(
            control.archive_passport(&sha).await.unwrap(),
            Some(expected_passport.clone())
        );
        assert_eq!(
            receipt.facts.archive_bytes,
            <i64 as TryFrom<usize>>::try_from(bytes.len()).unwrap()
        );
        assert_eq!(
            receipt.facts.database_bytes,
            <i64 as TryFrom<u64>>::try_from(captured.database.bytes).unwrap()
        );
        assert_eq!(
            receipt.facts.composition_sha256,
            captured.composition.declared_manifest_sha256
        );
        assert_eq!(receipt.facts.module_count, 2);
        assert_eq!(receipt.facts.object_count, 1);
        let repeated: rustok_backup::ArchiveRecord =
            serde_json::from_str(&success(register(&archive, &sha), "catalog repeat")).unwrap();
        assert_eq!(receipt, repeated);
        let mut conflict = receipt.facts.clone();
        conflict.object_count += 1;
        assert!(matches!(
            control
                .register_archive(&conflict, &expected_passport)
                .await,
            Err(rustok_backup::LedgerError::Conflict)
        ));
        // A different valid archive byte stream is a distinct index entry,
        // even when the archived objects and module composition are unchanged.
        let padded = root.path().join("padded-catalog.tar");
        let mut padded_bytes = bytes;
        padded_bytes.extend([0u8; 512]);
        fs::write(&padded, &padded_bytes).unwrap();
        let padded_sha = digest(&padded_bytes);
        let second: rustok_backup::ArchiveRecord = serde_json::from_str(&success(
            register(&padded, &padded_sha),
            "catalog distinct valid archive",
        ))
        .unwrap();
        assert_ne!(receipt.facts.archive_sha256, second.facts.archive_sha256);
        let mut padded_passport = expected_passport.clone();
        padded_passport.archive_sha256 = padded_sha.clone();
        assert_eq!(
            control.archive_passport(&padded_sha).await.unwrap(),
            Some(padded_passport)
        );
        let first_page = control.archives(None, 1).await.unwrap();
        assert_eq!(first_page.records.len(), 1);
        let second_page = control
            .archives(first_page.next_after.as_deref(), 1)
            .await
            .unwrap();
        assert_eq!(second_page.records.len(), 1);
        assert!(second_page.next_after.is_none());
        assert!(
            first_page.records[0].facts.archive_sha256
                < second_page.records[0].facts.archive_sha256
        );
        assert!(control.archives(None, 0).await.is_err());
        assert!(control.archives(Some("invalid"), 1).await.is_err());
        assert!(matches!(
            control.initialize_catalog().await,
            Err(rustok_backup::LedgerError::CatalogAlreadyInitialized)
        ));
        {
            use sea_orm_migration::sea_orm::{ConnectionTrait, Database};
            let direct =
                Database::connect(std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE_URL").unwrap())
                    .await
                    .unwrap();
            for sql in [
                "UPDATE backup_control.archives SET object_count=0",
                "DELETE FROM backup_control.archives",
                "TRUNCATE backup_control.archives",
                "UPDATE backup_control.archive_passports SET document='{}'",
                "DELETE FROM backup_control.archive_passports",
                "TRUNCATE backup_control.archive_passports",
            ] {
                assert!(direct.execute_unprepared(sql).await.is_err());
            }
            direct.close().await.unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
            let vault_root = root.path().join("vault");
            let wrong_root = root.path().join("wrong-vault");
            for dir in [&vault_root, &wrong_root] {
                fs::create_dir(dir).unwrap();
                fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
            }
            let vault_id = "00000000-0000-0000-0000-000000000072";
            let vault_call = |directory: &Path, args: &[&str]| {
                Command::new(BINARY)
                    .env("RUSTOK_BACKUP_VAULT_ROOT", directory)
                    .env("RUSTOK_BACKUP_VAULT_ID", vault_id)
                    .args(args)
                    .output()
                    .unwrap()
            };
            let pin: rustok_backup::VaultPin = serde_json::from_str(&success(
                vault_call(&vault_root, &["vault-enroll", "--confirm"]),
                "enroll empty independent vault",
            ))
            .unwrap();
            assert!(
                !vault_call(&wrong_root, &["vault-enroll", "--confirm"])
                    .status
                    .success()
            );
            let sha = &receipt.facts.archive_sha256;
            let stored = vault_root.join(format!("{sha}.tar"));
            let store = ["catalog-store", "--archive-sha256", sha, path(&archive)];
            assert!(!vault_call(&wrong_root, &store).status.success());
            let copy: rustok_backup::ArchiveCopy = serde_json::from_str(&success(
                vault_call(&vault_root, &store),
                "store actual archive in independent vault",
            ))
            .unwrap();
            assert_eq!(copy.vault, pin);
            assert_eq!(fs::read(&stored).unwrap(), fs::read(&archive).unwrap());
            assert_eq!(
                fs::metadata(&stored).unwrap().permissions().mode() & 0o077,
                0
            );
            assert_eq!(fs::metadata(&stored).unwrap().nlink(), 1);
            let verify_copy = ["catalog-verify-copy", "--archive-sha256", sha];
            let read: rustok_backup::ArchiveCopy = serde_json::from_str(&success(
                vault_call(&vault_root, &verify_copy),
                "live copy readback",
            ))
            .unwrap();
            assert_eq!(read, copy);
            let replay: rustok_backup::ArchiveCopy = serde_json::from_str(&success(
                vault_call(&vault_root, &store),
                "exact copy replay",
            ))
            .unwrap();
            assert_eq!(replay, copy);
            assert_eq!(
                control.archive_copy(sha, &pin).await.unwrap(),
                Some(copy.clone())
            );
            let second_key = &second.facts.archive_sha256;
            let orphan = vault_root.join(format!("{second_key}.tar"));
            let second_store = [
                "catalog-store",
                "--archive-sha256",
                second_key,
                path(&padded),
            ];
            assert!(
                !vault_call(
                    &vault_root,
                    &[
                        "catalog-store",
                        "--archive-sha256",
                        second_key,
                        path(&corrupt)
                    ]
                )
                .status
                .success()
            );
            assert!(!orphan.exists());
            assert!(
                control
                    .archive_copy(second_key, &pin)
                    .await
                    .unwrap()
                    .is_none()
            );
            fs::hard_link(&padded, &orphan).unwrap();
            assert!(!vault_call(&vault_root, &second_store).status.success());
            fs::remove_file(&orphan).unwrap();
            symlink(&padded, &orphan).unwrap();
            assert!(!vault_call(&vault_root, &second_store).status.success());
            fs::remove_file(&orphan).unwrap();
            fs::write(&orphan, b"not the archive").unwrap();
            fs::set_permissions(&orphan, fs::Permissions::from_mode(0o600)).unwrap();
            assert!(!vault_call(&vault_root, &second_store).status.success());
            assert_eq!(fs::read(&orphan).unwrap(), b"not the archive");
            assert!(
                control
                    .archive_copy(second_key, &pin)
                    .await
                    .unwrap()
                    .is_none()
            );
            fs::remove_file(&orphan).unwrap();
            // Simulate a crash after durable file publication, before catalog receipt.
            fs::copy(&padded, &orphan).unwrap();
            fs::set_permissions(&orphan, fs::Permissions::from_mode(0o600)).unwrap();
            success(
                vault_call(&vault_root, &second_store),
                "reconcile verified orphan copy",
            );
            let mut corrupt = fs::read(&stored).unwrap();
            corrupt[0] ^= 1;
            fs::write(&stored, &corrupt).unwrap();
            assert!(!vault_call(&vault_root, &verify_copy).status.success());
            assert!(!vault_call(&vault_root, &store).status.success());
            assert_eq!(fs::read(&stored).unwrap(), corrupt);
            fs::remove_file(&stored).unwrap();
            assert!(!vault_call(&vault_root, &store).status.success());
            assert!(!stored.exists());
            assert_eq!(control.archive_copy(sha, &pin).await.unwrap(), Some(copy));
            {
                use sea_orm_migration::sea_orm::{ConnectionTrait, Database};
                let direct =
                    Database::connect(std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE_URL").unwrap())
                        .await
                        .unwrap();
                for sql in [
                    "UPDATE backup_control.vaults SET root_inode='1'",
                    "DELETE FROM backup_control.archive_copies",
                    "TRUNCATE backup_control.archive_copies",
                ] {
                    assert!(direct.execute_unprepared(sql).await.is_err());
                }
                direct.close().await.unwrap();
            }
        }
        vec![receipt, second]
    };
    let binding = RecoveryOperationBinding {
        operation_id: permit.payload.operation_id,
        actor_id: permit.payload.actor_id,
        reviewed_request_sha256: scope_candidate.acknowledgement_sha256.clone(),
        archive_sha256: scope_candidate.request.archive_sha256.clone(),
        target_release_receipt_digest: permit.payload.target_release_receipt_digest.clone(),
        target_database: scope_candidate.request.phase.isolated_database.clone(),
        target_identity: scope_candidate.request.phase.database_identity.clone(),
    };
    let started = control.begin(&binding).await.unwrap();
    assert_eq!(started.phase, RecoveryPhase::Reviewed);
    assert_eq!(control.begin(&binding).await.unwrap(), started);

    let mut tampered = permit.clone();
    tampered.payload.policy_revision = "changed".into();
    let mut expired = payload.clone();
    expired.issued_at = now - Duration::minutes(10);
    expired.expires_at = now - Duration::seconds(1);
    let mut wrong_request = payload.clone();
    wrong_request.request_sha256 = candidate.acknowledgement_sha256.clone();
    let mut missing_evidence = payload.clone();
    missing_evidence
        .source_compatibility_evidence_digest
        .clear();
    for denied in [
        tampered,
        sign(expired),
        sign(wrong_request),
        sign(missing_evidence),
    ] {
        assert!(
            StepRunner::connect_authorized_standard_scope(
                &scope_url,
                scoped_inventory(),
                scope_candidate.clone(),
                &scope_candidate.acknowledgement_sha256,
                &denied,
                &trusted_key
            )
            .await
            .is_err()
        );
    }
    let wrong_key = STANDARD.encode(SigningKey::from_bytes(&[44; 32]).verifying_key().to_bytes());
    assert!(
        StepRunner::connect_authorized_standard_scope(
            &scope_url,
            scoped_inventory(),
            scope_candidate.clone(),
            &scope_candidate.acknowledgement_sha256,
            &permit,
            &wrong_key
        )
        .await
        .is_err()
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            scope_db,
            "SELECT count(*) FROM public.seaql_migrations"
        ),
        "2"
    );
    let scoped_failing = target_inventory_with_platform(
        true,
        true,
        true,
        false,
        vec![Box::new(FixtureStep {
            name: SCOPE_TARGET,
            fail: false,
        })],
        false,
    );
    let mut failing = StepRunner::connect_authorized_standard_scope(
        &scope_url,
        scoped_failing,
        scope_candidate.clone(),
        &scope_candidate.acknowledgement_sha256,
        &permit,
        &trusted_key,
    )
    .await
    .unwrap();
    assert_eq!(
        failing.apply_next().await.unwrap().as_deref(),
        Some(EARLY_EXTRA)
    );
    assert!(matches!(
        failing.apply_next().await,
        Err(ExecutionError::Migration { .. })
    ));
    assert!(failing.observe_standard_scope_completion().await.is_err());
    failing.close().await.unwrap();
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            scope_db,
            "SELECT count(*) FROM public.seaql_migrations"
        ),
        "3"
    );
    let mut scoped_runner = StepRunner::connect_authorized_standard_scope(
        &scope_url,
        scoped_inventory(),
        scope_candidate.clone(),
        &scope_candidate.acknowledgement_sha256,
        &permit,
        &trusted_key,
    )
    .await
    .unwrap();
    assert_eq!(
        scoped_runner
            .pending_migrations()
            .unwrap()
            .collect::<Vec<_>>(),
        [BACKFILL]
    );
    assert!(
        scoped_runner
            .observe_standard_scope_completion()
            .await
            .is_err()
    );
    assert_eq!(
        scoped_runner.apply_next().await.unwrap().as_deref(),
        Some(BACKFILL)
    );
    assert!(scoped_runner.apply_next().await.unwrap().is_none());
    let completion = scoped_runner
        .observe_standard_scope_completion()
        .await
        .unwrap();
    completion.validate_integrity().unwrap();
    assert_eq!(completion.payload.operation_id, permit.payload.operation_id);
    assert_eq!(
        completion.payload.reviewed_request_sha256,
        scope_candidate.acknowledgement_sha256
    );
    assert_eq!(
        completion.payload.signed_authorization_sha256,
        rustok_api::manifest_hash::hash_manifest(&permit).unwrap()
    );
    assert_eq!(
        completion.payload.captured_journal_sha256,
        captured.migration_journal.entries_sha256
    );
    assert_eq!(
        completion.payload.completed_data_steps,
        [EARLY_EXTRA, BACKFILL]
    );
    assert_eq!(
        completion.payload.deferred_target_binding.as_deref(),
        Some(SCOPE_TARGET)
    );
    assert_eq!(completion.payload.terminal_journal.len(), 4);
    assert!(
        !completion.payload.serving_authorized
            && !completion.payload.storage_verified
            && !completion.payload.active_schema_verified
    );
    let receipt_file = scope_dir.join("scope-completion.json");
    completion.write_new(&receipt_file).unwrap();
    let migrated = control
        .record_migrated(&binding, &completion.receipt_sha256)
        .await
        .unwrap();
    assert_eq!(migrated.phase, RecoveryPhase::Migrated);
    assert_eq!(
        control
            .record_migrated(&binding, &completion.receipt_sha256)
            .await
            .unwrap(),
        migrated
    );

    let initial_receipt_bytes = fs::read(&receipt_file).unwrap();
    assert!(completion.write_new(&receipt_file).is_err());
    assert_eq!(fs::read(&receipt_file).unwrap(), initial_receipt_bytes);
    let read_back = rustok_migrations::execution::StandardScopeCompletionReceipt::read(
        initial_receipt_bytes.as_slice(),
    )
    .unwrap();
    assert_eq!(read_back, completion);
    let mut tampered_completion = completion.clone();
    tampered_completion.payload.serving_authorized = true;
    tampered_completion.receipt_sha256 =
        rustok_api::manifest_hash::hash_manifest(&tampered_completion.payload).unwrap();
    assert!(tampered_completion.validate_integrity().is_err());
    let mut changed_history = completion.clone();
    changed_history
        .payload
        .terminal_journal
        .iter_mut()
        .find(|row| row.version == BASE)
        .unwrap()
        .applied_at += 1;
    changed_history.payload.terminal_journal_sha256 =
        digest(&serde_json::to_vec(&changed_history.payload.terminal_journal).unwrap());
    changed_history.receipt_sha256 =
        rustok_api::manifest_hash::hash_manifest(&changed_history.payload).unwrap();
    assert!(changed_history.validate_integrity().is_err());
    macro_rules! verify_completion {
        ($url:expr, $permit:expr, $key:expr, $receipt:expr) => {
            verify_standard_scope_completion(
                $url,
                scoped_inventory(),
                &scope_candidate,
                &scope_candidate.acknowledgement_sha256,
                $permit,
                $key,
                $receipt,
            )
            .await
        };
    }
    // A separate observation must not race the live migration writer.
    assert!(matches!(
        verify_completion!(&scope_url, &permit, &trusted_key, &completion),
        Err(ExecutionError::ConcurrentWriter)
    ));
    scoped_runner.close().await.unwrap();
    let mut replay_scope = StepRunner::connect_authorized_standard_scope(
        &scope_url,
        scoped_inventory(),
        scope_candidate.clone(),
        &scope_candidate.acknowledgement_sha256,
        &permit,
        &trusted_key,
    )
    .await
    .unwrap();
    assert!(replay_scope.apply_next().await.unwrap().is_none());
    assert_eq!(
        replay_scope
            .observe_standard_scope_completion()
            .await
            .unwrap(),
        completion
    );
    replay_scope.close().await.unwrap();
    // Independent, read-only observation of the exact terminal journal.
    verify_completion!(&scope_url, &permit, &trusted_key, &completion).unwrap();
    macro_rules! verify_schema {
        ($url:expr, $evidence:expr) => {
            verify_standard_scope_schema(
                $url,
                scoped_inventory(),
                &scope_candidate,
                &scope_candidate.acknowledgement_sha256,
                &permit,
                &trusted_key,
                &completion,
                $evidence,
                Path::new("pg_dump"),
            )
            .await
        };
    }
    verify_schema!(&scope_url, &schema_evidence).unwrap();
    // Review a deliberately nominated fixture roster against the actual
    // terminal database observation and independently read archive/root.
    // These synthetic reports exercise composition, not a claim of native
    // Media/Translation coverage; their actual owner tests run separately.
    use rustok_migrations::execution::{
        RestoredOwnerCoverageBundle, RestoredOwnerReferenceObservation, RestoredOwnerScope,
        review_owner_reference_coverage,
    };
    use sea_orm_migration::sea_orm::{AccessMode, Database, IsolationLevel, TransactionTrait};
    let observer = Database::connect(scope_url.as_str()).await.unwrap();
    let tx = observer
        .begin_with_config(
            Some(IsolationLevel::RepeatableRead),
            Some(AccessMode::ReadOnly),
        )
        .await
        .unwrap();
    let db_observation = rustok_core::migrations::observe_restored_database(&tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    observer.close().await.unwrap();
    assert_eq!(
        db_observation.terminal_journal_sha256,
        completion.payload.terminal_journal_sha256
    );
    assert_eq!(
        db_observation.database_identity,
        completion.payload.database_identity
    );
    let storage_observation = rustok_backup_archive::verify_local_storage(
        fs::File::open(&archive).unwrap(),
        Path::new(local.trim()),
        &scope_candidate.request.archive_sha256,
    )
    .await
    .unwrap();
    // Direct async library entry points also run inside this Tokio test.
    // The CLI paths are covered independently by the existing roundtrip.
    let second_root =
        rustok_backup_archive::restore_local_storage(fs::File::open(&archive).unwrap(), &parent)
            .await
            .unwrap();
    let second_observation = rustok_backup_archive::verify_local_storage(
        fs::File::open(&archive).unwrap(),
        &second_root,
        &scope_candidate.request.archive_sha256,
    )
    .await
    .unwrap();
    assert_ne!(
        second_observation.root_inode,
        storage_observation.root_inode
    );
    assert_eq!(
        second_observation.archive_sha256,
        storage_observation.archive_sha256
    );
    assert_eq!(
        second_observation.object_bytes,
        storage_observation.object_bytes
    );
    let scope_a = RestoredOwnerScope {
        owner: "fixture_base".into(),
        tenant_id: "00000000-0000-0000-0000-000000000011".parse().unwrap(),
    };
    let scope_b = RestoredOwnerScope {
        owner: "business_plus".into(),
        tenant_id: "00000000-0000-0000-0000-000000000022".parse().unwrap(),
    };
    let root_device = storage_observation.root_device;
    let root_inode = storage_observation.root_inode;
    let mint = |scope: &RestoredOwnerScope| RestoredOwnerReferenceObservation {
        owner: scope.owner.clone(),
        tenant_id: scope.tenant_id,
        database: db_observation.clone(),
        root_device,
        root_inode,
        verified: true,
    };
    let mut bundle = RestoredOwnerCoverageBundle {
        reviewed_request_sha256: scope_candidate.acknowledgement_sha256.clone(),
        root_device: storage_observation.root_device,
        root_inode: storage_observation.root_inode,
        required: vec![scope_a.clone(), scope_b.clone()],
        observations: vec![mint(&scope_a), mint(&scope_b)],
        storage: storage_observation,
    };
    let review = review_owner_reference_coverage(&completion, &bundle).unwrap();
    assert_eq!(review.covered_scopes, 2);
    assert!(
        review.reported_scope_matches && !review.all_owners_verified && !review.serving_authorized
    );
    let missing = bundle.observations.pop().unwrap();
    assert!(review_owner_reference_coverage(&completion, &bundle).is_err());
    bundle.observations.push(bundle.observations[0].clone());
    assert!(review_owner_reference_coverage(&completion, &bundle).is_err());
    bundle.observations[1] = missing;
    let mut wrong = bundle.observations[1].clone();
    wrong.database.terminal_journal_sha256 = "f".repeat(64);
    bundle.observations[1] = wrong;
    assert!(review_owner_reference_coverage(&completion, &bundle).is_err());
    bundle.observations[1] = mint(&scope_b);
    bundle.observations[1]
        .database
        .database_identity
        .database_oid += 1;
    assert!(review_owner_reference_coverage(&completion, &bundle).is_err());
    bundle.observations[1] = mint(&scope_b);
    bundle.observations[1].root_inode += 1;
    assert!(review_owner_reference_coverage(&completion, &bundle).is_err());
    bundle.observations[1] = mint(&scope_b);
    bundle.observations[1].verified = false;
    assert!(review_owner_reference_coverage(&completion, &bundle).is_err());
    bundle.observations[1] = mint(&scope_b);
    bundle.observations[1].tenant_id = scope_a.tenant_id;
    assert!(review_owner_reference_coverage(&completion, &bundle).is_err());
    bundle.observations[1] = mint(&scope_b);
    let original_digest = bundle.storage.archive_sha256.clone();
    bundle.storage.archive_sha256 = "d".repeat(64);
    assert!(review_owner_reference_coverage(&completion, &bundle).is_err());
    bundle.storage.archive_sha256 = original_digest;
    assert!(review_owner_reference_coverage(&completion, &bundle).is_ok());
    // The independent post-verification key signs the exact restored roster
    // and observations, execution/terminal/schema receipts and policy, not
    // a permission to serve traffic. The fixture uses a distinct key.
    use rustok_migrations::execution::{
        STANDARD_SCOPE_VERIFICATION_CONTRACT, StandardScopeVerificationAttestation,
        StandardScopeVerificationContext, StandardScopeVerificationPayload,
        verify_attested_standard_scope_recovery,
    };
    let verification_signer = SigningKey::from_bytes(&[45; 32]);
    let verification_key = STANDARD.encode(verification_signer.verifying_key().to_bytes());
    let sign_verification = |payload: StandardScopeVerificationPayload, signer: &SigningKey| {
        let bytes = rustok_api::manifest_hash::canonical_json_bytes(&payload).unwrap();
        StandardScopeVerificationAttestation {
            payload,
            signature: STANDARD.encode(signer.sign(&bytes).to_bytes()),
        }
    };
    let verification_payload = StandardScopeVerificationPayload {
        contract: STANDARD_SCOPE_VERIFICATION_CONTRACT.into(),
        operation_id: permit.payload.operation_id,
        reviewer_id: "00000000-0000-0000-0000-000000000003".parse().unwrap(),
        policy_revision: "fixture-current-verification-policy".into(),
        reviewed_request_sha256: scope_candidate.acknowledgement_sha256.clone(),
        signed_execution_authorization_sha256: rustok_api::manifest_hash::hash_manifest(&permit)
            .unwrap(),
        completion_sha256: completion.receipt_sha256.clone(),
        target_release_receipt_digest: permit.payload.target_release_receipt_digest.clone(),
        schema_evidence_digest: schema_evidence.digest().unwrap(),
        coverage_bundle_sha256: rustok_api::manifest_hash::hash_manifest(&bundle).unwrap(),
        owner_roster_evidence_digest: format!("sha256:{}", "d".repeat(64)),
        endpoint_mount_evidence_digest: format!("sha256:{}", "e".repeat(64)),
        signer_key_digest: format!(
            "sha256:{}",
            digest(&verification_signer.verifying_key().to_bytes())
        ),
        issued_at: Utc::now(),
        expires_at: Utc::now() + Duration::minutes(10),
    };
    let attestation = sign_verification(verification_payload.clone(), &verification_signer);
    macro_rules! verify_attested {
        ($url:expr, $attestation:expr, $key:expr, $policy:expr) => {
            verify_attested_standard_scope_recovery(
                $url,
                scoped_inventory(),
                StandardScopeVerificationContext {
                    preview: &scope_candidate,
                    acknowledgement: &scope_candidate.acknowledgement_sha256,
                    execution: &permit,
                    execution_key: &trusted_key,
                    completion: &completion,
                    schema: &schema_evidence,
                    pg_dump: Path::new("pg_dump"),
                    coverage: &bundle,
                    attestation: $attestation,
                    verification_key: $key,
                    verification_policy_revision: $policy,
                },
            )
            .await
        };
    }
    let current_policy = verification_payload.policy_revision.as_str();
    let verified =
        verify_attested!(&scope_url, &attestation, &verification_key, current_policy).unwrap();
    assert_eq!(verified.operation_id, permit.payload.operation_id);
    let report_digest = rustok_api::manifest_hash::hash_manifest(&verified).unwrap();
    let recorded = control
        .record_verified(&binding, &completion.receipt_sha256, &report_digest)
        .await
        .unwrap();
    assert_eq!(recorded.phase, RecoveryPhase::Verified);
    assert_eq!(
        control
            .record_verified(&binding, &completion.receipt_sha256, &report_digest)
            .await
            .unwrap(),
        recorded
    );
    assert!(
        control
            .record_verified(&binding, &"f".repeat(64), &report_digest)
            .await
            .is_err()
    );
    control.close().await.unwrap();
    let reopened = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    let operation = reopened
        .status(binding.operation_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(operation.events, vec![started, migrated, recorded]);
    assert!(!operation.serving_authorized);
    #[cfg(feature = "catalog-control")]
    for record in catalog_records {
        assert_eq!(
            reopened
                .archive(&record.facts.archive_sha256)
                .await
                .unwrap(),
            Some(record)
        );
    }
    reopened.close().await.unwrap();

    assert!(verified.journal_and_schema_match && verified.owner_observations_attested);
    assert!(
        !verified.issuer_revocation_verified
            && !verified.serving_authorized
            && !verified.reported_coverage.all_owners_verified
    );
    assert!(verify_attested!("not-a-db-url", &attestation, &trusted_key, current_policy).is_err());
    assert!(
        verify_attested!(
            "not-a-db-url",
            &attestation,
            &verification_key,
            "revoked-policy"
        )
        .is_err()
    );
    let mut changed_attestation = attestation.clone();
    changed_attestation.payload.reviewer_id =
        "00000000-0000-0000-0000-000000000004".parse().unwrap();
    assert!(
        verify_attested!(
            "not-a-db-url",
            &changed_attestation,
            &verification_key,
            current_policy
        )
        .is_err()
    );
    let mut expired_attestation = verification_payload.clone();
    expired_attestation.issued_at = permit.payload.issued_at;
    expired_attestation.expires_at = Utc::now() - Duration::milliseconds(1);
    let expired_attestation = sign_verification(expired_attestation, &verification_signer);
    assert!(
        verify_attested!(
            "not-a-db-url",
            &expired_attestation,
            &verification_key,
            current_policy
        )
        .is_err()
    );
    let mut self_review = verification_payload.clone();
    self_review.signer_key_digest = permit.payload.signer_key_digest.clone();
    let self_review = sign_verification(self_review, &signing_key);
    assert!(verify_attested!("not-a-db-url", &self_review, &trusted_key, current_policy).is_err());
    let removed_scope = bundle.required.pop().unwrap();
    let removed_observation = bundle.observations.pop().unwrap();
    // A consistent but smaller roster passed unsigned diagnostic review.
    // It cannot be substituted under the existing independent signature.
    assert!(review_owner_reference_coverage(&completion, &bundle).is_ok());
    assert!(matches!(
        verify_attested!(
            "not-a-db-url",
            &attestation,
            &verification_key,
            current_policy
        ),
        Err(ExecutionError::InvalidRestoredHistory(
            "independent verification attestation differs from reviewed evidence or current policy"
        ))
    ));
    bundle.required.push(removed_scope);
    bundle.observations.push(removed_observation);
    assert!(verify_attested!(&scope_url, &attestation, &verification_key, current_policy).is_ok());

    let mut false_reference = schema_evidence.clone();
    false_reference.schema_definition_sha256 = "c".repeat(64);
    assert!(matches!(
        verify_schema!("not-a-db-url", &false_reference),
        Err(ExecutionError::InvalidRestoredHistory(
            "schema reference differs from signed independent evidence"
        ))
    ));
    sql(
        TARGET,
        "forward_restore",
        scope_db,
        "ALTER TABLE recovery_records ALTER COLUMN normalized_label DROP NOT NULL",
    );
    // Migration history alone keeps matching while the actual schema does not.
    verify_completion!(&scope_url, &permit, &trusted_key, &completion).unwrap();
    assert!(matches!(
        verify_schema!(&scope_url, &schema_evidence),
        Err(ExecutionError::InvalidRestoredHistory(
            "live schema definitions differ from signed reference"
        ))
    ));
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            scope_db,
            "SELECT is_nullable FROM information_schema.columns WHERE table_name='recovery_records' AND column_name='normalized_label'"
        ),
        "YES"
    );
    sql(
        TARGET,
        "forward_restore",
        scope_db,
        "ALTER TABLE recovery_records ALTER COLUMN normalized_label SET NOT NULL",
    );
    verify_schema!(&scope_url, &schema_evidence).unwrap();

    assert!(verify_completion!(&scope_url, &permit, &wrong_key, &completion).is_err());
    assert!(verify_completion!(&full_url, &permit, &trusted_key, &completion).is_err());
    let mut forged = completion.clone();
    forged.payload.archive_sha256 = "d".repeat(64);
    forged.receipt_sha256 = rustok_api::manifest_hash::hash_manifest(&forged.payload).unwrap();
    forged.validate_integrity().unwrap();
    assert!(matches!(
        verify_completion!("not-a-db-url", &permit, &trusted_key, &forged),
        Err(ExecutionError::InvalidRestoredHistory(
            "scope completion differs from signed reviewed request"
        ))
    ));

    // A receipt can be internally coherent while falsely reporting a new
    // migration timestamp. Only observing the real journal detects this.
    let mut forged_timestamp = completion.clone();
    forged_timestamp
        .payload
        .terminal_journal
        .iter_mut()
        .find(|row| row.version == BACKFILL)
        .unwrap()
        .applied_at += 1;
    forged_timestamp.payload.terminal_journal_sha256 =
        digest(&serde_json::to_vec(&forged_timestamp.payload.terminal_journal).unwrap());
    forged_timestamp.receipt_sha256 =
        rustok_api::manifest_hash::hash_manifest(&forged_timestamp.payload).unwrap();
    forged_timestamp.validate_integrity().unwrap();
    assert!(matches!(
        verify_completion!(&scope_url, &permit, &trusted_key, &forged_timestamp),
        Err(ExecutionError::InvalidRestoredHistory(
            "live isolated journal differs from scope completion"
        ))
    ));

    // An expired historical signature can be inspected, not used to execute.
    // This fabricated diagnostic demonstrates that signature/row matching is
    // not proof that any particular signed permit was used during execution.
    let mut historical_payload = payload.clone();
    historical_payload.issued_at = now - Duration::minutes(10);
    historical_payload.expires_at = now - Duration::seconds(1);
    let historical_permit = sign(historical_payload);
    let mut historical_receipt = completion.clone();
    historical_receipt.payload.signed_authorization_sha256 =
        rustok_api::manifest_hash::hash_manifest(&historical_permit).unwrap();
    historical_receipt.receipt_sha256 =
        rustok_api::manifest_hash::hash_manifest(&historical_receipt.payload).unwrap();
    verify_completion!(
        &scope_url,
        &historical_permit,
        &trusted_key,
        &historical_receipt
    )
    .unwrap();
    assert!(
        StepRunner::connect_authorized_standard_scope(
            &scope_url,
            scoped_inventory(),
            scope_candidate.clone(),
            &scope_candidate.acknowledgement_sha256,
            &historical_permit,
            &trusted_key,
        )
        .await
        .is_err()
    );

    // A later change to the live journal is denied even with the original
    // receipt and valid signature. Observation does not repair the row.
    sql(
        TARGET,
        "forward_restore",
        scope_db,
        &format!(
            "UPDATE public.seaql_migrations SET applied_at=applied_at+1 WHERE version='{BACKFILL}'"
        ),
    );
    assert!(verify_completion!(&scope_url, &permit, &trusted_key, &completion).is_err());
    let original = completion
        .payload
        .terminal_journal
        .iter()
        .find(|row| row.version == BACKFILL)
        .unwrap()
        .applied_at;
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            scope_db,
            &format!("SELECT applied_at FROM public.seaql_migrations WHERE version='{BACKFILL}'")
        ),
        (original + 1).to_string()
    );
    sql(
        TARGET,
        "forward_restore",
        scope_db,
        &format!(
            "UPDATE public.seaql_migrations SET applied_at={original} WHERE version='{BACKFILL}'"
        ),
    );
    verify_completion!(&scope_url, &permit, &trusted_key, &completion).unwrap();

    let scope_history: rustok_backup_archive::MigrationJournal = serde_json::from_str(&success(
        invoke(
            TARGET,
            "forward_restore",
            scope_db,
            &["observe-migration-journal"],
        ),
        "observed signed scope history",
    ))
    .unwrap();
    assert_eq!(scope_history.entries.len(), 4);
    assert_eq!(
        scope_history.entries_sha256,
        completion.payload.terminal_journal_sha256
    );
    for row in &captured.migration_journal.entries {
        assert!(scope_history.entries.contains(row));
    }
    assert!(
        !scope_history
            .entries
            .iter()
            .any(|row| row.version == SCOPE_TARGET)
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            scope_db,
            "SELECT note FROM business_notes"
        ),
        "retain custom owner"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            scope_db,
            "SELECT normalized_label FROM recovery_records"
        ),
        "historical"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            scope_db,
            "SELECT count(*) FROM extra_preferences"
        ),
        "1"
    );

    let mut full_runner = StepRunner::connect_acknowledged_restored_phase(
        &full_url,
        inventory(true, false, true),
        full_request.clone(),
        &full_request.acknowledgement_sha256,
    )
    .await
    .unwrap();
    assert_eq!(
        full_runner.apply_next().await.unwrap().as_deref(),
        Some(EARLY_EXTRA)
    );
    assert_eq!(
        full_runner.apply_next().await.unwrap().as_deref(),
        Some(BACKFILL)
    );
    assert!(full_runner.apply_next().await.unwrap().is_none());
    full_runner.close().await.unwrap();
    let mut full_replay = StepRunner::connect_acknowledged_restored_phase(
        &full_url,
        inventory(true, false, true),
        full_request.clone(),
        &full_request.acknowledgement_sha256,
    )
    .await
    .unwrap();
    assert!(full_replay.apply_next().await.unwrap().is_none());
    full_replay.close().await.unwrap();
    let full_history: rustok_backup_archive::MigrationJournal = serde_json::from_str(&success(
        invoke(
            TARGET,
            "forward_restore",
            full_db,
            &["observe-migration-journal"],
        ),
        "complete restored journal",
    ))
    .unwrap();
    assert_eq!(full_history.entries.len(), 4);
    for row in &captured.migration_journal.entries {
        assert!(full_history.entries.contains(row));
    }
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            full_db,
            "SELECT note FROM business_notes"
        ),
        "retain custom owner"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            full_db,
            "SELECT normalized_label FROM recovery_records"
        ),
        "historical"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            full_db,
            "SELECT count(*) FROM extra_preferences"
        ),
        "1"
    );

    let initial_count = count();
    let preview = |archive: &Path| {
        let output = success(
            invoke(
                TARGET,
                "forward_restore",
                "postgres",
                &[
                    "preview-partial-restore",
                    path(archive),
                    path(&partial_target),
                    "business_plus",
                ],
            ),
            "preview partial import",
        );
        serde_json::from_str::<Value>(&output).unwrap()
    };
    let partial = preview(&archive);
    assert_eq!(
        partial["plan"]["excluded_modules"][0]["slug"],
        "business_plus"
    );
    assert_eq!(
        partial["plan"]["excluded_modules"][0]["data_status"],
        "unknown"
    );
    assert_eq!(
        partial["plan"]["excluded_modules"][0]["recorded_migration_names"],
        json!([BUSINESS])
    );
    assert_eq!(
        partial["plan"]["archive_sha256"],
        digest(&fs::read(&archive).unwrap())
    );
    assert_eq!(partial["plan"]["serving_authorized"], false);
    let acknowledgement = partial["acknowledgement_sha256"].as_str().unwrap();
    let apply_partial = |archive: &Path, ack: &str| {
        invoke(
            TARGET,
            "forward_restore",
            "postgres",
            &[
                "restore-db-partial",
                "--isolated-target",
                "--trusted-archive",
                "--acknowledge",
                ack,
                path(archive),
                path(&parent),
                path(&partial_target),
                "business_plus",
            ],
        )
    };
    assert!(!apply_partial(&archive, &"0".repeat(64)).status.success());
    let wrong_excluded = invoke(
        TARGET,
        "forward_restore",
        "postgres",
        &[
            "restore-db-partial",
            "--isolated-target",
            "--trusted-archive",
            "--acknowledge",
            acknowledgement,
            path(&archive),
            path(&parent),
            path(&partial_target),
            "business_plus",
            "fixture_base",
        ],
    );
    assert!(!wrong_excluded.status.success());

    assert_eq!(count(), initial_count);
    fs::write(
        &partial_target,
        format!("{partial_toml}# changed manifest\n"),
    )
    .unwrap();
    assert!(!apply_partial(&archive, acknowledgement).status.success());
    assert_eq!(count(), initial_count);
    fs::write(&partial_target, partial_toml).unwrap();
    let receipt: Value = serde_json::from_str(&success(
        apply_partial(&archive, acknowledgement),
        "partial isolated import with retained custom data",
    ))
    .unwrap();
    let partial_db = receipt["database"].as_str().unwrap();
    assert_ne!(partial_db, db);
    assert_eq!(receipt["outcome"], "isolated_partial_database_import");
    assert_eq!(receipt["excluded_modules"], json!(["business_plus"]));
    assert_eq!(receipt["serving_authorized"], false);
    assert_eq!(receipt["migration_authorized"], false);
    assert_eq!(receipt["storage_imported"], false);
    assert_eq!(
        receipt["archive_migration_journal_sha256"],
        captured.migration_journal.entries_sha256
    );
    let denied = command("psql", TARGET, "forward_reader", partial_db)
        .args(["-XAtq", "--no-password", "--command", "SELECT 1"])
        .output()
        .unwrap();
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("permission denied"));
    assert_eq!(count(), initial_count + 1);
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            partial_db,
            "SELECT note FROM business_notes"
        ),
        "retain custom owner"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            partial_db,
            "SELECT count(*) FROM public.seaql_migrations"
        ),
        "2"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            partial_db,
            "SELECT to_regclass('public.extra_preferences') IS NULL"
        ),
        "t"
    );
    let staged = PathBuf::from(receipt["staging"].as_str().unwrap());
    let persisted: Value =
        serde_json::from_slice(&fs::read(staged.join("partial-import-receipt.json")).unwrap())
            .unwrap();
    assert_eq!(persisted, receipt);
    let persisted_plan: Value =
        serde_json::from_slice(&fs::read(staged.join("partial-restore-plan.json")).unwrap())
            .unwrap();
    assert_eq!(persisted_plan, partial);
    assert_eq!(fs::read(staged.join("objects/00000000")).unwrap(), object);
    let partial_storage = success(
        invoke(
            TARGET,
            "forward_restore",
            "postgres",
            &["restore-local-storage", path(&archive), path(&parent)],
        ),
        "restore partial point Storage independently",
    );
    assert_eq!(
        fs::read(PathBuf::from(partial_storage.trim()).join("restore/file.bin")).unwrap(),
        object
    );

    // An explicitly emptied *disposable fixture* owner still has its
    // migration history. A new archive needs a new exact acknowledgement.
    sql(
        SOURCE,
        "forward_backup",
        "forward_source",
        "DELETE FROM business_notes",
    );
    let empty_archive = root.path().join("empty-business.tar");
    success(
        invoke(
            SOURCE,
            "forward_backup",
            "forward_source",
            &[
                "capture",
                "--writers-drained",
                path(&staging),
                path(&empty_archive),
            ],
        ),
        "capture empty fixture owner",
    );
    let empty_preview = preview(&empty_archive);
    let empty_ack = empty_preview["acknowledgement_sha256"].as_str().unwrap();
    assert_ne!(empty_ack, acknowledgement);
    assert!(
        !apply_partial(&empty_archive, acknowledgement)
            .status
            .success()
    );
    assert_eq!(count(), initial_count + 1);
    let empty: Value = serde_json::from_str(&success(
        apply_partial(&empty_archive, empty_ack),
        "partial isolated import empty custom owner",
    ))
    .unwrap();
    let empty_db = empty["database"].as_str().unwrap();
    assert_ne!(empty_db, partial_db);
    assert_eq!(count(), initial_count + 2);
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            empty_db,
            "SELECT count(*) FROM business_notes"
        ),
        "0"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            empty_db,
            "SELECT count(*) FROM public.seaql_migrations"
        ),
        "2"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            partial_db,
            "SELECT count(*) FROM business_notes"
        ),
        "1"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            partial_db,
            "SELECT object_sha256 FROM recovery_records"
        ),
        hash
    );
    assert_eq!(empty["serving_authorized"], false);

    // Use the exact recorded journal + contributing-owner evidence from the
    // captured archive against the actual newer compiled fixture inventory.
    // The ordinary prefix-only path must still refuse the excluded history.
    let archived_owners = captured
        .identity_evidence
        .as_ref()
        .unwrap()
        .applied_migrations
        .as_ref()
        .unwrap();
    let captured_history = captured
        .migration_journal
        .entries
        .iter()
        .map(|row| {
            let evidence = archived_owners
                .entries
                .iter()
                .find(|entry| entry.migration == row.version)
                .unwrap();
            let owner = match &evidence.owner {
                rustok_backup_archive::MigrationOwner::Platform => MigrationOwner::Platform,
                rustok_backup_archive::MigrationOwner::Module { slug } => {
                    MigrationOwner::Module { slug: slug.clone() }
                }
            };
            CapturedMigration {
                version: row.version.clone(),
                applied_at: row.applied_at,
                owner,
            }
        })
        .collect::<Vec<_>>();
    let exclusions = vec!["business_plus".to_owned()];
    let partial_url = url(TARGET, "forward_restore", partial_db);
    assert!(matches!(
        StepRunner::connect(
            &partial_url,
            target_inventory(true, false, true, true).into_migrations()
        )
        .await,
        Err(ExecutionError::InvalidJournal)
    ));
    let plan = plan_restored_migrations(
        &target_inventory(true, false, true, true),
        &captured_history,
        &exclusions,
    )
    .unwrap();
    assert_eq!(plan.selected_applied, [BASE]);
    assert_eq!(plan.retained_excluded.len(), 1);
    assert_eq!(plan.retained_excluded[0].version, BUSINESS);
    assert_eq!(plan.pending, [EARLY_EXTRA, BACKFILL]);
    assert!(
        plan_restored_migrations(
            &target_inventory(true, false, true, true),
            &captured_history,
            &[]
        )
        .is_err()
    );
    assert!(
        plan_restored_migrations(
            &target_inventory(true, false, true, false),
            &captured_history,
            &exclusions
        )
        .is_err()
    );
    let mut bad_history = captured_history.clone();
    bad_history[0].owner = MigrationOwner::Platform;
    assert!(
        plan_restored_migrations(
            &target_inventory(true, false, true, true),
            &bad_history,
            &exclusions
        )
        .is_err()
    );

    assert!(
        plan_restored_migrations(
            &inventory_with_new_prerequisite(),
            &captured_history,
            &exclusions
        )
        .is_err()
    );
    // Matching reserved names are not sufficient. A module cannot contribute
    // an installation marker, and malformed or multiple marker declarations
    // must fail the actual planner before connecting to PostgreSQL.
    let marker = "m20250101_000000_bind_standard_scope_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let malformed = "m20250101_000000_bind_standard_scope_unknown";
    let other = "m20250101_000000_bind_standard_scope_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    for names in [vec![marker], vec![malformed], vec![marker, other]] {
        let owner = FixtureOwner {
            names: names.clone(),
            fail: false,
        };
        let inventory = MigrationInventory::compose(
            vec![],
            &[ModuleMigrationSource::from_source("fixture_base", &owner)],
        )
        .unwrap();
        let mut rows = names
            .iter()
            .map(|name| CapturedMigration {
                version: (*name).to_owned(),
                applied_at: 1,
                owner: MigrationOwner::Module {
                    slug: "fixture_base".to_owned(),
                },
            })
            .collect::<Vec<_>>();
        rows.sort_by(|a, b| a.version.cmp(&b.version));
        assert!(plan_restored_migrations(&inventory, &rows, &[]).is_err());
    }

    let platform_inventory = |name| {
        let owner = FixtureOwner {
            names: vec![name],
            fail: false,
        };
        MigrationInventory::compose(owner.migrations(), &[]).unwrap()
    };
    let platform_history = vec![CapturedMigration {
        version: marker.to_owned(),
        applied_at: 1,
        owner: MigrationOwner::Platform,
    }];
    let same =
        plan_restored_migrations(&platform_inventory(marker), &platform_history, &[]).unwrap();
    assert_eq!(same.selected_applied, [marker]);
    assert!(same.pending.is_empty());
    assert!(plan_restored_migrations(&platform_inventory(other), &platform_history, &[]).is_err());
    assert!(
        plan_restored_migrations(
            &platform_inventory("m20250101_000000_bind_iggy_installation_schema"),
            &platform_history,
            &[]
        )
        .is_err()
    );

    let phase = RestoredExecutionPhase {
        isolated_database: partial_db.to_owned(),
        database_identity: serde_json::from_value(receipt["database_identity"].clone()).unwrap(),
        captured: captured_history.clone(),
        excluded_modules: exclusions.clone(),
        steps: plan.pending.clone(),
    };
    let mut wrong_target = phase.clone();
    wrong_target.isolated_database = empty_db.to_owned();
    assert!(
        StepRunner::connect_restored_phase(
            &partial_url,
            target_inventory(true, false, true, true),
            wrong_target
        )
        .await
        .is_err()
    );
    let mut wrong_steps = phase.clone();
    wrong_steps.steps.reverse();
    assert!(
        StepRunner::connect_restored_phase(
            &partial_url,
            target_inventory(true, false, true, true),
            wrong_steps
        )
        .await
        .is_err()
    );
    let mut wrong_timestamp = phase.clone();
    wrong_timestamp.captured[0].applied_at += 1;
    assert!(
        StepRunner::connect_restored_phase(
            &partial_url,
            target_inventory(true, false, true, true),
            wrong_timestamp
        )
        .await
        .is_err()
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            partial_db,
            "SELECT count(*) FROM public.seaql_migrations"
        ),
        "2"
    );

    // The actual utility CLI produces a request tied to the private import
    // receipt and canonical export of the partial target. The same target
    // CLI adapter checks acknowledgment and re-exports its linked inventory.
    let handoff = success(
        invoke(
            TARGET,
            "forward_restore",
            "postgres",
            &[
                "prepare-partial-migrations",
                path(&archive),
                path(&staged),
                path(&partial_target),
                path(&partial_plan),
                path(&partial_evidence),
            ],
        ),
        "prepare exact partial migration handoff",
    );
    let handoff = RestoredPhasePreview::read(handoff.as_bytes()).unwrap();
    assert_eq!(handoff.request.phase, phase);
    assert_eq!(
        handoff.request.phase.captured,
        partial_candidate.request.captured
    );
    assert_eq!(
        handoff.request.phase.excluded_modules,
        partial_candidate.request.excluded_modules
    );
    assert_eq!(handoff.request.phase.steps, partial_candidate.request.steps);
    assert_eq!(
        handoff.request.import_acknowledgement_sha256,
        partial_candidate.request.import_acknowledgement_sha256
    );
    handoff
        .validate_acknowledgement(&handoff.acknowledgement_sha256)
        .unwrap();
    assert!(
        StepRunner::connect_acknowledged_restored_phase(
            &partial_url,
            target_inventory(true, false, true, true),
            handoff.clone(),
            &"0".repeat(64)
        )
        .await
        .is_err()
    );
    assert!(
        StepRunner::connect_acknowledged_restored_phase(
            &partial_url,
            target_inventory(true, false, false, true),
            handoff.clone(),
            &handoff.acknowledgement_sha256
        )
        .await
        .is_err()
    );
    let mut tampered = handoff.clone();
    tampered.request.phase.steps.reverse();
    assert!(
        tampered
            .validate_acknowledgement(&handoff.acknowledgement_sha256)
            .is_err()
    );
    let changed_plan = partial_evidence.join("changed-scope.json");
    let mut changed: Value = serde_json::from_slice(&fs::read(&partial_plan).unwrap()).unwrap();
    let binding = format!("m20250101_000000_bind_standard_scope_{}", "a".repeat(64));
    changed["migrations"]
        .as_array_mut()
        .unwrap()
        .insert(0, json!(binding));
    changed["entries"].as_array_mut().unwrap().insert(0,json!({"migration":binding,"owner":{"kind":"platform"},"after":[],"safety":null,"use_transaction":true}));
    fs::write(&changed_plan, serde_json::to_vec(&changed).unwrap()).unwrap();
    let denied = invoke(
        TARGET,
        "forward_restore",
        "postgres",
        &[
            "prepare-partial-migrations",
            path(&archive),
            path(&staged),
            path(&partial_target),
            path(&changed_plan),
            path(&partial_evidence),
        ],
    );
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("explicit rebinding is required"));

    // The first newly interleaved step commits; a deliberately failing second
    // step cannot alter the captured history or run additional work. A fresh
    // session resumes exactly the committed pending prefix.
    let mut failed_sparse = StepRunner::connect_acknowledged_restored_phase(
        &partial_url,
        target_inventory(true, true, true, true),
        handoff.clone(),
        &handoff.acknowledgement_sha256,
    )
    .await
    .unwrap();
    assert_eq!(
        failed_sparse.apply_next().await.unwrap().as_deref(),
        Some(EARLY_EXTRA)
    );
    assert!(matches!(
        failed_sparse.apply_next().await,
        Err(ExecutionError::Migration { .. })
    ));
    assert!(matches!(
        failed_sparse.apply_next().await,
        Err(ExecutionError::Interrupted)
    ));
    failed_sparse.close().await.unwrap();
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            partial_db,
            "SELECT count(*) FROM public.seaql_migrations"
        ),
        "3"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            partial_db,
            "SELECT count(*) FROM information_schema.columns WHERE table_name='recovery_records' AND column_name='normalized_label'"
        ),
        "0"
    );
    let mut runner = StepRunner::connect_acknowledged_restored_phase(
        &partial_url,
        target_inventory(true, false, true, true),
        handoff.clone(),
        &handoff.acknowledgement_sha256,
    )
    .await
    .unwrap();
    assert_eq!(
        runner.pending_migrations().unwrap().collect::<Vec<_>>(),
        [BACKFILL]
    );
    assert_eq!(
        runner.apply_next().await.unwrap().as_deref(),
        Some(BACKFILL)
    );
    assert!(runner.apply_next().await.unwrap().is_none());
    runner.close().await.unwrap();
    let mut replay = StepRunner::connect_acknowledged_restored_phase(
        &partial_url,
        target_inventory(true, false, true, true),
        handoff.clone(),
        &handoff.acknowledgement_sha256,
    )
    .await
    .unwrap();
    assert!(replay.apply_next().await.unwrap().is_none());
    replay.close().await.unwrap();
    let actual: rustok_backup_archive::MigrationJournal = serde_json::from_str(&success(
        invoke(
            TARGET,
            "forward_restore",
            partial_db,
            &["observe-migration-journal"],
        ),
        "observe restored sparse phase",
    ))
    .unwrap();
    assert_eq!(actual.entries.len(), 4);
    for row in &captured.migration_journal.entries {
        assert!(actual.entries.contains(row));
    }
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            partial_db,
            "SELECT note FROM business_notes"
        ),
        "retain custom owner"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            partial_db,
            "SELECT normalized_label FROM recovery_records"
        ),
        "historical"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            partial_db,
            "SELECT count(*) FROM extra_preferences"
        ),
        "1"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            empty_db,
            "SELECT count(*) FROM public.seaql_migrations"
        ),
        "2"
    );

    // Reinstall on a newer composition in which the same data owner is
    // explicitly shared schema-only, not a missing runtime or exclusion.
    let shared_inventory =
        || target_inventory_with_platform(true, false, true, false, vec![], true);
    assert_eq!(
        shared_inventory().entries(),
        inventory(true, false, true).entries()
    );
    assert_ne!(
        rustok_migrations::execution::restored_inventory_sha256(&shared_inventory()).unwrap(),
        rustok_migrations::execution::restored_inventory_sha256(&inventory(true, false, true))
            .unwrap()
    );
    let shared_evidence = root.path().join("shared-schema-target");
    let shared_plan = stage_identity_inventory(&shared_evidence, true, true, shared_inventory());
    let unknown_evidence = root.path().join("unknown-schema-target");
    let unknown_plan =
        stage_identity_inventory(&unknown_evidence, true, true, inventory(true, false, true));
    let schema_sha = digest(&fs::read(&schema_archive).unwrap());
    let schema_target_sha = digest(&fs::read(&partial_target).unwrap());
    let before_schema = count();
    let history_args = |plan: &Path, dir: &Path| {
        invoke(
            TARGET,
            "forward_restore",
            "nonexistent_preimport_database",
            &[
                "preview-restored-history",
                "--full",
                "--archive-sha256",
                &schema_sha,
                path(&schema_archive),
                path(&partial_target),
                path(plan),
                path(dir),
            ],
        )
    };
    assert!(
        !history_args(&unknown_plan, &unknown_evidence)
            .status
            .success()
    );
    let shared_identity: Value = serde_json::from_str(&success(
        invoke(
            TARGET,
            "forward_restore",
            "nonexistent_preimport_database",
            &[
                "preview-restore",
                path(&schema_archive),
                path(&partial_target),
                path(&shared_plan),
                path(&shared_evidence),
            ],
        ),
        "compare shared schema and registered module identities",
    ))
    .unwrap();
    assert_eq!(
        shared_identity["identity_preview"]["source_schema_only_contributors"],
        json!(["business_plus"])
    );
    assert_eq!(
        shared_identity["identity_preview"]["target_schema_only_contributors"],
        json!(["business_plus"])
    );
    assert_eq!(
        shared_identity["identity_preview"]["source_migration_owners_without_registry"],
        json!([])
    );
    assert_eq!(
        shared_identity["identity_preview"]["target_migration_owners_without_registry"],
        json!([])
    );
    let shared_candidate = RestoredHistoryCandidate::read(
        success(
            history_args(&shared_plan, &shared_evidence),
            "review shared schema before import",
        )
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(
        shared_candidate.request.source_schema_only_contributors,
        ["business_plus"]
    );
    assert_eq!(
        shared_candidate.request.target_schema_only_contributors,
        ["business_plus"]
    );
    assert!(shared_candidate.request.excluded_modules.is_empty());
    assert_eq!(
        shared_candidate
            .request
            .target_modules
            .iter()
            .map(|m| m.slug.as_str())
            .collect::<Vec<_>>(),
        ["fixture_base", "fixture_extra"]
    );
    let shared_review = review_restored_history_candidate(
        &shared_inventory(),
        &shared_candidate,
        &schema_sha,
        &schema_target_sha,
        &shared_candidate.acknowledgement_sha256,
    )
    .unwrap();
    assert_eq!(
        shared_review.target_schema_only_contributors,
        ["business_plus"]
    );
    assert!(shared_review.migration_plan.retained_excluded.is_empty());
    assert_eq!(
        shared_review.migration_plan.pending,
        [EARLY_EXTRA, BACKFILL]
    );
    assert!(
        !shared_review.restore_authorized
            && !shared_review.execution_authorized
            && !shared_review.serving_authorized
    );
    let mut forged = shared_candidate.request.clone();
    forged.target_schema_only_contributors.clear();
    let forged = RestoredHistoryCandidate::new(forged).unwrap();
    assert!(
        review_restored_history_candidate(
            &shared_inventory(),
            &forged,
            &schema_sha,
            &schema_target_sha,
            &forged.acknowledgement_sha256
        )
        .is_err()
    );
    assert_eq!(count(), before_schema);
    let shared_preview: Value = serde_json::from_str(&success(
        invoke(
            TARGET,
            "forward_restore",
            "postgres",
            &[
                "preview-full-restore",
                path(&schema_archive),
                path(&partial_target),
            ],
        ),
        "preview full shared-schema restore",
    ))
    .unwrap();
    let shared_ack = shared_preview["acknowledgement_sha256"].as_str().unwrap();
    assert_eq!(
        shared_ack,
        shared_candidate.request.import_acknowledgement_sha256
    );
    let shared_receipt: Value = serde_json::from_str(&success(
        invoke(
            TARGET,
            "forward_restore",
            "postgres",
            &[
                "restore-db-full",
                "--isolated-target",
                "--trusted-archive",
                "--acknowledge",
                shared_ack,
                path(&schema_archive),
                path(&parent),
                path(&partial_target),
            ],
        ),
        "import shared-schema archive into new isolated database",
    ))
    .unwrap();
    assert_eq!(count(), before_schema + 1);
    let shared_db = shared_receipt["database"].as_str().unwrap();
    let shared_stage = shared_receipt["staging"].as_str().unwrap();
    let shared_request = RestoredPhasePreview::read(
        success(
            invoke(
                TARGET,
                "forward_restore",
                "postgres",
                &[
                    "prepare-full-migrations",
                    path(&schema_archive),
                    shared_stage,
                    path(&partial_target),
                    path(&shared_plan),
                    path(&shared_evidence),
                ],
            ),
            "bind shared schema to actual isolated phase",
        )
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(
        shared_request.request.phase.captured,
        shared_candidate.request.captured
    );
    assert_eq!(
        shared_request.request.phase.steps,
        shared_candidate.request.steps
    );
    assert!(shared_request.request.phase.excluded_modules.is_empty());
    let shared_url = url(TARGET, "forward_restore", shared_db);
    let mut shared_runner = StepRunner::connect_acknowledged_restored_phase(
        &shared_url,
        shared_inventory(),
        shared_request.clone(),
        &shared_request.acknowledgement_sha256,
    )
    .await
    .unwrap();
    for step in [EARLY_EXTRA, BACKFILL] {
        assert_eq!(
            shared_runner.apply_next().await.unwrap().as_deref(),
            Some(step)
        );
    }
    assert!(shared_runner.apply_next().await.unwrap().is_none());
    shared_runner.close().await.unwrap();
    let shared_journal: rustok_backup_archive::MigrationJournal = serde_json::from_str(&success(
        invoke(
            TARGET,
            "forward_restore",
            shared_db,
            &["observe-migration-journal"],
        ),
        "observe shared-schema restore journal",
    ))
    .unwrap();
    assert_eq!(shared_journal.entries.len(), 4);
    for row in &schema_manifest.migration_journal.entries {
        assert!(shared_journal.entries.contains(row));
    }
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            shared_db,
            "SELECT note FROM business_notes"
        ),
        "retain custom owner"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            shared_db,
            "SELECT normalized_label FROM recovery_records"
        ),
        "historical"
    );
    let shared_storage = success(
        invoke(
            TARGET,
            "forward_restore",
            "postgres",
            &[
                "restore-local-storage",
                path(&schema_archive),
                path(&parent),
            ],
        ),
        "restore shared-schema object",
    );
    assert_eq!(
        fs::read(PathBuf::from(shared_storage.trim()).join("restore/file.bin")).unwrap(),
        object
    );

    let mut evidence = json!({
        "scope": "disposable-canonical-migrator-forward-restore-fixture",
        "shared_schema_forward_restore": true,
        "shared_schema_unexplained_contributor_refused": true,
        "shared_schema_historical_rows_and_objects_preserved": true,
        "source_applied": 2,
        "target_applied": 4,
        "new_steps": 2,
        "source_modules": 2,
        "target_modules": 3,
        "partial_isolated_restores": 2,
        "partial_retained_custom_rows": 1,
        "partial_empty_custom_rows": 0,
        "restored_phase_active_steps": 2,
        "restored_phase_retained_excluded_history": 1,
        "restored_phase_terminal_journal": 4,
    });
    for key in [
        "target_nonprefix_refused",
        "transactional_failure_rolled_back",
        "repeat_phase_noop",
        "original_journal_rows_preserved",
        "source_unchanged_by_restore",
        "historical_data_backfilled",
        "custom_owner_data_preserved",
        "extra_owner_initialized",
        "object_hash_preserved",
        "preview_did_not_authorize_execution",
        "partial_journal_preserved",
        "partial_stale_acknowledgement_refused_before_db_creation",
        "partial_receipt_and_objects_preserved",
        "partial_serving_not_authorized",
        "partial_public_connect_refused",
        "restored_phase_ordinary_runner_refused",
        "restored_phase_wrong_owner_target_steps_timestamp_refused",
        "restored_phase_replay_noop",
        "restored_phase_original_data_and_timestamps_preserved",
        "restored_phase_failure_resume_exact",
        "restored_phase_unmet_prerequisite_refused",
        "restored_request_bound_to_import_and_compiled_inventory",
        "restored_request_changed_ack_or_inventory_refused",
        "changed_installation_scope_refused",
        "preimport_changed_standard_scope_physical_marker_preserved",
        "ambiguous_and_foreign_binding_refused",
        "full_reviewed_import_and_interleaved_migration",
        "full_missing_or_stale_refused_before_database",
        "full_wrong_mode_and_redirected_receipt_refused",
        "full_history_and_replay_preserved",
        "reviewed_catalog_permission_required_before_creation",
        "wrong_cluster_and_database_oid_refused_before_migration",
        "standard_scope_candidate_preserves_history_without_executing_marker",
        "standard_scope_candidate_refuses_deferred_prerequisite_and_wrong_request",
        "signed_scope_execution_refuses_untrusted_stale_or_different_authority",
        "signed_scope_execution_commits_only_data_steps_resumes_and_preserves_history",
        "signed_scope_terminal_receipt_exact_and_no_clobber",
        "signed_scope_partial_or_tampered_completion_refused",
        "independent_scope_completion_matches_live_journal",
        "independent_scope_completion_refuses_lock_forgery_and_live_drift",
        "independent_scope_schema_reference_matches_actual_definitions",
        "independent_scope_schema_drift_refused_without_journal_change",
        "owner_coverage_matches_exact_database_journal_and_root",
        "storage_library_async_restore_and_verify_inside_existing_runtime",
        "independent_verification_attestation_and_live_recheck",
        "independent_backup_control_ledger_persisted_actual_recovery_checkpoints",
        "independent_verification_attestation_refuses_scope_policy_key_and_expiry_drift",
        "owner_coverage_refuses_missing_duplicate_foreign_and_failed",
    ] {
        evidence[key] = json!(true);
    }
    #[cfg(feature = "catalog-control")]
    {
        evidence["actual_archive_catalog_integrity_retry_and_pagination"] = json!(true);
        #[cfg(unix)]
        {
            evidence["local_vault_copy_readback_and_conflict_refusal"] = json!(true);
        }
    }
    println!("backup-forward: {evidence}");
}

#[cfg(all(feature = "catalog-control", unix))]
#[tokio::test]
#[ignore = "requires completed disposable forward, retention and schedule fixtures"]
async fn scheduled_capture_publishes_actual_archive_once() {
    use rustok_backup::{
        CapturePublication, CaptureSource, ControlDatabaseConfig, RecoveryLedger, ScheduleChange,
        VaultPin,
    };
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::time::Duration;
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_ROUNDTRIP_CI").as_deref(),
        Ok("1")
    );
    assert_eq!(std::env::var("CI").as_deref(), Ok("true"));
    let control = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let staging = root.path().join("storage-stage");
    fs::create_dir(&staging).unwrap();
    create_composition(&staging, false);
    stage_identity(&staging, false, false);
    let payload = b"historical object";
    let local_root = root.path().join("source-local");
    fs::create_dir(&local_root).unwrap();
    fs::set_permissions(&local_root, fs::Permissions::from_mode(0o700)).unwrap();
    fs::create_dir(local_root.join("restore")).unwrap();
    fs::write(local_root.join("restore/file.bin"), payload).unwrap();
    fs::write(local_root.join("restore/empty.bin"), []).unwrap();
    let local_meta = fs::metadata(&local_root).unwrap();
    let vault = root.path().join("capture-vault");
    fs::create_dir(&vault).unwrap();
    fs::set_permissions(&vault, fs::Permissions::from_mode(0o700)).unwrap();
    let vault_id = "00000000-0000-0000-0000-000000000091";
    let pin: VaultPin = serde_json::from_str(&success(
        Command::new(BINARY)
            .env("RUSTOK_BACKUP_VAULT_ROOT", &vault)
            .env("RUSTOK_BACKUP_VAULT_ID", vault_id)
            .args(["vault-enroll", "--confirm"])
            .output()
            .unwrap(),
        "enroll capture vault",
    ))
    .unwrap();
    sql(
        SOURCE,
        "postgres",
        "postgres",
        "GRANT EXECUTE ON FUNCTION pg_catalog.pg_control_system() TO forward_backup",
    );
    let source_json = sql(
        SOURCE,
        "forward_backup",
        "forward_source",
        "SELECT json_build_object('database',current_database(),'identity',json_build_object('system_identifier',system_identifier::text,'database_oid',(SELECT oid::bigint FROM pg_catalog.pg_database WHERE datname=current_database()))) FROM pg_catalog.pg_control_system()",
    );
    let source: CaptureSource = serde_json::from_str(&source_json).unwrap();
    // The earlier forward fixture deliberately emptied the optional owner.
    // Populate a distinct capture-point row in the actual scheduled backup.
    sql(
        SOURCE,
        "forward_backup",
        "forward_source",
        "INSERT INTO business_notes VALUES (100,1,'scheduled capture point')",
    );
    let current = control.schedule_status().await.unwrap();
    let revision = current.schedule.unwrap().revision;
    let change = ScheduleChange {
        request_id: "00000000-0000-0000-0000-000000000092".parse().unwrap(),
        actor_id: "00000000-0000-0000-0000-000000000093".parse().unwrap(),
        expected_revision: revision,
        enabled: true,
        first_due_epoch: current.observed_epoch + 5,
        interval_hours: 24,
        vault_id: pin.vault_id,
    };
    let schedule = control.change_schedule(&change).await.unwrap();
    let revision = schedule.revision.to_string();
    let claim_id = "00000000-0000-0000-0000-000000000094";
    let worker_id = "00000000-0000-0000-0000-000000000095";
    let configured_command = |source: &str| {
        let mut child = command(BINARY, SOURCE, "forward_backup", "forward_source");
        // The isolated source helper clears its environment; forward only the
        // four independent control configuration variables this adapter needs.
        for name in [
            "RUSTOK_BACKUP_CONTROL_DATABASE_URL",
            "RUSTOK_BACKUP_CONTROL_DATABASE",
            "RUSTOK_BACKUP_CONTROL_SYSTEM_IDENTIFIER",
            "RUSTOK_BACKUP_CONTROL_DATABASE_OID",
        ] {
            child.env(name, std::env::var_os(name).unwrap());
        }
        child
            .env("RUSTOK_BACKUP_VAULT_ROOT", &vault)
            .env("RUSTOK_BACKUP_VAULT_ID", vault_id)
            .env("RUSTOK_BACKUP_CAPTURE_SOURCE", source)
            .env("RUSTOK_BACKUP_CAPTURE_LOCAL_ROOT", &local_root)
            .env(
                "RUSTOK_BACKUP_CAPTURE_LOCAL_DEVICE",
                local_meta.dev().to_string(),
            )
            .env(
                "RUSTOK_BACKUP_CAPTURE_LOCAL_INODE",
                local_meta.ino().to_string(),
            )
            .env("RUSTOK_BACKUP_CAPTURE_POSTGRES_MAJOR", "16")
            .env(
                "RUSTOK_BACKUP_DOCKER_WRITERS",
                std::env::var_os("RUSTOK_BACKUP_DOCKER_WRITERS").unwrap(),
            );
        child
    };
    let call = |source: &str, id: &str| {
        configured_command(source)
            .args([
                "capture-due-managed-local",
                "--external-writers-drained",
                "--claim-id",
                id,
                "--worker-id",
                worker_id,
                "--revision",
                &revision,
                path(&staging),
            ])
            .output()
            .unwrap()
    };
    let mut wrong = source.clone();
    wrong.identity.database_oid = wrong.identity.database_oid.checked_add(1).unwrap();
    let refusal = call(&serde_json::to_string(&wrong).unwrap(), claim_id);
    assert!(!refusal.status.success());
    assert!(
        String::from_utf8_lossy(&refusal.stderr).contains("source database identity changed"),
        "wrong physical source must be refused for the expected reason"
    );
    assert!(
        control
            .schedule_status()
            .await
            .unwrap()
            .outstanding
            .is_none()
    );
    // A real standalone poller waits on the control database clock and
    // executes the eligible slot itself, without a caller-assigned claim UUID.
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut worker_process = tokio::process::Command::from(configured_command(&source_json));
    worker_process
        .args([
            "schedule-worker",
            "--external-writers-fenced",
            "--worker-id",
            worker_id,
            "--poll-seconds",
            "1",
            path(&staging),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    let mut child = worker_process.spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let active = tokio::time::timeout(Duration::from_secs(45), async {
        loop {
            if let Some(claim) = control.schedule_status().await.unwrap().outstanding {
                break claim;
            }
            assert!(
                child.try_wait().unwrap().is_none(),
                "scheduler exited before claim"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    // SIGTERM while the durable capture claim is outstanding must not
    // cancel the stop/capture/resume future. Publication must still resolve.
    let pid = child.id().unwrap().to_string();
    assert!(
        Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .unwrap()
            .success()
    );
    let result: serde_json::Value = tokio::time::timeout(Duration::from_secs(90), async {
        while let Some(line) = lines.next_line().await.unwrap() {
            let value: serde_json::Value = serde_json::from_str(&line).unwrap();
            if value["state"] == "published" {
                return value;
            }
            assert_eq!(value["state"], "not_due");
        }
        panic!("standalone scheduler exited before publication")
    })
    .await
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(10), child.wait())
            .await
            .unwrap()
            .unwrap()
            .success()
    );
    let receipt: CapturePublication =
        serde_json::from_value(result["publication"].clone()).unwrap();
    assert_ne!(receipt.claim_id.to_string(), claim_id);
    assert_eq!(receipt.claim_id, active.claim_id);
    let claim_id = receipt.claim_id.to_string();
    let idle: serde_json::Value = serde_json::from_str(&success(
        configured_command("invalid-source-json")
            .args([
                "schedule-tick",
                "--external-writers-fenced",
                "--worker-id",
                worker_id,
                path(&staging),
            ])
            .output()
            .unwrap(),
        "idle scheduler tick needs no source",
    ))
    .unwrap();
    assert_eq!(idle["state"], "not_due");
    let drain = control
        .writer_drain_status(receipt.claim_id)
        .await
        .unwrap()
        .unwrap();
    assert!(drain.drained && drain.resumed);
    assert_eq!(drain.plan.writers.len(), 2);
    let original_running = std::env::var("BACKUP_WRITER_RUNNING").unwrap();
    let original_stopped = std::env::var("BACKUP_WRITER_STOPPED").unwrap();
    assert_eq!(
        drain
            .plan
            .writers
            .iter()
            .find(|w| w.id == original_running)
            .unwrap()
            .status,
        "running"
    );
    assert_eq!(
        drain
            .plan
            .writers
            .iter()
            .find(|w| w.id == original_stopped)
            .unwrap()
            .status,
        "created"
    );
    let inspect = |id: &str| {
        success(
            Command::new("docker")
                .args(["inspect", "--format", "{{.State.Status}}", id])
                .output()
                .unwrap(),
            "inspect disposable writer",
        )
        .trim()
        .to_owned()
    };
    assert_eq!(inspect(&original_running), "running");
    assert_eq!(inspect(&original_stopped), "created");
    assert_eq!(receipt.vault_id, pin.vault_id);
    assert_eq!(receipt.claim_id.to_string(), claim_id);
    assert_eq!(
        control.capture_publication(receipt.claim_id).await.unwrap(),
        Some(receipt.clone())
    );
    assert!(
        control
            .schedule_status()
            .await
            .unwrap()
            .outstanding
            .is_none()
    );
    let archived = vault.join(format!("{}.tar", receipt.archive_sha256));
    let manifest = rustok_backup_archive::verify(fs::File::open(&archived).unwrap()).unwrap();
    let (_, expected_passport) = rustok_backup_archive::verified_catalog_entry(
        fs::File::open(&archived).unwrap(),
        &receipt.archive_sha256,
    )
    .unwrap();
    assert_eq!(
        control
            .archive_passport(&receipt.archive_sha256)
            .await
            .unwrap(),
        Some(expected_passport)
    );
    assert_eq!(manifest.migration_journal.entries.len(), 2);
    assert_eq!(manifest.objects.len(), 2);
    assert_eq!(manifest.objects[0].key, "restore/empty.bin");
    assert_eq!(manifest.objects[0].payload.bytes, 0);
    assert_eq!(manifest.objects[1].key, "restore/file.bin");
    assert_eq!(manifest.objects[1].payload.sha256, digest(payload));
    let observed = rustok_backup_archive::verify_local_storage(
        fs::File::open(&archived).unwrap(),
        &local_root,
        &receipt.archive_sha256,
    )
    .await
    .unwrap();
    assert_eq!(observed.object_count, 2);
    assert!(observed.archive_objects_match);
    assert_eq!(
        digest(&fs::read(&archived).unwrap()),
        receipt.archive_sha256
    );
    let replay: serde_json::Value = serde_json::from_str(&success(
        call(&source_json, &claim_id),
        "exact publication replay",
    ))
    .unwrap();
    assert_eq!(replay, result);
    let another: serde_json::Value = serde_json::from_str(&success(
        call(&source_json, "00000000-0000-0000-0000-000000000096"),
        "no duplicate firing",
    ))
    .unwrap();
    assert_eq!(another["state"], "not_due");
    assert!(
        control
            .abandon_claim(receipt.claim_id, change.actor_id)
            .await
            .is_err()
    );
    // Transfer the scheduler's exact published bytes out of the vault. No
    // re-packing, file-list reconstruction or catalog-derived substitute.
    let cold_root = tempfile::tempdir().unwrap();
    let transferred = cold_root.path().join("published.tar");
    assert_eq!(
        fs::copy(&archived, &transferred).unwrap(),
        fs::metadata(&archived).unwrap().len()
    );
    assert_eq!(
        digest(&fs::read(&transferred).unwrap()),
        receipt.archive_sha256
    );
    let later = b"not present at the scheduled capture point";
    fs::write(local_root.join("restore/later.bin"), later).unwrap();
    sql(
        SOURCE,
        "forward_backup",
        "forward_source",
        &format!(
            "INSERT INTO recovery_records VALUES (2,'Later','restore/later.bin','{}',{}); INSERT INTO business_notes VALUES (101,2,'after scheduled capture')",
            digest(later),
            later.len()
        ),
    );
    // A lost copy is not silently recreated by a retry.
    fs::remove_file(&archived).unwrap();
    assert!(!call(&source_json, &claim_id).status.success());
    assert!(!archived.exists());
    // Simulate interruption between actual stop and its terminal drain
    // checkpoint. The next operator may reconcile the exact roster only
    // after the original execution guard has gone away.
    let now = control.schedule_status().await.unwrap();
    let interrupted_change = ScheduleChange {
        request_id: "00000000-0000-0000-0000-000000000101".parse().unwrap(),
        expected_revision: now.schedule.unwrap().revision,
        first_due_epoch: now.observed_epoch + 3,
        ..change.clone()
    };
    let interrupted_schedule = control.change_schedule(&interrupted_change).await.unwrap();
    for _ in 0..80 {
        if control.schedule_status().await.unwrap().observed_epoch
            >= interrupted_change.first_due_epoch
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let interrupted_id = "00000000-0000-0000-0000-000000000102".parse().unwrap();
    let rustok_backup::ClaimOutcome::Acquired { claim: interrupted } = control
        .claim_due(
            interrupted_id,
            worker_id.parse().unwrap(),
            interrupted_schedule.revision,
        )
        .await
        .unwrap()
    else {
        panic!("expected interrupted fixture claim");
    };
    let guard = control
        .acquire_writer_operation(interrupted_id)
        .await
        .unwrap();
    let start = control.start_capture(&interrupted, &source).await.unwrap();
    let supervisor = rustok_backup_archive::docker_drain::DockerWriterConfig::from_env().unwrap();
    let plan = supervisor.prepare(&start).unwrap();
    control.record_writer_drain_plan(&plan).await.unwrap();
    supervisor.stop(&plan).unwrap();
    assert_eq!(inspect(&original_running), "exited");
    assert_eq!(inspect(&original_stopped), "created");
    let blocked: serde_json::Value = serde_json::from_str(&success(
        configured_command("invalid-source-json")
            .args([
                "schedule-tick",
                "--external-writers-fenced",
                "--worker-id",
                worker_id,
                path(&staging),
            ])
            .output()
            .unwrap(),
        "unresolved claim blocks scheduler without touching source",
    ))
    .unwrap();
    assert_eq!(blocked["state"], "blocked");
    assert_eq!(blocked["claim"]["claim_id"], interrupted_id.to_string());
    assert!(
        control
            .abandon_claim(interrupted_id, change.actor_id)
            .await
            .is_err()
    );
    let recover = |actor: &str| {
        Command::new(BINARY)
            .args([
                "reconcile-writers",
                "--claim-id",
                &interrupted_id.to_string(),
                "--actor-id",
                actor,
                "--confirm-no-capture-running",
            ])
            .output()
            .unwrap()
    };
    assert!(!recover(&change.actor_id.to_string()).status.success());
    assert_eq!(inspect(&original_running), "exited");
    guard.release().await.unwrap();
    let recovered: rustok_backup::WriterDrainStatus = serde_json::from_str(&success(
        recover(&change.actor_id.to_string()),
        "reconcile interrupted clean stop",
    ))
    .unwrap();
    assert!(recovered.resolved());
    assert!(!recovered.drained && !recovered.resumed);
    assert!(
        recovered
            .reconciliation
            .as_ref()
            .unwrap()
            .observed
            .is_some()
    );
    assert_eq!(inspect(&original_running), "running");
    assert_eq!(inspect(&original_stopped), "created");
    let started = || {
        success(
            Command::new("docker")
                .args([
                    "inspect",
                    "--format",
                    "{{.State.StartedAt}}",
                    &original_running,
                ])
                .output()
                .unwrap(),
            "inspect resumed writer timestamp",
        )
    };
    let timestamp = started();
    let replay: rustok_backup::WriterDrainStatus = serde_json::from_str(&success(
        recover(&change.actor_id.to_string()),
        "exact reconciliation replay",
    ))
    .unwrap();
    assert_eq!(replay, recovered);
    assert_eq!(timestamp, started());
    assert!(
        !recover("00000000-0000-0000-0000-000000000103")
            .status
            .success()
    );
    // Reconciliation proves writer state, not a completed backup.
    assert!(
        control
            .finish_capture(&start, &interrupted, &receipt.archive_sha256, &pin)
            .await
            .is_err()
    );
    assert!(
        control
            .capture_publication(interrupted_id)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        control
            .abandon_claim(interrupted_id, change.actor_id)
            .await
            .unwrap()
            .abandoned_by
            .is_some()
    );
    control.close().await.unwrap();

    // Disaster rehearsal: both original application and control databases are
    // unreachable, even to their original owners. These are exclusively the
    // named disposable CI databases. The recovered installation only receives
    // the transferred archive and its own executable inventory/credentials.
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_CONTROL_DATABASE").as_deref(),
        Ok("rustok_backup_control_ci")
    );
    for (port, database, owner) in [
        (SOURCE, "forward_source", "forward_backup"),
        (5434, "rustok_backup_control_ci", "backup_control_operator"),
    ] {
        assert_eq!(
            sql(
                port,
                "postgres",
                "postgres",
                &format!("SELECT count(*) FROM pg_stat_activity WHERE datname='{database}'")
            ),
            "0"
        );
        sql(
            port,
            "postgres",
            "postgres",
            &format!("ALTER DATABASE {database} ALLOW_CONNECTIONS false"),
        );
        let refused = command("psql", port, owner, database)
            .args(["-XAtq", "--no-password", "--command", "SELECT 1"])
            .output()
            .unwrap();
        assert!(!refused.status.success());
        assert!(
            String::from_utf8_lossy(&refused.stderr)
                .contains("not currently accepting connections")
        );
    }

    assert!(!archived.exists());
    let cold = |args: &[&str]| invoke(TARGET, "forward_restore", "postgres", args);
    success(
        cold(&["verify", path(&transferred)]),
        "offline verification of scheduled archive",
    );
    let newer = cold_root.path().join("newer");
    let target_plan = stage_identity(&newer, true, false);
    let target_modules = create_composition(&newer, true);
    let parent = cold_root.path().join("isolated");
    fs::create_dir(&parent).unwrap();
    let preview: Value = serde_json::from_str(&success(
        cold(&[
            "preview-restore",
            path(&transferred),
            path(&target_modules),
            path(&target_plan),
            path(&newer),
        ]),
        "offline comparison to newer owner inventory",
    ))
    .unwrap();
    assert_eq!(
        preview["additional_target_modules"],
        json!(["fixture_extra"])
    );
    assert_eq!(
        preview["identity_preview"]["changed_module_versions"],
        json!([{"slug":"fixture_base","source_version":"0.1.0","target_version":"0.2.0"}])
    );
    assert_eq!(preview["forward_review"]["candidate_available"], true);
    assert_eq!(preview["forward_review"]["execution_authorized"], false);
    assert_eq!(preview["restore_authorized"], false);
    let reviewed: Value = serde_json::from_str(&success(
        cold(&[
            "preview-full-restore",
            path(&transferred),
            path(&target_modules),
        ]),
        "review exact scheduled archive",
    ))
    .unwrap();
    assert_eq!(reviewed["plan"]["archive_sha256"], receipt.archive_sha256);
    assert_eq!(reviewed["plan"]["excluded_modules"], json!([]));
    assert_eq!(reviewed["plan"]["serving_authorized"], false);
    let ack = reviewed["acknowledgement_sha256"].as_str().unwrap();
    let imported: Value = serde_json::from_str(&success(
        cold(&[
            "restore-db-full",
            "--isolated-target",
            "--trusted-archive",
            "--acknowledge",
            ack,
            path(&transferred),
            path(&parent),
            path(&target_modules),
        ]),
        "isolated import without original server or catalog",
    ))
    .unwrap();
    assert_eq!(imported["serving_authorized"], false);
    assert_eq!(imported["migration_authorized"], false);
    let db = imported["database"].as_str().unwrap();
    let staged = imported["staging"].as_str().unwrap();
    let journal = || -> rustok_backup_archive::MigrationJournal {
        serde_json::from_str(&success(
            invoke(
                TARGET,
                "forward_restore",
                db,
                &["observe-migration-journal"],
            ),
            "observe actual recovered journal",
        ))
        .unwrap()
    };
    assert_eq!(journal(), manifest.migration_journal);
    let request = RestoredPhasePreview::read(
        success(
            cold(&[
                "prepare-full-migrations",
                path(&transferred),
                staged,
                path(&target_modules),
                path(&target_plan),
                path(&newer),
            ]),
            "prepare exact scheduled archive forward phase",
        )
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(request.request.archive_sha256, receipt.archive_sha256);
    assert_eq!(request.request.phase.isolated_database, db);
    assert_eq!(request.request.phase.steps, [BACKFILL, EXTRA]);
    let target_url = url(TARGET, "forward_restore", db);
    let mut runner = StepRunner::connect_acknowledged_restored_phase(
        &target_url,
        inventory(true, false, false),
        request.clone(),
        &request.acknowledgement_sha256,
    )
    .await
    .unwrap();
    for step in [BACKFILL, EXTRA] {
        assert_eq!(runner.apply_next().await.unwrap().as_deref(), Some(step));
    }
    assert!(runner.apply_next().await.unwrap().is_none());
    runner.close().await.unwrap();
    let finished = journal();
    assert_eq!(finished.entries.len(), 4);
    for row in &manifest.migration_journal.entries {
        assert!(finished.entries.contains(row));
    }
    let mut replay = StepRunner::connect_acknowledged_restored_phase(
        &target_url,
        inventory(true, false, false),
        request.clone(),
        &request.acknowledgement_sha256,
    )
    .await
    .unwrap();
    assert!(replay.apply_next().await.unwrap().is_none());
    replay.close().await.unwrap();
    assert_eq!(journal(), finished);

    let restored_root = PathBuf::from(
        success(
            cold(&["restore-local-storage", path(&transferred), path(&parent)]),
            "restore exact scheduled archive Storage",
        )
        .trim(),
    );
    let storage: rustok_backup_archive::LocalStorageVerification = serde_json::from_str(&success(
        cold(&[
            "verify-local-storage",
            "--writers-drained",
            "--archive-sha256",
            &receipt.archive_sha256,
            path(&transferred),
            path(&restored_root),
        ]),
        "independently verify recovered Storage",
    ))
    .unwrap();
    assert!(storage.archive_objects_match);
    assert!(!storage.serving_authorized);
    assert_eq!(storage.archive_sha256, receipt.archive_sha256);
    assert_eq!(storage.object_count, 2);
    let restored_payload = fs::read(restored_root.join("restore/file.bin")).unwrap();
    assert_eq!(restored_payload, payload);
    assert_eq!(
        fs::read(restored_root.join("restore/empty.bin")).unwrap(),
        b""
    );
    assert!(!restored_root.join("restore/later.bin").exists());
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            db,
            "SELECT id,normalized_label,object_key,object_sha256,object_bytes FROM recovery_records ORDER BY id"
        ),
        format!(
            "1|historical|restore/file.bin|{}|{}",
            digest(&restored_payload),
            restored_payload.len()
        )
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            db,
            "SELECT id,note FROM business_notes ORDER BY id"
        ),
        "100|scheduled capture point"
    );
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            db,
            "SELECT id,value FROM extra_preferences"
        ),
        "1|default"
    );
    let denied = command("psql", TARGET, "forward_reader", db)
        .args(["-XAtq", "--no-password", "--command", "SELECT 1"])
        .output()
        .unwrap();
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("permission denied"));
    assert_eq!(
        digest(&fs::read(&transferred).unwrap()),
        receipt.archive_sha256
    );

    // Re-open only the disposable original databases after the isolated
    // verification; verify the later data/objects and publication persisted.
    for (port, database, _) in [
        (SOURCE, "forward_source", "forward_backup"),
        (5434, "rustok_backup_control_ci", "backup_control_operator"),
    ] {
        sql(
            port,
            "postgres",
            "postgres",
            &format!("ALTER DATABASE {database} ALLOW_CONNECTIONS true"),
        );
    }
    assert_eq!(
        sql(
            SOURCE,
            "forward_backup",
            "forward_source",
            "SELECT id,note FROM business_notes ORDER BY id"
        ),
        "100|scheduled capture point\n101|after scheduled capture"
    );
    assert_eq!(
        sql(
            SOURCE,
            "forward_backup",
            "forward_source",
            "SELECT count(*) FROM recovery_records"
        ),
        "2"
    );
    assert_eq!(
        fs::read(local_root.join("restore/later.bin")).unwrap(),
        later
    );
    let control = RecoveryLedger::connect(ControlDatabaseConfig::from_env().unwrap())
        .await
        .unwrap();
    assert_eq!(
        control.capture_publication(receipt.claim_id).await.unwrap(),
        Some(receipt)
    );
    // Same independent executor, source and vault, but a manual origin.
    // Disable the repeating schedule first; the manual request must not
    // manufacture a due slot or create a schedule revision.
    use rustok_api::{HostAuthorityContext, with_host_authority_scope};
    use rustok_backup::ports::{BackupManualCapturePort, BackupManualCaptureRequest};
    use rustok_backup::{
        BackupManualCaptureManager, CaptureOrigin, ManualCaptureIntent, ManualCaptureState,
    };
    assert!(control.manual_claims_enabled().await.unwrap());
    let before = control.schedule_status().await.unwrap().schedule.unwrap();
    let disabled = control
        .change_schedule(&ScheduleChange {
            request_id: uuid::Uuid::new_v4(),
            actor_id: change.actor_id,
            expected_revision: before.revision,
            enabled: false,
            ..before.change
        })
        .await
        .unwrap();
    let manual = ManualCaptureIntent {
        request_id: uuid::Uuid::new_v4(),
        actor_id: change.actor_id,
        vault_id: pin.vault_id,
    };
    // Use the connected serving-side owner port to admit the intent, not a
    // fabricated queue row. The independent worker still owns physical work.
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_MANUAL_VAULT_ID").unwrap(),
        pin.vault_id.to_string()
    );
    let authority = HostAuthorityContext::manage(manual.actor_id).unwrap();
    let connected = with_host_authority_scope(
        Some(authority),
        BackupManualCaptureManager.request_capture(BackupManualCaptureRequest {
            request_id: manual.request_id,
            vault_id: manual.vault_id,
        }),
    )
    .await
    .unwrap();
    assert_eq!(connected.state, ManualCaptureState::Pending);
    assert!(!connected.capture_authorized && !connected.restore_authorized);
    assert_eq!(
        control
            .manual_capture_status(manual.request_id)
            .await
            .unwrap()
            .unwrap()
            .intent,
        manual
    );
    let manual_outcome: Value = serde_json::from_str(&success(
        configured_command(&source_json)
            .args([
                "schedule-tick",
                "--external-writers-fenced",
                "--worker-id",
                worker_id,
                path(&staging),
            ])
            .output()
            .unwrap(),
        "standalone worker captures the explicit manual request while schedule disabled",
    ))
    .unwrap();
    assert_eq!(manual_outcome["state"], "published");
    let manual_publication: CapturePublication =
        serde_json::from_value(manual_outcome["publication"].clone()).unwrap();
    let manual_status = control
        .manual_capture_status(manual.request_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(manual_status.state, ManualCaptureState::Published);
    assert_eq!(manual_status.claim_id, Some(manual_publication.claim_id));
    assert_eq!(
        manual_status.archive_sha256.as_deref(),
        Some(manual_publication.archive_sha256.as_str())
    );
    assert!(!manual_status.capture_authorized);
    let connected_status = with_host_authority_scope(
        Some(authority),
        BackupManualCaptureManager.capture_status(manual.request_id),
    )
    .await
    .unwrap();
    assert_eq!(connected_status.state, ManualCaptureState::Published);
    assert_eq!(
        connected_status.archive_sha256,
        manual_status.archive_sha256
    );
    assert_eq!(connected_status.accepted_epoch, connected.accepted_epoch);
    assert_eq!(connected_status.expires_epoch, connected.expires_epoch);
    assert!(!connected_status.capture_authorized && !connected_status.restore_authorized);
    let duplicate = control
        .claim_manual_capture(
            manual_publication.claim_id,
            worker_id.parse().unwrap(),
            manual.request_id,
            pin.vault_id,
        )
        .await
        .unwrap();
    let rustok_backup::ClaimOutcome::Existing { claim } = duplicate else {
        panic!("manual replay must return the existing claim")
    };
    assert_eq!(
        claim.origin,
        CaptureOrigin::Manual {
            request_id: manual.request_id
        }
    );
    assert_eq!(
        control.capture_publication(claim.claim_id).await.unwrap(),
        Some(manual_publication.clone())
    );
    assert!(
        control
            .claim_manual_capture(
                uuid::Uuid::new_v4(),
                worker_id.parse().unwrap(),
                manual.request_id,
                pin.vault_id
            )
            .await
            .is_err()
    );
    assert_eq!(
        control.request_manual_capture(&manual).await.unwrap(),
        manual_status
    );
    let drain = control
        .writer_drain_status(claim.claim_id)
        .await
        .unwrap()
        .unwrap();
    assert!(drain.drained && drain.resumed);
    assert_eq!(inspect(&original_running), "running");
    assert_eq!(inspect(&original_stopped), "created");
    let manual_archive = vault.join(format!("{}.tar", manual_publication.archive_sha256));
    assert_eq!(
        digest(&fs::read(&manual_archive).unwrap()),
        manual_publication.archive_sha256
    );
    let manual_manifest =
        rustok_backup_archive::verify(fs::File::open(&manual_archive).unwrap()).unwrap();
    let (_, expected_passport) = rustok_backup_archive::verified_catalog_entry(
        fs::File::open(&manual_archive).unwrap(),
        &manual_publication.archive_sha256,
    )
    .unwrap();
    assert_eq!(
        control
            .archive_passport(&manual_publication.archive_sha256)
            .await
            .unwrap(),
        Some(expected_passport)
    );
    assert_eq!(manual_manifest.objects.len(), 3);
    assert_eq!(
        manual_manifest.migration_journal,
        manifest.migration_journal
    );
    let manual_parent = cold_root.path().join("manual-restore");
    fs::create_dir(&manual_parent).unwrap();
    let restored = success(
        invoke(
            TARGET,
            "forward_restore",
            "postgres",
            &[
                "restore-db",
                "--isolated-target",
                "--trusted-archive",
                path(&manual_archive),
                path(&manual_parent),
            ],
        ),
        "restore manually captured snapshot",
    );
    let manual_db = restored
        .lines()
        .find_map(|line| line.strip_prefix("Database: "))
        .unwrap()
        .to_owned();
    assert_eq!(
        sql(
            TARGET,
            "forward_restore",
            &manual_db,
            "SELECT id,note FROM business_notes ORDER BY id"
        ),
        "100|scheduled capture point\n101|after scheduled capture"
    );
    let manual_storage = PathBuf::from(
        success(
            invoke(
                TARGET,
                "forward_restore",
                "postgres",
                &[
                    "restore-local-storage",
                    path(&manual_archive),
                    path(&manual_parent),
                ],
            ),
            "restore manual capture Storage",
        )
        .trim()
        .to_owned(),
    );
    assert_eq!(
        fs::read(manual_storage.join("restore/later.bin")).unwrap(),
        later
    );
    let manual_storage_report = rustok_backup_archive::verify_local_storage(
        fs::File::open(&manual_archive).unwrap(),
        &manual_storage,
        &manual_publication.archive_sha256,
    )
    .await
    .unwrap();
    assert!(
        manual_storage_report.archive_objects_match && !manual_storage_report.serving_authorized
    );
    assert_eq!(manual_storage_report.object_count, 3);
    let unchanged = control.schedule_status().await.unwrap();
    assert_eq!(unchanged.schedule, Some(disabled));
    assert!(unchanged.outstanding.is_none() && unchanged.due_epoch.is_none());
    let idle: Value = serde_json::from_str(&success(
        configured_command("invalid-source-json")
            .args([
                "schedule-tick",
                "--external-writers-fenced",
                "--worker-id",
                worker_id,
                path(&staging),
            ])
            .output()
            .unwrap(),
        "manual publication does not replay on idle worker poll",
    ))
    .unwrap();
    assert_eq!(idle["state"], "not_due");
    assert_eq!(control.pending_manual_capture().await.unwrap(), None);
    control.close().await.unwrap();
    println!(
        "backup-manual-capture: {}",
        json!({
            "scope":"disposable-shared-worker-manual-capture","connected_manage_intent_and_status_verified":true,
            "manual_origin":true,"schedule_disabled_and_unchanged":true,"archive_digest_verified":true,
            "writer_roster_resumed":true,"manual_request_terminal":true,"replay_no_second_claim":true,
            "actual_postgres_restore_verified":true,"restored_objects":manual_storage_report.object_count,
            "serving_authorized":false
        })
    );

    println!(
        "backup-scheduled-cold: {}",
        json!({
            "scope": "disposable-scheduler-vault-cold-restore",
            "exact_publication_digest": true,
            "original_archive_absent": true,
            "source_and_control_connections_refused": true,
            "captured_journal_rows": manifest.migration_journal.entries.len(),
            "restored_journal_rows": finished.entries.len(),
            "restored_objects": storage.object_count,
            "post_capture_row_and_object_excluded": true,
            "source_post_capture_data_preserved": true,
            "original_publication_preserved": true,
            "forward_phase_replay_noop": true,
            "serving_authorized": false
        })
    );
}

/// Real stock CLI source evidence, fresh Core journal and a separately linked
/// Digital Case reviewer. The import and file restore are physical; executing
/// the deferred target data migrations still requires a separately signed permit.
#[test]
#[ignore = "requires two stock binaries, bound reports and two independent CI-only PostgreSQL clusters"]
fn stock_core_archive_imports_and_reviews_on_digital_case() {
    use std::collections::BTreeSet;

    assert_eq!(std::env::var("CI").ok().as_deref(), Some("true"));
    assert_eq!(
        std::env::var("RUSTOK_BACKUP_STOCK_CI").ok().as_deref(),
        Some("1")
    );
    let revision = std::env::var("GITHUB_SHA").unwrap();
    let core_migrator = std::env::var("RUSTOK_BACKUP_STOCK_CORE_MIGRATOR").unwrap();
    let target_migrator = std::env::var("RUSTOK_BACKUP_STOCK_DIGITAL_MIGRATOR").unwrap();
    assert_ne!(
        digest(&fs::read(&core_migrator).unwrap()),
        digest(&fs::read(&target_migrator).unwrap())
    );
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("core");
    let target = root.path().join("digital-case");
    let stage = |dir: &Path, report_env: &str, manifest: &str| -> Value {
        fs::create_dir(dir).unwrap();
        let report_bytes = fs::read(std::env::var(report_env).unwrap()).unwrap();
        let report: Value = serde_json::from_slice(&report_bytes).unwrap();
        assert_eq!(report["commit"], revision);
        assert_eq!(report["evidence_kind"], "observed-standard-cli");
        assert_eq!(report["historical_compiler_reads_verified"], false);
        for flag in [
            "restore_authorized",
            "execution_authorized",
            "serving_authorized",
        ] {
            assert_eq!(report[flag], false);
        }
        let observation = &report["observation"];
        for (file, field, checksum) in [
            (
                "module-registry.json",
                "module_registry_json",
                "module_registry_sha256",
            ),
            (
                "migration-plan.json",
                "migration_plan_json",
                "target_inventory_sha256",
            ),
        ] {
            let bytes = observation[field].as_str().unwrap().as_bytes();
            assert_eq!(digest(bytes), observation[checksum]);
            fs::write(dir.join(file), bytes).unwrap();
        }
        assert_eq!(
            report["inventory_sha256"],
            observation["target_inventory_sha256"]
        );
        let coverage = &report["coverage"];
        let entries = report["entries"].as_array().unwrap();
        assert!(!entries.is_empty());
        for key in [
            "inventory_steps",
            "declared_source_steps",
            "local_link_checked_steps",
        ] {
            assert_eq!(coverage[key], entries.len());
        }
        assert_eq!(coverage["transitive_build_inputs_verified"], false);
        fs::write(dir.join("migration-source-report.json"), report_bytes).unwrap();
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../..")
                .join(manifest),
            dir.join("modules.toml"),
        )
        .unwrap();
        report
    };
    let source_report = stage(
        &source,
        "RUSTOK_BACKUP_STOCK_CORE_REPORT",
        "modules.browser-smoke.toml",
    );
    let target_report = stage(
        &target,
        "RUSTOK_BACKUP_STOCK_DIGITAL_REPORT",
        "modules.digital-case.toml",
    );
    assert_ne!(
        source_report["executable_sha256"],
        target_report["executable_sha256"]
    );
    let inventory_names = |report: &Value| {
        let plan: Value = serde_json::from_str(
            report["observation"]["migration_plan_json"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        plan["migrations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap().to_owned())
            .collect::<BTreeSet<_>>()
    };
    let source_names = inventory_names(&source_report);
    let target_names = inventory_names(&target_report);
    let marker = |names: &BTreeSet<String>| {
        let markers: Vec<_> = names
            .iter()
            .filter(|name| name.starts_with("m20250101_000000_bind_standard_scope_"))
            .collect();
        assert_eq!(markers.len(), 1);
        markers[0].as_str().to_owned()
    };
    let source_marker = marker(&source_names);
    let target_marker = marker(&target_names);
    assert_ne!(source_marker, target_marker);
    assert_eq!(
        source_names
            .difference(&target_names)
            .cloned()
            .collect::<Vec<_>>(),
        [source_marker.clone()]
    );
    let pending: BTreeSet<_> = target_names
        .difference(&source_names)
        .filter(|name| name.as_str() != target_marker.as_str())
        .cloned()
        .collect();
    assert!(!pending.is_empty());

    let cluster = |port| {
        sql(
            port,
            "postgres",
            "postgres",
            "SELECT system_identifier FROM pg_control_system()",
        )
    };
    assert_ne!(cluster(SOURCE), cluster(TARGET));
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
    sql(
        SOURCE,
        "postgres",
        "postgres",
        "CREATE ROLE stock_backup LOGIN NOSUPERUSER PASSWORD 'backup-fixture-only'",
    );
    sql(
        SOURCE,
        "postgres",
        "postgres",
        "CREATE DATABASE stock_core_source OWNER stock_backup TEMPLATE template0",
    );
    sql(
        TARGET,
        "postgres",
        "postgres",
        "CREATE ROLE stock_restore LOGIN NOSUPERUSER CREATEDB PASSWORD 'backup-fixture-only'",
    );
    sql(
        TARGET,
        "postgres",
        "postgres",
        "GRANT EXECUTE ON FUNCTION pg_catalog.pg_control_system() TO stock_restore",
    );
    let source_db = "stock_core_source";
    success(
        command(&core_migrator, SOURCE, "stock_backup", source_db)
            .env("DATABASE_URL", url(SOURCE, "stock_backup", source_db))
            .arg("up")
            .output()
            .unwrap(),
        "actual stock Core fresh migration",
    );
    let journal = |port, user, db| {
        sql(
            port,
            user,
            db,
            "SELECT version, applied_at FROM public.seaql_migrations ORDER BY version",
        )
    };
    let captured = journal(SOURCE, "stock_backup", source_db);
    assert_eq!(
        captured
            .lines()
            .map(|line| line.split_once('|').unwrap().0.to_owned())
            .collect::<BTreeSet<_>>(),
        source_names
    );
    const TENANT: &str = "2b6b99a4-4b69-4ea0-95c1-82d1d9e98dcb";
    let object = b"stock core captured object";
    let object_hash = digest(object);
    sql(
        SOURCE,
        "stock_backup",
        source_db,
        &format!(
            "INSERT INTO tenants(id,name,slug,settings) VALUES ('{TENANT}','stock historical','stock-fixture','{{\"backup_fixture_sha256\":\"{object_hash}\"}}')"
        ),
    );
    fs::create_dir(source.join("objects")).unwrap();
    fs::write(source.join("objects/00000000"), object).unwrap();
    fs::write(source.join("capture.json"), serde_json::to_vec(&json!({
        "postgres_major":16,"objects":[{"store":"media","key":"restore/stock.bin","source_version":null}]
    })).unwrap()).unwrap();
    let archive = root.path().join("stock.tar");
    success(
        invoke(
            SOURCE,
            "stock_backup",
            source_db,
            &[
                "capture",
                "--writers-drained",
                path(&source),
                path(&archive),
            ],
        ),
        "capture physically migrated Core data",
    );
    let archive_sha = digest(&fs::read(&archive).unwrap());
    sql(
        SOURCE,
        "stock_backup",
        source_db,
        &format!("UPDATE tenants SET name='post-capture' WHERE id='{TENANT}'"),
    );
    let manifest = target.join("modules.toml");
    let manifest_sha = digest(&fs::read(&manifest).unwrap());
    let plan = target.join("migration-plan.json");
    let before_count = sql(
        TARGET,
        "postgres",
        "postgres",
        "SELECT count(*) FROM pg_database WHERE datname LIKE 'rustok_restore_%'",
    );
    let candidate_bytes = success(
        invoke(
            TARGET,
            "stock_restore",
            "nonexistent_preimport_database",
            &[
                "preview-restored-history",
                "--standard-scope-full",
                "--archive-sha256",
                &archive_sha,
                path(&archive),
                path(&manifest),
                path(&plan),
                path(&target),
            ],
        ),
        "pre-import stock scope review from verified archive",
    );
    let candidate = RestoredHistoryCandidate::read(candidate_bytes.as_bytes()).unwrap();
    assert!(candidate.request.excluded_modules.is_empty());
    assert_eq!(candidate.request.captured.len(), source_names.len());
    assert_eq!(
        candidate
            .request
            .steps
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>(),
        pending
    );
    let candidate_path = root.path().join("candidate.json");
    fs::write(&candidate_path, candidate_bytes).unwrap();
    let linked_review: Value = serde_json::from_str(&success(
        command(
            &target_migrator,
            TARGET,
            "stock_restore",
            "nonexistent_preimport_database",
        )
        .args([
            "review-restored-history",
            "--schema",
            "standard",
            "--archive-sha256",
            &archive_sha,
            "--target-manifest-sha256",
            &manifest_sha,
            "--acknowledge",
            &candidate.acknowledgement_sha256,
            path(&candidate_path),
        ])
        .output()
        .unwrap(),
        "actual Digital Case migration review without a database URL",
    ))
    .unwrap();
    assert_eq!(
        linked_review["migration_plan"]["pending"],
        json!(candidate.request.steps)
    );
    assert_eq!(
        linked_review["migration_plan"]["retained_source_binding"]["version"],
        source_marker
    );
    assert_eq!(
        linked_review["migration_plan"]["deferred_target_binding"],
        target_marker
    );
    assert_eq!(linked_review["execution_authorized"], false);
    assert_eq!(
        sql(
            TARGET,
            "postgres",
            "postgres",
            "SELECT count(*) FROM pg_database WHERE datname LIKE 'rustok_restore_%'"
        ),
        before_count
    );

    let parent = root.path().join("isolated");
    fs::create_dir(&parent).unwrap();
    let import: Value = serde_json::from_str(&success(
        invoke(
            TARGET,
            "stock_restore",
            "postgres",
            &[
                "restore-db-full",
                "--isolated-target",
                "--trusted-archive",
                "--acknowledge",
                &candidate.request.import_acknowledgement_sha256,
                path(&archive),
                path(&parent),
                path(&manifest),
            ],
        ),
        "physical reviewed full stock import",
    ))
    .unwrap();
    assert_eq!(import["outcome"], "isolated_full_database_import");
    assert_eq!(import["migration_authorized"], false);
    assert_eq!(import["serving_authorized"], false);
    let restored_db = import["database"].as_str().unwrap();
    let stage_dir = PathBuf::from(import["staging"].as_str().unwrap());
    assert_eq!(journal(TARGET, "stock_restore", restored_db), captured);
    assert_eq!(
        sql(
            TARGET,
            "stock_restore",
            restored_db,
            &format!(
                "SELECT name || '|' || (settings->>'backup_fixture_sha256') FROM tenants WHERE id='{TENANT}'"
            )
        ),
        format!("stock historical|{object_hash}")
    );
    let local = success(
        invoke(
            TARGET,
            "stock_restore",
            "postgres",
            &["restore-local-storage", path(&archive), path(&parent)],
        ),
        "restore actual stock archive object",
    );
    assert_eq!(
        fs::read(PathBuf::from(local.trim()).join("restore/stock.bin")).unwrap(),
        object
    );
    assert_eq!(
        sql(
            SOURCE,
            "stock_backup",
            source_db,
            &format!("SELECT name FROM tenants WHERE id='{TENANT}'")
        ),
        "post-capture"
    );
    let scope_bytes = success(
        invoke(
            TARGET,
            "stock_restore",
            "postgres",
            &[
                "prepare-standard-scope-review",
                "--full",
                path(&archive),
                path(&stage_dir),
                path(&manifest),
                path(&plan),
                path(&target),
            ],
        ),
        "review independently imported stock journal",
    );
    let scope = RestoredPhasePreview::read(scope_bytes.as_bytes()).unwrap();
    assert_eq!(scope.request.phase.captured, candidate.request.captured);
    assert_eq!(scope.request.phase.steps, candidate.request.steps);
    let scope_path = root.path().join("scope.json");
    fs::write(&scope_path, scope_bytes).unwrap();
    let receipt_review: Value = serde_json::from_str(&success(
        command(
            &target_migrator,
            TARGET,
            "stock_restore",
            "nonexistent_preimport_database",
        )
        .args([
            "review-standard-scope",
            "--acknowledge",
            &scope.acknowledgement_sha256,
            path(&scope_path),
        ])
        .output()
        .unwrap(),
        "actual Digital Case receipt-bound migration review",
    ))
    .unwrap();
    assert_eq!(
        receipt_review["migration_plan"],
        linked_review["migration_plan"]
    );
    assert_eq!(receipt_review["execution_authorized"], false);
    assert_eq!(journal(TARGET, "stock_restore", restored_db), captured);
    println!(
        "stock-backup-roundtrip: {}",
        json!({
            "scope":"actual-core-to-digital-case-import-and-linked-review",
            "revision":revision,"captured_migrations":source_names.len(),
            "pending_migrations":pending.len(),"object_bytes":object.len(),
            "post_capture_source_data_preserved":true,"captured_journal_preserved":true,
            "linked_review_matches_receipt":true,"migration_authorized":false,"serving_authorized":false
        })
    );
}
