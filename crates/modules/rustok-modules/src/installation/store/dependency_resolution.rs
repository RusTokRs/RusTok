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
    ModuleArtifactDescriptor, ModuleArtifactRegistryReleaseStatus, ModuleArtifactSecurityStatus,
    ModuleDependencyConstraint, ModuleDependencyLockGraph, ModuleDependencyLockNode,
    ModuleResolutionCandidate, ModuleResolutionError, ModuleResolutionProvider,
    ModuleResolutionProviderKind, ModuleResolutionRequest, ModuleResolutionScope,
    SeaOrmModuleArtifactSecurityResolver, TrustPolicyRevision, TrustVerificationRequest,
    resolve_module_dependencies,
};

use super::super::commands::ArtifactAdmissionCommand;
use super::super::error::ModuleInstallationError;
use super::super::helpers::{
    configure_rls_scope, installation_scope_predicate, positive_revision, required_uuid_from_row,
    scope_kind_and_optional_tenant,
};
use super::super::locks::{
    acquire_artifact_activation_lock, active_predecessor_installation,
    assert_no_unresolved_governed_checkpoint, require_no_artifact_serving_journal_claim,
};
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

/// Host-facing preview for a published release. Neither the registry host,
/// descriptor nor reviewed graph is supplied by an operator transport.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublishedArtifactDependencyReview {
    pub reference: OciArtifactReference,
    pub descriptor: ModuleArtifactDescriptor,
    pub registry_id: String,
    pub payload_media_type: String,
    pub dependency_review: ArtifactDependencyReview,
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
    published_contract_digest: Option<String>,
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
        rustok_modules_ports::parse_module_version_requirement(&descriptor.platform_compatibility)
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
        let Some(witness) = load_candidate(
            self.tx,
            self.request,
            &dependency.slug,
            DependencyUse::NewAdmission,
        )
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum DependencyUse {
    NewAdmission,
    ExistingSelection,
}

async fn load_candidate(
    tx: &DatabaseTransaction,
    request: &ArtifactDependencyReviewRequest,
    slug: &str,
    use_kind: DependencyUse,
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
    if security.status != ModuleArtifactSecurityStatus::Clear
        || (use_kind == DependencyUse::NewAdmission && !registry.eligible_for_admission())
    {
        return Ok(None);
    }
    let published_contract_digest = if use_kind == DependencyUse::NewAdmission {
        let target = require_published_target_matches(
            tx,
            &registry,
            &artifact.descriptor,
            &artifact.reference,
            Some(&artifact.payload_media_type),
        )
        .await?;
        target
            .as_ref()
            .map(crate::promotion::digest_json)
            .transpose()
            .map_err(dependency_error)?
    } else {
        None
    };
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
        published_contract_digest,
        capability_grant_revision: artifact.capability_grant_revision,
        dependency_lock: artifact.dependency_lock,
    }))
}

async fn require_release_eligible_on(
    tx: &DatabaseTransaction,
    release: &crate::ArtifactReleaseRef,
) -> Result<(u64, ArtifactRegistryExecutionAuthority), ModuleInstallationError> {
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
    Ok((security.revision, registry))
}

/// A listed runtime release cannot be admitted from a different manifest,
/// registry host, repository, descriptor, or payload representation even
/// if its executable bytes have the same digest.
async fn require_published_target_matches(
    tx: &DatabaseTransaction,
    registry: &ArtifactRegistryExecutionAuthority,
    descriptor: &ModuleArtifactDescriptor,
    reference: &OciArtifactReference,
    payload_media_type: Option<&str>,
) -> Result<
    Option<crate::governance::market_projections::PublishedArtifactAdmissionTarget>,
    ModuleInstallationError,
