//! Owner intake for a native composition build. An admitted input is not a
//! worker claim, signed release, or permission to replace serving state.

use async_trait::async_trait;
use rustok_build::{
    BuildCandidateReleaseInput, BuildService, NativeCandidateOverlayBinding,
    load_native_candidate_overlay,
};
use rustok_build_source::CasArchiveStore;
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, Statement};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::backend::{SupportedBackend, begin_fenced_transaction, set_platform_scope};
use crate::{
    ModuleCommandContext, ModuleCompositionError, ModuleCompositionSnapshot,
    SeaOrmModuleCompositionService,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeCandidateBuildAdmissionCommand {
    pub context: ModuleCommandContext,
    pub build_id: Uuid,
    pub platform_source_digest: String,
    pub overlay_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeCandidateBuildAdmission {
    pub binding: NativeCandidateOverlayBinding,
    pub overlay_digest: String,
    pub requested_by: Uuid,
    pub idempotency_key: Uuid,
}

#[derive(Debug, Error)]
pub enum NativeCandidateBuildAdmissionError {
    #[error("native candidate intake requires a valid platform command and exact CAS digests")]
    InvalidCommand,
    #[error("native candidate intake was not authorized")]
    Unauthorized,
    #[error("this build has no admitted native candidate")]
    NotAdmitted,
    #[error("the local build no longer has the bound candidate input")]
    CandidateUnavailable,
    #[error("the CAS overlay could not be verified against the candidate and reviewed code")]
    InvalidOverlay,
    #[error("a different native input is already bound to this build or idempotency key")]
    AdmissionConflict,
    #[error(transparent)]
    Composition(#[from] ModuleCompositionError),
    #[error("native candidate intake store failed: {0}")]
    Store(#[from] sea_orm::DbErr),
    #[error("native candidate intake record is invalid")]
    InvalidRecord,
}

/// The host must authorize the platform actor and prove the exact code digest
/// was reviewed. A syntactically valid digest or a verified overlay is not
/// approval. Acquire the authorization fences before the composition fence;
/// the proof must remain valid until the intake transaction commits.
#[async_trait]
pub trait NativeCandidateBuildAdmissionAuthorizer: Send + Sync {
    async fn authorize_native_candidate(
        &self,
        transaction: &DatabaseTransaction,
        command: &NativeCandidateBuildAdmissionCommand,
    ) -> Result<(), NativeCandidateBuildAdmissionError>;
}

pub struct SeaOrmNativeCandidateBuildAdmissionService<A> {
    db: DatabaseConnection,
    authorizer: A,
    source_cas: CasArchiveStore,
}

impl<A: NativeCandidateBuildAdmissionAuthorizer> SeaOrmNativeCandidateBuildAdmissionService<A> {
    pub(crate) fn new(db: DatabaseConnection, authorizer: A, source_cas: CasArchiveStore) -> Self {
        Self {
            db,
            authorizer,
            source_cas,
        }
    }

    /// Check the exact input and pin it durably while the serving base is
    /// fenced. This writes only the intake record. The signing worker must
    /// recheck the base before claiming work; the current static-promotion
    /// worker cannot consume this intake.
    pub async fn admit(
        &self,
        command: NativeCandidateBuildAdmissionCommand,
    ) -> Result<NativeCandidateBuildAdmission, NativeCandidateBuildAdmissionError> {
        validate_command(&command)?;
        let input = BuildService::new(self.db.clone())
            .read_candidate_release_input(command.build_id)
            .await
            .map_err(|error| {
                tracing::debug!(build_id = %command.build_id, %error, "native candidate intake input unavailable");
                NativeCandidateBuildAdmissionError::CandidateUnavailable
            })?;
        let verified = input.native_overlay_binding(&command.platform_source_digest);
        // Bounded filesystem work occurs before locks; under the transaction
        // we compare against the durable candidate again and pin both digests.
        self.verify_overlay(&command, &verified).await?;

        let transaction = begin_fenced_transaction(&self.db).await?;
        set_platform_scope(&transaction).await?;
        self.authorizer
            .authorize_native_candidate(&transaction, &command)
            .await?;
        let serving =
            SeaOrmModuleCompositionService::lock_active_snapshot_in_transaction(&transaction)
                .await?;
        require_serving_base(&serving, &verified)?;

        let locked = BuildService::read_candidate_release_input_in_transaction(
            &transaction, command.build_id,
        )
        .await
        .map_err(|error| {
            tracing::debug!(build_id = %command.build_id, %error, "native candidate intake locked input unavailable");
            NativeCandidateBuildAdmissionError::CandidateUnavailable
        })?;
        if locked.native_overlay_binding(&command.platform_source_digest) != verified {
            return Err(NativeCandidateBuildAdmissionError::CandidateUnavailable);
        }
        let record = NativeCandidateBuildAdmission {
            binding: verified,
            overlay_digest: command.overlay_digest,
            requested_by: command.context.actor_id,
            idempotency_key: command.context.idempotency_key,
        };
        store_exact(&transaction, &record).await?;
        transaction.commit().await?;
        Ok(record)
    }

    async fn verify_overlay(
        &self,
        command: &NativeCandidateBuildAdmissionCommand,
        expected: &NativeCandidateOverlayBinding,
    ) -> Result<(), NativeCandidateBuildAdmissionError> {
        read_verified_overlay(
            self.source_cas.clone(),
            command.overlay_digest.clone(),
            expected.clone(),
        )
        .await
        .map(drop)
    }
}

/// A separately authorized worker may read inputs for preparation. The
/// authorizer must hold the worker's authority through the fenced read.
#[async_trait]
pub trait NativeCandidateSourceAuthorizer: Send + Sync {
    async fn authorize_source_read(
        &self,
        transaction: &DatabaseTransaction,
        build_id: Uuid,
    ) -> Result<(), NativeCandidateBuildAdmissionError>;
}

/// Checked source bytes and the immutable plan from the owner. This is not a
/// claim or evidence that the worker built, signed or deployed anything.
pub struct NativeCandidateSource {
    admission: NativeCandidateBuildAdmission,
    release_input: BuildCandidateReleaseInput,
}

impl NativeCandidateSource {
    pub fn admission(&self) -> &NativeCandidateBuildAdmission {
        &self.admission
    }

    pub fn release_input(&self) -> &BuildCandidateReleaseInput {
        &self.release_input
    }
}

pub struct NativeCandidateSourceReader<A> {
    db: DatabaseConnection,
    authorizer: A,
    source_cas: CasArchiveStore,
}

impl<A: NativeCandidateSourceAuthorizer> NativeCandidateSourceReader<A> {
    pub(crate) fn new(db: DatabaseConnection, authorizer: A, source_cas: CasArchiveStore) -> Self {
        Self {
            db,
            authorizer,
            source_cas,
        }
    }

    /// Check the admitted base and immutable build under the owner fence,
    /// then revalidate the CAS bytes without holding database locks. Freshness
    /// is point-in-time; claim and release admission must each recheck it.
    pub async fn read(
        &self,
        build_id: Uuid,
    ) -> Result<NativeCandidateSource, NativeCandidateBuildAdmissionError> {
        if build_id.is_nil() {
            return Err(NativeCandidateBuildAdmissionError::InvalidCommand);
        }
        let transaction = begin_fenced_transaction(&self.db).await?;
        set_platform_scope(&transaction).await?;
        self.authorizer
            .authorize_source_read(&transaction, build_id)
            .await?;
        let source = read_bound_source(&transaction, build_id, false).await?;
        transaction.commit().await?;
        verify_source_overlay(&self.source_cas, &source).await?;
        Ok(source)
    }
}

/// Read the exact intake and build under the serving fence. Issuers reserve
/// the intake row as the per-build lease serialization point.
pub(crate) async fn read_bound_source(
    transaction: &DatabaseTransaction,
    build_id: Uuid,
    reserve_intake: bool,
) -> Result<NativeCandidateSource, NativeCandidateBuildAdmissionError> {
    let serving =
        SeaOrmModuleCompositionService::lock_active_snapshot_in_transaction(transaction).await?;
    let admission = load_admitted_input(transaction, build_id, reserve_intake).await?;
    require_serving_base(&serving, &admission.binding)?;
    let release_input =
        BuildService::read_candidate_release_input_in_transaction(transaction, build_id)
            .await
            .map_err(|error| {
                tracing::debug!(%build_id, %error, "native candidate worker input unavailable");
                NativeCandidateBuildAdmissionError::CandidateUnavailable
            })?;
    if release_input.native_overlay_binding(&admission.binding.platform_source_digest)
        != admission.binding
    {
        return Err(NativeCandidateBuildAdmissionError::CandidateUnavailable);
    }
    Ok(NativeCandidateSource {
        admission,
        release_input,
    })
}

pub(crate) async fn verify_source_overlay(
    source_cas: &CasArchiveStore,
    source: &NativeCandidateSource,
) -> Result<(), NativeCandidateBuildAdmissionError> {
    let overlay = read_verified_overlay(
        source_cas.clone(),
        source.admission.overlay_digest.clone(),
        source.admission.binding.clone(),
    )
    .await?;
    if overlay.as_slice() != source.release_input.manifest_bytes() {
        return Err(NativeCandidateBuildAdmissionError::InvalidOverlay);
    }
    Ok(())
}

async fn load_admitted_input(
    transaction: &DatabaseTransaction,
    build_id: Uuid,
    reserve_intake: bool,
) -> Result<NativeCandidateBuildAdmission, NativeCandidateBuildAdmissionError> {
    let backend =
        SupportedBackend::new(transaction.get_database_backend()).map_err(sea_orm::DbErr::from)?;
    let lock = if reserve_intake && backend == SupportedBackend::Postgres {
        " FOR UPDATE"
    } else {
        ""
    };
    let row = transaction.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT idempotency_key, input_json FROM module_native_candidate_build_inputs WHERE build_id = {}{lock}", backend.placeholder(1)),
        [build_id.to_string().into()],
    )).await?.ok_or(NativeCandidateBuildAdmissionError::NotAdmitted)?;
    let json: String = row.try_get("", "input_json")?;
    let key: String = row.try_get("", "idempotency_key")?;
    let admission: NativeCandidateBuildAdmission = serde_json::from_str(&json)
        .map_err(|_| NativeCandidateBuildAdmissionError::InvalidRecord)?;
    if admission.binding.build_id != build_id
        || admission.idempotency_key.to_string() != key
        || admission.idempotency_key.is_nil()
        || admission.requested_by.is_nil()
        || !valid_digest(&admission.overlay_digest)
        || !valid_digest(&admission.binding.platform_source_digest)
    {
        return Err(NativeCandidateBuildAdmissionError::InvalidRecord);
    }
    Ok(admission)
}

fn require_serving_base(
    serving: &ModuleCompositionSnapshot,
    binding: &NativeCandidateOverlayBinding,
) -> Result<(), NativeCandidateBuildAdmissionError> {
    if serving.revision != binding.candidate.base_revision {
        return Err(ModuleCompositionError::RevisionConflict {
            expected: binding.candidate.base_revision,
            current: serving.revision,
        }
        .into());
    }
    if serving.manifest_hash != binding.candidate.base_manifest_hash {
        return Err(ModuleCompositionError::ManifestHashMismatch.into());
    }
    Ok(())
}

async fn read_verified_overlay(
    store: CasArchiveStore,
    overlay_digest: String,
    expected: NativeCandidateOverlayBinding,
) -> Result<Vec<u8>, NativeCandidateBuildAdmissionError> {
    tokio::task::spawn_blocking(move || {
        load_native_candidate_overlay(&store, &overlay_digest, &expected)
    })
    .await
    .map_err(|error| {
        tracing::warn!(%error, "native overlay verification task failed");
        NativeCandidateBuildAdmissionError::InvalidOverlay
    })?
    .map_err(|error| {
        tracing::debug!(%error, "native overlay verification rejected input");
        NativeCandidateBuildAdmissionError::InvalidOverlay
    })
}

fn validate_command(
    command: &NativeCandidateBuildAdmissionCommand,
) -> Result<(), NativeCandidateBuildAdmissionError> {
    if command.context.validate().is_err()
        || command.context.tenant_id.is_some()
        || command.build_id.is_nil()
        || !valid_digest(&command.platform_source_digest)
        || !valid_digest(&command.overlay_digest)
    {
        return Err(NativeCandidateBuildAdmissionError::InvalidCommand);
    }
    Ok(())
}

fn valid_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

async fn store_exact(
    transaction: &DatabaseTransaction,
    record: &NativeCandidateBuildAdmission,
) -> Result<(), NativeCandidateBuildAdmissionError> {
    let backend =
        SupportedBackend::new(transaction.get_database_backend()).map_err(sea_orm::DbErr::from)?;
    let args = (1..=3)
        .map(|param| backend.placeholder(param))
        .collect::<Vec<_>>()
        .join(", ");
    let expected = serde_json::to_string(record)
        .map_err(|_| NativeCandidateBuildAdmissionError::InvalidRecord)?;
    let build_id = record.binding.build_id.to_string();
    let key = record.idempotency_key.to_string();
    if let Some(stored) = lookup_exact(transaction, backend, &build_id, &key).await? {
        return require_exact(stored, &expected);
    }
    transaction
        .execute_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "INSERT INTO module_native_candidate_build_inputs \
                 (build_id, idempotency_key, input_json) VALUES ({args}) ON CONFLICT DO NOTHING"
            ),
            [
                build_id.clone().into(),
                key.clone().into(),
                expected.clone().into(),
            ],
        ))
        .await?;
    // PostgreSQL admissions hold a shared serving lock, so another request
    // can win the unique-key race. Read its committed row before replaying.
    let stored = lookup_exact(transaction, backend, &build_id, &key)
        .await?
        .ok_or(NativeCandidateBuildAdmissionError::AdmissionConflict)?;
    require_exact(stored, &expected)
}

