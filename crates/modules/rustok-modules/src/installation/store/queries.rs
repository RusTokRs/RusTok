use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement, TransactionTrait};
use std::collections::BTreeSet;
use uuid::Uuid;

use rustok_modules_ports::{
    AlloyImportedDraftPolicyError, AlloyImportedDraftPolicyProvider, InstalledParentPolicy,
};
use rustok_sandbox::SandboxPolicy;

use crate::backend::SupportedBackend;
use crate::{
    ArtifactInstallationResolveError, ArtifactReleaseRef, ArtifactSandboxPolicyResolveError,
    ArtifactSandboxPolicyResolver, ModuleArtifactDescriptor, ModuleDependencyLockGraph,
};

use super::super::commands::ArtifactActivationResult;
use super::super::error::ModuleInstallationError;
use super::super::helpers::{
    configure_rls_scope, installation_scope_predicate, optional_uuid_from_row, positive_revision,
    required_uuid_from_row, scope_kind_and_optional_tenant, valid_media_type_for,
    validate_sandbox_policy,
};
use super::super::locks::active_predecessor_installation;
use super::super::types::{InstalledModuleArtifact, ModuleInstallationScope, OciArtifactReference};
use super::{SeaOrmArtifactInstallationStore, SeaOrmArtifactSandboxPolicyResolver};