> {
    if registry.status() != ModuleArtifactRegistryReleaseStatus::Active {
        return Ok(None);
    }
    let target = crate::SeaOrmModuleGovernanceService::published_artifact_admission_target_for(
        tx,
        &descriptor.slug,
        &descriptor.version,
    )
    .await
    .map_err(dependency_error)?;
    if target.reference != *reference
        || target.contract.descriptor != *descriptor
        || payload_media_type
            .is_some_and(|media_type| media_type != target.contract.payload_media_type)
    {
        return Err(dependency_error(
            "selected artifact does not match the exact published OCI admission contract",
        ));
    }
    Ok(Some(target))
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
    payload_media_type: Option<&str>,
) -> Result<ArtifactDependencyReview, ModuleInstallationError> {
    request.validate()?;
    let (security_revision, registry) =
        require_release_eligible_on(tx, &request.descriptor.release_ref()).await?;
    let published_target = require_published_target_matches(
        tx,
        &registry,
        &request.descriptor,
        &request.reference,
        payload_media_type,
    )
    .await?;
    let root_authority = (security_revision, registry.revision(), published_target);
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
        let review = review_on(&tx, &request, &composition, None, None).await?;
        tx.commit().await.map_err(store_error)?;
        Ok(review)
    }

    pub(crate) async fn review_published_dependencies(
        &self,
        slug: &str,
        version: &str,
        scope: ModuleInstallationScope,
        graph_revision: u64,
        trust_policy: TrustPolicyRevision,
    ) -> Result<PublishedArtifactDependencyReview, ModuleInstallationError> {
        if !rustok_api::is_valid_module_slug(slug) || semver::Version::parse(version).is_err() {
            return Err(dependency_error("invalid published release selection"));
        }
        let tx = crate::backend::begin_snapshot_transaction(&self.db)
            .await
            .map_err(store_error)?;
        configure_rls_scope(&tx, &scope).await?;
        let target = crate::SeaOrmModuleGovernanceService::published_artifact_admission_target_for(
            &tx, slug, version,
        )
        .await
        .map_err(dependency_error)?;
        let request = ArtifactDependencyReviewRequest {
            reference: target.reference.clone(),
            descriptor: target.contract.descriptor.clone(),
            scope,
            graph_revision,
            platform_version: env!("CARGO_PKG_VERSION").into(),
            trust_policy,
        };
        let composition = crate::SeaOrmModuleCompositionService::active_snapshot_on(&tx)
            .await
            .map_err(dependency_error)?;
        let dependency_review = review_on(
            &tx,
            &request,
            &composition,
            None,
            Some(&target.contract.payload_media_type),
        )
        .await?;
        tx.commit().await.map_err(store_error)?;
        Ok(PublishedArtifactDependencyReview {
            reference: target.reference,
            descriptor: target.contract.descriptor,
            registry_id: target.contract.artifact.registry_id,
            payload_media_type: target.contract.payload_media_type,
            dependency_review,
        })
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
        let (_, registry) = require_release_eligible_on(tx, &artifact.release).await?;
        if registry.status() == ModuleArtifactRegistryReleaseStatus::Active {
            return Err(dependency_error(
                "a listed artifact requires an exact published dependency review even without dependencies",
            ));
        }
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
        Some(&artifact.payload_media_type),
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

/// Immutable pre-fence identity of the target selection. Only the graph and
/// slug are read before the locks; mutable eligibility is read after replay.
pub(super) struct ServingDependencyFence {
    pub(super) installation_id: Uuid,
    pub(super) slug: String,
    scope: ModuleInstallationScope,
    lock: ModuleDependencyLockGraph,
    composition: crate::ModuleCompositionSnapshot,
}

async fn read_selection_lock_identity(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    installation_id: Uuid,
    scope: &ModuleInstallationScope,
) -> Result<(String, ModuleDependencyLockGraph), ModuleInstallationError> {
    let (scope_kind, tenant_id) = scope_kind_and_optional_tenant(scope);
    let predicate = installation_scope_predicate(backend, 2, 3);
    let row = tx.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!(
                "SELECT installation.slug, CAST(installation.dependency_lock AS TEXT) AS dependency_lock \
                 FROM module_artifact_installations installation WHERE installation.installation_id = {} AND {predicate}",
                backend.placeholder(1),
            ),
            vec![backend.uuid_value(installation_id), scope_kind.into(), backend.optional_uuid_value(tenant_id)],
        )).await.map_err(store_error)?.ok_or_else(|| {
            ModuleInstallationError::AdmissionRevisionConflict("selection target is absent from the requested scope".into())
        })?;
    let slug: String = row.try_get("", "slug").map_err(store_error)?;
    let lock: ModuleDependencyLockGraph = serde_json::from_str(
        &row.try_get::<String>("", "dependency_lock")
            .map_err(store_error)?,
    )
    .map_err(dependency_error)?;
    lock.validate().map_err(dependency_error)?;
    if !rustok_api::is_valid_module_slug(&slug) || lock.nodes.iter().any(|node| node.slug == slug) {
        return Err(dependency_error(
            "invalid selection dependency fence identity",
        ));
    }
    Ok((slug, lock))
}

