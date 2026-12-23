//! Operator read-model projections for the module release and rollback lifecycle.
//!
//! This module is a read-only projection layer over canonical control-plane
//! state. It executes no lifecycle commands: submission, admission,
//! installation, enable/disable, rollback, finalization, and purge effects are
//! owned by the canonical services in `installation`, `lifecycle`,
//! `transition_service`, and `data`. Every projected value is derived from
//! those owners' tables (`module_artifact_installations`,
//! `module_artifact_admissions`, `module_admitted_oci_releases`,
//! `module_external_prebuilt_ingress`, `module_artifact_work_generations`,
//! `module_retention_holds`, `module_transition_checkpoints`,
//! `module_artifact_node_reconciliation_assignments`); where no canonical
//! source exists, the projection reports `None` or an empty collection
//! instead of an invented value.
//!
//! Status (2026-10-21): not wired into any transport. A caller that exposes
//! these projections must authorize the request first; the support bundle in
//! particular aggregates diagnostics and must not be treated as
//! pre-authorized.

use chrono::{DateTime, Utc};
use sea_orm::{ConnectionTrait, DatabaseConnection, DatabaseTransaction, QueryResult, Statement};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::backend::SupportedBackend;
use crate::installation::valid_digest;
use crate::transition_store::RetentionHoldStore;
use crate::{
    ArtifactReleaseRef, ConflictFenceSet, ModuleArtifactDescriptor,
    ModuleArtifactRegistryReleaseStatus, ModuleArtifactSecurityStatus, ModuleInstallationScope,
    RetentionHoldRecord, RetentionTarget, SeaOrmModuleArtifactSecurityResolver, UpdateMode,
};

/// Canonical presentation state tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanonicalPresentationState {
    Ready,
    Running,
    Observing,
    Accepted,
    Recovering,
    Recovered,
    Rejected,
    Cancelled,
    RecoveryRequired,
}

impl CanonicalPresentationState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Running => "running",
            Self::Observing => "observing",
            Self::Accepted => "accepted",
            Self::Recovering => "recovering",
            Self::Recovered => "recovered",
            Self::Rejected => "rejected",
            Self::Cancelled => "cancelled",
            Self::RecoveryRequired => "recovery_required",
        }
    }

    pub fn display_label(&self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::Running => "Updating",
            Self::Observing => "Observing",
            Self::Accepted => "Active",
            Self::Recovering => "Recovering",
            Self::Recovered => "Recovered",
            Self::Rejected => "Rejected",
            Self::Cancelled => "Cancelled",
            Self::RecoveryRequired => "Recovery required",
        }
    }
}

/// Typed containment outcome rendered beneath `recovery_required`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContainmentOutcome {
    Stopped,
    Fenced,
    DiagnosticsRetained,
}

impl ContainmentOutcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Fenced => "fenced",
            Self::DiagnosticsRetained => "diagnostics_retained",
        }
    }
}

/// Exact release coordinate identifying either a dynamic artifact or a static
/// distribution composition.
///
/// For dynamic artifacts, `release_digest` is the admitted release (OCI
/// manifest) digest recorded on the installation, and `publisher_identity` is
/// the externally attested publisher from `module_external_prebuilt_ingress`.
/// It is `None` for internally built releases, which carry no ingress record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModuleReleaseCoordinate {
    Dynamic {
        publisher_identity: Option<String>,
        module_slug: String,
        version: String,
        release_digest: String,
        payload_digest: String,
    },
    Static {
        distribution_lineage: String,
        version_label: String,
        distribution_release_id: Uuid,
        bundle_root_digest: String,
        module_version_diffs: Vec<ModuleVersionDiff>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleVersionDiff {
    pub module_slug: String,
    pub previous_version: Option<String>,
    pub candidate_version: String,
    pub previous_digest: Option<String>,
    pub candidate_digest: String,
}

/// Operator blast radius evaluation for preflight and preview.
///
/// Every field is derived from canonical state:
/// - `affected_tenants_count`: exactly one for a tenant-scoped transition.
///   None for a platform preview: this internal read model cannot enumerate
///   the Tenant owner's users of shared platform installations. Counting
///   tenant-specific installations is not equivalent to the affected fleet.
/// - `affected_nodes`: distinct node identifiers holding a reconciliation
///   assignment for the active installation (empty before any assignment).
/// - `dependent_modules`: slugs of other installations in the same scope
///   whose admitted descriptor declares a dependency on this module.
/// - `has_schema_migration`: comparison of the active and candidate admitted
///   descriptors' data-schema fingerprints; `true` by policy for static
///   candidates, whose native migrations cannot be introspected here.
/// - `data_owner_id` / `settings_instance_id`: the active installation's
///   owners; `None` when nothing is installed yet.
///
/// Irreversibility is deliberately not projected here: it is an operation
/// property derived from live evidence by
/// `data_upgrade::evaluate_data_upgrade_decision`, not a descriptor fact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleBlastRadius {
    pub affected_scope: ModuleInstallationScope,
    pub affected_tenants_count: Option<u64>,
    pub affected_nodes: Vec<String>,
    pub dependent_modules: Vec<String>,
    pub has_schema_migration: bool,
    pub data_owner_id: Option<Uuid>,
    pub settings_instance_id: Option<Uuid>,
}