impl SeaOrmArtifactInstallationStore {
    /// Loads the complete bounded serving selection using the same owner
    /// eligibility, scope precedence and immutable row validation as dispatch.
    /// A corrupt or ambiguous winner fails closed; never expose a partial catalog.
    pub(crate) async fn list_active_for_tenant(
        &self,
        tenant_id: Uuid,
    ) -> Result<Vec<InstalledModuleArtifact>, ArtifactInstallationResolveError> {
        if tenant_id.is_nil() {
            return Err(ArtifactInstallationResolveError::InvalidRequest(
                "artifact installation resolution requires a non-nil tenant".to_string(),
            ));
        }
        let tx = self
            .db
            .begin()
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        configure_rls_scope(&tx, &ModuleInstallationScope::Tenant { tenant_id })
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        let backend = SupportedBackend::new(tx.get_database_backend())
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        let rows = load_active_candidate_rows(&tx, tenant_id, None).await?;
        let selection = crate::installation_selection::select_projection_rows(rows)
            .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?;
        if selection.ambiguous_count != 0 || selection.rows.len() > 1000 {
            return Err(ArtifactInstallationResolveError::Invariant(
                "ambiguous or oversized active artifact catalog".to_string(),
            ));
        }
        let mut artifacts = Vec::with_capacity(selection.rows.len());
        for row in selection.rows {
            let field = |name: &str| {
                row.try_get::<String>("", name)
                    .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))
            };
            let release = ArtifactReleaseRef {
                slug: field("slug")?,
                version: field("version")?,
                digest: field("payload_digest")?,
            };
            artifacts.push(decode_installed_artifact_row(&row, backend, &release)?);
        }
        tx.commit()
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        Ok(artifacts)
    }

    pub(crate) async fn resolve_active_many(
        &self,
        releases: &[ArtifactReleaseRef],
        tenant_id: Uuid,
    ) -> Result<
        Vec<Result<InstalledModuleArtifact, ArtifactInstallationResolveError>>,
        ArtifactInstallationResolveError,
    > {
        if tenant_id.is_nil() {
            return Err(ArtifactInstallationResolveError::InvalidRequest(
                "artifact installation resolution requires a non-nil tenant".to_string(),
            ));
        }
        if releases.is_empty() {
            return Ok(Vec::new());
        }
        let transaction = self
            .db
            .begin()
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, &ModuleInstallationScope::Tenant { tenant_id })
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        let results = resolve_active_many_in_transaction(&transaction, releases, tenant_id).await?;
        transaction
            .commit()
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        Ok(results)
    }

    /// Loads one exact admitted installation by ID and scope for
    /// pre-activation owner work (executor readiness and governed
    /// transition staging), regardless of whether it is the active
    /// serving selection.
    pub(crate) async fn load_admitted_installation_exact(
        &self,
        installation_id: Uuid,
        scope: &ModuleInstallationScope,
    ) -> Result<InstalledModuleArtifact, ArtifactInstallationResolveError> {
        let transaction = self
            .db
            .begin()
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, scope)
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        let artifact =
            Self::load_admitted_installation_exact_on(&transaction, installation_id, scope).await?;
        transaction
            .commit()
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        Ok(artifact)
    }

    /// Same exact row decoder on an existing owner snapshot/commit fence.
    pub(super) async fn load_admitted_installation_exact_on(
        transaction: &DatabaseTransaction,
        installation_id: Uuid,
        scope: &ModuleInstallationScope,
    ) -> Result<InstalledModuleArtifact, ArtifactInstallationResolveError> {
        if installation_id.is_nil() {
            return Err(ArtifactInstallationResolveError::InvalidRequest(
                "exact admitted installation load requires a non-nil installation id".to_string(),
            ));
        }
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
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
        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT installation.installation_id, installation.data_owner_id, \
                     installation.namespace_instance_id, installation.secret_instance_id, \
                     installation.settings_instance_id, installation.scope_kind, installation.tenant_id, \
                     installation.registry, installation.repository, installation.manifest_digest, \
                     installation.slug, installation.version, installation.payload_digest, \
                     admission.media_type AS payload_media_type, \
                     admission.payload_digest AS admission_payload_digest, \
                     CAST(installation.descriptor AS TEXT) AS descriptor, \
                     installation.dependency_graph_revision, installation.dependency_graph_digest, \
                     CAST(installation.dependency_lock AS TEXT) AS dependency_lock, \
                     installation.capability_grant_revision, installation.installed_at \
                     FROM module_artifact_installations installation \
                     JOIN module_artifact_admissions admission \
                       ON admission.installation_id = installation.installation_id \
                     WHERE installation.installation_id = {} \
                       AND installation.scope_kind = {} \
                       AND {scope_predicate} \
                       AND admission.status IN ('admitted', 'installed', 'active', 'inactive', 'rolled_back') \
                       AND NOT EXISTS (SELECT 1 FROM module_artifact_uninstall_operations uninstall \
                                       WHERE uninstall.installation_id = installation.installation_id) \
                     LIMIT 1",
                    backend.placeholder(1),
                    backend.placeholder(2),
                ),
                values,
            ))
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        let Some(row) = row else {
            return Err(ArtifactInstallationResolveError::Unavailable);
        };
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
        let artifact = decode_installed_artifact_row(&row, backend, &release)?;
        if artifact.scope != *scope {
            return Err(ArtifactInstallationResolveError::Invariant(
                "artifact installation scope does not match the requested exact scope".to_string(),
            ));
        }
        Ok(artifact)
    }

    /// Loads the sole active serving installation for one scope and slug,
    /// for governed-transition predecessor discovery. Returns `None` for
    /// an add-to-absent baseline; ambiguity or a corrupt active row is an
    /// invariant failure, never a silent absent baseline.
    pub(crate) async fn load_active_installation_for_scope(
        &self,
        scope: &ModuleInstallationScope,
        module_slug: &str,
    ) -> Result<Option<InstalledModuleArtifact>, ArtifactInstallationResolveError> {
        let transaction = self
            .db
            .begin()
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, scope)
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        let installation_id =
            active_predecessor_installation(&transaction, scope, module_slug, backend)
                .await
                .map_err(|error| match error {
                    ModuleInstallationError::Store(message) => {
                        ArtifactInstallationResolveError::Store(message)
                    }
                    error => ArtifactInstallationResolveError::Invariant(error.to_string()),
                })?;
        transaction
            .commit()
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        match installation_id {
            Some(installation_id) => Ok(Some(
                self.load_admitted_installation_exact(installation_id, scope)
                    .await?,
            )),
            None => Ok(None),
        }
    }

    /// Loads a committed activation receipt by operation identity within
    /// one exact scope. Governed-transition resume uses this after the
    /// checkpoint has already reached `Observing`, when the activation
    /// transaction committed but the caller never observed its result.
    pub(crate) async fn load_activation_result(
        &self,
        operation_id: Uuid,
        scope: &ModuleInstallationScope,
    ) -> Result<Option<ArtifactActivationResult>, ArtifactInstallationResolveError> {
        let transaction = self
            .db
            .begin()
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, scope)
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        let backend = SupportedBackend::new(transaction.get_database_backend())
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(scope);
        let scope_predicate = installation_scope_predicate(backend, 2, 3);
        let row = transaction
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT operation.operation_id, operation.predecessor_installation_id, \
                     operation.installation_revision, operation.predecessor_revision \
                     FROM module_artifact_activation_operations operation \
                     JOIN module_artifact_installations installation \
                       ON installation.installation_id = operation.installation_id \
                     WHERE operation.operation_id = {} AND {scope_predicate}",
                    backend.placeholder(1),
                ),
                vec![
                    backend.uuid_value(operation_id),
                    scope_kind.into(),
                    backend.optional_uuid_value(tenant_id),
                ],
            ))
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        transaction
            .commit()
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        let Some(row) = row else {
            return Ok(None);
        };
        let invariant = |error: ModuleInstallationError| {
            ArtifactInstallationResolveError::Invariant(error.to_string())
        };
        let installation_revision: i64 = row
            .try_get("", "installation_revision")
            .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?;
        let predecessor_revision: Option<i64> = row
            .try_get("", "predecessor_revision")
            .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?;
        Ok(Some(ArtifactActivationResult {
            operation_id: required_uuid_from_row(&row, "operation_id", backend)
                .map_err(invariant)?,
            predecessor_installation_id: optional_uuid_from_row(
                &row,
                "predecessor_installation_id",
                backend,
            )
            .map_err(invariant)?,
            installation_revision: positive_revision(installation_revision, "activation")
                .map_err(invariant)?,
            predecessor_revision: predecessor_revision
                .map(|revision| positive_revision(revision, "activation predecessor"))
                .transpose()
                .map_err(invariant)?,
        }))
    }
}

