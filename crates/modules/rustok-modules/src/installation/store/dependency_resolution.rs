//! Owner-backed dependency review and commit-time revalidation.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use async_trait::async_trait;
use sea_orm::{ConnectionTrait, DatabaseTransaction, Statement};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::backend::SupportedBackend;
use crate::{
    ArtifactModuleKind, ArtifactPayloadKind, ArtifactRegistryExecutionAuthority,
    ModuleArtifactDescriptor, ModuleArtifactSecurityStatus, ModuleDependencyConstraint,
    ModuleDependencyLockGraph, ModuleDependencyLockNode, ModuleResolutionCandidate,
    ModuleResolutionError, ModuleResolutionProvider, ModuleResolutionProviderKind,
    ModuleResolutionRequest, ModuleResolutionScope, SeaOrmModuleArtifactSecurityResolver,
    TrustPolicyRevision, TrustVerificationRequest, resolve_module_dependencies,
};

use super::super::commands::ArtifactAdmissionCommand;
use super::super::error::ModuleInstallationError;
use super::super::helpers::{configure_rls_scope, positive_revision};
use super::super::locks::{acquire_artifact_activation_lock, active_predecessor_installation};
use super::super::types::{
    ArtifactVerificationEvidence, InstalledModuleArtifact, ModuleInstallationScope,
    OciArtifactReference,
};
use super::SeaOrmArtifactInstallationStore;

/// Host-selected immutable review input. The host derives scope, platform
/// version and policy revisions; a reviewed digest is not authorization.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactDependencyReviewRequest {
    pub reference: OciArtifactReference,
    pub descriptor: ModuleArtifactDescriptor,
    pub scope: ModuleInstallationScope,
    pub graph_revision: u64,
    pub platform_version: String,
    pub trust_policy: TrustPolicyRevision,
}

/// The exact lock and catalog witness required for dependency-bearing admission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactDependencyReview {
    pub dependency_lock: ModuleDependencyLockGraph,
    pub review_digest: String,
}

#[derive(Clone, Serialize)]
struct CandidateWitness {
    candidate: ModuleResolutionCandidate,
    installation_id: Uuid,
    admission_revision: u64,
    selection_generation: u64,
    tenant_lifecycle_revision: u64,
    security_revision: u64,
    registry_revision: u64,
    capability_grant_revision: u64,
    dependency_lock: ModuleDependencyLockGraph,
}

/// Each lookup uses the same owner transaction. A preview uses a repeatable
/// snapshot; commit holds the proposed graph's slug fences before resolving.
struct OwnerDependencyProvider<'a> {
    tx: &'a DatabaseTransaction,
    request: &'a ArtifactDependencyReviewRequest,
    allowed_slugs: Option<&'a BTreeSet<String>>,
    static_slugs: &'a BTreeSet<String>,
    witnesses: Mutex<BTreeMap<String, CandidateWitness>>,
}

fn store_error(error: impl std::fmt::Display) -> ModuleInstallationError {
    ModuleInstallationError::Store(error.to_string())
}

fn dependency_error(error: impl std::fmt::Display) -> ModuleInstallationError {
    ModuleInstallationError::DependencyLock(error.to_string())
}

impl ArtifactDependencyReviewRequest {
    fn validate(&self) -> Result<(), ModuleInstallationError> {
        self.reference.validate()?;
        self.descriptor.validate()?;
        if self.descriptor.payload_kind == ArtifactPayloadKind::StaticPromoted {
            return Err(ModuleInstallationError::StaticPromotionRequired);
        }
        if matches!(&self.scope, ModuleInstallationScope::Tenant { tenant_id } if tenant_id.is_nil())
            || self.trust_policy.trust_policy_revision == 0
            || self.trust_policy.capability_policy_revision == 0
            || self.trust_policy.capability_grant_revision == 0
        {
            return Err(dependency_error("invalid review scope or policy revision"));
        }
        if self.platform_version != env!("CARGO_PKG_VERSION") {
            return Err(dependency_error(
                "review platform version does not match the compiled platform",
            ));
        }
        validate_platform_compatibility(&self.descriptor, &self.platform_version)?;
        ModuleDependencyLockGraph::create(self.graph_revision, Vec::new())
            .map_err(dependency_error)?;
        Ok(())
    }
}

