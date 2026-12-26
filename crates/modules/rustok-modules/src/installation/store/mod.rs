use chrono::{DateTime, Utc};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, Statement, TransactionTrait,
};
use uuid::Uuid;

use crate::backend::SupportedBackend;
use crate::{ArtifactInstallationResolveError, ArtifactReleaseRef, ControlPlaneInfrastructure};

use super::error::ModuleInstallationError;
use super::helpers::configure_rls_scope;
use super::types::{InstalledModuleArtifact, ModuleInstallationScope};

mod activation;
mod admission;
mod blob_gc;
mod blob_generation;
mod deactivation_uninstall;
mod dependency_resolution;
mod inventory;
mod migration_checkpoint;
mod queries;
mod reverification;
mod rollback;
mod tenant_lifecycle;

pub use blob_generation::LegacyBlobCopyReceipt;
pub(crate) use blob_generation::{BlobGeneration, LegacyBlobCopyAdmission};
pub(crate) use dependency_resolution::validate_platform_compatibility;
pub use dependency_resolution::{
    ArtifactDependencyReview, ArtifactDependencyReviewRequest, PublishedArtifactDependencyReview,
};
#[cfg(test)]
pub(super) use migration_checkpoint::{
    MAX_ARTIFACT_MIGRATION_CHECKPOINT_BYTES, validate_migration_checkpoint_request,
};
pub(crate) use queries::{resolve_active_many_in_transaction, resolve_sandbox_policy_on};
#[cfg(test)]
pub(super) use reverification::ensure_no_active_transition_for_reverification;
pub(super) use reverification::{
    admission_reverification_request_digest, validate_admission_reverification,
};

/// SeaORM adapter for the module-owned installation and admission tables. The
/// OCI payload is deliberately not copied into PostgreSQL: CAS owns the bytes.
#[derive(Clone)]
pub struct SeaOrmArtifactInstallationStore {
    pub(super) db: DatabaseConnection,
    pub(super) infrastructure: ControlPlaneInfrastructure,
    pub(super) operator_authorizer:
        Option<std::sync::Arc<dyn super::traits::ArtifactOperatorAuthorizer>>,
    pub(super) serving_policy: Option<std::sync::Arc<dyn super::traits::ArtifactServingPolicy>>,
}

/// Resolves the host-owned durable sandbox policy for one exact admitted
/// artifact installation. Descriptor capabilities are declarations only; a
/// policy must explicitly grant them before the sandbox can use a host
/// capability.
#[derive(Clone)]
pub struct SeaOrmArtifactSandboxPolicyResolver {
    pub(super) db: DatabaseConnection,
}

impl SeaOrmArtifactSandboxPolicyResolver {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }
}

impl SeaOrmArtifactInstallationStore {
    pub fn new(db: DatabaseConnection) -> Self {
        let infrastructure = ControlPlaneInfrastructure::for_database(db.clone());
        Self::with_infrastructure(db, infrastructure)
    }

    pub fn with_infrastructure(
        db: DatabaseConnection,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self {
            db,
            infrastructure,
            operator_authorizer: None,
            serving_policy: None,
        }
    }

    pub(crate) fn with_operator_authorizer(
        mut self,
        authorizer: std::sync::Arc<dyn super::traits::ArtifactOperatorAuthorizer>,
    ) -> Self {
        self.operator_authorizer = Some(authorizer);
        self
    }

    pub(crate) fn with_serving_authorization(
        mut self,
        authority: crate::ArtifactServingAuthorization,
    ) -> Self {
        self.operator_authorizer = Some(authority.operator);
        self.serving_policy = authority.policy;
        self
    }

    pub(super) fn current_serving_policy(
        &self,
    ) -> Result<Option<&dyn crate::ArtifactServingPolicy>, ModuleInstallationError> {
        if self.operator_authorizer.is_some() && self.serving_policy.is_none() {
            return Err(ModuleInstallationError::ServingPolicyDenied);
        }
        Ok(self.serving_policy.as_deref())
    }

    pub(super) async fn lock_operator_identity(
        &self,
        tx: &DatabaseTransaction,
        scope: &ModuleInstallationScope,
        context: &crate::ModuleCommandContext,
    ) -> Result<(), ModuleInstallationError> {
        if let Some(authorizer) = &self.operator_authorizer {
            authorizer.authorize_identity(tx, scope, context).await?;
        }
        Ok(())
    }