/// Resolves the one active immutable artifact that may execute a catalog release
/// for a tenant. A tenant-scoped admission shadows an active platform admission;
/// an explicit tenant disable suppresses the platform candidate. This keeps
/// runtime dispatch independent from registry lookups and mutable tags.
#[async_trait]
impl crate::ArtifactInstallationResolver for SeaOrmArtifactInstallationStore {
    async fn resolve(
        &self,
        release: &ArtifactReleaseRef,
        tenant_id: Uuid,
    ) -> Result<InstalledModuleArtifact, ArtifactInstallationResolveError> {
        self.resolve_active_many(std::slice::from_ref(release), tenant_id)
            .await?
            .pop()
            .ok_or_else(|| {
                ArtifactInstallationResolveError::Invariant(
                    "single artifact resolution returned no result".to_string(),
                )
            })?
    }
}

/// Resolves effective selections on the caller's tenant-scoped transaction.
/// The caller must configure tenant RLS before calling and retain any locks it
/// needs until its transaction commits. It intentionally performs no commit.
pub(crate) async fn resolve_active_many_in_transaction(
    transaction: &DatabaseTransaction,
    releases: &[ArtifactReleaseRef],
    tenant_id: Uuid,
) -> Result<
    Vec<Result<InstalledModuleArtifact, ArtifactInstallationResolveError>>,
    ArtifactInstallationResolveError,