impl ServingDependencyFence {
    pub(super) async fn lock(
        tx: &DatabaseTransaction,
        backend: SupportedBackend,
        installation_id: Uuid,
        scope: &ModuleInstallationScope,
    ) -> Result<Self, ModuleInstallationError> {
        let (slug, lock) =
            read_selection_lock_identity(tx, backend, installation_id, scope).await?;
        let composition =
            crate::SeaOrmModuleCompositionService::lock_active_snapshot_in_transaction(tx)
                .await
                .map_err(dependency_error)?;
        let slugs = lock
            .nodes
            .iter()
            .map(|node| node.slug.as_str())
            .chain(std::iter::once(slug.as_str()))
            .collect::<BTreeSet<_>>();
        for member in slugs {
            acquire_artifact_activation_lock(tx, &ModuleInstallationScope::Platform, member)
                .await?;
            if matches!(scope, ModuleInstallationScope::Tenant { .. }) {
                acquire_artifact_activation_lock(tx, scope, member).await?;
            }
        }
        Ok(Self {
            installation_id,
            slug,
            scope: scope.clone(),
            lock,
            composition,
        })
    }

    /// No new version resolution is authorized by activation or rollback.
    /// Validate the already-admitted exact root and every frozen transitive
    /// dependency under their serving fences before selecting the target.
    pub(super) async fn require_current(
        &self,
        tx: &DatabaseTransaction,
        policy: Option<&dyn crate::ArtifactServingPolicy>,
    ) -> Result<(), ModuleInstallationError> {
        let artifact = self.require_current_dependencies(tx, None, policy).await?;
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        require_active_dependents_preserved(tx, backend, &artifact).await?;
        require_platform_withdrawals_preserved(tx, backend, &artifact).await
    }