    pub(super) async fn lock_current_operator(
        &self,
        tx: &DatabaseTransaction,
        scope: &ModuleInstallationScope,
        context: &crate::ModuleCommandContext,
    ) -> Result<(), ModuleInstallationError> {
        if let Some(authorizer) = &self.operator_authorizer {
            authorizer.authorize_operator(tx, scope, context).await?;
        }
        Ok(())
    }

    pub(super) async fn ensure_operator_at_commit(
        &self,
        tx: &DatabaseTransaction,
        scope: &ModuleInstallationScope,
        context: &crate::ModuleCommandContext,
    ) -> Result<(), ModuleInstallationError> {
        if let Some(authorizer) = &self.operator_authorizer {
            authorizer
                .ensure_authority_at_commit(tx, scope, context)
                .await?;
        }
        Ok(())
    }

    pub(super) async fn commit_operator_replay(
        &self,
        tx: DatabaseTransaction,
        scope: &ModuleInstallationScope,
        context: &crate::ModuleCommandContext,
    ) -> Result<(), ModuleInstallationError> {
        self.lock_current_operator(&tx, scope, context).await?;
        self.ensure_operator_at_commit(&tx, scope, context).await?;
        tx.commit()
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))
    }

    pub(super) fn infrastructure_now(&self) -> DateTime<Utc> {
        self.infrastructure.now()
    }

    pub(super) async fn begin_platform_blob_gc_transaction(
        &self,
    ) -> Result<(DatabaseTransaction, SupportedBackend), ModuleInstallationError> {
        let transaction = crate::backend::begin_fenced_transaction(&self.db)
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, &ModuleInstallationScope::Platform).await?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
        Ok((transaction, backend))
    }

    /// Resolves the exact active installation named by a platform-routed binding.
    /// The initial identity lookup is not trusted for execution: it is reduced
    /// to an immutable release tuple and then rechecked through `resolve_exact`.
    pub async fn resolve_routed_installation(
        &self,
        installation_id: Uuid,
        tenant_id: Uuid,
    ) -> Result<InstalledModuleArtifact, ArtifactInstallationResolveError> {
        if installation_id.is_nil() || tenant_id.is_nil() {
            return Err(ArtifactInstallationResolveError::InvalidRequest(
                "artifact route requires non-nil identities".to_string(),
            ));
        }
        let transaction = self
            .db
            .begin()
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, &ModuleInstallationScope::Tenant { tenant_id })
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT slug, version, payload_digest FROM module_artifact_installations WHERE installation_id = {} LIMIT 1",
                    backend.placeholder(1),
                ),
                vec![backend.uuid_value(installation_id)],
            ))
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        transaction
            .commit()
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        let row = row.ok_or(ArtifactInstallationResolveError::Unavailable)?;
        let release = ArtifactReleaseRef {
            slug: row
                .try_get("", "slug")
                .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?,
            version: row
                .try_get("", "version")
                .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?,
            digest: row
                .try_get("", "payload_digest")
                .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?,
        };
        <Self as crate::ArtifactInstallationResolver>::resolve_exact(
            self,
            installation_id,
            &release,
            tenant_id,
        )
        .await
    }
}