pub(crate) fn validate_platform_compatibility(
    descriptor: &ModuleArtifactDescriptor,
    platform_version: &str,
) -> Result<(), ModuleInstallationError> {
    let platform = semver::Version::parse(platform_version).map_err(dependency_error)?;
    let range =
        crate::artifact::parse_module_version_requirement(&descriptor.platform_compatibility)
            .map_err(dependency_error)?;
    if !range.matches(&platform) {
        return Err(dependency_error(
            "artifact is incompatible with the selected platform version",
        ));
    }
    Ok(())
}

#[async_trait]
impl ModuleResolutionProvider for OwnerDependencyProvider<'_> {
    async fn candidates(
        &self,
        dependency: &ModuleDependencyConstraint,
    ) -> Result<Vec<ModuleResolutionCandidate>, ModuleResolutionError> {
        let provider_error =
            |error: ModuleInstallationError| ModuleResolutionError::Provider(error.to_string());
        if dependency.slug == self.request.descriptor.slug
            || self.static_slugs.contains(&dependency.slug)
            || self
                .allowed_slugs
                .is_some_and(|slugs| !slugs.contains(&dependency.slug))
        {
            return Ok(Vec::new());
        }
        let existing = self
            .witnesses
            .lock()
            .map_err(|_| {
                ModuleResolutionError::Provider("dependency witness lock unavailable".into())
            })?
            .get(&dependency.slug)
            .cloned();
        if let Some(witness) = existing {
            return Ok(vec![witness.candidate]);
        }
        let Some(witness) = load_candidate(self.tx, self.request, &dependency.slug)
            .await
            .map_err(provider_error)?
        else {
            return Ok(Vec::new());
        };
        let candidate = witness.candidate.clone();
        self.witnesses
            .lock()
            .map_err(|_| {
                ModuleResolutionError::Provider("dependency witness lock unavailable".into())
            })?
            .insert(dependency.slug.clone(), witness);
        Ok(vec![candidate])
    }
}