    async fn require_current_dependencies(
        &self,
        tx: &DatabaseTransaction,
        tenant_id: Option<Uuid>,
        policy: Option<&dyn crate::ArtifactServingPolicy>,
    ) -> Result<InstalledModuleArtifact, ModuleInstallationError> {
        let fence_scope = tenant_id
            .map(|tenant_id| ModuleInstallationScope::Tenant { tenant_id })
            .unwrap_or_else(|| self.scope.clone());
        require_no_artifact_serving_journal_claim(tx, &fence_scope, &self.slug).await?;
        let artifact = SeaOrmArtifactInstallationStore::load_admitted_installation_exact_on(
            tx,
            self.installation_id,
            &self.scope,
        )
        .await
        .map_err(dependency_error)?;
        if artifact.release.slug != self.slug || artifact.dependency_lock != self.lock {
            return Err(ModuleInstallationError::AdmissionRevisionConflict(
                "selection target or its graph changed during fence acquisition".into(),
            ));
        }
        let static_slugs = static_slugs(&self.composition)?;
        if static_slugs.contains(&self.slug) {
            return Err(dependency_error(
                "artifact cannot replace a selected native module",
            ));
        }
        let backend = SupportedBackend::new(tx.get_database_backend()).map_err(store_error)?;
        let row = tx.query_one_raw(Statement::from_sql_and_values(
            backend.db_backend(),
            format!("SELECT CAST(verification_evidence AS TEXT) AS evidence, permission_registration_status FROM module_artifact_admissions WHERE installation_id = {}", backend.placeholder(1)),
            vec![backend.uuid_value(artifact.installation_id)],
        )).await.map_err(store_error)?.ok_or_else(|| dependency_error("selection target admission evidence is missing"))?;
        if tenant_id.is_some()
            && row
                .try_get::<String>("", "permission_registration_status")
                .map_err(store_error)?
                != "registered"
        {
            return Err(dependency_conflict(
                "new tenant selection has no registered permissions",
            ));
        }
        let evidence: ArtifactVerificationEvidence =
            serde_json::from_str(&row.try_get::<String>("", "evidence").map_err(store_error)?)
                .map_err(dependency_error)?;
        if evidence.manifest_digest != artifact.reference.digest
            || evidence.payload_digest != artifact.release.digest
            || evidence.media_type != artifact.payload_media_type
            || evidence.signer_identity.trim().is_empty()
            || !evidence.decision().admitted()
        {
            return Err(dependency_error(
                "selection target has invalid verification evidence",
            ));
        }
        // The host's immutable current deployment approval is separate
        // from persisted evidence; authenticated serving mutations require both.
        if let Some(policy) = policy {
            require_approved_serving_policy(tx, backend, &artifact, &evidence, policy, tenant_id)
                .await?;
        }
        // The exact dependency solver still uses the verified revisions, which
        // the approval above has just compared against the current policy.
        let request = ArtifactDependencyReviewRequest {
            reference: artifact.reference.clone(),
            descriptor: artifact.descriptor.clone(),
            scope: self.scope.clone(),
            graph_revision: self.lock.graph_revision,
            platform_version: env!("CARGO_PKG_VERSION").into(),
            trust_policy: TrustPolicyRevision {
                trust_policy_revision: evidence.trust_policy_revision,
                capability_policy_revision: evidence.capability_policy_revision,
                capability_grant_revision: artifact.capability_grant_revision,
            },
        };
        request.validate()?;
        // Yanking affects discovery/new admission, not an existing admitted
        // release's execution or retained rollback authority.
        SeaOrmModuleArtifactSecurityResolver::require_clear_on(tx, &artifact.release)
            .await
            .map_err(dependency_error)?;
        ArtifactRegistryExecutionAuthority::load_on(tx, &artifact.release)
            .await
            .map_err(dependency_error)?;
        let nodes = self
            .lock
            .nodes
            .iter()
            .map(|node| (node.slug.as_str(), node))
            .collect::<BTreeMap<_, _>>();
        for node in &self.lock.nodes {
            if static_slugs.contains(&node.slug) {
                return Err(dependency_error(
                    "dependency now belongs to the selected native composition",
                ));
            }
            require_no_artifact_serving_journal_claim(tx, &fence_scope, &node.slug).await?;
            assert_no_unresolved_governed_checkpoint(
                tx,
                &fence_scope,
                &node.slug,
                "dependency selection",
            )
            .await?;
            let mut dependency_request = request.clone();
            if let Some(tenant_id) = tenant_id {
                let provider = effective_provider(tx, tenant_id, &node.slug)
                    .await?
                    .ok_or_else(|| {
                        dependency_conflict(
                            "locked dependency is disabled or unavailable for the tenant",
                        )
                    })?;
                dependency_request.scope = provider.scope;
            }
            let witness = load_candidate(
                tx,
                &dependency_request,
                &node.slug,
                DependencyUse::ExistingSelection,
            )
            .await?
            .ok_or_else(|| {
                ModuleInstallationError::AdmissionRevisionConflict(format!(
                    "locked dependency `{}` is no longer an eligible serving selection",
                    node.slug
                ))
            })?;
            if let Some(policy) = policy {
                let dependency =
                    SeaOrmArtifactInstallationStore::load_admitted_installation_exact_on(
                        tx,
                        witness.installation_id,
                        &dependency_request.scope,
                    )
                    .await
                    .map_err(dependency_error)?;
                let row = tx.query_one_raw(Statement::from_sql_and_values(
                    backend.db_backend(),
                    format!("SELECT CAST(verification_evidence AS TEXT) AS evidence FROM module_artifact_admissions WHERE installation_id = {}", backend.placeholder(1)),
                    vec![backend.uuid_value(dependency.installation_id)]
                )).await.map_err(store_error)?.ok_or(ModuleInstallationError::ServingPolicyDenied)?;
                let evidence: ArtifactVerificationEvidence = serde_json::from_str(
                    &row.try_get::<String>("", "evidence").map_err(store_error)?,
                )
                .map_err(dependency_error)?;
                require_approved_serving_policy(
                    tx,
                    backend,
                    &dependency,
                    &evidence,
                    policy,
                    tenant_id,
                )
                .await?;
            }
            let mut selected = witness.candidate.node;
            selected.dependencies.sort();
            let platform =
                semver::Version::parse(&request.platform_version).map_err(dependency_error)?;
            let compatibility = rustok_modules_ports::parse_module_version_requirement(
                &witness.candidate.platform_compatibility,
            )
            .map_err(dependency_error)?;
            if selected != *node
                || witness.candidate.runtime_abi != request.descriptor.runtime_abi
                || !compatibility.matches(&platform)
                || witness
                    .dependency_lock
                    .nodes
                    .iter()
                    .any(|child| nodes.get(child.slug.as_str()).copied() != Some(child))
            {
                return Err(ModuleInstallationError::AdmissionRevisionConflict(format!(
                    "locked dependency `{}` has a different serving identity or frozen closure",
                    node.slug
                )));
            }
        }
        Ok(artifact)
    }
}

