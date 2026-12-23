use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement, Value as SqlValue};
use std::collections::HashSet;
use uuid::Uuid;

use rustok_sandbox::SandboxPolicy;

use crate::backend::SupportedBackend;
use crate::{
    ArtifactPayloadKind, ArtifactSandboxPolicyResolveError, ModuleArtifactDescriptor,
    ModuleCommandContext,
};

use super::error::ModuleInstallationError;
use super::types::{
    ArtifactAdmissionStatus, ArtifactPermissionRegistrationStatus, ArtifactVerificationEvidence,
    InstalledModuleArtifact, ModuleInstallationScope, StagedArtifactBlob,
    initial_permission_registration_status,
};

pub(super) fn scope_kind_and_optional_tenant(
    scope: &ModuleInstallationScope,
) -> (&'static str, Option<Uuid>) {
    match scope {
        ModuleInstallationScope::Platform => ("platform", None),
        ModuleInstallationScope::Tenant { tenant_id } => ("tenant", Some(*tenant_id)),
    }
}

// Only immutable identity may be discovered before the serving fence.
pub(super) async fn load_scoped_installation_slug(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    installation_id: Uuid,
    scope: &ModuleInstallationScope,
) -> Result<String, ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(scope);
    let scope_predicate = installation_scope_predicate(backend, 2, 3);
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT installation.slug FROM module_artifact_installations installation \
                 WHERE installation.installation_id = {} AND {scope_predicate}",
                backend.placeholder(1),
            ),
            vec![
                backend.uuid_value(installation_id),
                scope_kind.into(),
                backend.optional_uuid_value(tenant_id),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "installation is absent or outside the requested scope".into(),
            )
        })?;
    row.try_get("", "slug")
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))
}

pub(super) fn installation_scope_predicate(
    backend: SupportedBackend,
    scope_kind_index: usize,
    tenant_id_index: usize,
) -> String {
    let p_kind = backend.placeholder(scope_kind_index);
    let p_tenant = backend.placeholder(tenant_id_index);
    match backend {
        SupportedBackend::Postgres => {
            format!(
                "installation.scope_kind = {p_kind} AND installation.tenant_id IS NOT DISTINCT FROM {p_tenant}"
            )
        }
        SupportedBackend::Sqlite => {
            format!("installation.scope_kind = {p_kind} AND installation.tenant_id IS {p_tenant}")
        }
    }
}

pub(super) fn bool_from_row(
    row: &sea_orm::QueryResult,
    backend: SupportedBackend,
    column: &str,
) -> Result<bool, ModuleInstallationError> {
    match backend {
        SupportedBackend::Postgres => row
            .try_get::<bool>("", column)
            .map_err(|error| ModuleInstallationError::Store(error.to_string())),
        SupportedBackend::Sqlite => Ok(row
            .try_get::<i64>("", column)
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
            != 0),
    }
}

/// The same immutable descriptor identity gate used by artifact delivery and
/// active projections, with the lifecycle owner's typed error on inconsistency.
pub(super) fn decode_installed_descriptor(
    row: &sea_orm::QueryResult,
    error_message: &str,
) -> Result<ModuleArtifactDescriptor, ModuleInstallationError> {
    crate::installation_selection::descriptor_with_identity(row)
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .ok_or_else(|| ModuleInstallationError::AdmissionRevisionConflict(error_message.into()))
}

pub(super) async fn ensure_no_active_dependents(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    installation_id: Uuid,
    scope: &ModuleInstallationScope,
    target_slug: &str,
    action: &str,
) -> Result<(), ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(scope);
    let scope_predicate = installation_scope_predicate(backend, 2, 3);
    let dependents = transaction
        .query_all_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT installation.slug, installation.version, installation.payload_digest, \
                 admission.payload_digest AS admission_payload_digest, \
                 CAST(installation.descriptor AS TEXT) AS descriptor \
                 FROM module_artifact_installations installation \
                 JOIN module_artifact_admissions admission ON admission.installation_id = installation.installation_id \
                 WHERE installation.installation_id <> {} AND {scope_predicate} AND admission.status = 'active'",
                backend.placeholder(1),
            ),
            vec![
                backend.uuid_value(installation_id),
                scope_kind.into(),
                backend.optional_uuid_value(tenant_id),
            ],
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    for dependent in dependents {
        let descriptor = decode_installed_descriptor(
            &dependent,
            "active dependent descriptor does not match its persisted identity",
        )?;
        if descriptor
            .dependencies
            .iter()
            .any(|dependency| dependency.slug == target_slug)
        {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(format!(
                "{action} is blocked by an active dependent in the same scope"
            )));
        }
    }
    Ok(())
}