async fn load_candidate(
    tx: &DatabaseTransaction,
    request: &ArtifactDependencyReviewRequest,
    slug: &str,
) -> Result<Option<CandidateWitness>, ModuleInstallationError> {
    let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
    let Some(installation_id) =
        active_predecessor_installation(tx, &request.scope, slug, backend).await?
    else {
        return Ok(None);
    };
    let artifact = SeaOrmArtifactInstallationStore::load_admitted_installation_exact_on(
        tx,
        installation_id,
        &request.scope,
    )
    .await
    .map_err(dependency_error)?;
    if artifact.release.slug != slug {
        return Err(dependency_error(
            "owner dependency identity does not match the selected slug",
        ));
    }
    // Runtime-only artifacts cannot substitute static/Core definitions.
    if artifact.descriptor.payload_kind == ArtifactPayloadKind::StaticPromoted
        || artifact.descriptor.module_kind != ArtifactModuleKind::Optional
    {
        return Ok(None);
    }
    let p = |index| backend.placeholder(index);
    let row = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT revision, status, permission_registration_status, CAST(verification_evidence AS TEXT) AS evidence FROM module_artifact_admissions WHERE installation_id = {}", p(1)),
        vec![backend.uuid_value(installation_id)],
    )).await.map_err(store_error)?.ok_or_else(|| store_error("active dependency admission missing"))?;
    let status: String = row.try_get("", "status").map_err(store_error)?;
    let registration: String = row
        .try_get("", "permission_registration_status")
        .map_err(store_error)?;
    if status != "active" || registration != "registered" {
        return Ok(None);
    }
    let admission_revision = positive_revision(
        row.try_get("", "revision").map_err(store_error)?,
        "dependency admission",
    )?;
    let evidence: ArtifactVerificationEvidence =
        serde_json::from_str(&row.try_get::<String>("", "evidence").map_err(store_error)?)
            .map_err(store_error)?;
    // Current revisions and exact immutable identity, not merely a historic
    // successful signature or an operator-supplied "trusted" flag.
    let verification = TrustVerificationRequest {
        reference: artifact.reference.clone(),
        descriptor: artifact.descriptor.clone(),
        trust_policy_revision: request.trust_policy.trust_policy_revision,
        capability_policy_revision: request.trust_policy.capability_policy_revision,
        expected_alloy_workspace_provenance: None,
    };
    if evidence.manifest_digest != artifact.reference.digest
        || evidence.payload_digest != artifact.release.digest
        || evidence.media_type != artifact.payload_media_type
        || evidence.signer_identity.trim().is_empty()
        || !evidence.decision().admitted_for(&verification)
    {
        return Ok(None);
    }

    let (scope_kind, scope_key, tenant_lifecycle_revision) = match &request.scope {
        ModuleInstallationScope::Platform => ("platform", "platform".to_string(), 0),
        ModuleInstallationScope::Tenant { tenant_id } => {
            let lifecycle = tx.query_one_raw(Statement::from_sql_and_values(
                backend.db_backend(),
                format!("SELECT enabled, revision FROM module_artifact_tenant_lifecycle WHERE installation_id = {} AND tenant_id = {}", p(1), p(2)),
                vec![backend.uuid_value(installation_id), backend.uuid_value(*tenant_id)],
            )).await.map_err(store_error)?;
            let revision = match lifecycle {
                Some(row) => {
                    if !backend
                        .bool_from_row(&row, "enabled")
                        .map_err(store_error)?
                    {
                        return Ok(None);
                    }
                    positive_revision(
                        row.try_get("", "revision").map_err(store_error)?,
                        "dependency tenant lifecycle",
                    )?
                }
                None => 0,
            };
            ("tenant", tenant_id.to_string(), revision)
        }
    };
    let generation = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT selection_generation FROM module_artifact_activation_locks WHERE scope_kind = {} AND scope_tenant_key = {} AND slug = {}", p(1), p(2), p(3)),
        vec![scope_kind.into(), scope_key.into(), slug.into()],
    )).await.map_err(store_error)?;
    let selection_generation = match generation {
        Some(row) => positive_revision(
            row.try_get::<i64>("", "selection_generation")
                .map_err(store_error)?,
            "dependency selection generation",
        )?,
        None => {
            return Err(dependency_error(
                "active dependency is missing its selection fence",
            ));
        }
    };

    let security = SeaOrmModuleArtifactSecurityResolver::resolve_on(tx, &artifact.release)
        .await
        .map_err(dependency_error)?;
    let registry = ArtifactRegistryExecutionAuthority::load_on(tx, &artifact.release)
        .await
        .map_err(dependency_error)?;
    if security.status != ModuleArtifactSecurityStatus::Clear || !registry.eligible_for_admission()
    {
        return Ok(None);
    }
    let candidate = ModuleResolutionCandidate {
        node: ModuleDependencyLockNode {
            slug: artifact.release.slug,
            version: artifact.release.version,
            payload_digest: artifact.release.digest,
            manifest_digest: artifact.reference.digest,
            dependencies: artifact
                .descriptor
                .dependencies
                .iter()
                .map(|item| item.slug.clone())
                .collect(),
        },
        runtime_abi: artifact.descriptor.runtime_abi,
        platform_compatibility: artifact.descriptor.platform_compatibility,
        trusted: true,
        active: true,
        yanked: false,
        revoked: false,
        scope: match request.scope {
            ModuleInstallationScope::Platform => ModuleResolutionScope::Platform,
            ModuleInstallationScope::Tenant { .. } => ModuleResolutionScope::Tenant,
        },
        module_kind: artifact.descriptor.module_kind,
        provider_kind: ModuleResolutionProviderKind::Artifact,
        dependencies: artifact.descriptor.dependencies,
    };
    Ok(Some(CandidateWitness {
        candidate,
        installation_id,
        admission_revision,
        selection_generation,
        tenant_lifecycle_revision,
        security_revision: security.revision,
        registry_revision: registry.revision(),
        capability_grant_revision: artifact.capability_grant_revision,
        dependency_lock: artifact.dependency_lock,
    }))
}