async fn lookup_exact(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    build_id: &str,
    key: &str,
) -> Result<Option<String>, NativeCandidateBuildAdmissionError> {
    let found = transaction
        .query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT input_json FROM module_native_candidate_build_inputs \
                 WHERE build_id = {} OR idempotency_key = {}",
                backend.placeholder(1),
                backend.placeholder(2),
            ),
            [build_id.to_owned().into(), key.to_owned().into()],
        ))
        .await?;
    match found.as_slice() {
        [] => Ok(None),
        [row] => Ok(Some(row.try_get("", "input_json")?)),
        _ => Err(NativeCandidateBuildAdmissionError::AdmissionConflict),
    }
}

fn require_exact(stored: String, expected: &str) -> Result<(), NativeCandidateBuildAdmissionError> {
    if stored == expected {
        Ok(())
    } else {
        Err(NativeCandidateBuildAdmissionError::AdmissionConflict)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{collections::HashMap, path::Path};

    use rustok_api::manifest_hash::hash_manifest_snapshot;
    use rustok_build::{
        BuildCandidateBinding, BuildExecutionPlan, BuildRequest, BuildRuntimeMode,
        DeploymentProfile,
    };
    use sea_orm::{Database, DbBackend, Schema};
    use sea_orm_migration::{MigrationTrait, SchemaManager};
    use serde_json::json;

    use super::*;
    use crate::{ModuleControlPlane, migrations::m20261208_000300_native_candidate_build_inputs};

    pub(crate) struct ReviewedSource {
        allowed: bool,
        reviewed_digest: String,
    }

    #[async_trait]
    impl NativeCandidateBuildAdmissionAuthorizer for ReviewedSource {
        async fn authorize_native_candidate(
            &self,
            _: &DatabaseTransaction,
            command: &NativeCandidateBuildAdmissionCommand,
        ) -> Result<(), NativeCandidateBuildAdmissionError> {
            if self.allowed && command.platform_source_digest == self.reviewed_digest {
                Ok(())
            } else {
                Err(NativeCandidateBuildAdmissionError::Unauthorized)
            }
        }
    }

    struct WorkerRead(bool);

    #[async_trait]
    impl NativeCandidateSourceAuthorizer for WorkerRead {
        async fn authorize_source_read(
            &self,
            _: &DatabaseTransaction,
            _: Uuid,
        ) -> Result<(), NativeCandidateBuildAdmissionError> {
            if self.0 {
                Ok(())
            } else {
                Err(NativeCandidateBuildAdmissionError::Unauthorized)
            }
        }
    }

    fn reader(
        db: &DatabaseConnection,
        source_cas: &Path,
        worker_allowed: bool,
    ) -> NativeCandidateSourceReader<WorkerRead> {
        ModuleControlPlane::new(db.clone()).native_candidate_source_reader(
            WorkerRead(worker_allowed),
            CasArchiveStore::new(source_cas.to_path_buf()).unwrap(),
        )
    }

    fn digest(hex: &str) -> String {
        format!("sha256:{}", hex.repeat(64))
    }

    pub(crate) async fn setup() -> (DatabaseConnection, String) {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        let base_hash = setup_on(&db).await;
        (db, base_hash)
    }

    pub(crate) async fn setup_on(db: &DatabaseConnection) -> String {
        let backend = db.get_database_backend();
        let schema = match backend {
            DbBackend::Postgres => "CREATE TABLE platform_state (
                id TEXT PRIMARY KEY, revision BIGINT NOT NULL, manifest_json JSONB NOT NULL,
                manifest_hash TEXT NOT NULL, updated_by TEXT, created_at TIMESTAMPTZ NOT NULL, updated_at TIMESTAMPTZ NOT NULL
            )",
            DbBackend::Sqlite => "CREATE TABLE platform_state (
                id TEXT PRIMARY KEY, revision INTEGER NOT NULL, manifest_json TEXT NOT NULL,
                manifest_hash TEXT NOT NULL, updated_by TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            )",
            _ => panic!("unsupported fixture backend"),
        };
        db.execute_unprepared(schema).await.unwrap();
        let base = json!({"modules": {"forum": {"source": "path"}}});
        let base_hash = hash_manifest_snapshot(&base);
        let (insert, base_value) = if backend == DbBackend::Postgres {
            (
                "INSERT INTO platform_state VALUES ('active', 4, $1, $2, NULL, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
                base.into(),
            )
        } else {
            (
                "INSERT INTO platform_state VALUES ('active', 4, ?1, ?2, NULL, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
                base.to_string().into(),
            )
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
        m20261208_000300_native_candidate_build_inputs::Migration
            .up(&SchemaManager::new(db))
            .await
            .unwrap();
        crate::migrations::m20261223_000343_native_intake_rowid_guard::Migration
            .up(&SchemaManager::new(db))
            .await
            .unwrap();
        base_hash
    }

    async fn candidate(
        db: &DatabaseConnection,
        source_cas: &Path,
        expected_base_hash: &str,
        revision: i64,
    ) -> NativeCandidateBuildAdmissionCommand {
        candidate_with_target(db, source_cas, expected_base_hash, revision, None).await
    }

    pub(crate) async fn candidate_with_target(
        db: &DatabaseConnection,
        source_cas: &Path,
        expected_base_hash: &str,
        revision: i64,
        cargo_target: Option<String>,
    ) -> NativeCandidateBuildAdmissionCommand {
        let actor = Uuid::new_v4();
        let target = json!({"modules": {"blog": {"source":"path"}}});
        let binding = BuildCandidateBinding {
            base_revision: revision,
            base_manifest_hash: expected_base_hash.to_string(),
            target_manifest_hash: hash_manifest_snapshot(&target),
        };
        let request = BuildRequest {
            manifest_ref: binding.manifest_ref(),
            manifest_revision: revision,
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
                cargo_target,
                cargo_no_default_features: true,
                cargo_features: vec!["mod-blog".into()],
                cargo_command: "cargo build".into(),
                admin_build: None,
                storefront_build: None,
            },
        };
        let tx = crate::backend::begin_fenced_transaction(db).await.unwrap();
        SeaOrmModuleCompositionService::lock_active_snapshot_in_transaction(&tx)
            .await
            .unwrap();
        let (build, _) = BuildService::request_candidate_on_connection(&tx, request, binding)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let input = BuildService::new(db.clone())
            .read_candidate_release_input(build.id)
            .await
            .unwrap();
        let overlay = input
            .publish_native_candidate_overlay(source_cas, &digest("a"))
            .unwrap();
        NativeCandidateBuildAdmissionCommand {
            context: ModuleCommandContext {
                actor_id: actor,
                tenant_id: None,
                trace_id: "native-candidate-admission-test".into(),
                correlation_id: Uuid::new_v4(),
                idempotency_key: Uuid::new_v4(),
            },
            build_id: build.id,
            platform_source_digest: digest("a"),
            overlay_digest: overlay.overlay_digest,
        }
    }

    pub(crate) fn intake(
        db: &DatabaseConnection,
        source_cas: &Path,
        allowed: bool,
    ) -> SeaOrmNativeCandidateBuildAdmissionService<ReviewedSource> {
        ModuleControlPlane::new(db.clone()).native_candidate_build_admission(
            ReviewedSource {
                allowed,
                reviewed_digest: digest("a"),
            },
            CasArchiveStore::new(source_cas.to_path_buf()).unwrap(),
        )
    }

    async fn count(db: &DatabaseConnection) -> i64 {
        db.query_one_raw(Statement::from_string(
            DbBackend::Sqlite,
            "SELECT count(*) AS count FROM module_native_candidate_build_inputs",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get("", "count")
        .unwrap()
    }

    #[tokio::test]
    async fn exact_intake_replays_without_replacing_serving_state_or_allowing_edits() {
        let (db, base_hash) = setup().await;
        let cas = tempfile::tempdir().unwrap();
        let command = candidate(&db, cas.path(), &base_hash, 4).await;
        let service = intake(&db, cas.path(), true);
        let before = SeaOrmModuleCompositionService::active_snapshot_on(&db)
            .await
            .unwrap();
        let first = service.admit(command.clone()).await.unwrap();
        let retry = service.admit(command.clone()).await.unwrap();
        assert_eq!(first, retry);
        assert_eq!(
            first.binding.platform_source_digest,
            command.platform_source_digest
        );
        assert_eq!(first.overlay_digest, command.overlay_digest);
        assert_eq!(count(&db).await, 1);
        assert_eq!(
            SeaOrmModuleCompositionService::active_snapshot_on(&db)
                .await
                .unwrap(),
            before
        );
        assert!(
            db.execute_unprepared("DELETE FROM module_native_candidate_build_inputs")
                .await
                .is_err()
        );
        assert!(
            db.execute_unprepared(
                "UPDATE module_native_candidate_build_inputs SET input_json = '{}'"
            )
            .await
            .is_err()
        );
        assert!(db.execute_unprepared(
            "INSERT OR REPLACE INTO module_native_candidate_build_inputs \
             SELECT build_id, idempotency_key, input_json, admitted_at FROM module_native_candidate_build_inputs"
        ).await.is_err());
        // A different primary key and idempotency key must not allow
        // implicit deletion via OR REPLACE on the physical SQLite rowid.
        let replacement_build = Uuid::new_v4().to_string();
        let replacement_key = Uuid::new_v4().to_string();
        assert!(db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT OR REPLACE INTO module_native_candidate_build_inputs (rowid, build_id, idempotency_key, input_json, admitted_at)
             SELECT rowid, ?1, ?2, json_set(input_json, '$.binding.build_id', ?1, '$.idempotency_key', ?2), admitted_at FROM module_native_candidate_build_inputs",
            vec![replacement_build.into(), replacement_key.into()],
        )).await.is_err());
        assert_eq!(service.admit(command.clone()).await.unwrap(), first);
        let mut other_request = command;
        other_request.context.idempotency_key = Uuid::new_v4();
        assert!(matches!(
            service.admit(other_request).await,
            Err(NativeCandidateBuildAdmissionError::AdmissionConflict)
        ));
        assert_eq!(count(&db).await, 1);
    }

    #[tokio::test]
    async fn native_candidate_worker_reads_only_the_admitted_immutable_input() {
        let (db, base_hash) = setup().await;
        let cas = tempfile::tempdir().unwrap();
        let command = candidate(&db, cas.path(), &base_hash, 4).await;
        let reader = reader(&db, cas.path(), true);
        assert!(matches!(
            reader.read(command.build_id).await,
            Err(NativeCandidateBuildAdmissionError::NotAdmitted)
        ));
        let expected = BuildService::new(db.clone())
            .read_candidate_release_input(command.build_id)
            .await
            .unwrap();
        let admission = intake(&db, cas.path(), true)
            .admit(command.clone())
            .await
            .unwrap();
        let source = reader.read(command.build_id).await.unwrap();
        assert_eq!(source.admission(), &admission);
        assert_eq!(
            source.release_input().manifest_bytes(),
            expected.manifest_bytes()
        );
        assert_eq!(
            source.release_input().execution_plan().cargo_features,
            ["mod-blog"]
        );
        assert_eq!(
            BuildService::new(db.clone())
                .get_build(command.build_id)
                .await
                .unwrap()
                .unwrap()
                .status,
            rustok_build::build::BuildStatus::Queued
        );
        assert_eq!(count(&db).await, 1);
    }

    #[tokio::test]
    async fn native_candidate_worker_rejects_denied_stale_or_unavailable_input() {
        let (db, base_hash) = setup().await;
        let cas = tempfile::tempdir().unwrap();
        let empty_cas = tempfile::tempdir().unwrap();
        let command = candidate(&db, cas.path(), &base_hash, 4).await;
        intake(&db, cas.path(), true)
            .admit(command.clone())
            .await
            .unwrap();
        assert!(matches!(
            reader(&db, cas.path(), false).read(command.build_id).await,
            Err(NativeCandidateBuildAdmissionError::Unauthorized)
        ));
        assert!(matches!(
            reader(&db, empty_cas.path(), true)
                .read(command.build_id)
                .await,
            Err(NativeCandidateBuildAdmissionError::InvalidOverlay)
        ));
        let backend = db.get_database_backend();
        db.execute_raw(Statement::from_sql_and_values(
            backend,
            "UPDATE builds SET status = 'cancelled' WHERE id = ?1",
            [command.build_id.into()],
        ))
        .await
        .unwrap();
        assert!(matches!(
            reader(&db, cas.path(), true).read(command.build_id).await,
            Err(NativeCandidateBuildAdmissionError::CandidateUnavailable)
        ));
        db.execute_unprepared("UPDATE platform_state SET revision = 5 WHERE id = 'active'")
            .await
            .unwrap();
        assert!(matches!(
            reader(&db, cas.path(), true).read(command.build_id).await,
            Err(NativeCandidateBuildAdmissionError::Composition(
                ModuleCompositionError::RevisionConflict {
                    expected: 4,
                    current: 5
                }
            ))
        ));
    }

    pub(crate) struct ClaimWorker(Option<Uuid>);

    #[async_trait]
    impl crate::NativeCandidateLeaseAuthorizer for ClaimWorker {
        async fn authorize_native_candidate_lease(
            &self,
            _: &DatabaseTransaction,
            _: &crate::NativeCandidateLeaseRequest,
        ) -> Result<Uuid, crate::NativeCandidateLeaseError> {
            self.0.ok_or(crate::NativeCandidateLeaseError::Unauthorized)
        }
    }

    pub(crate) fn leases(
        db: &DatabaseConnection,
        source_cas: &Path,
        worker: Option<Uuid>,
    ) -> crate::NativeCandidateLeaseService<ClaimWorker> {
        ModuleControlPlane::new(db.clone()).native_candidate_leases(
            ClaimWorker(worker),
            CasArchiveStore::new(source_cas.to_path_buf()).unwrap(),
        )
    }

    pub(crate) async fn install_lease_schema(db: &DatabaseConnection) {
        use sea_orm_migration::{MigrationTrait, SchemaManager};
        crate::migrations::m20261209_000001_native_candidate_build_leases::Migration
            .up(&SchemaManager::new(db))
            .await
            .unwrap();
        crate::migrations::m20261210_000001_native_candidate_lease_renewals::Migration
            .up(&SchemaManager::new(db))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn native_candidate_lease_authorizes_and_serializes_exact_replays() {
        use crate::{NativeCandidateLeaseError, NativeCandidateLeaseRequest};
        let (db, base_hash) = setup().await;
        install_lease_schema(&db).await;
        let cas = tempfile::tempdir().unwrap();
        let command = candidate(&db, cas.path(), &base_hash, 4).await;
        let request = NativeCandidateLeaseRequest {
            build_id: command.build_id,
            request_id: Uuid::new_v4(),
        };
        let worker_a = Uuid::new_v4();
        let first = leases(&db, cas.path(), Some(worker_a));
        assert!(matches!(
            first.claim(request.clone()).await,
            Err(NativeCandidateLeaseError::Source(
                NativeCandidateBuildAdmissionError::NotAdmitted
            ))
        ));
        let admission = intake(&db, cas.path(), true).admit(command).await.unwrap();
        assert!(matches!(
            leases(&db, cas.path(), None).claim(request.clone()).await,
            Err(NativeCandidateLeaseError::Unauthorized)
        ));
        let second = leases(&db, cas.path(), Some(Uuid::new_v4()));
        let issued = first.claim(request.clone()).await.unwrap();
        assert_eq!(issued.lease().worker_id, worker_a);
        assert_eq!(issued.source().admission(), &admission);
        assert_eq!(
            issued.lease(),
            first.claim(request.clone()).await.unwrap().lease()
        );
        assert!(matches!(
            second.claim(request.clone()).await,
            Err(NativeCandidateLeaseError::RequestConflict)
        ));
        assert!(matches!(
            second
                .claim(NativeCandidateLeaseRequest {
                    request_id: Uuid::new_v4(),
                    ..request.clone()
                })
                .await,
            Err(NativeCandidateLeaseError::Busy)
        ));
        assert!(
            db.execute_unprepared(
                "INSERT OR REPLACE INTO module_native_candidate_build_leases
             SELECT lease_id, request_id, build_id, worker_id, issued_at_ms, expires_at_ms
             FROM module_native_candidate_build_leases"
            )
            .await
            .is_err()
        );
        assert!(
            db.execute_unprepared("DELETE FROM module_native_candidate_build_leases")
                .await
                .is_err()
        );
        assert_eq!(
            SeaOrmModuleCompositionService::active_snapshot_on(&db)
                .await
                .unwrap()
                .revision,
            4
        );
        assert_eq!(
            BuildService::new(db)
                .get_build(request.build_id)
                .await
                .unwrap()
                .unwrap()
                .status,
            rustok_build::build::BuildStatus::Queued
        );
    }

    #[tokio::test]
    async fn native_candidate_renewal_extends_the_current_lease_once_per_deadline() {
        use crate::{NativeCandidateLeaseError, NativeCandidateLeaseRequest};
        let (db, base_hash) = setup().await;
        install_lease_schema(&db).await;
        let cas = tempfile::tempdir().unwrap();
        let command = candidate(&db, cas.path(), &base_hash, 4).await;
        let request = NativeCandidateLeaseRequest {
            build_id: command.build_id,
            request_id: Uuid::new_v4(),
        };
        intake(&db, cas.path(), true).admit(command).await.unwrap();
        let worker = Uuid::new_v4();
        let lease_id = Uuid::new_v4();
        let inserted = db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Sqlite,
                "INSERT INTO module_native_candidate_build_leases
             (lease_id, request_id, build_id, worker_id, issued_at_ms, expires_at_ms)
             SELECT ?1, ?2, ?3, ?4, now_ms - 10000, now_ms + 890000 FROM
                (SELECT CAST(ROUND((julianday('now') - 2440587.5) * 86400000) AS INTEGER) AS now_ms)
             RETURNING expires_at_ms",
                [
                    lease_id.to_string().into(),
                    request.request_id.to_string().into(),
                    request.build_id.to_string().into(),
                    worker.to_string().into(),
                ],
            ))
            .await
            .unwrap()
            .unwrap();
        let initial: i64 = inserted.try_get("", "expires_at_ms").unwrap();
        let first = leases(&db, cas.path(), Some(worker));
        let other = leases(&db, cas.path(), Some(Uuid::new_v4()));
        assert!(matches!(
            other.renew(request.clone(), lease_id, initial).await,
            Err(NativeCandidateLeaseError::RequestConflict)
        ));
        let extended = first
            .renew(request.clone(), lease_id, initial)
            .await
            .unwrap();
        assert_eq!(extended.lease_id, lease_id);
        assert!(extended.expires_at_ms > initial);
        assert_eq!(
            extended,
            first
                .renew(request.clone(), lease_id, initial)
                .await
                .unwrap()
        );
        assert_eq!(
            &extended,
            first.claim(request.clone()).await.unwrap().lease()
        );
        assert!(matches!(
            first.renew(request.clone(), lease_id, initial - 1).await,
            Err(NativeCandidateLeaseError::RequestConflict)
        ));
        assert!(
            db.execute_unprepared("DELETE FROM module_native_candidate_lease_renewals")
                .await
                .is_err()
        );
        assert!(
            db.execute_unprepared(
                "INSERT OR REPLACE INTO module_native_candidate_lease_renewals
                 SELECT lease_id, previous_expires_at_ms, renewed_at_ms, expires_at_ms
                 FROM module_native_candidate_lease_renewals"
            )
            .await
            .is_err()
        );
        db.execute_unprepared("UPDATE platform_state SET revision = 5 WHERE id = 'active'")
            .await
            .unwrap();
        assert!(matches!(
            first.renew(request, lease_id, extended.expires_at_ms).await,
            Err(NativeCandidateLeaseError::Source(
                NativeCandidateBuildAdmissionError::Composition(
                    ModuleCompositionError::RevisionConflict {
                        expected: 4,
                        current: 5
                    }
                )
            ))
        ));
    }

    #[tokio::test]
    async fn native_candidate_lease_reclaims_expiry_but_never_a_stale_base() {
        use crate::{NativeCandidateLeaseError, NativeCandidateLeaseRequest};
        let (db, base_hash) = setup().await;
        install_lease_schema(&db).await;
        let cas = tempfile::tempdir().unwrap();
        let command = candidate(&db, cas.path(), &base_hash, 4).await;
        let build_id = command.build_id;
        intake(&db, cas.path(), true).admit(command).await.unwrap();
        let worker_id = Uuid::new_v4();
        let old_request = Uuid::new_v4();
        let old_lease = Uuid::new_v4();
        // Seed an append-only historical row; no sleep or disabling schema guards.
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO module_native_candidate_build_leases
             (lease_id, request_id, build_id, worker_id, issued_at_ms, expires_at_ms)
             VALUES (?1, ?2, ?3, ?4, 1, 900001)",
            [
                old_lease.to_string().into(),
                old_request.to_string().into(),
                build_id.to_string().into(),
                worker_id.to_string().into(),
            ],
        ))
        .await
        .unwrap();
        let first = leases(&db, cas.path(), Some(worker_id));
        assert!(matches!(
            first
                .claim(NativeCandidateLeaseRequest {
                    build_id,
                    request_id: old_request
                })
                .await,
            Err(NativeCandidateLeaseError::Expired)
        ));
        let request = NativeCandidateLeaseRequest {
            build_id,
            request_id: Uuid::new_v4(),
        };
        let empty_cas = tempfile::tempdir().unwrap();
        assert!(matches!(
            leases(&db, empty_cas.path(), Some(worker_id))
                .claim(request.clone())
                .await,
            Err(NativeCandidateLeaseError::Source(
                NativeCandidateBuildAdmissionError::InvalidOverlay
            ))
        ));
        let replacement = first.claim(request.clone()).await.unwrap();
        assert!(matches!(
            first
                .renew(
                    NativeCandidateLeaseRequest {
                        build_id,
                        request_id: old_request
                    },
                    old_lease,
                    900001
                )
                .await,
            Err(NativeCandidateLeaseError::Expired)
        ));
        assert_ne!(replacement.lease().lease_id, old_lease);
        assert!(replacement.lease().issued_at_ms >= 900001);
        db.execute_unprepared("UPDATE platform_state SET revision = 5 WHERE id = 'active'")
            .await
            .unwrap();
        assert!(matches!(
            first.claim(request).await,
            Err(NativeCandidateLeaseError::Source(
                NativeCandidateBuildAdmissionError::Composition(
                    ModuleCompositionError::RevisionConflict {
                        expected: 4,
                        current: 5
                    }
                )
            ))
        ));
    }

    #[tokio::test]
    async fn stale_or_unreviewed_input_never_enters_intake() {
        let (db, base_hash) = setup().await;
        let cas = tempfile::tempdir().unwrap();
        let old_revision = candidate(&db, cas.path(), &base_hash, 3).await;
        let changed_hash = candidate(&db, cas.path(), &"f".repeat(64), 4).await;
        let good = candidate(&db, cas.path(), &base_hash, 4).await;
        let service = intake(&db, cas.path(), true);
        assert!(matches!(
            service.admit(old_revision).await,
            Err(NativeCandidateBuildAdmissionError::Composition(
                ModuleCompositionError::RevisionConflict {
                    expected: 3,
                    current: 4
                }
            ))
        ));
        assert!(matches!(
            service.admit(changed_hash).await,
            Err(NativeCandidateBuildAdmissionError::Composition(
                ModuleCompositionError::ManifestHashMismatch
            ))
        ));
        assert!(matches!(
            intake(&db, cas.path(), false).admit(good.clone()).await,
            Err(NativeCandidateBuildAdmissionError::Unauthorized)
        ));
        let mut bad_source = good;
        bad_source.platform_source_digest = digest("b");
        assert!(matches!(
            service.admit(bad_source.clone()).await,
            Err(NativeCandidateBuildAdmissionError::InvalidOverlay)
        ));
        let input = BuildService::new(db.clone())
            .read_candidate_release_input(bad_source.build_id)
            .await
            .unwrap();
        bad_source.overlay_digest = input
            .publish_native_candidate_overlay(cas.path(), &bad_source.platform_source_digest)
            .unwrap()
            .overlay_digest;
        assert!(matches!(
            service.admit(bad_source).await,
            Err(NativeCandidateBuildAdmissionError::Unauthorized)
        ));
        assert_eq!(count(&db).await, 0);
    }
}