/// Platform maintenance must be able to observe every tenant admission and its
/// terminal uninstall receipt. The current PostgreSQL admission/uninstall RLS
/// policies can filter tenant rows even after setting the platform owner GUC.
/// Reject that incomplete view instead of interpreting hidden references as
/// unreferenced CAS or reporting a deceptively complete maintenance scan.
/// Referencing the tables retains relation locks across the caller's transaction.
async fn require_complete_admission_visibility(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
) -> Result<(), ModuleInstallationError> {
    if backend == SupportedBackend::Postgres {
        let row = transaction
            .query_one_raw(Statement::from_string(
                backend.db_backend(),
                "SELECT (row_security_active('module_artifact_installations'::regclass) OR \
                 row_security_active('module_artifact_admissions'::regclass) OR \
                 row_security_active('module_artifact_uninstall_operations'::regclass)) AS enforced \
                 FROM (SELECT count(*) FROM module_artifact_installations WHERE FALSE) i \
                 CROSS JOIN (SELECT count(*) FROM module_artifact_admissions WHERE FALSE) a \
                 CROSS JOIN (SELECT count(*) FROM module_artifact_uninstall_operations WHERE FALSE) u"
                    .to_string(),
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
            .ok_or_else(|| ModuleInstallationError::Store("could not verify admission row security".into()))?;
        if row
            .try_get::<bool>("", "enforced")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        {
            return Err(ModuleInstallationError::Store(
                "platform maintenance cannot prove complete admission and uninstall visibility under active RLS".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod visibility_tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires RUSTOK_MODULES_TEST_DATABASE_URL and PostgreSQL schema/role privileges"]
    async fn postgres_platform_maintenance_rejects_hidden_admissions_and_uninstalls() {
        let db =
            sea_orm::Database::connect(std::env::var("RUSTOK_MODULES_TEST_DATABASE_URL").unwrap())
                .await
                .unwrap();
        assert_eq!(db.get_database_backend(), sea_orm::DbBackend::Postgres);
        let tx = db.begin().await.unwrap();
        let schema = format!("admission_visibility_{}", Uuid::new_v4().simple());
        tx.execute_unprepared(&format!(
            "CREATE SCHEMA {schema}; SET LOCAL search_path TO {schema}; \
             CREATE TABLE module_artifact_installations (installation_id uuid PRIMARY KEY); \
             CREATE TABLE module_artifact_admissions (installation_id uuid PRIMARY KEY); \
             CREATE TABLE module_artifact_uninstall_operations (installation_id uuid PRIMARY KEY); \
             CREATE TABLE module_artifact_tenant_lifecycle (installation_id uuid PRIMARY KEY); \
             INSERT INTO module_artifact_admissions VALUES ('11111111-1111-4111-8111-111111111111'); \
             ALTER TABLE module_artifact_admissions ENABLE ROW LEVEL SECURITY; \
             CREATE POLICY hide_admission ON module_artifact_admissions USING (false)"
        )).await.unwrap();
        crate::backend::set_platform_scope(&tx).await.unwrap();
        require_complete_admission_visibility(&tx, SupportedBackend::Postgres)
            .await
            .unwrap();
        tx.execute_unprepared("SET LOCAL ROLE pg_read_all_data")
            .await
            .unwrap();
        let hidden = tx
            .query_all_raw(Statement::from_string(
                sea_orm::DbBackend::Postgres,
                "SELECT * FROM module_artifact_admissions".to_string(),
            ))
            .await
            .unwrap();
        assert!(hidden.is_empty(), "fixture must hide a live reference");
        assert!(
            matches!(require_complete_admission_visibility(&tx, SupportedBackend::Postgres).await,
            Err(ModuleInstallationError::Store(message)) if message.contains("active RLS"))
        );
        tx.execute_unprepared("RESET ROLE; ALTER TABLE module_artifact_admissions DISABLE ROW LEVEL SECURITY; ALTER TABLE module_artifact_uninstall_operations ENABLE ROW LEVEL SECURITY; SET LOCAL ROLE pg_read_all_data").await.unwrap();
        assert!(
            matches!(require_complete_admission_visibility(&tx, SupportedBackend::Postgres).await,
            Err(ModuleInstallationError::Store(message)) if message.contains("active RLS"))
        );
        tx.execute_unprepared("RESET ROLE; ALTER TABLE module_artifact_uninstall_operations DISABLE ROW LEVEL SECURITY; ALTER TABLE module_artifact_tenant_lifecycle ENABLE ROW LEVEL SECURITY; SET LOCAL ROLE pg_read_all_data").await.unwrap();
        assert!(matches!(
            crate::lifecycle_transition_fence::ensure_artifact_selection_visibility(&tx).await,
            Err(crate::lifecycle_transition_fence::LifecycleAdmissionError::Database(message)) if message.contains("complete selection visibility")
        ));
        tx.execute_unprepared(
            "RESET ROLE; ALTER TABLE module_artifact_tenant_lifecycle DISABLE ROW LEVEL SECURITY",
        )
        .await
        .unwrap();
        crate::lifecycle_transition_fence::ensure_artifact_selection_visibility(&tx)
            .await
            .unwrap();
        tx.rollback().await.unwrap();
    }
}