pub(super) fn expected_media_types_for(kind: ArtifactPayloadKind) -> &'static str {
    match kind {
        ArtifactPayloadKind::Rhai => {
            "application/vnd.rustok.rhai.source.v1 or application/vnd.rustok.rhai.workspace.v1"
        }
        _ => kind.oci_layer_media_type(),
    }
}

pub(super) fn valid_media_type_for(kind: ArtifactPayloadKind, media_type: &str) -> bool {
    kind.supports_media_type(media_type)
}

pub(super) fn valid_repository_segment(value: &str) -> bool {
    value.chars().all(|character| {
        character.is_ascii_lowercase()
            || character.is_ascii_digit()
            || matches!(character, '-' | '_' | '.')
    })
}

pub(super) fn optional_uuid_from_row(
    row: &sea_orm::QueryResult,
    column: &str,
    backend: SupportedBackend,
) -> Result<Option<Uuid>, ModuleInstallationError> {
    backend
        .optional_uuid_from_row(row, column)
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))
}

pub(super) fn required_uuid_from_row(
    row: &sea_orm::QueryResult,
    column: &str,
    backend: SupportedBackend,
) -> Result<Uuid, ModuleInstallationError> {
    backend
        .uuid_from_row(row, column)
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))
}

pub(super) fn positive_revision(
    revision: i64,
    operation: &str,
) -> Result<u64, ModuleInstallationError> {
    u64::try_from(revision)
        .ok()
        .filter(|revision| *revision > 0)
        .ok_or_else(|| {
            ModuleInstallationError::Store(format!("{operation} revision is not positive"))
        })
}

pub(super) async fn configure_rls_scope<C: ConnectionTrait>(
    connection: &C,
    scope: &ModuleInstallationScope,
) -> Result<(), ModuleInstallationError> {
    // The GUCs themselves are owned by `crate::backend`; this adapter only
    // translates the installation scope and maps the error type.
    let result = match scope {
        // A platform-owned lifecycle transaction must examine every tenant
        // overlay before it can activate a platform contribution. This
        // setting is transaction-local and is accepted only by the
        // module-control-plane RLS policy.
        ModuleInstallationScope::Platform => crate::backend::set_platform_scope(connection).await,
        ModuleInstallationScope::Tenant { tenant_id } => {
            crate::backend::set_tenant_scope(connection, *tenant_id).await
        }
    };
    result.map_err(|error| ModuleInstallationError::Store(error.to_string()))
}

pub(super) fn validate_lifecycle_command(
    installation_id: Uuid,
    scope: &ModuleInstallationScope,
    expected_revision: u64,
    context: &ModuleCommandContext,
    reason: &str,
) -> Result<(), ModuleInstallationError> {
    let scope_tenant_id = match scope {
        ModuleInstallationScope::Platform => None,
        ModuleInstallationScope::Tenant { tenant_id } if !tenant_id.is_nil() => Some(*tenant_id),
        ModuleInstallationScope::Tenant { .. } => {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "lifecycle command requires a valid scope and matching command context".into(),
            ));
        }
    };
    if installation_id.is_nil()
        || expected_revision == 0
        // Every lifecycle mutation advances a signed database revision.
        // Leave room for the successor; SQLite may otherwise promote an
        // overflowing INTEGER expression to REAL.
        || expected_revision >= i64::MAX as u64
        || reason.trim().is_empty()
        || context.tenant_id != scope_tenant_id
        || context.validate().is_err()
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "lifecycle command requires validated command evidence, a matching scope, a positive revision below the database maximum, and a non-empty reason".into(),
        ));
    }
    Ok(())
}

pub(super) fn installation_insert_sql(backend: SupportedBackend) -> String {
    let placeholders = (1..=23)
        .map(|index| backend.placeholder(index))
        .collect::<Vec<_>>();
    format!(
        "INSERT INTO module_artifact_installations (\
            installation_id, scope_kind, tenant_id, registry, repository, manifest_digest, \
            slug, version, payload_kind, runtime_abi, payload_digest, entrypoint, descriptor, \
            data_owner_id, settings_instance_id, dependency_graph_revision, dependency_graph_digest, dependency_lock, installed_at, \
            previous_installation_id, capability_grant_revision, namespace_instance_id, secret_instance_id\
         ) VALUES ({})",
        placeholders.join(", ")
    )
}