/// Read the exact persisted policy even for an inactive candidate. Runtime
/// policy resolution requires an active installation, which would incorrectly
/// reject pre-activation checks. Scope and grant revision are exact here.
async fn require_approved_serving_policy(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    artifact: &InstalledModuleArtifact,
    evidence: &ArtifactVerificationEvidence,
    approval: &dyn crate::ArtifactServingPolicy,
    serving_tenant: Option<Uuid>,
) -> Result<(), ModuleInstallationError> {
    // Tenant intent changes validate an already-active, now-effective
    // installation. Resolve the actual tenant sandbox policy (including a
    // platform policy override) through the execution owner, not the base
    // platform grant that this tenant might never use.
    if let Some(tenant) = serving_tenant {
        let policy = super::queries::resolve_sandbox_policy_on(tx, artifact, tenant)
            .await
            .map_err(|_| ModuleInstallationError::ServingPolicyDenied)?;
        return approval.authorize_selection(artifact, evidence, &policy);
    }
    let mut values = vec![backend.uuid_value(artifact.installation_id)];
    let scope_predicate = match &artifact.scope {
        ModuleInstallationScope::Platform => "tenant_id IS NULL".to_string(),
        ModuleInstallationScope::Tenant { tenant_id } => {
            values.push(backend.uuid_value(*tenant_id));
            format!("tenant_id = {}", backend.placeholder(2))
        }
    };
    let rows = tx.query_all_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!(
            "SELECT capability_grant_revision, CAST(policy AS TEXT) AS policy FROM module_artifact_sandbox_policies WHERE installation_id = {} AND {scope_predicate} LIMIT 2",
            backend.placeholder(1)
        ),
        values,
    )).await.map_err(store_error)?;
    let [row] = rows.as_slice() else {
        return Err(ModuleInstallationError::ServingPolicyDenied);
    };
    let revision = positive_revision(
        row.try_get("", "capability_grant_revision")
            .map_err(store_error)?,
        "serving grant",
    )?;
    if revision != artifact.capability_grant_revision {
        return Err(ModuleInstallationError::ServingPolicyDenied);
    }
    let sandbox_policy = serde_json::from_str::<rustok_sandbox::SandboxPolicy>(
        &row.try_get::<String>("", "policy").map_err(store_error)?,
    )
    .map_err(store_error)?;
    super::super::helpers::validate_sandbox_policy_for_admission(
        &artifact.descriptor,
        &sandbox_policy,
    )?;
    approval.authorize_selection(artifact, evidence, &sandbox_policy)
}

fn artifact_lock_node(artifact: &InstalledModuleArtifact) -> ModuleDependencyLockNode {
    let mut dependencies = artifact
        .descriptor
        .dependencies
        .iter()
        .map(|item| item.slug.clone())
        .collect::<Vec<_>>();
    dependencies.sort();
    ModuleDependencyLockNode {
        slug: artifact.release.slug.clone(),
        version: artifact.release.version.clone(),
        payload_digest: artifact.release.digest.clone(),
        manifest_digest: artifact.reference.digest.clone(),
        dependencies,
    }
}

fn preserves_locked_selection(
    dependent: &InstalledModuleArtifact,
    locked: &ModuleDependencyLockNode,
    provider: &InstalledModuleArtifact,
) -> bool {
    artifact_lock_node(provider) == *locked
        && provider
            .dependency_lock
            .nodes
            .iter()
            .all(|child| dependent.dependency_lock.nodes.contains(child))
}

/// A global slug fence also serializes dependent selections: they must take
/// the same fence for their outgoing graph. Do not replace or shadow a locked
/// identity still selected by another active artifact. For platform changes
/// a tenant's own enabled exact provider is unaffected by the replacement.
/// Global selection explicitly chooses a new default, not permission to
/// undo a tenant's prior withdrawal. An exact retained disabled intent on
/// the candidate is required for each disabled predecessor tenant. Never
/// fabricate a tenant command or silently transfer enablement receipts.
async fn require_platform_withdrawals_preserved(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    target: &InstalledModuleArtifact,
) -> Result<(), ModuleInstallationError> {
    if target.scope != ModuleInstallationScope::Platform {
        return Ok(());
    }
    let Some(previous) =
        active_predecessor_installation(tx, &target.scope, &target.release.slug, backend).await?
    else {
        return Ok(());
    };
    if previous == target.installation_id {
        return Ok(());
    }
    let p = |n| backend.placeholder(n);
    let row = tx.query_one_raw(Statement::from_sql_and_values(backend.db_backend(),
        format!("SELECT 1 AS withdrawal FROM module_artifact_tenant_lifecycle old_intent WHERE old_intent.installation_id = {} AND old_intent.enabled = FALSE AND NOT EXISTS (SELECT 1 FROM module_artifact_tenant_lifecycle new_intent WHERE new_intent.installation_id = {} AND new_intent.tenant_id = old_intent.tenant_id AND new_intent.enabled = FALSE) LIMIT 1", p(1), p(2)),
        vec![backend.uuid_value(previous), backend.uuid_value(target.installation_id)]
    )).await.map_err(store_error)?;
    if row.is_some() {
        return Err(dependency_conflict(
            "platform selection would silently withdraw a tenant's retained disable intent",
        ));
    }
    Ok(())
}