> {
    if tenant_id.is_nil() {
        return Err(ArtifactInstallationResolveError::InvalidRequest(
            "artifact installation resolution requires a non-nil tenant".to_string(),
        ));
    }
    if releases.is_empty() {
        return Ok(Vec::new());
    }
    let backend = SupportedBackend::new(transaction.get_database_backend())
        .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
    let slugs = releases
        .iter()
        .map(|release| release.slug.as_str())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let rows = load_active_candidate_rows(transaction, tenant_id, Some(&slugs)).await?;
    // Select before comparing release identity or decoding the descriptor.
    // Both projections use the same precedence/ambiguity algorithm.
    let mut selection = crate::installation_selection::EffectiveInstallationSelection::new();
    for (index, row) in rows.iter().enumerate() {
        let field = |name: &str| {
            row.try_get::<String>("", name)
                .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))
        };
        let tenant_scoped = match field("scope_kind")?.as_str() {
            "tenant" => true,
            "platform" => false,
            _ => {
                return Err(ArtifactInstallationResolveError::Invariant(
                    "active artifact has an invalid scope".to_string(),
                ));
            }
        };
        selection.observe(
            field("slug")?,
            tenant_scoped,
            (index, field("version")?, field("payload_digest")?),
        );
    }
    let candidates = selection.finish();
    let mut results = Vec::with_capacity(releases.len());
    for release in releases {
        let result = match candidates.get(&release.slug) {
            None => Err(ArtifactInstallationResolveError::Unavailable),
            Some(None) => Err(ArtifactInstallationResolveError::Invariant(
                "multiple active artifact installations in the selected scope".to_string(),
            )),
            Some(Some((_, version, digest)))
                if version != &release.version || digest != &release.digest =>
            {
                Err(ArtifactInstallationResolveError::NotActiveSelection)
            }
            Some(Some((index, _, _))) => {
                decode_installed_artifact_row(&rows[*index], backend, release)
            }
        };
        results.push(result);
    }
    Ok(results)
}

/// Effective winner by slug, before comparing any expected release identity.
pub(super) async fn load_effective_artifact_for_slug_on(
    transaction: &DatabaseTransaction,
    tenant_id: Uuid,
    slug: &str,
) -> Result<Option<InstalledModuleArtifact>, ArtifactInstallationResolveError> {
    let backend = SupportedBackend::new(transaction.get_database_backend())
        .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
    let rows = load_active_candidate_rows(transaction, tenant_id, Some(&[slug])).await?;
    let selection = crate::installation_selection::select_projection_rows(rows)
        .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?;
    if selection.ambiguous_count != 0 || selection.rows.len() > 1 {
        return Err(ArtifactInstallationResolveError::Invariant(
            "ambiguous active artifact selection".into(),
        ));
    }
    selection
        .rows
        .first()
        .map(|row| {
            let release = ArtifactReleaseRef {
                slug: row.try_get("", "slug").map_err(|error| {
                    ArtifactInstallationResolveError::Invariant(error.to_string())
                })?,
                version: row.try_get("", "version").map_err(|error| {
                    ArtifactInstallationResolveError::Invariant(error.to_string())
                })?,
                digest: row.try_get("", "payload_digest").map_err(|error| {
                    ArtifactInstallationResolveError::Invariant(error.to_string())
                })?,
            };
            decode_installed_artifact_row(row, backend, &release)
        })
        .transpose()
}