pub(super) fn work_generation_insert_sql(backend: SupportedBackend) -> String {
    let (installation_id, updated_at, not_retired) = match backend {
        SupportedBackend::Postgres => ("$1", "$2", "FALSE"),
        SupportedBackend::Sqlite => ("?1", "?2", "0"),
    };
    format!(
        "INSERT INTO module_artifact_work_generations (\
            installation_id, work_generation, retired, retired_at, updated_at\
         ) VALUES ({installation_id}, 1, {not_retired}, NULL, {updated_at})"
    )
}

pub(super) fn work_generation_retire_sql(backend: SupportedBackend) -> String {
    match backend {
        SupportedBackend::Postgres => "INSERT INTO module_artifact_work_generations (installation_id, work_generation, retired, retired_at, updated_at) VALUES ($1, 2, TRUE, NOW(), NOW()) ON CONFLICT (installation_id) DO UPDATE SET work_generation = module_artifact_work_generations.work_generation + 1, retired = TRUE, retired_at = NOW(), updated_at = NOW()".to_string(),
        SupportedBackend::Sqlite => "INSERT INTO module_artifact_work_generations (installation_id, work_generation, retired, retired_at, updated_at) VALUES (?1, 2, 1, strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now'), strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')) ON CONFLICT (installation_id) DO UPDATE SET work_generation = work_generation + 1, retired = 1, retired_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now'), updated_at = strftime('%Y-%m-%dT%H:%M:%f+00:00', 'now')".to_string(),
    }
}

pub(super) fn sandbox_policy_insert_sql(backend: SupportedBackend) -> String {
    let placeholders = (1..=5)
        .map(|index| backend.placeholder(index))
        .collect::<Vec<_>>();
    format!(
        "INSERT INTO module_artifact_sandbox_policies \
         (installation_id, tenant_id, capability_grant_revision, policy, created_at) \
         VALUES ({})",
        placeholders.join(", ")
    )
}

pub(super) fn sandbox_policy_values(
    artifact: &InstalledModuleArtifact,
    policy: &SandboxPolicy,
    backend: SupportedBackend,
    committed_at: &DateTime<Utc>,
) -> Result<Vec<SqlValue>, ModuleInstallationError> {
    let (_, tenant_id) = scope_kind_and_optional_tenant(&artifact.scope);
    let revision = i64::try_from(artifact.capability_grant_revision).map_err(|_| {
        ModuleInstallationError::AdmissionRevisionConflict(
            "sandbox policy revision exceeds database range".to_string(),
        )
    })?;
    let policy = serde_json::to_value(policy)
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    Ok(vec![
        backend.uuid_value(artifact.installation_id),
        backend.optional_uuid_value(tenant_id),
        revision.into(),
        SqlValue::Json(Some(Box::new(policy))),
        backend.datetime_value(*committed_at),
    ])
}

pub(super) fn validate_sandbox_policy(
    artifact: &InstalledModuleArtifact,
    policy: &SandboxPolicy,
) -> Result<(), ArtifactSandboxPolicyResolveError> {
    validate_sandbox_policy_for_admission(&artifact.descriptor, policy)
        .map_err(|error| ArtifactSandboxPolicyResolveError::Invariant(error.to_string()))
}

pub(super) fn validate_sandbox_policy_for_admission(
    descriptor: &ModuleArtifactDescriptor,
    policy: &SandboxPolicy,
) -> Result<(), ModuleInstallationError> {
    let limits = policy.limits;
    if limits.wall_clock_ms == 0
        || limits.instruction_budget == 0
        || limits.max_memory_bytes == 0
        || limits.max_output_bytes == 0
        || limits.max_concurrency == 0
        || limits.max_capability_calls == 0
        || limits.max_capability_input_bytes == 0
        || limits.max_capability_calls_per_second == 0
    {
        return Err(ModuleInstallationError::InvalidSandboxPolicy(
            "sandbox policy limits must be positive".to_string(),
        ));
    }
    let mut granted = HashSet::new();
    for grant in &policy.grants {
        let name = grant.name.as_str();
        if !descriptor
            .capabilities
            .iter()
            .any(|declared| declared == &grant.name)
        {
            return Err(ModuleInstallationError::UndeclaredCapability(
                grant.name.as_str().to_string(),
            ));
        }
        if !granted.insert(name) {
            return Err(ModuleInstallationError::InvalidSandboxPolicy(
                "sandbox policy contains a duplicate capability grant".to_string(),
            ));
        }
    }
    Ok(())
}

