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
mod migration_checkpoint;
mod queries;
mod reverification;
mod rollback;
mod tenant_lifecycle;

#[cfg(test)]
pub(super) use migration_checkpoint::{
    MAX_ARTIFACT_MIGRATION_CHECKPOINT_BYTES, validate_migration_checkpoint_request,
};
pub use blob_generation::LegacyBlobCopyReceipt;
pub(crate) use blob_generation::{BlobGeneration, LegacyBlobCopyAdmission};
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
        Self { db, infrastructure }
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