/// Shared active-candidate query for exact resolution and whole-catalog policy.
async fn load_active_candidate_rows(
    transaction: &DatabaseTransaction,
    tenant_id: Uuid,
    slugs: Option<&[&str]>,
) -> Result<Vec<sea_orm::QueryResult>, ArtifactInstallationResolveError> {
    let backend = SupportedBackend::new(transaction.get_database_backend())
        .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
    let enabled = match backend {
        SupportedBackend::Postgres => "COALESCE(tenant_lifecycle.enabled, TRUE) = TRUE",
        SupportedBackend::Sqlite => "COALESCE(tenant_lifecycle.enabled, 1) = 1",
    };
    let mut rows = Vec::new();
    let chunks: Vec<&[&str]> = match slugs {
        Some(slugs) => slugs.chunks(100).collect(),
        None => vec![&[]],
    };
    for chunk in chunks {
        let mut values = vec![backend.uuid_value(tenant_id)];
        let mut placeholders = Vec::with_capacity(chunk.len());
        for (index, slug) in chunk.iter().enumerate() {
            placeholders.push(backend.placeholder(index + 2));
            values.push((*slug).to_string().into());
        }
        let slug_filter = if chunk.is_empty() {
            String::new()
        } else {
            format!("installation.slug IN ({}) AND ", placeholders.join(", "))
        };
        // A full catalog has at most two candidates per scope and slug.
        // Read one extra row and reject rather than silently truncate.
        let catalog_limit = if slugs.is_none() { " LIMIT 4001" } else { "" };
        // At most two rows per slug and scope are needed to detect an
        // ambiguous winner, even if durable state contains many duplicates.
        let chunk_rows = transaction
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT * FROM (\
                     SELECT installation.installation_id, installation.data_owner_id, \
                     installation.namespace_instance_id, installation.secret_instance_id, \
                     installation.settings_instance_id, installation.scope_kind, installation.tenant_id, \
                     installation.registry, installation.repository, installation.manifest_digest, \
                     installation.slug, installation.version, installation.payload_digest, \
                     admission.media_type AS payload_media_type, \
                     admission.payload_digest AS admission_payload_digest, \
                     CAST(installation.descriptor AS TEXT) AS descriptor, \
                     installation.dependency_graph_revision, installation.dependency_graph_digest, \
                     CAST(installation.dependency_lock AS TEXT) AS dependency_lock, \
                     installation.capability_grant_revision, installation.installed_at, \
                     ROW_NUMBER() OVER (PARTITION BY installation.slug, installation.scope_kind \
                                        ORDER BY installation.installation_id) AS selection_rank \
                     FROM module_artifact_installations installation \
                     JOIN module_artifact_admissions admission \
                       ON admission.installation_id = installation.installation_id \
                     LEFT JOIN module_artifact_tenant_lifecycle tenant_lifecycle \
                       ON tenant_lifecycle.installation_id = installation.installation_id \
                      AND tenant_lifecycle.tenant_id = {tenant} \
                     WHERE {slug_filter}admission.status = 'active' \
                       AND NOT EXISTS (SELECT 1 FROM module_artifact_uninstall_operations uninstall \
                                       WHERE uninstall.installation_id = installation.installation_id) \
                       AND {enabled} \
                       AND ((installation.scope_kind = 'tenant' AND installation.tenant_id = {tenant}) \
                            OR (installation.scope_kind = 'platform' \
                                AND installation.tenant_id IS NULL)) \
                     ) candidates WHERE selection_rank <= 2 \
                     ORDER BY slug, CASE WHEN scope_kind = 'tenant' THEN 0 ELSE 1 END, installation_id{catalog_limit}",
                    tenant = backend.placeholder(1),
                ),
                values,
            ))
            .await
            .map_err(|error| ArtifactInstallationResolveError::Store(error.to_string()))?;
        rows.extend(chunk_rows);
    }
    if slugs.is_none() && rows.len() > 4000 {
        return Err(ArtifactInstallationResolveError::Invariant(
            "active artifact catalog exceeds the supported bound".to_string(),
        ));
    }
    Ok(rows)
}