pub(super) fn installation_values(
    artifact: &InstalledModuleArtifact,
    previous_installation_id: Option<Uuid>,
    backend: SupportedBackend,
) -> Result<Vec<SqlValue>, ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(&artifact.scope);
    let descriptor = serde_json::to_value(&artifact.descriptor)
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let dependency_lock = serde_json::to_value(&artifact.dependency_lock)
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let dependency_graph_revision = i64::try_from(artifact.dependency_lock.graph_revision)
        .map_err(|_| {
            ModuleInstallationError::DependencyLock(
                "graph revision exceeds database integer range".into(),
            )
        })?;
    let capability_grant_revision =
        i64::try_from(artifact.capability_grant_revision).map_err(|_| {
            ModuleInstallationError::DependencyLock(
                "capability grant revision exceeds database integer range".into(),
            )
        })?;
    let installation_id = backend.uuid_value(artifact.installation_id);
    let tenant_id = backend.optional_uuid_value(tenant_id);
    let installed_at = backend.datetime_value(artifact.installed_at);
    Ok(vec![
        installation_id,
        scope_kind.into(),
        tenant_id,
        artifact.reference.registry.clone().into(),
        artifact.reference.repository.clone().into(),
        artifact.reference.digest.clone().into(),
        artifact.release.slug.clone().into(),
        artifact.release.version.clone().into(),
        artifact.descriptor.payload_kind.as_str().into(),
        artifact.descriptor.runtime_abi.clone().into(),
        artifact.descriptor.artifact_digest.clone().into(),
        artifact.descriptor.entrypoint.clone().into(),
        SqlValue::Json(Some(Box::new(descriptor))),
        backend.uuid_value(artifact.data_owner_id),
        backend.uuid_value(artifact.settings_instance_id),
        dependency_graph_revision.into(),
        artifact.dependency_lock.graph_digest.clone().into(),
        SqlValue::Json(Some(Box::new(dependency_lock))),
        installed_at,
        backend.optional_uuid_value(previous_installation_id),
        capability_grant_revision.into(),
        backend.optional_uuid_value(artifact.namespace_instance_id),
        backend.optional_uuid_value(artifact.secret_instance_id),
    ])
}

pub(super) fn admission_insert_sql(backend: SupportedBackend) -> String {
    let placeholders = (1..=10)
        .map(|index| backend.placeholder(index))
        .collect::<Vec<_>>();
    format!(
        "INSERT INTO module_artifact_admissions (\
            stage_id, installation_id, payload_digest, media_type, size_bytes, verification_evidence, status, revision, committed_at, permission_registration_status\
         ) VALUES ({})",
        placeholders.join(", ")
    )
}

pub(super) fn admission_values(
    artifact: &InstalledModuleArtifact,
    staged: &StagedArtifactBlob,
    evidence: &ArtifactVerificationEvidence,
    backend: SupportedBackend,
    committed_at: &DateTime<Utc>,
) -> Result<Vec<SqlValue>, ModuleInstallationError> {
    if evidence.manifest_digest != artifact.reference.digest
        || evidence.payload_digest != staged.digest
        || evidence.media_type != staged.media_type
    {
        return Err(ModuleInstallationError::VerificationMismatch(
            "verification evidence does not match the admitted artifact".into(),
        ));
    }
    let evidence = serde_json::to_value(evidence)
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let size_bytes = i64::try_from(staged.size_bytes).map_err(|_| {
        ModuleInstallationError::Blob("artifact payload exceeds database size range".into())
    })?;
    Ok(vec![
        backend.uuid_value(staged.stage_id),
        backend.uuid_value(artifact.installation_id),
        staged.digest.clone().into(),
        staged.media_type.clone().into(),
        size_bytes.into(),
        SqlValue::Json(Some(Box::new(evidence))),
        ArtifactAdmissionStatus::Admitted.as_str().into(),
        1_i64.into(),
        backend.datetime_value(*committed_at),
        initial_permission_registration_status(&artifact.descriptor)
            .as_str()
            .into(),
    ])
}

