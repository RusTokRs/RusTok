//! Bounded, exact scoped installation inventory for operator commands.
//! Serving readiness is intentionally not inferred from admission status.
use rustok_api::module_marketplace::{
    ArtifactInstallationInventoryItem, ArtifactTenantIntentInventory,
};
use sea_orm::{ConnectionTrait, Statement, TransactionTrait};
use uuid::Uuid;

use super::{
    super::{
        error::ModuleInstallationError,
        helpers::{
            bool_from_row, configure_rls_scope, decode_installed_descriptor,
            optional_uuid_from_row, positive_revision, required_uuid_from_row,
        },
        types::{
            ArtifactPermissionRegistrationStatus, ModuleInstallationScope, OciArtifactReference,
        },
    },
    SeaOrmArtifactInstallationStore,
};
use crate::{ArtifactModuleKind, ModuleCommandContext, backend::SupportedBackend};

const MAX_SCOPE_ARTIFACTS: usize = 1_000;

impl SeaOrmArtifactInstallationStore {
    /// Returns retained non-uninstalled tenant-owned installations and
    /// active inherited Optional platform installations for tenant intent
    /// review only. Neither scope is observed runtime availability.
    pub async fn tenant_artifact_inventory(
        &self,
        tenant_id: Uuid,
        context: &ModuleCommandContext,
    ) -> Result<Vec<ArtifactInstallationInventoryItem>, ModuleInstallationError> {
        self.scoped_artifact_inventory(ModuleInstallationScope::Tenant { tenant_id }, context)
            .await
    }

    /// Host-only platform projection; never returns tenant-owned installations
    /// or tenant lifecycle rows. The caller must bind the host operator port.
    pub async fn platform_artifact_inventory(
        &self,
        context: &ModuleCommandContext,
    ) -> Result<Vec<ArtifactInstallationInventoryItem>, ModuleInstallationError> {
        if self.operator_authorizer.is_none() {
            return Err(ModuleInstallationError::OperatorAuthorizationDenied);
        }
        self.scoped_artifact_inventory(ModuleInstallationScope::Platform, context)
            .await
    }

    async fn scoped_artifact_inventory(
        &self,
        scope: ModuleInstallationScope,
        context: &ModuleCommandContext,
    ) -> Result<Vec<ArtifactInstallationInventoryItem>, ModuleInstallationError> {
        if matches!(scope, ModuleInstallationScope::Tenant { tenant_id } if tenant_id.is_nil())
            || !scope.matches_command_context(context)
        {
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
        let (intent_columns, intent_join, scope_predicate, values) = match scope {
            ModuleInstallationScope::Tenant { tenant_id } => (
                "lifecycle.enabled AS intent_enabled, lifecycle.revision AS intent_revision",
                format!(
                    "LEFT JOIN module_artifact_tenant_lifecycle lifecycle ON lifecycle.installation_id = installation.installation_id AND lifecycle.tenant_id = {}",
                    backend.placeholder(1)
                ),
                format!(
                    "((installation.scope_kind = 'tenant' AND installation.tenant_id = {tenant}) OR (installation.scope_kind = 'platform' AND installation.tenant_id IS NULL AND admission.status = 'active'))",
                    tenant = backend.placeholder(1)
                ),
                vec![backend.uuid_value(tenant_id)],
            ),
            ModuleInstallationScope::Platform => (
                "NULL AS intent_enabled, NULL AS intent_revision",
                String::new(),
                "installation.scope_kind = 'platform' AND installation.tenant_id IS NULL"
                    .to_string(),
                vec![],
            ),
        };
        let rows = tx.query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT installation.installation_id, installation.scope_kind, installation.slug, installation.version,
                 installation.registry, installation.repository, installation.manifest_digest,
                 installation.payload_digest, admission.payload_digest AS admission_payload_digest,
                 CAST(installation.descriptor AS TEXT) AS descriptor,
                 admission.status, admission.revision, admission.permission_registration_status,
                 installation.capability_grant_revision, installation.previous_installation_id,
                 installation.has_irreversible_migration, {intent_columns}
                 FROM module_artifact_installations installation
                 JOIN module_artifact_admissions admission ON admission.installation_id = installation.installation_id
                 {intent_join}
                 WHERE {scope_predicate}
                 AND NOT EXISTS (SELECT 1 FROM module_artifact_uninstall_operations uninstall
                                 WHERE uninstall.installation_id = installation.installation_id)
                 ORDER BY installation.slug, installation.version, installation.installation_id LIMIT {limit}",
                limit = MAX_SCOPE_ARTIFACTS + 1
            ),
            values,
        )).await.map_err(store_error)?;
        if rows.len() > MAX_SCOPE_ARTIFACTS {
            return Err(store_error(
                "scoped artifact inventory exceeds its bounded completeness limit",
            ));
        }
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            let installation_id = required_uuid_from_row(&row, "installation_id", backend)?;
            let descriptor =
                decode_installed_descriptor(&row, "inventory installation identity is invalid")?;
            let scope_kind: String = row.try_get("", "scope_kind").map_err(store_error)?;
            if scope_kind == "platform" && descriptor.module_kind != ArtifactModuleKind::Optional {
                continue;
            }
            if !matches!(scope_kind.as_str(), "tenant" | "platform") {
                return Err(store_error("invalid artifact inventory scope"));
            }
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
            let tenant_intent = if matches!(scope, ModuleInstallationScope::Tenant { .. })
                && descriptor.module_kind == ArtifactModuleKind::Optional
                && matches!(
                    status.as_str(),
                    "admitted" | "installed" | "active" | "inactive" | "rolled_back"
                ) {
                let intent_enabled: Option<bool> =
                    row.try_get("", "intent_enabled").map_err(store_error)?;
                let intent_revision: Option<i64> =
                    row.try_get("", "intent_revision").map_err(store_error)?;
                let (enabled, revision) = match (intent_enabled, intent_revision) {
                    (None, None) => (true, 0),
                    (Some(enabled), Some(revision)) => (
                        enabled,
                        positive_revision(revision, "tenant inventory intent")?,
                    ),
                    _ => return Err(store_error("incomplete tenant inventory intent")),
                };
                Some(ArtifactTenantIntentInventory {
                    enabled,
                    revision: revision.to_string(),
                    expected_revision: revision.max(1).to_string(),
                })
            } else {
                None
            };
            let previous_installation_id =
                optional_uuid_from_row(&row, "previous_installation_id", backend)?;
            if previous_installation_id.is_some_and(|id| id.is_nil() || id == installation_id) {
                return Err(store_error("invalid rollback predecessor identity"));
            }
            items.push(ArtifactInstallationInventoryItem {
                installation_id,
                scope_kind: scope_kind.clone(),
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
                tenant_intent,
                capability_grant_revision: positive_revision(
                    row.try_get("", "capability_grant_revision")
                        .map_err(store_error)?,
                    "inventory grant",
                )?
                .to_string(),
                previous_installation_id: if scope_kind == "tenant"
                    || matches!(scope, ModuleInstallationScope::Platform)
                {
                    previous_installation_id
                } else {
                    None
                },
                rollback_prohibited: (scope_kind == "platform"
                    && matches!(scope, ModuleInstallationScope::Tenant { .. }))
                    || bool_from_row(&row, backend, "has_irreversible_migration")?,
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