/// Decodes and validates descriptor, media type, dependency lock and persisted identity.
fn decode_installed_artifact_row(
    row: &sea_orm::QueryResult,
    backend: SupportedBackend,
    release: &ArtifactReleaseRef,
) -> Result<InstalledModuleArtifact, ArtifactInstallationResolveError> {
    let invariant = |error: ModuleInstallationError| {
        ArtifactInstallationResolveError::Invariant(error.to_string())
    };
    let installation_id =
        required_uuid_from_row(row, "installation_id", backend).map_err(invariant)?;
    let data_owner_id = required_uuid_from_row(row, "data_owner_id", backend).map_err(invariant)?;
    let namespace_instance_id =
        optional_uuid_from_row(row, "namespace_instance_id", backend).map_err(invariant)?;
    let secret_instance_id =
        optional_uuid_from_row(row, "secret_instance_id", backend).map_err(invariant)?;
    let settings_instance_id =
        required_uuid_from_row(row, "settings_instance_id", backend).map_err(invariant)?;
    let scope_kind: String = row
        .try_get("", "scope_kind")
        .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?;
    let scope = match scope_kind.as_str() {
        "platform" => ModuleInstallationScope::Platform,
        "tenant" => ModuleInstallationScope::Tenant {
            tenant_id: required_uuid_from_row(row, "tenant_id", backend).map_err(invariant)?,
        },
        _ => {
            return Err(ArtifactInstallationResolveError::Invariant(
                "artifact installation has an invalid scope".to_string(),
            ));
        }
    };
    let reference = OciArtifactReference {
        registry: row
            .try_get("", "registry")
            .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?,
        repository: row
            .try_get("", "repository")
            .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?,
        digest: row
            .try_get("", "manifest_digest")
            .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?,
    };
    reference
        .validate()
        .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?;
    let descriptor: ModuleArtifactDescriptor = serde_json::from_str(
        &row.try_get::<String>("", "descriptor")
            .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?,
    )
    .map_err(|_| {
        ArtifactInstallationResolveError::Invariant(
            "artifact installation descriptor is invalid".to_string(),
        )
    })?;
    descriptor.validate().map_err(|_| {
        ArtifactInstallationResolveError::Invariant(
            "artifact installation descriptor is invalid".to_string(),
        )
    })?;
    let payload_media_type: String = row
        .try_get("", "payload_media_type")
        .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?;
    if !valid_media_type_for(descriptor.payload_kind, &payload_media_type) {
        return Err(ArtifactInstallationResolveError::Invariant(
            "artifact installation payload media type is invalid".to_string(),
        ));
    }
    let dependency_lock: ModuleDependencyLockGraph = serde_json::from_str(
        &row.try_get::<String>("", "dependency_lock")
            .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?,
    )
    .map_err(|_| {
        ArtifactInstallationResolveError::Invariant(
            "artifact installation dependency lock is invalid".to_string(),
        )
    })?;
    let persisted_graph_revision: i64 = row
        .try_get("", "dependency_graph_revision")
        .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?;
    let persisted_graph_digest: String = row
        .try_get("", "dependency_graph_digest")
        .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?;
    let capability_grant_revision: i64 = row
        .try_get("", "capability_grant_revision")
        .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?;
    let installed_at = match backend {
        SupportedBackend::Postgres => row
            .try_get::<DateTime<Utc>>("", "installed_at")
            .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?,
        SupportedBackend::Sqlite => {
            let installed_at_text: String = row
                .try_get("", "installed_at")
                .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?;
            crate::backend::parse_sqlite_datetime(&installed_at_text).map_err(|_| {
                ArtifactInstallationResolveError::Invariant(
                    "artifact installation timestamp is invalid".to_string(),
                )
            })?
        }
    };
    let persisted_slug: String = row
        .try_get("", "slug")
        .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?;
    let persisted_version: String = row
        .try_get("", "version")
        .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?;
    let persisted_payload_digest: String = row
        .try_get("", "payload_digest")
        .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?;
    let admission_digest: String = row
        .try_get("", "admission_payload_digest")
        .map_err(|error| ArtifactInstallationResolveError::Invariant(error.to_string()))?;
    let persisted_graph_revision = u64::try_from(persisted_graph_revision).map_err(|_| {
        ArtifactInstallationResolveError::Invariant(
            "artifact installation dependency graph revision is invalid".to_string(),
        )
    })?;
    if descriptor.slug != persisted_slug
        || descriptor.version != persisted_version
        || descriptor.artifact_digest != persisted_payload_digest
        || admission_digest != persisted_payload_digest
        || descriptor.release_ref() != *release
        || dependency_lock.graph_revision != persisted_graph_revision
        || dependency_lock.graph_digest != persisted_graph_digest
    {
        return Err(ArtifactInstallationResolveError::Invariant(
            "artifact installation immutable state does not match its persisted identity"
                .to_string(),
        ));
    }
    let capability_grant_revision = u64::try_from(capability_grant_revision)
        .ok()
        .filter(|revision| *revision > 0)
        .ok_or_else(|| {
            ArtifactInstallationResolveError::Invariant(
                "artifact installation capability revision is invalid".to_string(),
            )
        })?;
    let artifact = InstalledModuleArtifact {
        installation_id,
        data_owner_id,
        namespace_instance_id,
        secret_instance_id,
        settings_instance_id,
        scope,
        reference,
        release: release.clone(),
        descriptor,
        payload_media_type,
        dependency_lock,
        capability_grant_revision,
        installed_at,
    };
    artifact.validate_dependency_lock().map_err(invariant)?;
    Ok(artifact)
}