async fn load_active_dependents(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    slug: &str,
    affected_scope: &ModuleInstallationScope,
    validate_same_scope: bool,
) -> Result<Vec<InstalledModuleArtifact>, ModuleInstallationError> {
    if *affected_scope == ModuleInstallationScope::Platform {
        crate::lifecycle_transition_fence::ensure_artifact_selection_visibility(tx)
            .await
            .map_err(store_error)?;
    }
    let p = |index| backend.placeholder(index);
    let references = match backend {
        SupportedBackend::Postgres => format!(
            "(CAST(installation.dependency_lock AS jsonb) @> jsonb_build_object('nodes', jsonb_build_array(jsonb_build_object('slug', CAST({} AS TEXT)))) \
             OR CAST(installation.descriptor AS jsonb) @> jsonb_build_object('dependencies', jsonb_build_array(jsonb_build_object('slug', CAST({} AS TEXT)))))",
            p(1),
            p(1),
        ),
        SupportedBackend::Sqlite => format!(
            "(EXISTS (SELECT 1 FROM json_each(installation.dependency_lock, '$.nodes') node WHERE json_extract(node.value, '$.slug') = {}) \
             OR EXISTS (SELECT 1 FROM json_each(installation.descriptor, '$.dependencies') dep WHERE json_extract(dep.value, '$.slug') = {}))",
            p(1),
            p(1),
        ),
    };
    let mut values = vec![slug.to_string().into()];
    let scope_filter = match affected_scope {
        ModuleInstallationScope::Platform => String::new(),
        ModuleInstallationScope::Tenant { tenant_id } => {
            values.push(backend.uuid_value(*tenant_id));
            format!(
                " AND (installation.scope_kind = 'platform' OR (installation.scope_kind = 'tenant' AND installation.tenant_id = {}))",
                p(2)
            )
        }
    };
    let references = if validate_same_scope {
        match affected_scope {
            ModuleInstallationScope::Platform => {
                format!("({references} OR installation.scope_kind = 'platform')")
            }
            ModuleInstallationScope::Tenant { .. } => format!(
                "({references} OR (installation.scope_kind = 'tenant' AND installation.tenant_id = {}))",
                p(2)
            ),
        }
    } else {
        references
    };
    let dependents = tx.query_all_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT installation.installation_id, installation.scope_kind, installation.tenant_id
          FROM module_artifact_installations installation JOIN module_artifact_admissions admission
          ON admission.installation_id = installation.installation_id
          WHERE admission.status = 'active' AND installation.slug <> {} AND {references}{scope_filter}
            AND NOT EXISTS (SELECT 1 FROM module_artifact_uninstall_operations uninstall WHERE uninstall.installation_id = installation.installation_id)
          LIMIT 1001", p(1)), values,
    )).await.map_err(store_error)?;
    if dependents.len() > 1000 {
        return Err(dependency_error(
            "active dependent selection exceeds the supported bound",
        ));
    }
    let mut result = Vec::with_capacity(dependents.len());
    for row in dependents {
        let kind: String = row.try_get("", "scope_kind").map_err(store_error)?;
        let scope = match kind.as_str() {
            "platform" => ModuleInstallationScope::Platform,
            "tenant" => ModuleInstallationScope::Tenant {
                tenant_id: required_uuid_from_row(&row, "tenant_id", backend)?,
            },
            _ => {
                return Err(dependency_error(
                    "active dependent has an invalid installation scope",
                ));
            }
        };
        let dependent = SeaOrmArtifactInstallationStore::load_admitted_installation_exact_on(
            tx,
            required_uuid_from_row(&row, "installation_id", backend)?,
            &scope,
        )
        .await
        .map_err(|error| match error {
            crate::ArtifactInstallationResolveError::Store(message) => ModuleInstallationError::Store(message),
            _ => dependency_conflict("active dependent descriptor or dependency lock does not match its persisted identity"),
        })?;
        if dependent
            .dependency_lock
            .nodes
            .iter()
            .any(|node| node.slug == slug)
        {
            result.push(dependent);
        }
    }
    Ok(result)
}

fn dependency_conflict(message: &str) -> ModuleInstallationError {
    ModuleInstallationError::AdmissionRevisionConflict(message.into())
}