/// Transition eligibility evaluation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransitionEligibility {
    pub eligible: bool,
    pub denial_reasons: Vec<String>,
}

/// Operator preview projection prior to transition application.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransitionPreviewProjection {
    pub operation_id: Uuid,
    pub module_slug: String,
    pub scope: ModuleInstallationScope,
    pub current_identity: Option<ModuleReleaseCoordinate>,
    pub candidate_identity: Option<ModuleReleaseCoordinate>,
    pub predecessor_identity: Option<ModuleReleaseCoordinate>,
    pub mode: UpdateMode,
    pub reason: String,
    pub blast_radius: ModuleBlastRadius,
    pub point_of_no_return: Option<String>,
    pub eligibility: TransitionEligibility,
    pub fence_state: ConflictFenceSet,
    pub preview_digest: String,
}

/// Operator status projection for runtime and dashboard presentation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStatusProjection {
    pub module_slug: String,
    pub scope: ModuleInstallationScope,
    pub installation_id: Option<Uuid>,
    pub presentation_state: CanonicalPresentationState,
    pub display_label: String,
    /// Security is a projection separate from lifecycle operation state.
    pub security_status: Option<ModuleArtifactSecurityStatus>,
    pub registry_status: Option<ModuleArtifactRegistryReleaseStatus>,
    pub tenant_enabled: Option<bool>,
    pub containment_outcome: Option<ContainmentOutcome>,
    pub current_identity: Option<ModuleReleaseCoordinate>,
    pub candidate_identity: Option<ModuleReleaseCoordinate>,
    pub predecessor_identity: Option<ModuleReleaseCoordinate>,
    pub work_generation: u64,
    pub retired: bool,
    pub active_retention_holds_count: usize,
    pub diagnostics: Vec<String>,
    pub recovery_action: Option<String>,
}

/// Support bundle aggregating redacted diagnostic evidence for incident
/// handling. Assembling a bundle performs no authorization; the exposing
/// caller must authorize the request before returning it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleSupportBundle {
    pub bundle_id: Uuid,
    pub module_slug: String,
    pub installation_id: Option<Uuid>,
    pub operation_id: Option<Uuid>,
    pub generated_at: DateTime<Utc>,
    pub presentation_state: CanonicalPresentationState,
    pub security_status: Option<ModuleArtifactSecurityStatus>,
    pub registry_status: Option<ModuleArtifactRegistryReleaseStatus>,
    pub tenant_enabled: Option<bool>,
    pub containment_outcome: Option<ContainmentOutcome>,
    pub diagnostics: Vec<String>,
    pub recovery_action: Option<String>,
    pub active_retention_holds: Vec<RetentionHoldRecord>,
    pub work_generation: u64,
    pub retired: bool,
}

#[derive(Debug, Error)]
pub enum ModuleOperatorError {
    #[error("Module installation not found for slug `{0}`")]
    InstallationNotFound(String),
    #[error(
        "Module version conflict: publisher `{publisher}` / module `{slug}` version `{version}` already bound to a different digest"
    )]
    VersionConflict {
        publisher: String,
        slug: String,
        version: String,
        existing_digest: String,
        new_digest: String,
    },
    #[error("Transition is not eligible: {0:?}")]
    TransitionIneligible(Vec<String>),
    #[error("Database error: {0}")]
    Database(String),
}

fn database_error(error: impl std::fmt::Display) -> ModuleOperatorError {
    ModuleOperatorError::Database(error.to_string())
}

fn scope_parts(scope: &ModuleInstallationScope) -> (&'static str, Option<Uuid>) {
    match scope {
        ModuleInstallationScope::Platform => ("platform", None),
        ModuleInstallationScope::Tenant { tenant_id } => ("tenant", Some(*tenant_id)),
    }
}

fn scope_key(scope: &ModuleInstallationScope) -> (&'static str, String) {
    let (kind, tenant) = scope_parts(scope);
    (
        kind,
        tenant.map_or_else(|| "platform".to_string(), |id| id.to_string()),
    )
}

/// SQL fragment matching the nullable tenant column against an optional
/// tenant value, for `tenant_id` columns expressed without a table alias.
fn tenant_clause(backend: SupportedBackend, column: &str, index: usize) -> String {
    match backend {
        SupportedBackend::Postgres => format!("{column} IS NOT DISTINCT FROM ${index}"),
        SupportedBackend::Sqlite => format!("{column} IS ?{index}"),
    }
}

/// Reads a `NOT NULL` UUID column. A malformed stored value is a typed
/// database error; projections never substitute a fabricated identifier.
fn uuid_column(
    row: &QueryResult,
    backend: SupportedBackend,
    column: &str,
) -> Result<Uuid, ModuleOperatorError> {
    backend.uuid_from_row(row, column).map_err(database_error)
}

/// Data-schema fingerprint of an admitted descriptor: the persistence
/// contract schema digest and the declared data schema digest. A change in
/// either means live data may require conversion.
fn data_schema_fingerprint(descriptor: &ModuleArtifactDescriptor) -> (Option<&str>, Option<&str>) {
    (
        descriptor
            .persistence_contract
            .as_ref()
            .map(|contract| contract.schema_digest.as_str()),
        descriptor.data_schema_digest.as_deref(),
    )
}

