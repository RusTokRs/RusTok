//! Actual Modules intake/lease fixtures and synthetic signed evidence for the
//! real mTLS owner transport. No production registry/KMS/candidate deployment.
use super::*;
use rustok_api::manifest_hash::hash_manifest_snapshot;
use rustok_build::{
    BuildCandidateBinding, BuildExecutionPlan, BuildRequest, BuildRuntimeMode, BuildService,
    DeploymentProfile,
};
use rustok_build_source::CasArchiveStore;
use sea_orm::{ConnectionTrait, DbBackend, Schema, Statement, TransactionTrait};
use sea_orm_migration::SchemaManager;
use serde_json::json;
use std::{collections::HashMap, path::Path};

pub(super) async fn candidate(
    db: &DatabaseConnection,
    cas: &Path,
) -> NativeCandidateBuildAdmissionCommand {
    let backend = db.get_database_backend();
    let schema = match backend {
        DbBackend::Sqlite => {
            "CREATE TABLE platform_state (id TEXT PRIMARY KEY, revision INTEGER NOT NULL, manifest_json TEXT NOT NULL, manifest_hash TEXT NOT NULL, updated_by TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL)"
        }
        DbBackend::Postgres => {
            "CREATE TABLE platform_state (id TEXT PRIMARY KEY, revision BIGINT NOT NULL, manifest_json JSONB NOT NULL, manifest_hash TEXT NOT NULL, updated_by TEXT, created_at TIMESTAMPTZ NOT NULL, updated_at TIMESTAMPTZ NOT NULL)"
        }
        _ => panic!("unsupported fixture backend"),
    };
    db.execute_unprepared(schema).await.unwrap();
    let base = json!({"modules":{"forum":{"source":"path"}}});
    let base_hash = hash_manifest_snapshot(&base);
    let (insert, base_value) = match backend {
        DbBackend::Postgres => (
            "INSERT INTO platform_state VALUES ('active', 4, $1, $2, NULL, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            base.into(),
        ),
        DbBackend::Sqlite => (
            "INSERT INTO platform_state VALUES ('active', 4, ?1, ?2, NULL, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            base.to_string().into(),
        ),
        _ => panic!("unsupported fixture backend"),
    };
    db.execute_raw(Statement::from_sql_and_values(
        backend,
        insert,
        [base_value, base_hash.clone().into()],
    ))
    .await
    .unwrap();
    db.execute_unprepared(
        &backend
            .build(&Schema::new(backend).create_table_from_entity(rustok_build::build::Entity))
            .sql,
    )
    .await
    .unwrap();
    for name in [
        "m20261208_000300_native_candidate_build_inputs",
        "m20261223_000343_native_intake_rowid_guard",
        "m20261209_000001_native_candidate_build_leases",
        "m20261210_000001_native_candidate_lease_renewals",
        "m20261226_000356_native_server_publications",
        "m20261227_000357_native_release_admissions",
        "m20261227_000358_native_owner_assignments",
        "m20261227_000359_native_server_publication_intents",
        "m20261227_000360_native_release_bundle_intents",
        "m20261227_000361_native_release_install_grants",
    ] {
        let migration = rustok_modules::migrations::migrations()
            .into_iter()
            .find(|m| m.name() == name)
            .unwrap_or_else(|| panic!("missing native owner migration {name}"));
        migration.up(&SchemaManager::new(db)).await.unwrap();
    }
    let actor = Uuid::new_v4();
    let target = json!({"modules":{"blog":{"source":"path"}}});
    let binding = BuildCandidateBinding {
        base_revision: 4,
        base_manifest_hash: base_hash,
        target_manifest_hash: hash_manifest_snapshot(&target),
    };
    let req = BuildRequest {
        manifest_ref: binding.manifest_ref(),
        manifest_revision: 4,
        manifest_snapshot: target,
        artifact_identity: binding.target_manifest_hash.clone(),
        requested_by: actor.to_string(),
        reason: None,
        modules_delta: String::new(),
        modules: HashMap::new(),
        profile: DeploymentProfile::HeadlessApi,
        execution_plan: BuildExecutionPlan {
            runtime_mode: BuildRuntimeMode::Full,
            cargo_package: "rustok-server".into(),
            cargo_profile: "release".into(),
            cargo_target: Some("x86_64-unknown-linux-gnu".into()),
            cargo_no_default_features: true,
            cargo_features: vec!["mod-blog".into()],
            cargo_command: "cargo build".into(),
            admin_build: None,
            storefront_build: None,
        },
    };
    let tx = db.begin().await.unwrap();
    SeaOrmModuleCompositionService::lock_active_snapshot_in_transaction(&tx)
        .await
        .unwrap();
    let (build, _) = BuildService::request_candidate_on_connection(&tx, req, binding)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let input = BuildService::new(db.clone())
        .read_candidate_release_input(build.id)
        .await
        .unwrap();
    let platform_source_digest = sha2_local::digest(b"fixture source");
    let overlay = input
        .publish_native_candidate_overlay(cas, &platform_source_digest)
        .unwrap();
    let command = NativeCandidateBuildAdmissionCommand {
        context: ModuleCommandContext {
            actor_id: actor,
            tenant_id: None,
            trace_id: "native-owner-mtls-fixture".into(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        },
        build_id: build.id,
        platform_source_digest,
        overlay_digest: overlay.overlay_digest,
    };
    ModuleControlPlane::new(db.clone())
        .native_candidate_build_admission(
            Reviewed,
            CasArchiveStore::new(cas.to_path_buf()).unwrap(),
        )
        .admit(command.clone())
        .await
        .unwrap();
    command
}
struct Reviewed;
#[async_trait]
impl NativeCandidateBuildAdmissionAuthorizer for Reviewed {
    async fn authorize_native_candidate(
        &self,
        _: &DatabaseTransaction,
        command: &NativeCandidateBuildAdmissionCommand,
    ) -> Result<(), NativeCandidateBuildAdmissionError> {
        if command.platform_source_digest == sha2_local::digest(b"fixture source") {
            Ok(())
        } else {
            Err(NativeCandidateBuildAdmissionError::Unauthorized)
        }
    }
}