async fn require_active_dependents_preserved(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    target: &InstalledModuleArtifact,
) -> Result<(), ModuleInstallationError> {
    for dependent in
        load_active_dependents(tx, backend, &target.release.slug, &target.scope, false).await?
    {
        let scope = &dependent.scope;
        let node = dependent
            .dependency_lock
            .nodes
            .iter()
            .find(|node| node.slug == target.release.slug)
            .ok_or_else(|| {
                dependency_error("active dependent is missing its declared locked selection")
            })?;
        if preserves_locked_selection(&dependent, node, target) {
            continue;
        }

        if let (ModuleInstallationScope::Platform, ModuleInstallationScope::Tenant { tenant_id }) =
            (&target.scope, scope)
            && let Some(local_id) =
                active_predecessor_installation(tx, scope, &target.release.slug, backend).await?
        {
            let local = SeaOrmArtifactInstallationStore::load_admitted_installation_exact_on(
                tx, local_id, scope,
            )
            .await
            .map_err(dependency_error)?;
            let enabled = tenant_intent_enabled(tx, backend, local_id, *tenant_id).await?;
            if enabled && preserves_locked_selection(&dependent, node, &local) {
                continue;
            }
        }
        return Err(ModuleInstallationError::AdmissionRevisionConflict(
            "selection would replace or shadow an active dependent's exact locked release".into(),
        ));
    }
    Ok(())
}

/// Read the same enabled precedence as the active installation resolver:
/// tenant-local active and enabled first, then platform active and enabled.
async fn tenant_intent_enabled(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    installation_id: Uuid,
    tenant_id: Uuid,
) -> Result<bool, ModuleInstallationError> {
    let row = tx.query_one_raw(Statement::from_sql_and_values(
        backend.db_backend(),
        format!("SELECT enabled FROM module_artifact_tenant_lifecycle WHERE installation_id = {} AND tenant_id = {}", backend.placeholder(1), backend.placeholder(2)),
        vec![backend.uuid_value(installation_id), backend.uuid_value(tenant_id)],
    )).await.map_err(store_error)?;
    match row {
        Some(row) => backend.bool_from_row(&row, "enabled").map_err(store_error),
        None => Ok(true),
    }
}

async fn effective_provider(
    tx: &DatabaseTransaction,
    tenant_id: Uuid,
    slug: &str,
) -> Result<Option<InstalledModuleArtifact>, ModuleInstallationError> {
    super::queries::load_effective_artifact_for_slug_on(tx, tenant_id, slug)
        .await
        .map_err(dependency_error)
}

/// Check the prospective selection *inside* the mutation transaction after
/// writing the status/intent but before recording any receipt or event. The
/// caller owns the global slug fence; selecting a dependent holds that same
/// fence for every node of its outgoing graph.
pub(super) async fn require_dependents_after_change(
    tx: &DatabaseTransaction,
    backend: SupportedBackend,
    slug: &str,
    affected_scope: &ModuleInstallationScope,
) -> Result<(), ModuleInstallationError> {
    for dependent in load_active_dependents(tx, backend, slug, affected_scope, true).await? {
        let tenant_id = match (affected_scope, &dependent.scope) {
            (ModuleInstallationScope::Tenant { tenant_id }, _)
            | (_, ModuleInstallationScope::Tenant { tenant_id }) => Some(*tenant_id),
            _ => None,
        };
        let provider = if let Some(tenant_id) = tenant_id {
            // A disabled or shadowed dependent does not serve this tenant.
            // Re-enabling or revealing it must validate its outgoing graph.
            if effective_provider(tx, tenant_id, &dependent.release.slug)
                .await?
                .is_none_or(|selected| selected.installation_id != dependent.installation_id)
            {
                continue;
            }
            effective_provider(tx, tenant_id, slug).await?
        } else {
            match active_predecessor_installation(
                tx,
                &ModuleInstallationScope::Platform,
                slug,
                backend,
            )
            .await?
            {
                Some(id) => Some(
                    SeaOrmArtifactInstallationStore::load_admitted_installation_exact_on(
                        tx,
                        id,
                        &ModuleInstallationScope::Platform,
                    )
                    .await
                    .map_err(dependency_error)?,
                ),
                None => None,
            }
        };
        let node = dependent
            .dependency_lock
            .nodes
            .iter()
            .find(|node| node.slug == slug)
            .ok_or_else(|| {
                dependency_error("active dependent is missing its declared locked selection")
            })?;
        let Some(provider) =
            provider.filter(|provider| preserves_locked_selection(&dependent, node, provider))
        else {
            return Err(dependency_conflict(
                "selection change would break an active dependent's exact locked release",
            ));
        };
        SeaOrmModuleArtifactSecurityResolver::require_clear_on(tx, &provider.release)
            .await
            .map_err(dependency_error)?;
        ArtifactRegistryExecutionAuthority::load_on(tx, &provider.release)
            .await
            .map_err(dependency_error)?;
    }
    Ok(())
}