#[async_trait]
impl ArtifactSandboxPolicyResolver for SeaOrmArtifactSandboxPolicyResolver {
    async fn resolve(
        &self,
        artifact: &InstalledModuleArtifact,
        tenant_id: Uuid,
    ) -> Result<SandboxPolicy, ArtifactSandboxPolicyResolveError> {
        let transaction = self
            .db
            .begin()
            .await
            .map_err(|error| ArtifactSandboxPolicyResolveError::Store(error.to_string()))?;
        configure_rls_scope(&transaction, &ModuleInstallationScope::Tenant { tenant_id })
            .await
            .map_err(|error| ArtifactSandboxPolicyResolveError::Store(error.to_string()))?;
        let policy = resolve_sandbox_policy_on(&transaction, artifact, tenant_id).await?;
        transaction
            .commit()
            .await
            .map_err(|error| ArtifactSandboxPolicyResolveError::Store(error.to_string()))?;
        Ok(policy)
    }
}

/// Resolve selection and policy in one owner snapshot so an admission,
/// tenant override or grant revision cannot come from different snapshots.
#[async_trait]
impl AlloyImportedDraftPolicyProvider for SeaOrmArtifactSandboxPolicyResolver {
    async fn resolve_policy(
        &self,
        tenant_id: Uuid,
        parent_release: &ArtifactReleaseRef,
    ) -> Result<InstalledParentPolicy, AlloyImportedDraftPolicyError> {
        let unavailable = |_| AlloyImportedDraftPolicyError::Unavailable;
        parent_release.validate().map_err(unavailable)?;
        let tx = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(|_| AlloyImportedDraftPolicyError::Unavailable)?;
        configure_rls_scope(&tx, &ModuleInstallationScope::Tenant { tenant_id })
            .await
            .map_err(|_| AlloyImportedDraftPolicyError::Unavailable)?;
        let artifact = resolve_active_many_in_transaction(
            &tx,
            std::slice::from_ref(parent_release),
            tenant_id,
        )
        .await
        .map_err(|_| AlloyImportedDraftPolicyError::Unavailable)?
        .pop()
        .ok_or(AlloyImportedDraftPolicyError::Unavailable)?
        .map_err(|_| AlloyImportedDraftPolicyError::Unavailable)?;
        let evidence = resolve_sandbox_policy_evidence_on(&tx, &artifact, tenant_id)
            .await
            .map_err(|_| AlloyImportedDraftPolicyError::Unavailable)?;
        if !evidence.matches_parent(tenant_id, parent_release) {
            return Err(AlloyImportedDraftPolicyError::Unavailable);
        }
        tx.commit()
            .await
            .map_err(|_| AlloyImportedDraftPolicyError::Unavailable)?;
        Ok(evidence)
    }
}

/// Canonical sandbox policy lookup on a caller-owned, tenant-scoped
/// transaction. Effect callers must retain the serving selection locks.
pub(crate) async fn resolve_sandbox_policy_on(
    transaction: &DatabaseTransaction,
    artifact: &InstalledModuleArtifact,
    tenant_id: Uuid,
) -> Result<SandboxPolicy, ArtifactSandboxPolicyResolveError> {
    Ok(
        resolve_sandbox_policy_evidence_on(transaction, artifact, tenant_id)
            .await?
            .policy,
    )
}