/// One installation row joined with its admission status, newest first.
struct InstallationRow {
    installation_id: Uuid,
    previous_installation_id: Option<Uuid>,
    uninstalled: bool,
    tenant_enabled: Option<bool>,
    version: String,
    manifest_digest: String,
    payload_digest: String,
    data_owner_id: Uuid,
    settings_instance_id: Uuid,
    descriptor: ModuleArtifactDescriptor,
    admission_status: String,
}

impl InstallationRow {
    fn from_row(row: &QueryResult, backend: SupportedBackend) -> Result<Self, ModuleOperatorError> {
        let descriptor = crate::installation_selection::descriptor_with_identity(row)
            .map_err(database_error)?
            .ok_or_else(|| {
                database_error(
                    "operator installation/admission descriptor identity is inconsistent",
                )
            })?;
        let manifest_digest: String = row.try_get("", "manifest_digest").map_err(database_error)?;
        if !valid_digest(&manifest_digest) {
            return Err(database_error(
                "operator installation manifest digest is invalid",
            ));
        }
        Ok(Self {
            installation_id: uuid_column(row, backend, "installation_id")?,
            previous_installation_id: backend
                .optional_uuid_from_row(row, "previous_installation_id")
                .map_err(database_error)?,
            uninstalled: backend
                .bool_from_row(row, "uninstalled")
                .map_err(database_error)?,
            tenant_enabled: if row
                .try_get::<String>("", "scope_kind")
                .map_err(database_error)?
                == "tenant"
            {
                Some(
                    backend
                        .bool_from_row(row, "tenant_enabled")
                        .map_err(database_error)?,
                )
            } else {
                None
            },
            version: row.try_get("", "version").map_err(database_error)?,
            descriptor,
            manifest_digest,
            payload_digest: row.try_get("", "payload_digest").map_err(database_error)?,
            data_owner_id: uuid_column(row, backend, "data_owner_id")?,
            settings_instance_id: uuid_column(row, backend, "settings_instance_id")?,
            admission_status: row
                .try_get("", "admission_status")
                .map_err(database_error)?,
        })
    }
}

fn active_index(chain: &[InstallationRow]) -> Result<Option<usize>, ModuleOperatorError> {
    let mut active = chain
        .iter()
        .enumerate()
        .filter(|(_, row)| row.admission_status == "active");
    let first = active.next();
    if active.next().is_some() || first.is_some_and(|(_, row)| row.uninstalled) {
        return Err(database_error(
            "operator scope contains ambiguous or uninstalled active admission",
        ));
    }
    Ok(first.map(|(index, _)| index))
}

fn exact_predecessor<'a>(
    chain: &'a [InstallationRow],
    current: &InstallationRow,
) -> Result<Option<&'a InstallationRow>, ModuleOperatorError> {
    let Some(id) = current.previous_installation_id else {
        return Ok(None);
    };
    if id.is_nil() || id == current.installation_id {
        return Err(database_error("invalid operator predecessor identity"));
    }
    chain
        .iter()
        .find(|row| row.installation_id == id)
        .map(Some)
        .ok_or_else(|| {
            database_error("operator direct predecessor is outside the exact installation scope")
        })
}

/// Read-only operator projection service over canonical module state.
#[derive(Clone)]
pub struct ModuleOperatorService {
    db: DatabaseConnection,
}

impl ModuleOperatorService {
    pub fn new(db: DatabaseConnection) -> Self {
        Self { db }
    }

    async fn read_snapshot(
        &self,
        scope: &ModuleInstallationScope,
    ) -> Result<DatabaseTransaction, ModuleOperatorError> {
        if matches!(scope, ModuleInstallationScope::Tenant { tenant_id } if tenant_id.is_nil()) {
            return Err(database_error("operator scope requires a non-nil tenant"));
        }
        let tx = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(database_error)?;
        crate::backend::set_installation_scope(&tx, scope)
            .await
            .map_err(database_error)?;
        Ok(tx)
    }