/// Tenant intent can reveal an already-active platform fallback. Lock the
/// union of both immutable candidate graphs before writing intent/status,
/// and reject if either active identity changed while waiting on the fences.
pub(super) struct TenantSelectionFence {
    tenant_id: Uuid,
    slug: String,
    candidates: Vec<ServingDependencyFence>,
}

impl TenantSelectionFence {
    pub(super) async fn lock(
        tx: &DatabaseTransaction,
        backend: SupportedBackend,
        tenant_id: Uuid,
        slug: &str,
    ) -> Result<Self, ModuleInstallationError> {
        let composition =
            crate::SeaOrmModuleCompositionService::lock_active_snapshot_in_transaction(tx)
                .await
                .map_err(dependency_error)?;
        let scope = ModuleInstallationScope::Tenant { tenant_id };
        let mut candidates = Vec::new();
        for candidate_scope in [&scope, &ModuleInstallationScope::Platform] {
            if let Some(id) =
                active_predecessor_installation(tx, candidate_scope, slug, backend).await?
            {
                let (candidate_slug, lock) =
                    read_selection_lock_identity(tx, backend, id, candidate_scope).await?;
                if candidate_slug != slug {
                    return Err(dependency_conflict(
                        "tenant selection identity does not match its slug",
                    ));
                }
                candidates.push(ServingDependencyFence {
                    installation_id: id,
                    slug: candidate_slug,
                    scope: candidate_scope.clone(),
                    lock,
                    composition: composition.clone(),
                });
            }
        }
        let slugs = candidates
            .iter()
            .flat_map(|candidate| candidate.lock.nodes.iter().map(|node| node.slug.as_str()))
            .chain(std::iter::once(slug))
            .collect::<BTreeSet<_>>();
        for member in slugs {
            acquire_artifact_activation_lock(tx, &ModuleInstallationScope::Platform, member)
                .await?;
            acquire_artifact_activation_lock(tx, &scope, member).await?;
        }
        Ok(Self {
            tenant_id,
            slug: slug.into(),
            candidates,
        })
    }

    pub(super) async fn current(
        &self,
        tx: &DatabaseTransaction,
        backend: SupportedBackend,
    ) -> Result<Option<Uuid>, ModuleInstallationError> {
        let scope = ModuleInstallationScope::Tenant {
            tenant_id: self.tenant_id,
        };
        for candidate_scope in [&scope, &ModuleInstallationScope::Platform] {
            let id =
                active_predecessor_installation(tx, candidate_scope, &self.slug, backend).await?;
            let locked = self
                .candidates
                .iter()
                .find(|candidate| &candidate.scope == candidate_scope)
                .map(|candidate| candidate.installation_id);
            if id != locked {
                return Err(dependency_conflict(
                    "tenant selection changed while acquiring dependency fences",
                ));
            }
        }
        Ok(effective_provider(tx, self.tenant_id, &self.slug)
            .await?
            .map(|artifact| artifact.installation_id))
    }

    pub(super) async fn require_changed_selection(
        &self,
        tx: &DatabaseTransaction,
        backend: SupportedBackend,
        previous: Option<Uuid>,
        store: &SeaOrmArtifactInstallationStore,
        explicit_enable: Option<Uuid>,
    ) -> Result<(), ModuleInstallationError> {
        let selected = effective_provider(tx, self.tenant_id, &self.slug).await?;
        let selected_id = selected.as_ref().map(|artifact| artifact.installation_id);
        // A fresh authorized enable of the effective installation is also
        // reviewed, even when inherited intent already made it effective.
        // Disabling without exposing another provider needs no serving
        // approval: a stale or missing deployment policy must not block
        // withdrawing a selection.
        if selected_id == previous
            && (selected_id.is_none()
                || explicit_enable != selected_id
                || store.operator_authorizer.is_none())
        {
            return Ok(());
        }
        if let Some(selected) = selected {
            let candidate = self
                .candidates
                .iter()
                .find(|candidate| candidate.installation_id == selected.installation_id)
                .ok_or_else(|| {
                    dependency_conflict(
                        "tenant selection is outside the acquired dependency fences",
                    )
                })?;
            candidate
                .require_current_dependencies(
                    tx,
                    Some(self.tenant_id),
                    store.current_serving_policy()?,
                )
                .await?;
        }
        require_dependents_after_change(
            tx,
            backend,
            &self.slug,
            &ModuleInstallationScope::Tenant {
                tenant_id: self.tenant_id,
            },
        )
        .await
    }
}