async fn resolve_sandbox_policy_evidence_on(
    transaction: &DatabaseTransaction,
    artifact: &InstalledModuleArtifact,
    tenant_id: Uuid,
) -> Result<InstalledParentPolicy, ArtifactSandboxPolicyResolveError> {
    if artifact.installation_id.is_nil() || tenant_id.is_nil() {
        return Err(ArtifactSandboxPolicyResolveError::InvalidRequest(
            "artifact sandbox policy requires non-nil identities".to_string(),
        ));
    }
    if matches!(&artifact.scope, ModuleInstallationScope::Tenant { tenant_id: scope_tenant } if *scope_tenant != tenant_id)
    {
        return Err(ArtifactSandboxPolicyResolveError::InvalidRequest(
            "tenant-scoped artifact cannot execute for another tenant".to_string(),
        ));
    }

    let backend = SupportedBackend::new(transaction.get_database_backend())
        .map_err(|error| ArtifactSandboxPolicyResolveError::Store(error.to_string()))?;
    let policy_scope = match &artifact.scope {
        ModuleInstallationScope::Platform => format!(
            "(policy.tenant_id = {} OR policy.tenant_id IS NULL)",
            backend.placeholder(2)
        ),
        ModuleInstallationScope::Tenant { .. } => {
            format!("policy.tenant_id = {}", backend.placeholder(2))
        }
    };
    let lifecycle_enabled = match backend {
        SupportedBackend::Postgres => "COALESCE(lifecycle.enabled, TRUE) = TRUE",
        SupportedBackend::Sqlite => "COALESCE(lifecycle.enabled, 1) = 1",
    };
    let row = transaction
        .query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT policy.capability_grant_revision, policy.tenant_id AS policy_tenant_id, admission.revision AS admission_revision, CAST(policy.policy AS TEXT) AS policy \
                 FROM module_artifact_sandbox_policies policy \
                 JOIN module_artifact_installations installation \
                   ON installation.installation_id = policy.installation_id \
                 JOIN module_artifact_admissions admission \
                   ON admission.installation_id = installation.installation_id \
                 LEFT JOIN module_artifact_tenant_lifecycle lifecycle \
                   ON lifecycle.installation_id = installation.installation_id \
                  AND lifecycle.tenant_id = {tenant} \
                 WHERE policy.installation_id = {installation_id} \
                   AND installation.slug = {slug} \
                   AND installation.version = {version} \
                   AND installation.payload_digest = {digest} \
                   AND admission.status = 'active' \
                   AND (installation.scope_kind = 'platform' \
                        OR (installation.scope_kind = 'tenant' \
                            AND installation.tenant_id = {tenant})) \
                   AND {lifecycle_enabled} \
                   AND {policy_scope} \
                 ORDER BY CASE WHEN policy.tenant_id = {tenant} THEN 0 ELSE 1 END \
                 LIMIT 1",
                installation_id = backend.placeholder(1),
                tenant = backend.placeholder(2),
                slug = backend.placeholder(3),
                version = backend.placeholder(4),
                digest = backend.placeholder(5),
            ),
            vec![
                backend.uuid_value(artifact.installation_id),
                backend.uuid_value(tenant_id),
                artifact.release.slug.clone().into(),
                artifact.release.version.clone().into(),
                artifact.release.digest.clone().into(),
            ],
        ))
        .await
        .map_err(|error| ArtifactSandboxPolicyResolveError::Store(error.to_string()))?;
    let row = row.ok_or(ArtifactSandboxPolicyResolveError::Unavailable)?;
    let revision: i64 = row
        .try_get("", "capability_grant_revision")
        .map_err(|error| ArtifactSandboxPolicyResolveError::Invariant(error.to_string()))?;
    let revision = u64::try_from(revision).map_err(|_| {
        ArtifactSandboxPolicyResolveError::Invariant(
            "sandbox policy revision is outside the supported range".to_string(),
        )
    })?;
    if revision != artifact.capability_grant_revision {
        return Err(ArtifactSandboxPolicyResolveError::RevisionMismatch);
    }
    let policy: SandboxPolicy = serde_json::from_str(
        &row.try_get::<String>("", "policy")
            .map_err(|error| ArtifactSandboxPolicyResolveError::Invariant(error.to_string()))?,
    )
    .map_err(|_| {
        ArtifactSandboxPolicyResolveError::Invariant("sandbox policy is invalid".to_string())
    })?;
    validate_sandbox_policy(artifact, &policy)?;
    let admission_revision = positive_revision(
        row.try_get("", "admission_revision")
            .map_err(|error| ArtifactSandboxPolicyResolveError::Invariant(error.to_string()))?,
        "artifact admission",
    )
    .map_err(|error| ArtifactSandboxPolicyResolveError::Invariant(error.to_string()))?;
    let policy_tenant_id = backend
        .optional_uuid_from_row(&row, "policy_tenant_id")
        .map_err(|error| ArtifactSandboxPolicyResolveError::Invariant(error.to_string()))?;
    let installation_tenant_id = match artifact.scope {
        ModuleInstallationScope::Platform => None,
        ModuleInstallationScope::Tenant { tenant_id } => Some(tenant_id),
    };
    Ok(InstalledParentPolicy {
        tenant_id,
        release: artifact.release.clone(),
        installation_id: artifact.installation_id,
        installation_tenant_id,
        policy_tenant_id,
        admission_revision,
        capability_grant_revision: artifact.capability_grant_revision,
        policy_grant_revision: revision,
        policy,
    })
}