    /// Validates version coordinate immutability against admitted releases:
    /// rejects when the same module slug and version were already admitted
    /// with different bytes. Namespace ownership admits a single publisher
    /// per slug, so identity is checked on `(slug, version)`; the reported
    /// publisher is the attested ingress publisher when one exists.
    pub async fn validate_version_identity_immutability(
        &self,
        scope: &ModuleInstallationScope,
        publisher: &str,
        slug: &str,
        version: &str,
        candidate_release_digest: &str,
    ) -> Result<(), ModuleOperatorError> {
        if !rustok_api::is_valid_module_slug(slug)
            || semver::Version::parse(version).is_err()
            || !valid_digest(candidate_release_digest)
        {
            return Err(database_error("operator release coordinate is invalid"));
        }
        let backend =
            SupportedBackend::new(self.db.get_database_backend()).map_err(database_error)?;
        let (scope_kind, scope_tenant_key) = scope_key(scope);
        let tx = self.read_snapshot(scope).await?;
        let row = tx
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT r.release_digest, e.publisher_identity \
                     FROM module_admitted_oci_releases r \
                     LEFT JOIN module_external_prebuilt_ingress e ON e.release_digest = r.release_digest \
                         AND e.scope_kind = r.scope_kind AND e.scope_tenant_key = r.scope_tenant_key \
                     WHERE r.slug = {} AND r.version = {} AND r.release_digest <> {} \
                       AND r.scope_kind = {} AND r.scope_tenant_key = {} \
                     LIMIT 1",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                    backend.placeholder(4),
                    backend.placeholder(5),
                ),
                vec![
                    slug.to_string().into(),
                    version.to_string().into(),
                    candidate_release_digest.to_string().into(),
                    scope_kind.into(),
                    scope_tenant_key.into(),
                ],
            ))
            .await
            .map_err(database_error)?;

        if let Some(row) = row {
            let existing_digest: String =
                row.try_get("", "release_digest").map_err(database_error)?;
            let existing_publisher: Option<String> = row
                .try_get("", "publisher_identity")
                .map_err(database_error)?;
            return Err(ModuleOperatorError::VersionConflict {
                publisher: existing_publisher.unwrap_or_else(|| publisher.to_string()),
                slug: slug.to_string(),
                version: version.to_string(),
                existing_digest,
                new_digest: candidate_release_digest.to_string(),
            });
        }

        tx.commit().await.map_err(database_error)?;
        Ok(())
    }

    /// Evaluates and generates a complete transition preview projection.
    pub async fn generate_preview(
        &self,
        operation_id: Uuid,
        slug: &str,
        scope: &ModuleInstallationScope,
        candidate_coordinate: Option<ModuleReleaseCoordinate>,
        mode: UpdateMode,
        reason: &str,
    ) -> Result<TransitionPreviewProjection, ModuleOperatorError> {
        if operation_id.is_nil()
            || !rustok_api::is_valid_module_slug(slug)
            || reason.trim().is_empty()
        {
            return Err(database_error(
                "operator preview requires operation, module and reason",
            ));
        }
        let tx = self.read_snapshot(scope).await?;
        let chain = self.load_installation_chain(&tx, slug, scope).await?;
        let current_index = active_index(&chain)?;
        let current_row = current_index.map(|index| &chain[index]);
        let predecessor_row = match current_row {
            Some(row) => {
                if self.work_generation(&tx, row.installation_id).await?.1 {
                    return Err(database_error("operator active installation is retired"));
                }
                exact_predecessor(&chain, row)?
            }
            None => None,
        };

        let current_identity = match current_row {
            Some(row) => Some(self.dynamic_coordinate(&tx, slug, row, scope).await?),
            None => None,
        };
        let predecessor_identity = match predecessor_row {
            Some(row) => Some(self.dynamic_coordinate(&tx, slug, row, scope).await?),
            None => None,
        };

        // A scoped admitted descriptor is required to prove automatic
        // compatibility, even when the current installation has no data
        // schema. A missing candidate could introduce a schema.
        let mut has_schema_migration = false;
        let mut schema_unverifiable_digest: Option<&str> = None;
        let mut candidate_blocked = false;
        match &candidate_coordinate {
            Some(ModuleReleaseCoordinate::Static { .. }) => {
                has_schema_migration = true;
            }
            Some(ModuleReleaseCoordinate::Dynamic {
                module_slug,
                version,
                release_digest,
                payload_digest,
                publisher_identity,
            }) => {
                if module_slug != slug
                    || semver::Version::parse(version).is_err()
                    || !valid_digest(release_digest)
                    || !valid_digest(payload_digest)
                {
                    return Err(database_error("operator candidate coordinate is invalid"));
                }
                match self
                    .candidate_descriptor(&tx, release_digest, scope)
                    .await?
                {
                    Some(candidate) => {
                        if candidate.slug != *module_slug
                            || candidate.version != *version
                            || candidate.artifact_digest != *payload_digest
                            || self
                                .publisher_for_release(&tx, release_digest, scope)
                                .await?
                                != *publisher_identity
                        {
                            return Err(database_error(
                                "operator candidate coordinate disagrees with admitted release",
                            ));
                        }
                        let current_fingerprint = current_row
                            .map_or((None, None), |row| data_schema_fingerprint(&row.descriptor));
                        has_schema_migration =
                            data_schema_fingerprint(&candidate) != current_fingerprint;
                    }
                    None => schema_unverifiable_digest = Some(release_digest.as_str()),
                }
                candidate_blocked = SeaOrmModuleArtifactSecurityResolver::resolve_on(
                    &tx,
                    &ArtifactReleaseRef {
                        slug: module_slug.clone(),
                        version: version.clone(),
                        digest: payload_digest.clone(),
                    },
                )
                .await
                .map_err(database_error)?
                .execution_revision()
                .is_none();
            }
            None => {}
        }

        let dependent_modules = self.dependent_modules(&tx, slug, scope).await?;
        let affected_nodes = self
            .affected_nodes(&tx, current_row.map(|row| row.installation_id))
            .await?;
        let blast_radius = ModuleBlastRadius {
            affected_scope: scope.clone(),
            affected_tenants_count: match scope {
                ModuleInstallationScope::Tenant { .. } => Some(1),
                ModuleInstallationScope::Platform => None,
            },
            affected_nodes,
            dependent_modules,
            has_schema_migration,
            data_owner_id: current_row.map(|row| row.data_owner_id),
            settings_instance_id: current_row.map(|row| row.settings_instance_id),
        };

        let mut denial_reasons = Vec::new();
        if candidate_blocked {
            denial_reasons
                .push("Candidate release is blocked by current security authority".to_string());
        }
        // Exact transition rule: automatic mode is denied per exact transition
        // for data-schema migrations, cross-module impact, or when schema
        // compatibility cannot be verified from an admitted descriptor.
        if mode == UpdateMode::Automatic
            && (blast_radius.has_schema_migration || !blast_radius.dependent_modules.is_empty())
        {
            denial_reasons.push(
                "Automatic mode denied: transition requires manual approval due to data-schema migration or cross-module impact"
                    .to_string(),
            );
        }
        if mode == UpdateMode::Automatic && matches!(scope, ModuleInstallationScope::Platform) {
            denial_reasons.push("Automatic mode denied: this projection cannot establish shared platform tenant impact".into());
        }
        if mode == UpdateMode::Automatic
            && let Some(release_digest) = schema_unverifiable_digest
        {
            denial_reasons.push(format!(
                "Automatic mode denied: candidate release {release_digest} has no admitted descriptor; data-schema compatibility with the active installation cannot be verified"
            ));
        }
        let eligibility = TransitionEligibility {
            eligible: denial_reasons.is_empty(),
            denial_reasons,
        };

        let point_of_no_return = if blast_radius.has_schema_migration {
            Some(match &candidate_coordinate {
                Some(ModuleReleaseCoordinate::Static { .. }) => "PointOfNoReturn: static distribution updates may commit native schema migrations that cannot be introspected from admitted descriptors; manual approval is required".to_string(),
                _ => "PointOfNoReturn: candidate changes the admitted data-schema fingerprint of the active installation; live data conversion may be required".to_string(),
            })
        } else {
            None
        };

        let (_, tenant_id) = scope_parts(scope);
        let fence_state = ConflictFenceSet::derive_module_update_fences(
            slug,
            tenant_id,
            &blast_radius.affected_nodes,
        );

        // Fingerprint the facts actually displayed, not just a pair of
        // manifest digests. This remains a preview, never command authority.
        let preview_digest = crate::promotion::digest_json(&(
            operation_id,
            slug,
            scope,
            &current_identity,
            &candidate_coordinate,
            &predecessor_identity,
            mode,
            reason,
            &blast_radius,
            &point_of_no_return,
            &eligibility,
            &fence_state,
        ))
        .map_err(database_error)?;
        tx.commit().await.map_err(database_error)?;

        Ok(TransitionPreviewProjection {
            operation_id,
            module_slug: slug.to_string(),
            scope: scope.clone(),
            current_identity,
            candidate_identity: candidate_coordinate,
            predecessor_identity,
            mode,
            reason: reason.to_string(),
            blast_radius,
            point_of_no_return,
            eligibility,
            fence_state,
            preview_digest,
        })
    }

    /// Queries the current operator status projection.
    pub async fn get_status(
        &self,
        slug: &str,
        scope: &ModuleInstallationScope,
    ) -> Result<ModuleStatusProjection, ModuleOperatorError> {
        let tx = self.read_snapshot(scope).await?;
        let (status, _) = self.project_status_with_holds(&tx, slug, scope).await?;
        tx.commit().await.map_err(database_error)?;
        Ok(status)
    }

    async fn project_status_with_holds(
        &self,
        tx: &DatabaseTransaction,
        slug: &str,
        scope: &ModuleInstallationScope,
    ) -> Result<(ModuleStatusProjection, Vec<RetentionHoldRecord>), ModuleOperatorError> {
        let chain = self.load_installation_chain(tx, slug, scope).await?;
        let Some(latest) = chain.first() else {
            let status = ModuleStatusProjection {
                module_slug: slug.to_string(),
                scope: scope.clone(),
                installation_id: None,
                presentation_state: CanonicalPresentationState::Ready,
                display_label: CanonicalPresentationState::Ready
                    .display_label()
                    .to_string(),
                security_status: None,
                registry_status: None,
                tenant_enabled: None,
                containment_outcome: None,
                current_identity: None,
                candidate_identity: None,
                predecessor_identity: None,
                work_generation: 0,
                retired: false,
                active_retention_holds_count: 0,
                diagnostics: vec!["No installation found".to_string()],
                recovery_action: Some("Install module".to_string()),
            };
            return Ok((status, Vec::new()));
        };

        // The serving admission must be the unique `active` installation; the
        // newest installation overall may instead be a staged candidate,
        // an inactive preparation, or a rolled-back candidate. Projecting
        // only the newest row mislabels a healthy serving predecessor
        // whenever a newer candidate exists, and any admission status
        // outside the durable admission vocabulary must surface as recovery-required rather
        // than a silent in-flight state.
        let serving_index = active_index(&chain)?;
        let basis = serving_index.map_or(latest, |index| &chain[index]);
        let (work_generation, generation_retired) =
            self.work_generation(tx, basis.installation_id).await?;
        let retired = generation_retired || basis.uninstalled;
        if serving_index.is_some() && retired {
            return Err(database_error("operator active installation is retired"));
        }
        let newest_retired = if basis.installation_id == latest.installation_id {
            retired
        } else {
            latest.uninstalled || self.work_generation(tx, latest.installation_id).await?.1
        };

        let (
            presentation_state,
            containment_outcome,
            mut diagnostics,
            recovery_action,
            current_index,
            candidate_index,
        ) = if retired {
            (
                CanonicalPresentationState::Cancelled,
                Some(ContainmentOutcome::Stopped),
                vec!["Installation is retired".to_string()],
                Some("Reinstall or purge data".to_string()),
                None,
                None,
            )
        } else if newest_retired && serving_index.is_some() {
            (
                CanonicalPresentationState::Accepted,
                None,
                vec!["Newer installation was retired; active admission remains".to_string()],
                None,
                serving_index,
                None,
            )
        } else {
            match latest.admission_status.as_str() {
                "active" => (
                    CanonicalPresentationState::Accepted,
                    None,
                    Vec::new(),
                    None,
                    Some(0),
                    None,
                ),
                "inactive" => match serving_index {
                    Some(index) => (
                        CanonicalPresentationState::Accepted,
                        None,
                        vec!["Newer inactive installation prepared".to_string()],
                        None,
                        Some(index),
                        Some(0),
                    ),
                    None => (
                        CanonicalPresentationState::Ready,
                        None,
                        vec!["Inactive installation prepared".to_string()],
                        Some("Enable when ready".to_string()),
                        None,
                        Some(0),
                    ),
                },
                "resolved" | "verifying" | "admitted" | "installed" => (
                    CanonicalPresentationState::Running,
                    None,
                    Vec::new(),
                    None,
                    serving_index,
                    Some(0),
                ),
                "rolled_back" => match serving_index {
                    Some(index) => (
                        CanonicalPresentationState::Recovered,
                        None,
                        vec!["Candidate was rolled back; predecessor is serving".to_string()],
                        None,
                        Some(index),
                        None,
                    ),
                    None => (
                        CanonicalPresentationState::RecoveryRequired,
                        Some(ContainmentOutcome::Fenced),
                        vec![
                            "Installation was rolled back with no serving predecessor".to_string(),
                        ],
                        Some("Investigate diagnostics and trigger recovery".to_string()),
                        None,
                        None,
                    ),
                },
                "failed" => (
                    CanonicalPresentationState::Rejected,
                    None,
                    vec!["Candidate admission failed".to_string()],
                    None,
                    serving_index,
                    None,
                ),
                other => (
                    CanonicalPresentationState::RecoveryRequired,
                    Some(ContainmentOutcome::Fenced),
                    vec![format!("Unknown admission status '{other}'")],
                    Some("Investigate diagnostics and trigger recovery".to_string()),
                    serving_index,
                    None,
                ),
            }
        };

        let current_identity = match current_index {
            Some(index) => Some(
                self.dynamic_coordinate(tx, slug, &chain[index], scope)
                    .await?,
            ),
            None => None,
        };
        let candidate_identity = match candidate_index {
            Some(index) => Some(
                self.dynamic_coordinate(tx, slug, &chain[index], scope)
                    .await?,
            ),
            None => None,
        };
        let predecessor_identity = match current_index {
            Some(index) => match exact_predecessor(&chain, &chain[index])? {
                Some(row) => Some(self.dynamic_coordinate(tx, slug, row, scope).await?),
                None => None,
            },
            None => None,
        };
        let security =
            SeaOrmModuleArtifactSecurityResolver::resolve_on(tx, &basis.descriptor.release_ref())
                .await
                .map_err(database_error)?;
        let security_label = match (security.status, security.registry_status) {
            (ModuleArtifactSecurityStatus::Quarantined, _) => Some("Quarantined"),
            (ModuleArtifactSecurityStatus::Revoked, _) => Some("Revoked"),
            (_, ModuleArtifactRegistryReleaseStatus::Unavailable) => Some("Registry unavailable"),
            _ => None,
        };
        if let Some(label) = security_label {
            diagnostics.push(format!("Release security blocks execution: {label}"));
        }
        let disabled = basis.tenant_enabled == Some(false);
        if disabled {
            diagnostics.push("Installation is disabled for the tenant".to_string());
        }
        let active_retention_holds = self.active_holds_for(tx, basis).await?;
        let active_retention_holds_count = active_retention_holds.len();

        let status = ModuleStatusProjection {
            module_slug: slug.to_string(),
            scope: scope.clone(),
            installation_id: Some(basis.installation_id),
            presentation_state,
            display_label: if retired {
                presentation_state.display_label()
            } else {
                security_label.unwrap_or(if disabled {
                    "Disabled for tenant"
                } else {
                    presentation_state.display_label()
                })
            }
            .to_string(),
            security_status: Some(security.status),
            registry_status: Some(security.registry_status),
            tenant_enabled: basis.tenant_enabled,
            containment_outcome,
            current_identity,
            candidate_identity,
            predecessor_identity,
            work_generation,
            retired,
            active_retention_holds_count,
            diagnostics,
            recovery_action,
        };
        Ok((status, active_retention_holds))
    }

    /// Assembles a support bundle with redacted diagnostic evidence. The
    /// caller is responsible for authorizing access before exposing it.
    pub async fn generate_support_bundle(
        &self,
        slug: &str,
        scope: &ModuleInstallationScope,
    ) -> Result<ModuleSupportBundle, ModuleOperatorError> {
        let tx = self.read_snapshot(scope).await?;
        let (status, active_retention_holds) =
            self.project_status_with_holds(&tx, slug, scope).await?;
        let operation_id = self.latest_operation_id(&tx, slug, scope).await?;
        tx.commit().await.map_err(database_error)?;

        Ok(ModuleSupportBundle {
            bundle_id: Uuid::new_v4(),
            module_slug: slug.to_string(),
            installation_id: status.installation_id,
            operation_id,
            generated_at: Utc::now(),
            presentation_state: status.presentation_state,
            security_status: status.security_status,
            registry_status: status.registry_status,
            tenant_enabled: status.tenant_enabled,
            containment_outcome: status.containment_outcome,
            diagnostics: status.diagnostics,
            recovery_action: status.recovery_action,
            active_retention_holds,
            work_generation: status.work_generation,
            retired: status.retired,
        })
    }

    /// Loads the installation chain for a slug in one scope, newest first.
    async fn load_installation_chain(
        &self,
        tx: &DatabaseTransaction,
        slug: &str,
        scope: &ModuleInstallationScope,
    ) -> Result<Vec<InstallationRow>, ModuleOperatorError> {
        if !rustok_api::is_valid_module_slug(slug) {
            return Err(database_error("operator module slug is invalid"));
        }
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(database_error)?;
        let (scope_kind, tenant_id) = scope_parts(scope);
        let rows = tx.query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT i.installation_id, i.previous_installation_id, i.scope_kind, i.slug, i.version, i.manifest_digest, i.payload_digest, \
                            i.data_owner_id, i.settings_instance_id, \
                            CAST(i.descriptor AS TEXT) AS descriptor, a.payload_digest AS admission_payload_digest, \
                            a.status AS admission_status, COALESCE(l.enabled, {true_value}) AS tenant_enabled, EXISTS (SELECT 1 FROM module_artifact_uninstall_operations u WHERE u.installation_id = i.installation_id) AS uninstalled \
                     FROM module_artifact_installations i \
                     LEFT JOIN module_artifact_admissions a ON a.installation_id = i.installation_id \
                     LEFT JOIN module_artifact_tenant_lifecycle l ON l.installation_id = i.installation_id AND l.tenant_id = i.tenant_id \
                     WHERE i.slug = {} AND i.scope_kind = {} AND {} \
                     ORDER BY i.installed_at DESC, i.installation_id DESC",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    tenant_clause(backend, "i.tenant_id", 3),
                    true_value = if backend == SupportedBackend::Postgres { "TRUE" } else { "1" },
                ),
                vec![
                    slug.to_string().into(),
                    scope_kind.into(),
                    backend.optional_uuid_value(tenant_id),
                ],
            ))
            .await
            .map_err(database_error)?;

        rows.iter()
            .map(|row| InstallationRow::from_row(row, backend))
            .collect()
    }

    /// Resolves the externally attested publisher of an admitted release, if
    /// the release arrived through external prebuilt ingress.
    async fn publisher_for_release(
        &self,
        tx: &DatabaseTransaction,
        release_digest: &str,
        scope: &ModuleInstallationScope,
    ) -> Result<Option<String>, ModuleOperatorError> {
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(database_error)?;
        let (scope_kind, scope_tenant_key) = scope_key(scope);
        let row = tx
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT publisher_identity FROM module_external_prebuilt_ingress \
                     WHERE release_digest = {} AND scope_kind = {} AND scope_tenant_key = {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                ),
                vec![
                    release_digest.to_string().into(),
                    scope_kind.into(),
                    scope_tenant_key.into(),
                ],
            ))
            .await
            .map_err(database_error)?;

        match row {
            Some(row) => row
                .try_get("", "publisher_identity")
                .map_err(database_error),
            None => Ok(None),
        }
    }

    async fn dynamic_coordinate(
        &self,
        tx: &DatabaseTransaction,
        slug: &str,
        row: &InstallationRow,
        scope: &ModuleInstallationScope,
    ) -> Result<ModuleReleaseCoordinate, ModuleOperatorError> {
        Ok(ModuleReleaseCoordinate::Dynamic {
            publisher_identity: self
                .publisher_for_release(tx, &row.manifest_digest, scope)
                .await?,
            module_slug: slug.to_string(),
            version: row.version.clone(),
            release_digest: row.manifest_digest.clone(),
            payload_digest: row.payload_digest.clone(),
        })
    }

    /// Loads the admitted descriptor of a candidate release by digest.
    async fn candidate_descriptor(
        &self,
        tx: &DatabaseTransaction,
        release_digest: &str,
        scope: &ModuleInstallationScope,
    ) -> Result<Option<ModuleArtifactDescriptor>, ModuleOperatorError> {
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(database_error)?;
        let (scope_kind, scope_tenant_key) = scope_key(scope);
        let row = tx
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT slug, version, payload_digest, payload_digest AS admission_payload_digest, CAST(descriptor_json AS TEXT) AS descriptor \
                     FROM module_admitted_oci_releases WHERE release_digest = {} AND scope_kind = {} AND scope_tenant_key = {}",
                    backend.placeholder(1),
                    backend.placeholder(2),
                    backend.placeholder(3),
                ),
                vec![release_digest.to_string().into(), scope_kind.into(), scope_tenant_key.into()],
            ))
            .await
            .map_err(database_error)?;

        match row {
            Some(row) => crate::installation_selection::descriptor_with_identity(&row)
                .map_err(database_error)?
                .map(Some)
                .ok_or_else(|| {
                    database_error(
                        "operator candidate admitted descriptor identity is inconsistent",
                    )
                }),
            None => Ok(None),
        }
    }

    /// Slugs of other installations in the scope whose admitted descriptor
    /// declares a dependency on `slug`.
    async fn dependent_modules(
        &self,
        tx: &DatabaseTransaction,
        slug: &str,
        scope: &ModuleInstallationScope,
    ) -> Result<Vec<String>, ModuleOperatorError> {
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(database_error)?;
        let (scope_kind, tenant_id) = scope_parts(scope);
        let rows = tx.query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT i.slug, i.version, i.payload_digest, a.payload_digest AS admission_payload_digest, CAST(i.descriptor AS TEXT) AS descriptor \
                     FROM module_artifact_installations i LEFT JOIN module_artifact_admissions a ON a.installation_id=i.installation_id \
                     WHERE i.scope_kind = {} AND {} AND i.slug <> {}",
                    backend.placeholder(1),
                    tenant_clause(backend, "i.tenant_id", 2),
                    backend.placeholder(3),
                ),
                vec![
                    scope_kind.into(),
                    backend.optional_uuid_value(tenant_id),
                    slug.to_string().into(),
                ],
            ))
            .await
            .map_err(database_error)?;

        let mut dependents = Vec::new();
        for row in &rows {
            let dependent_slug: String = row.try_get("", "slug").map_err(database_error)?;
            let descriptor = crate::installation_selection::descriptor_with_identity(row)
                .map_err(database_error)?
                .ok_or_else(|| {
                    database_error("operator dependent installation identity is inconsistent")
                })?;
            if descriptor
                .dependencies
                .iter()
                .any(|dependency| dependency.slug == slug)
            {
                dependents.push(dependent_slug);
            }
        }
        dependents.sort();
        dependents.dedup();
        Ok(dependents)
    }

    /// Distinct nodes holding a reconciliation assignment for an installation.
    async fn affected_nodes(
        &self,
        tx: &DatabaseTransaction,
        installation_id: Option<Uuid>,
    ) -> Result<Vec<String>, ModuleOperatorError> {
        let Some(installation_id) = installation_id else {
            return Ok(Vec::new());
        };
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(database_error)?;
        let rows = tx
            .query_all_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT DISTINCT node_id \
                     FROM module_artifact_node_reconciliation_assignments \
                     WHERE installation_id = {}",
                    backend.placeholder(1),
                ),
                vec![backend.uuid_value(installation_id)],
            ))
            .await
            .map_err(database_error)?;

        let mut nodes = Vec::with_capacity(rows.len());
        for row in &rows {
            nodes.push(uuid_column(row, backend, "node_id")?.to_string());
        }
        nodes.sort();
        Ok(nodes)
    }

    /// Work generation and retirement flag of an installation. A missing
    /// generation row means the installation predates generation tracking at
    /// admission time; canonically it is generation 1 and not retired.
    async fn work_generation(
        &self,
        tx: &DatabaseTransaction,
        installation_id: Uuid,
    ) -> Result<(u64, bool), ModuleOperatorError> {
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(database_error)?;
        let row = tx
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT work_generation, retired FROM module_artifact_work_generations \
                     WHERE installation_id = {}",
                    backend.placeholder(1),
                ),
                vec![backend.uuid_value(installation_id)],
            ))
            .await
            .map_err(database_error)?;

        let Some(row) = row else {
            return Ok((1, false));
        };
        let generation: i64 = row.try_get("", "work_generation").map_err(database_error)?;
        let generation = u64::try_from(generation)
            .ok()
            .filter(|generation| *generation > 0)
            .ok_or_else(|| database_error("operator work generation is invalid"))?;
        let retired = backend
            .bool_from_row(&row, "retired")
            .map_err(database_error)?;
        Ok((generation, retired))
    }

    /// Active retention holds targeting the installation's manifest or
    /// payload digests, from the canonical durable hold store.
    async fn active_holds_for(
        &self,
        tx: &DatabaseTransaction,
        row: &InstallationRow,
    ) -> Result<Vec<RetentionHoldRecord>, ModuleOperatorError> {
        RetentionHoldStore::list_active_holds_for_targets(
            tx,
            &[
                RetentionTarget::OciManifest {
                    digest: row.manifest_digest.clone(),
                },
                RetentionTarget::AdmittedPayloadCas {
                    digest: row.payload_digest.clone(),
                },
            ],
        )
        .await
        .map_err(database_error)
    }

    /// Most recent transition operation for the slug in the scope, from the
    /// durable checkpoint ledger.
    async fn latest_operation_id(
        &self,
        tx: &DatabaseTransaction,
        slug: &str,
        scope: &ModuleInstallationScope,
    ) -> Result<Option<Uuid>, ModuleOperatorError> {
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(database_error)?;
        let (_, tenant_id) = scope_parts(scope);
        let row = tx
            .query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!(
                    "SELECT operation_id FROM module_transition_checkpoints \
                     WHERE module_slug = {} AND {} \
                     ORDER BY created_at DESC, operation_id DESC LIMIT 1",
                    backend.placeholder(1),
                    tenant_clause(backend, "tenant_id", 2),
                ),
                vec![
                    slug.to_string().into(),
                    backend.optional_uuid_value(tenant_id),
                ],
            ))
            .await
            .map_err(database_error)?;

        match row {
            Some(row) => Ok(Some(uuid_column(&row, backend, "operation_id")?)),
            None => Ok(None),
        }
    }
}