pub(super) fn admission_scope_predicate(
    scope: &ModuleInstallationScope,
    backend: SupportedBackend,
) -> (String, Vec<SqlValue>) {
    let (scope_kind_placeholder, tenant_placeholder) = match backend {
        SupportedBackend::Postgres => ("$7", "$8"),
        SupportedBackend::Sqlite => ("?7", "?8"),
    };
    match scope {
        ModuleInstallationScope::Platform => (
            format!(
                " AND EXISTS (SELECT 1 FROM module_artifact_installations installation \
                 WHERE installation.installation_id = module_artifact_admissions.installation_id \
                 AND installation.scope_kind = {scope_kind_placeholder} \
                 AND installation.tenant_id IS NULL)"
            ),
            vec!["platform".into()],
        ),
        ModuleInstallationScope::Tenant { tenant_id } => (
            format!(
                " AND EXISTS (SELECT 1 FROM module_artifact_installations installation \
                 WHERE installation.installation_id = module_artifact_admissions.installation_id \
                 AND installation.scope_kind = {scope_kind_placeholder} \
                 AND installation.tenant_id = {tenant_placeholder})"
            ),
            vec!["tenant".into(), backend.uuid_value(*tenant_id)],
        ),
    }
}

pub(super) struct StoredAdmissionPermissionFacts {
    pub descriptor: ModuleArtifactDescriptor,
    pub registry: String,
    pub repository: String,
    pub manifest_digest: String,
    pub permission_registration: ArtifactPermissionRegistrationStatus,
}

pub(super) async fn stored_admission_permission_facts<C: ConnectionTrait>(
    connection: &C,
    backend: SupportedBackend,
    installation_id: Uuid,
    scope: &ModuleInstallationScope,
) -> Result<Option<StoredAdmissionPermissionFacts>, ModuleInstallationError> {
    let mut values = vec![
        backend.uuid_value(installation_id),
        match scope {
            ModuleInstallationScope::Platform => "platform".into(),
            ModuleInstallationScope::Tenant { .. } => "tenant".into(),
        },
    ];
    let scope_predicate = match scope {
        ModuleInstallationScope::Platform => "installation.tenant_id IS NULL".to_string(),
        ModuleInstallationScope::Tenant { tenant_id } => {
            values.push(backend.uuid_value(*tenant_id));
            format!("installation.tenant_id = {}", backend.placeholder(3))
        }
    };
    let row = connection
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT installation.registry, installation.repository, installation.manifest_digest, \
                        installation.slug, installation.version, installation.payload_digest, \
                        admission.payload_digest AS admission_payload_digest, \
                        CAST(installation.descriptor AS TEXT) AS descriptor, \
                        admission.permission_registration_status \
                 FROM module_artifact_installations installation \
                 JOIN module_artifact_admissions admission \
                   ON admission.installation_id = installation.installation_id \
                 WHERE installation.installation_id = {} \
                   AND installation.scope_kind = {} \
                   AND {scope_predicate}",
                backend.placeholder(1),
                backend.placeholder(2),
            ),
            values,
        ))
        .await
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?;
    let Some(row) = row else {
        return Ok(None);
    };
    let descriptor = crate::installation_selection::descriptor_with_identity(&row)
        .map_err(|error| ModuleInstallationError::Store(error.to_string()))?
        .ok_or_else(|| {
            ModuleInstallationError::Store(
                "stored admitted artifact descriptor does not match its persisted identity".into(),
            )
        })?;
    let permission_registration = ArtifactPermissionRegistrationStatus::from_store_str(
        &row.try_get::<String>("", "permission_registration_status")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
    )?;
    Ok(Some(StoredAdmissionPermissionFacts {
        descriptor,
        registry: row
            .try_get("", "registry")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
        repository: row
            .try_get("", "repository")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
        manifest_digest: row
            .try_get("", "manifest_digest")
            .map_err(|error| ModuleInstallationError::Store(error.to_string()))?,
        permission_registration,
    }))
}

// Serving selection must not bypass the separately committed RBAC projection.
// A legacy empty descriptor may still serve without grants; NotRequired is
// never accepted as a continuity witness.
pub(super) async fn require_activation_permission_registration(
    transaction: &DatabaseTransaction,
    backend: SupportedBackend,
    installation_id: Uuid,
    scope: &ModuleInstallationScope,
    descriptor: &ModuleArtifactDescriptor,
) -> Result<ArtifactPermissionRegistrationStatus, ModuleInstallationError> {
    let facts = stored_admission_permission_facts(transaction, backend, installation_id, scope)
        .await?
        .ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict(
                "permission registration evidence is absent for the serving target".into(),
            )
        })?;
    if &facts.descriptor != descriptor
        || !(facts.permission_registration == ArtifactPermissionRegistrationStatus::Registered
            || (descriptor.permissions.is_empty()
                && facts.permission_registration
                    == ArtifactPermissionRegistrationStatus::NotRequired))
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "serving target requires completed artifact permission registration".into(),
        ));
    }
    Ok(facts.permission_registration)
}
