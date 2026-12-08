//! Owner intake for a native composition build. An admitted input is not a
//! worker claim, signed release, or permission to replace serving state.

use async_trait::async_trait;
use rustok_build::{BuildService, NativeCandidateOverlayBinding, load_native_candidate_overlay};
use rustok_build_source::CasArchiveStore;
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, Statement};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::backend::{SupportedBackend, begin_fenced_transaction, set_platform_scope};
use crate::{ModuleCommandContext, ModuleCompositionError, SeaOrmModuleCompositionService};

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
        if serving.revision != verified.candidate.base_revision {
            return Err(ModuleCompositionError::RevisionConflict {
                expected: verified.candidate.base_revision,
                current: serving.revision,
            }
            .into());
        }
        if serving.manifest_hash != verified.candidate.base_manifest_hash {
            return Err(ModuleCompositionError::ManifestHashMismatch.into());
        }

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
        let store = self.source_cas.clone();
        let digest = command.overlay_digest.clone();
        let expected = expected.clone();
        tokio::task::spawn_blocking(move || {
            load_native_candidate_overlay(&store, &digest, &expected).map(drop)
        })
        .await
        .map_err(|error| {
            tracing::warn!(%error, "native overlay verification task failed");
            NativeCandidateBuildAdmissionError::InvalidOverlay
        })?
        .map_err(|error| {
            tracing::debug!(build_id = %command.build_id, %error, "native overlay verification rejected input");
            NativeCandidateBuildAdmissionError::InvalidOverlay
        })
    }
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
mod tests {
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

    struct ReviewedSource {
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

    fn digest(hex: &str) -> String {
        format!("sha256:{}", hex.repeat(64))
    }

    async fn setup() -> (DatabaseConnection, String) {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE platform_state (
                id TEXT PRIMARY KEY, revision INTEGER NOT NULL, manifest_json TEXT NOT NULL,
                manifest_hash TEXT NOT NULL, updated_by TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            )",
        ).await.unwrap();
        let base = json!({"modules": {"forum": {"source": "path"}}});
        let base_hash = hash_manifest_snapshot(&base);
        db.execute_raw(Statement::from_sql_and_values(
            DbBackend::Sqlite,
            "INSERT INTO platform_state VALUES ('active', 4, ?1, ?2, NULL, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            [base.to_string().into(), base_hash.clone().into()],
        )).await.unwrap();
        db.execute_unprepared(
            &db.get_database_backend()
                .build(
                    &Schema::new(DbBackend::Sqlite)
                        .create_table_from_entity(rustok_build::build::Entity),
                )
                .sql,
        )
        .await
        .unwrap();
        m20261208_000300_native_candidate_build_inputs::Migration
            .up(&SchemaManager::new(&db))
            .await
            .unwrap();
        (db, base_hash)
    }

    async fn candidate(
        db: &DatabaseConnection,
        source_cas: &Path,
        expected_base_hash: &str,
        revision: i64,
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
                cargo_target: None,
                cargo_no_default_features: true,
                cargo_features: vec!["mod-blog".into()],
                cargo_command: "cargo build".into(),
                admin_build: None,
                storefront_build: None,
            },
        };
        let (build, _) = BuildService::request_candidate_on_connection(db, request, binding)
            .await
            .unwrap();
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

    fn intake(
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
        let mut other_request = command;
        other_request.context.idempotency_key = Uuid::new_v4();
        assert!(matches!(
            service.admit(other_request).await,
            Err(NativeCandidateBuildAdmissionError::AdmissionConflict)
        ));
        assert_eq!(count(&db).await, 1);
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