async fn require_release_eligible_on(
    tx: &DatabaseTransaction,
    release: &crate::ArtifactReleaseRef,
) -> Result<(u64, u64), ModuleInstallationError> {
    let security = SeaOrmModuleArtifactSecurityResolver::resolve_on(tx, release)
        .await
        .map_err(dependency_error)?;
    let registry = ArtifactRegistryExecutionAuthority::load_on(tx, release)
        .await
        .map_err(dependency_error)?;
    if security.status != ModuleArtifactSecurityStatus::Clear || !registry.eligible_for_admission()
    {
        return Err(dependency_error(
            "artifact release is yanked, quarantined or revoked",
        ));
    }
    Ok((security.revision, registry.revision()))
}

fn static_slugs(
    composition: &crate::ModuleCompositionSnapshot,
) -> Result<BTreeSet<String>, ModuleInstallationError> {
    let modules = composition
        .manifest
        .get("modules")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| dependency_error("active composition has no native module map"))?;
    if modules
        .iter()
        .any(|(slug, spec)| !rustok_api::is_valid_module_slug(slug) || !spec.is_object())
    {
        return Err(dependency_error(
            "active composition has malformed native module entries",
        ));
    }
    Ok(modules.keys().cloned().collect())
}

async fn review_on(
    tx: &DatabaseTransaction,
    request: &ArtifactDependencyReviewRequest,
    composition: &crate::ModuleCompositionSnapshot,
    allowed_slugs: Option<&BTreeSet<String>>,
) -> Result<ArtifactDependencyReview, ModuleInstallationError> {
    request.validate()?;
    let root_authority = require_release_eligible_on(tx, &request.descriptor.release_ref()).await?;
    let static_slugs = static_slugs(composition)?;
    if static_slugs.contains(&request.descriptor.slug) {
        return Err(dependency_error(
            "artifact cannot replace a selected native module",
        ));
    }
    let provider = OwnerDependencyProvider {
        tx,
        request,
        allowed_slugs,
        static_slugs: &static_slugs,
        witnesses: Mutex::new(BTreeMap::new()),
    };
    let outcome = resolve_module_dependencies(
        &provider,
        ModuleResolutionRequest {
            graph_revision: request.graph_revision,
            runtime_abi: request.descriptor.runtime_abi.clone(),
            platform_version: request.platform_version.clone(),
            scope: match request.scope {
                ModuleInstallationScope::Platform => ModuleResolutionScope::Platform,
                ModuleInstallationScope::Tenant { .. } => ModuleResolutionScope::Tenant,
            },
            root_dependencies: request.descriptor.dependencies.clone(),
        },
    )
    .await?;
    let witnesses = provider
        .witnesses
        .into_inner()
        .map_err(|_| dependency_error("dependency witness lock unavailable"))?;
    let selected: BTreeMap<_, _> = outcome
        .lock_graph
        .nodes
        .iter()
        .map(|node| (node.slug.as_str(), node))
        .collect();
    let mut reviewed = BTreeMap::new();
    for node in &outcome.lock_graph.nodes {
        let witness = witnesses
            .get(&node.slug)
            .ok_or_else(|| dependency_error("selected dependency has no owner witness"))?;
        // A serving dependency has its own immutable transitive graph. A
        // newly solved parent cannot silently rewire that dependency.
        for child in &witness.dependency_lock.nodes {
            if selected.get(child.slug.as_str()).copied() != Some(child) {
                return Err(dependency_error(
                    "serving dependency has a different frozen transitive selection",
                ));
            }
        }
        reviewed.insert(node.slug.as_str(), witness);
    }
    let review_digest = crate::promotion::digest_json(&(
        request,
        composition.revision,
        &composition.manifest_hash,
        root_authority,
        &outcome.lock_graph,
        reviewed,
    ))
    .map_err(dependency_error)?;
    Ok(ArtifactDependencyReview {
        dependency_lock: outcome.lock_graph,
        review_digest,
    })
}

