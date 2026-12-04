use sea_orm::{ConnectionTrait, Statement, Value as SqlValue};
use std::collections::BTreeSet;

use crate::backend::SupportedBackend;
use crate::{ArtifactUiContributionContent, ModuleArtifactDescriptor};

use super::error::ModuleInstallationError;
use super::helpers::scope_kind_and_optional_tenant;
use super::types::{InstalledModuleArtifact, ModuleInstallationScope};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum ArtifactUiResourceKind {
    NavigationRoute,
    StorefrontSlot,
}

impl ArtifactUiResourceKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::NavigationRoute => "navigation_route",
            Self::StorefrontSlot => "storefront_slot",
        }
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct ArtifactUiResource {
    pub kind: ArtifactUiResourceKind,
    pub key: String,
}

/// Persists the admission-time UI-resource projection for one immutable
/// installation. Called exactly once per installation, inside the
/// admission transaction that creates its row; the projection is derived
/// data over the immutable descriptor, so it is never updated afterwards.
pub(super) async fn insert_artifact_ui_resources<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    artifact: &InstalledModuleArtifact,
) -> Result<(), ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(&artifact.scope);
    for resource in artifact_ui_resources(&artifact.descriptor) {
        connection
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_ui_resources \
                     (installation_id, resource_kind, resource_key, scope_kind, tenant_id) \
                     VALUES ({}, {}, {}, {}, {})",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                    backend.placeholder(5),
                ),
                vec![
                    backend.uuid_value(artifact.installation_id),
                    resource.kind.as_str().into(),
                    resource.key.into(),
                    scope_kind.into(),
                    backend.optional_uuid_value(tenant_id),
                ],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    }
    Ok(())
}

pub(super) fn artifact_ui_resources(
    descriptor: &ModuleArtifactDescriptor,
) -> BTreeSet<ArtifactUiResource> {
    descriptor
        .ui_contributions
        .iter()
        .filter_map(|contribution| match &contribution.content {
            ArtifactUiContributionContent::Navigation { route, .. } => Some(ArtifactUiResource {
                kind: ArtifactUiResourceKind::NavigationRoute,
                key: route.clone(),
            }),
            ArtifactUiContributionContent::StorefrontSlot { slot, .. } => {
                Some(ArtifactUiResource {
                    kind: ArtifactUiResourceKind::StorefrontSlot,
                    key: slot.clone(),
                })
            }
            _ => None,
        })
        .collect()
}

/// Locks every resource identity in one deterministic global order. A platform
/// activation can affect every tenant overlay, so a scope-local lock would
/// permit a concurrent tenant activation to create a route/slot collision.
/// Lock rows are permanent tombstones (one per resource identity ever
/// declared) for the same reason as `acquire_artifact_activation_lock`.
async fn acquire_artifact_ui_resource_locks<C: ConnectionTrait>(
    connection: &C,
    resources: &BTreeSet<ArtifactUiResource>,
) -> Result<(), ModuleInstallationError> {
    let backend = SupportedBackend::new(connection.get_database_backend())
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let values = match backend {
        SupportedBackend::Postgres => "$1,$2",
        SupportedBackend::Sqlite => "?1,?2",
    };
    for resource in resources {
        connection
            .execute_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "INSERT INTO module_artifact_ui_contribution_locks \
                     (resource_kind, resource_key) \
                     VALUES ({values}) \
                     ON CONFLICT (resource_kind, resource_key) \
                     DO UPDATE SET resource_key = EXCLUDED.resource_key"
                ),
                vec![resource.kind.as_str().into(), resource.key.clone().into()],
            ))
            .await
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    }
    Ok(())
}

/// Rejects an activation whose declared navigation route or storefront slot
/// would become visible alongside an active artifact in the same effective
/// tenant surface. The candidate's own slug is intentionally excluded because
/// activation replaces its direct predecessor atomically.
pub(super) async fn assert_artifact_ui_contributions_available<C: ConnectionTrait>(
    connection: &C,
    scope: &ModuleInstallationScope,
    candidate_slug: &str,
    candidate_descriptor: &ModuleArtifactDescriptor,
) -> Result<(), ModuleInstallationError> {
    let resources = artifact_ui_resources(candidate_descriptor);
    if resources.is_empty() {
        return Ok(());
    }
    acquire_artifact_ui_resource_locks(connection, &resources).await?;

    let backend = SupportedBackend::new(connection.get_database_backend())
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    // Collision detection reads the admission-time UI-resource
    // projection (indexed by resource identity) instead of deserializing
    // every active descriptor on the surface. Descriptor validity is an
    // admission-time invariant, so the read path trusts the projection.
    let mut values: Vec<SqlValue> = vec![candidate_slug.to_string().into()];
    let surface_clause = match scope {
        // A platform activation must not collide with any tenant overlay.
        ModuleInstallationScope::Platform => "1 = 1".to_string(),
        ModuleInstallationScope::Tenant { tenant_id } => {
            values.push(backend.uuid_value(*tenant_id));
            format!(
                "(installation.scope_kind = 'platform' \
                    OR (installation.scope_kind = 'tenant' \
                        AND installation.tenant_id = {}))",
                backend.placeholder(2)
            )
        }
    };
    let mut resource_clauses = Vec::with_capacity(resources.len());
    for resource in &resources {
        let kind_placeholder = backend.placeholder(values.len() + 1);
        values.push(resource.kind.as_str().into());
        let key_placeholder = backend.placeholder(values.len() + 1);
        values.push(resource.key.clone().into());
        resource_clauses.push(format!(
            "(resource.resource_kind = {kind_placeholder} \
              AND resource.resource_key = {key_placeholder})"
        ));
    }
    let sql = format!(
        "SELECT 1 AS collision \
         FROM module_artifact_ui_resources resource \
         JOIN module_artifact_installations installation \
           ON installation.installation_id = resource.installation_id \
         JOIN module_artifact_admissions admission \
           ON admission.installation_id = installation.installation_id \
         WHERE admission.status = 'active' \
           AND installation.slug <> {} \
           AND {surface_clause} \
           AND NOT EXISTS ( \
             SELECT 1 FROM module_artifact_uninstall_operations uninstall \
             WHERE uninstall.installation_id = installation.installation_id \
           ) \
           AND ({}) \
         LIMIT 1",
        backend.placeholder(1),
        resource_clauses.join(" OR "),
    );
    let collision = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            sql,
            values,
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    if collision.is_some() {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "activation conflicts with an active artifact UI contribution".into(),
        ));
    }
    Ok(())
}
