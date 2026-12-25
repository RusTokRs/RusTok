//! Bounded, exact tenant installation inventory for operator commands.
//! Serving readiness is intentionally not inferred from admission status.
use rustok_api::module_marketplace::ArtifactInstallationInventoryItem;
use sea_orm::{ConnectionTrait, Statement, TransactionTrait};
use uuid::Uuid;

use super::{
    super::{
        error::ModuleInstallationError,
        helpers::{
            configure_rls_scope, decode_installed_descriptor, positive_revision,
            required_uuid_from_row,
        },
        types::{
            ArtifactPermissionRegistrationStatus, ModuleInstallationScope, OciArtifactReference,
        },
    },
    SeaOrmArtifactInstallationStore,
};
use crate::{ModuleCommandContext, backend::SupportedBackend};

const MAX_TENANT_ARTIFACTS: usize = 1_000;

impl SeaOrmArtifactInstallationStore {
    /// Returns the full bounded set of retained, non-uninstalled tenant-owned
    /// installations, including inactive candidates. Platform installations
    /// and inherited availability are distinct owner projections.
    pub async fn tenant_artifact_inventory(
        &self,
        tenant_id: Uuid,
        context: &ModuleCommandContext,
    ) -> Result<Vec<ArtifactInstallationInventoryItem>, ModuleInstallationError> {
        let scope = ModuleInstallationScope::Tenant { tenant_id };
        if tenant_id.is_nil() || !scope.matches_command_context(context) {
            return Err(ModuleInstallationError::OperatorAuthorizationDenied);
        }
        let tx = if self.operator_authorizer.is_some() {
            crate::backend::begin_fenced_transaction(&self.db).await
        } else {
            self.db.begin().await
        }
        .map_err(store_error)?;
        configure_rls_scope(&tx, &scope).await?;
        self.lock_operator_identity(&tx, &scope, context).await?;
        self.lock_current_operator(&tx, &scope, context).await?;
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let rows = tx.query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT installation.installation_id, installation.slug, installation.version,
                 installation.registry, installation.repository, installation.manifest_digest,
                 installation.payload_digest, admission.payload_digest AS admission_payload_digest,
                 CAST(installation.descriptor AS TEXT) AS descriptor,
                 admission.status, admission.revision, admission.permission_registration_status
                 FROM module_artifact_installations installation
                 JOIN module_artifact_admissions admission ON admission.installation_id = installation.installation_id
                 WHERE installation.scope_kind = 'tenant' AND installation.tenant_id = {}
                 AND NOT EXISTS (SELECT 1 FROM module_artifact_uninstall_operations uninstall
                                 WHERE uninstall.installation_id = installation.installation_id)
                 ORDER BY installation.slug, installation.version, installation.installation_id LIMIT {}",
                backend.placeholder(1), MAX_TENANT_ARTIFACTS + 1
            ),
            vec![backend.uuid_value(tenant_id)],
        )).await.map_err(store_error)?;
        if rows.len() > MAX_TENANT_ARTIFACTS {
            return Err(store_error(
                "tenant artifact inventory exceeds its bounded completeness limit",
            ));
        }
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            let installation_id = required_uuid_from_row(&row, "installation_id", backend)?;
            let descriptor =
                decode_installed_descriptor(&row, "inventory installation identity is invalid")?;
            let reference = OciArtifactReference {
                registry: row.try_get("", "registry").map_err(store_error)?,
                repository: row.try_get("", "repository").map_err(store_error)?,
                digest: row.try_get("", "manifest_digest").map_err(store_error)?,
            };
            reference.validate().map_err(store_error)?;
            let status: String = row.try_get("", "status").map_err(store_error)?;
            if installation_id.is_nil()
                || !matches!(
                    status.as_str(),
                    "resolved"
                        | "verifying"
                        | "admitted"
                        | "installed"
                        | "active"
                        | "failed"
                        | "inactive"
                        | "rolled_back"
                )
            {
                return Err(store_error("invalid artifact inventory identity or status"));
            }
            let registration = ArtifactPermissionRegistrationStatus::from_store_str(
                &row.try_get::<String>("", "permission_registration_status")
                    .map_err(store_error)?,
            )?;
            items.push(ArtifactInstallationInventoryItem {
                installation_id,
                slug: descriptor.slug,
                version: descriptor.version,
                manifest_digest: reference.digest,
                payload_digest: descriptor.artifact_digest,
                status,
                permission_registration: registration.as_str().to_string(),
                revision: positive_revision(
                    row.try_get("", "revision").map_err(store_error)?,
                    "inventory",
                )?
                .to_string(),
            });
        }
        self.ensure_operator_at_commit(&tx, &scope, context).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(items)
    }
}

fn store_error(error: impl std::fmt::Display) -> ModuleInstallationError {
    ModuleInstallationError::Store(error.to_string())
}