impl SeaOrmArtifactInstallationStore {
    pub(crate) async fn review_dependencies(
        &self,
        request: ArtifactDependencyReviewRequest,
    ) -> Result<ArtifactDependencyReview, ModuleInstallationError> {
        request.validate()?;
        let tx = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(store_error)?;
        configure_rls_scope(&tx, &request.scope).await?;
        let composition = crate::SeaOrmModuleCompositionService::active_snapshot_on(&tx)
            .await
            .map_err(dependency_error)?;
        let review = review_on(&tx, &request, &composition, None).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(review)
    }
}

/// Before committing a new installation, hold all reviewed slug fences in
/// lexical order, then recompute the same proof from the current transaction.
/// A candidate graph cannot add a slug outside the fenced review.
pub(super) async fn require_reviewed_dependencies_on(
    tx: &DatabaseTransaction,
    command: &ArtifactAdmissionCommand,
    artifact: &InstalledModuleArtifact,
    evidence: &ArtifactVerificationEvidence,
) -> Result<(), ModuleInstallationError> {
    command.validate()?;
    artifact.validate_dependency_lock()?;
    if command.platform_version != env!("CARGO_PKG_VERSION") {
        return Err(dependency_error(
            "admission platform version does not match the compiled platform",
        ));
    }
    validate_platform_compatibility(&artifact.descriptor, &command.platform_version)?;

    if artifact.scope != command.scope
        || artifact.reference != command.reference
        || artifact.release != artifact.descriptor.release_ref()
        || artifact.dependency_lock != command.dependency_lock
        || (!artifact.dependency_lock.nodes.is_empty()
            && command.dependency_review_digest.is_none())
        || artifact.capability_grant_revision == 0
        || evidence.trust_policy_revision == 0
        || evidence.capability_policy_revision == 0
        || evidence.signer_identity.trim().is_empty()
        || !evidence.decision().admitted()
        || evidence.manifest_digest != artifact.reference.digest
        || evidence.payload_digest != artifact.release.digest
        || evidence.media_type != artifact.payload_media_type
    {
        return Err(dependency_error(
            "admission does not match its immutable reviewed identity",
        ));
    }
    // Keep the active native catalog fixed through the admission commit.
    // Match the platform composition-before-slug fence ordering.
    let composition =
        crate::SeaOrmModuleCompositionService::lock_active_snapshot_in_transaction(tx)
            .await
            .map_err(dependency_error)?;
    let slugs: BTreeSet<String> = artifact
        .dependency_lock
        .nodes
        .iter()
        .map(|node| node.slug.clone())
        .collect();
    let fenced_slugs = slugs
        .iter()
        .cloned()
        .chain(std::iter::once(artifact.release.slug.clone()))
        .collect::<BTreeSet<_>>();
    for slug in &fenced_slugs {
        acquire_artifact_activation_lock(tx, &ModuleInstallationScope::Platform, slug).await?;
        if matches!(artifact.scope, ModuleInstallationScope::Tenant { .. }) {
            acquire_artifact_activation_lock(tx, &artifact.scope, slug).await?;
        }
    }
    if slugs.is_empty() && command.dependency_review_digest.is_none() {
        if static_slugs(&composition)?.contains(&artifact.release.slug) {
            return Err(dependency_error(
                "artifact cannot replace a selected native module",
            ));
        }
        require_release_eligible_on(tx, &artifact.release).await?;
        return Ok(());
    }
    let current = review_on(
        tx,
        &ArtifactDependencyReviewRequest {
            reference: artifact.reference.clone(),
            descriptor: artifact.descriptor.clone(),
            scope: artifact.scope.clone(),
            graph_revision: artifact.dependency_lock.graph_revision,
            platform_version: command.platform_version.clone(),
            trust_policy: TrustPolicyRevision {
                trust_policy_revision: evidence.trust_policy_revision,
                capability_policy_revision: evidence.capability_policy_revision,
                capability_grant_revision: artifact.capability_grant_revision,
            },
        },
        &composition,
        Some(&slugs),
    )
    .await?;
    if current.dependency_lock != artifact.dependency_lock
        || command.dependency_review_digest.as_deref() != Some(current.review_digest.as_str())
    {
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "reviewed dependency graph or catalog authority has changed".into(),
        ));
    }
    Ok(())
}
