//! Deterministic PubGrub adapter for exact admitted module dependency resolution.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, VecDeque},
    convert::Infallible,
    ops::Bound::Included,
};

use async_trait::async_trait;
use pubgrub::{
    Dependencies, DependencyConstraints, DependencyProvider, PackageResolutionStatistics, Ranges,
    resolve,
};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::{
    ArtifactModuleKind, ModuleDependencyConstraint, ModuleDependencyLockGraph,
    ModuleDependencyLockNode,
};
use rustok_modules_ports::parse_module_version_requirement;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleResolutionScope {
    Platform,
    Tenant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleResolutionProviderKind {
    Artifact,
    StaticCore,
}

/// Candidate released by the owner catalog and eligible for solver evaluation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleResolutionCandidate {
    pub node: ModuleDependencyLockNode,
    pub runtime_abi: String,
    /// Semantic-version range from the admitted artifact descriptor.
    pub platform_compatibility: String,
    pub trusted: bool,
    pub active: bool,
    pub yanked: bool,
    pub revoked: bool,
    pub scope: ModuleResolutionScope,
    pub module_kind: ArtifactModuleKind,
    pub provider_kind: ModuleResolutionProviderKind,
    /// Constraints from the admitted descriptor for this exact release. The
    /// lock node intentionally stores only the selected dependency slugs.
    #[serde(default)]
    pub dependencies: Vec<ModuleDependencyConstraint>,
}

/// Owner provider. Its implementation may use `pubgrub`, but its dependency
/// solving types and derivation internals never cross this boundary.
#[async_trait]
pub trait ModuleResolutionProvider: Send + Sync {
    async fn candidates(
        &self,
        dependency: &ModuleDependencyConstraint,
    ) -> Result<Vec<ModuleResolutionCandidate>, ModuleResolutionError>;
}

/// Immutable inputs for one dependency solve. The catalog provider is queried
/// before PubGrub runs, so the solving algorithm never performs I/O and every
/// result can be reproduced from the admission snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleResolutionRequest {
    pub graph_revision: u64,
    pub runtime_abi: String,
    /// Exact platform release selected by deployment composition.
    pub platform_version: String,
    pub scope: ModuleResolutionScope,
    #[serde(default)]
    pub root_dependencies: Vec<ModuleDependencyConstraint>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleResolutionConflict {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub involved_slugs: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ModuleResolutionError {
    #[error("module resolution provider failed: {0}")]
    Provider(String),
    #[error("module dependency resolution conflict: {conflict:?}")]
    Conflict {
        conflict: ModuleResolutionConflict,
        diagnostics: Vec<ModuleResolutionConflict>,
    },
    #[error("module resolution snapshot exceeds its bound: {0}")]
    SnapshotTooLarge(String),
    #[error("module resolution received an invalid candidate: {0}")]
    InvalidCandidate(String),
    #[error("module resolution received an invalid platform version `{0}`")]
    InvalidPlatformVersion(String),
    #[error("module resolution received an invalid platform compatibility range `{0}`")]
    InvalidPlatformCompatibility(String),
    #[error("module resolution does not support prerelease versions in v1: {0}")]
    UnsupportedPrerelease(String),
    #[error("module resolution cannot represent version requirement `{0}")]
    UnsupportedRequirement(String),
}

impl ModuleResolutionError {
    /// Stable transport-neutral conflict data. Solver diagnostics intentionally
    /// remain private implementation detail and must not become an API.
    pub fn conflict(&self) -> Option<&ModuleResolutionConflict> {
        match self {
            Self::Conflict { conflict, .. } => Some(conflict),
            _ => None,
        }
    }

    /// Candidate-level diagnostics collected before an unsuccessful solve.
    /// Successful solves expose the same records in
    /// `ModuleResolutionResult::conflicts`.
    pub fn diagnostics(&self) -> &[ModuleResolutionConflict] {
        match self {
            Self::Conflict { diagnostics, .. } => diagnostics,
            _ => &[],
        }
    }
}

/// Immutable result returned by the solver adapter after selecting every
/// direct and transitive dependency for one scope/revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleResolutionResult {
    pub lock_graph: ModuleDependencyLockGraph,
    /// Non-fatal diagnostics for provider candidates that were skipped
    /// because their own release facts were malformed or duplicated an exact
    /// `(slug, version)` with different content. Request, provider-I/O, and
    /// snapshot-bound failures remain typed errors.
    #[serde(default)]
    pub conflicts: Vec<ModuleResolutionConflict>,
}

const MAX_RESOLUTION_CONSTRAINTS: usize = 4_096;
const MAX_RESOLUTION_CANDIDATES_EXAMINED: usize = 16_384;
const MAX_RESOLUTION_SNAPSHOT_CANDIDATES: usize = 4_096;
const ROOT_PACKAGE: &str = "__rustok_module_root__";
const ROOT_VERSION: Version = Version::new(0, 0, 0);

/// Resolves direct and transitive artifact dependencies with PubGrub, then
/// persists only the selected exact candidates in a tamper-evident lock graph.
pub async fn resolve_module_dependencies<P>(
    provider: &P,
    request: ModuleResolutionRequest,
) -> Result<ModuleResolutionResult, ModuleResolutionError>
where
    P: ModuleResolutionProvider,
{
    let platform_version = Version::parse(&request.platform_version).map_err(|_| {
        ModuleResolutionError::InvalidPlatformVersion(request.platform_version.clone())
    })?;
    if request.root_dependencies.len() > MAX_RESOLUTION_CONSTRAINTS {
        return Err(ModuleResolutionError::SnapshotTooLarge(format!(
            "root dependency count {} exceeds {MAX_RESOLUTION_CONSTRAINTS}",
            request.root_dependencies.len()
        )));
    }
    let snapshot = ResolutionSnapshot::collect(provider, &request, &platform_version).await?;
    let selected = resolve(&snapshot, ROOT_PACKAGE.to_string(), ROOT_VERSION).map_err(|_| {
        ModuleResolutionError::Conflict {
            conflict: conflict_for_request(&request, &snapshot.diagnostics),
            diagnostics: snapshot.diagnostics.clone(),
        }
    })?;
    let mut nodes = Vec::new();
    for (slug, version) in selected {
        if slug == ROOT_PACKAGE {
            continue;
        }
        // INVARIANT: PubGrub selects only candidates present in the dependency snapshot
        let candidate = snapshot
            .candidate(&slug, &version)
            .expect("PubGrub may select only a candidate present in its immutable snapshot");
        nodes.push(candidate.node.clone());
    }
    let lock_graph = ModuleDependencyLockGraph::create(request.graph_revision, nodes)
        .map_err(|error| ModuleResolutionError::InvalidCandidate(error.to_string()))?;
    Ok(ModuleResolutionResult {
        lock_graph,
        conflicts: snapshot.diagnostics,
    })
}

fn conflict_for_request(
    request: &ModuleResolutionRequest,
    diagnostics: &[ModuleResolutionConflict],
) -> ModuleResolutionConflict {
    let mut involved = request
        .root_dependencies
        .iter()
        .map(|dependency| dependency.slug.clone())
        .collect::<BTreeSet<_>>();
    involved.extend(
        diagnostics
            .iter()
            .flat_map(|diagnostic| diagnostic.involved_slugs.iter().cloned()),
    );
    ModuleResolutionConflict {
        code: "DEPENDENCY_CONFLICT".to_string(),
        message: "No compatible set of admitted module releases satisfies the requested dependency constraints."
            .to_string(),
        involved_slugs: involved.into_iter().collect(),
    }
}

fn candidate_diagnostic(
    candidate: &ModuleResolutionCandidate,
    error: &ModuleResolutionError,
) -> ModuleResolutionConflict {
    let code = match error {
        ModuleResolutionError::InvalidPlatformCompatibility(_) => "INVALID_PLATFORM_COMPATIBILITY",
        ModuleResolutionError::UnsupportedPrerelease(_) => "UNSUPPORTED_PRERELEASE",
        ModuleResolutionError::UnsupportedRequirement(_) => "UNSUPPORTED_REQUIREMENT",
        _ => "INVALID_CANDIDATE",
    };
    ModuleResolutionConflict {
        code: code.to_string(),
        message: format!(
            "Skipped module release candidate {} {}: {error}",
            candidate.node.slug, candidate.node.version
        ),
        involved_slugs: if candidate.node.slug.trim().is_empty() {
            Vec::new()
        } else {
            vec![candidate.node.slug.clone()]
        },
    }
}

#[derive(Debug)]
struct ResolutionSnapshot {
    releases: BTreeMap<String, BTreeMap<Version, ModuleResolutionCandidate>>,
    root_dependencies: DependencyConstraints<String, Ranges<Version>>,
    diagnostics: Vec<ModuleResolutionConflict>,
}

impl ResolutionSnapshot {
    async fn collect<P>(
        provider: &P,
        request: &ModuleResolutionRequest,
        platform_version: &Version,
    ) -> Result<Self, ModuleResolutionError>
    where
        P: ModuleResolutionProvider,
    {
        let mut releases = BTreeMap::<String, BTreeMap<Version, ModuleResolutionCandidate>>::new();
        let mut diagnostics = Vec::new();
        let mut rejected_releases = BTreeSet::<(String, Version)>::new();
        let mut queued = VecDeque::new();
        let mut requested = BTreeSet::new();
        // Reject malformed roots before calling the provider. Bound distinct
        // constraints at enqueue time, not after accumulating a whole frontier.
        for constraint in &request.root_dependencies {
            validate_constraint(constraint)?;
            enqueue_constraint(&mut queued, &mut requested, constraint)?;
        }
        let mut candidates_examined = 0usize;
        let mut candidates_accepted = 0usize;
        while let Some(constraint) = queued.pop_front() {
            let requirement = validate_constraint(&constraint)?;
            for candidate in provider.candidates(&constraint).await? {
                candidates_examined = candidates_examined.saturating_add(1);
                if candidates_examined > MAX_RESOLUTION_CANDIDATES_EXAMINED {
                    return Err(ModuleResolutionError::SnapshotTooLarge(format!(
                        "examined candidate count exceeds {MAX_RESOLUTION_CANDIDATES_EXAMINED}"
                    )));
                }
                if candidate.node.slug != constraint.slug {
                    diagnostics.push(ModuleResolutionConflict {
                        code: "INVALID_CANDIDATE".to_string(),
                        message: format!(
                            "Skipped module release candidate {} {} returned for dependency {}",
                            candidate.node.slug, candidate.node.version, constraint.slug
                        ),
                        involved_slugs: [constraint.slug.clone(), candidate.node.slug.clone()]
                            .into_iter()
                            .filter(|slug| !slug.trim().is_empty())
                            .collect::<BTreeSet<_>>()
                            .into_iter()
                            .collect(),
                    });
                    continue;
                }
                let version = match candidate_version(&candidate) {
                    Ok(version) => version,
                    Err(error) => {
                        diagnostics.push(candidate_diagnostic(&candidate, &error));
                        continue;
                    }
                };
                let eligible = match candidate_is_eligible(
                    &candidate,
                    &requirement,
                    request.scope,
                    &request.runtime_abi,
                    platform_version,
                    &version,
                ) {
                    Ok(eligible) => eligible,
                    Err(error) => {
                        diagnostics.push(candidate_diagnostic(&candidate, &error));
                        continue;
                    }
                };
                if !eligible {
                    continue;
                }
                if let Err(error) = validate_candidate(&candidate) {
                    diagnostics.push(candidate_diagnostic(&candidate, &error));
                    continue;
                }
                let release_key = (candidate.node.slug.clone(), version.clone());
                if rejected_releases.contains(&release_key) {
                    continue;
                }
                let candidates = releases.entry(candidate.node.slug.clone()).or_default();
                if let Some(existing) = candidates.get(&version) {
                    if existing != &candidate {
                        candidates.remove(&version);
                        candidates_accepted = candidates_accepted.saturating_sub(1);
                        diagnostics.push(ModuleResolutionConflict {
                            code: "DUPLICATE_RELEASE".to_string(),
                            message: format!(
                                "Skipped every release candidate for {} {version} because the provider returned conflicting content for one exact release",
                                candidate.node.slug
                            ),
                            involved_slugs: vec![candidate.node.slug.clone()],
                        });
                        rejected_releases.insert(release_key);
                    }
                } else {
                    if candidates_accepted >= MAX_RESOLUTION_SNAPSHOT_CANDIDATES {
                        return Err(ModuleResolutionError::SnapshotTooLarge(format!(
                            "accepted candidate count exceeds {MAX_RESOLUTION_SNAPSHOT_CANDIDATES}"
                        )));
                    }
                    for dependency in &candidate.dependencies {
                        enqueue_constraint(&mut queued, &mut requested, dependency)?;
                    }
                    candidates.insert(version, candidate);
                    candidates_accepted = candidates_accepted.saturating_add(1);
                }
            }
        }
        let root_dependencies = constraints_for(&releases, &request.root_dependencies)?;
        Ok(Self {
            releases,
            root_dependencies,
            diagnostics,
        })
    }

    fn candidate(&self, slug: &str, version: &Version) -> Option<&ModuleResolutionCandidate> {
        self.releases.get(slug)?.get(version)
    }
}

fn enqueue_constraint(
    queued: &mut VecDeque<ModuleDependencyConstraint>,
    requested: &mut BTreeSet<(String, String)>,
    constraint: &ModuleDependencyConstraint,
) -> Result<(), ModuleResolutionError> {
    let key = (
        constraint.slug.clone(),
        constraint.version_requirement.clone(),
    );
    if requested.insert(key) {
        if requested.len() > MAX_RESOLUTION_CONSTRAINTS {
            return Err(ModuleResolutionError::SnapshotTooLarge(format!(
                "requested constraint count exceeds {MAX_RESOLUTION_CONSTRAINTS}"
            )));
        }
        queued.push_back(constraint.clone());
    }
    Ok(())
}

impl DependencyProvider for ResolutionSnapshot {
    type P = String;
    type V = Version;
    type VS = Ranges<Version>;
    type Priority = Reverse<usize>;
    type M = String;
    type Err = Infallible;

    fn prioritize(
        &self,
        package: &Self::P,
        range: &Self::VS,
        _conflicts: &PackageResolutionStatistics,
    ) -> Self::Priority {
        Reverse(
            self.releases
                .get(package)
                .map(|versions| {
                    versions
                        .keys()
                        .filter(|version| range.contains(version))
                        .count()
                })
                .unwrap_or(0),
        )
    }

    fn choose_version(
        &self,
        package: &Self::P,
        range: &Self::VS,
    ) -> Result<Option<Self::V>, Self::Err> {
        Ok(if package == ROOT_PACKAGE {
            Some(ROOT_VERSION)
        } else {
            self.releases
                .get(package)
                .and_then(|versions| {
                    versions
                        .keys()
                        .rev()
                        .find(|version| range.contains(version))
                })
                .cloned()
        })
    }

    fn get_dependencies(
        &self,
        package: &Self::P,
        version: &Self::V,
    ) -> Result<Dependencies<Self::P, Self::VS, Self::M>, Self::Err> {
        if package == ROOT_PACKAGE && version == &ROOT_VERSION {
            return Ok(Dependencies::Available(self.root_dependencies.clone()));
        }
        // Candidate declarations are validated before snapshot insertion.
        // Project the canonical requirements onto the complete, immutable
        // candidate set rather than reconstructing SemVer comparator bounds.
        let dependencies = self
            .candidate(package, version)
            .map(|candidate| constraints_for(&self.releases, &candidate.dependencies))
            .transpose();
        Ok(match dependencies {
            Ok(Some(dependencies)) => Dependencies::Available(dependencies),
            Ok(None) => {
                Dependencies::Unavailable(format!("admitted release {package} {version} is absent"))
            }
            Err(error) => Dependencies::Unavailable(format!(
                "admitted release {package} {version} has unusable dependency constraints: {error}"
            )),
        })
    }
}

fn candidate_is_eligible(
    candidate: &ModuleResolutionCandidate,
    requirement: &VersionReq,
    scope: ModuleResolutionScope,
    runtime_abi: &str,
    platform_version: &Version,
    version: &Version,
) -> Result<bool, ModuleResolutionError> {
    let platform_compatibility =
        parse_module_version_requirement(&candidate.platform_compatibility).map_err(|_| {
            ModuleResolutionError::InvalidPlatformCompatibility(
                candidate.platform_compatibility.clone(),
            )
        })?;
    Ok(candidate.trusted
        && candidate.active
        && !candidate.yanked
        && !candidate.revoked
        && candidate.scope == scope
        && candidate.module_kind == ArtifactModuleKind::Optional
        && candidate.provider_kind == ModuleResolutionProviderKind::Artifact
        && candidate.runtime_abi == runtime_abi
        && platform_compatibility.matches(platform_version)
        && requirement.matches(version))
}

fn candidate_version(
    candidate: &ModuleResolutionCandidate,
) -> Result<Version, ModuleResolutionError> {
    let version = Version::parse(&candidate.node.version).map_err(|error| {
        ModuleResolutionError::InvalidCandidate(format!(
            "{} has invalid version: {error}",
            candidate.node.slug
        ))
    })?;
    if !version.pre.is_empty() {
        return Err(ModuleResolutionError::UnsupportedPrerelease(
            version.to_string(),
        ));
    }
    Ok(version)
}

fn validate_candidate(candidate: &ModuleResolutionCandidate) -> Result<(), ModuleResolutionError> {
    candidate
        .node
        .validate_identity()
        .map_err(|error| ModuleResolutionError::InvalidCandidate(error.to_string()))?;
    let declared = candidate
        .dependencies
        .iter()
        .map(|dependency| dependency.slug.as_str())
        .collect::<BTreeSet<_>>();
    let locked = candidate
        .node
        .dependencies
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    if declared.len() != candidate.dependencies.len()
        || locked.len() != candidate.node.dependencies.len()
        || declared != locked
    {
        return Err(ModuleResolutionError::InvalidCandidate(format!(
            "{} {} has inconsistent dependency metadata",
            candidate.node.slug, candidate.node.version
        )));
    }
    for dependency in &candidate.dependencies {
        if dependency.slug == candidate.node.slug {
            return Err(ModuleResolutionError::InvalidCandidate(format!(
                "{} {} depends on itself",
                candidate.node.slug, candidate.node.version
            )));
        }
        validate_constraint(dependency)?;
    }
    Ok(())
}

fn validate_constraint(
    constraint: &ModuleDependencyConstraint,
) -> Result<VersionReq, ModuleResolutionError> {
    if !rustok_api::is_valid_module_slug(&constraint.slug) {
        return Err(ModuleResolutionError::InvalidCandidate(
            "invalid dependency slug".into(),
        ));
    }
    let requirement =
        parse_module_version_requirement(&constraint.version_requirement).map_err(|_| {
            ModuleResolutionError::UnsupportedRequirement(constraint.version_requirement.clone())
        })?;
    if requirement
        .comparators
        .iter()
        .any(|comparator| !comparator.pre.is_empty())
    {
        return Err(ModuleResolutionError::UnsupportedPrerelease(
            constraint.version_requirement.clone(),
        ));
    }
    Ok(requirement)
}

fn constraints_for(
    releases: &BTreeMap<String, BTreeMap<Version, ModuleResolutionCandidate>>,
    dependencies: &[ModuleDependencyConstraint],
) -> Result<DependencyConstraints<String, Ranges<Version>>, ModuleResolutionError> {
    let mut merged = BTreeMap::<String, Ranges<Version>>::new();
    for dependency in dependencies {
        let requirement = validate_constraint(dependency)?;
        // PubGrub operates only on this finite release snapshot. SemVer
        // matching ignores build metadata, whereas Version's total ordering
        // distinguishes it. Project exact matching releases instead of
        // approximating requirements with independently maintained bounds.
        // This also handles valid requirements at the integer version limits.
        let range: Ranges<Version> = releases
            .get(&dependency.slug)
            .into_iter()
            .flat_map(|versions| versions.keys())
            .filter(|version| requirement.matches(version))
            .map(|version| (Included(version.clone()), Included(version.clone())))
            .collect();
        merged
            .entry(dependency.slug.clone())
            .and_modify(|existing| *existing = existing.intersection(&range))
            .or_insert(range);
    }
    Ok(merged.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ModuleDependencyLockNode;

    #[derive(Default)]
    struct Catalog(BTreeMap<String, Vec<ModuleResolutionCandidate>>);

    #[async_trait]
    impl ModuleResolutionProvider for Catalog {
        async fn candidates(
            &self,
            dependency: &ModuleDependencyConstraint,
        ) -> Result<Vec<ModuleResolutionCandidate>, ModuleResolutionError> {
            Ok(self.0.get(&dependency.slug).cloned().unwrap_or_default())
        }
    }

    fn candidate(
        slug: &str,
        version: &str,
        dependencies: &[(&str, &str)],
    ) -> ModuleResolutionCandidate {
        ModuleResolutionCandidate {
            node: ModuleDependencyLockNode {
                slug: slug.into(),
                version: version.into(),
                payload_digest: format!("sha256:{}", "a".repeat(64)),
                manifest_digest: format!("sha256:{}", "b".repeat(64)),
                dependencies: dependencies
                    .iter()
                    .map(|(slug, _)| (*slug).into())
                    .collect(),
            },
            runtime_abi: "v1".into(),
            platform_compatibility: "^1.0".into(),
            trusted: true,
            active: true,
            yanked: false,
            revoked: false,
            scope: ModuleResolutionScope::Platform,
            module_kind: ArtifactModuleKind::Optional,
            provider_kind: ModuleResolutionProviderKind::Artifact,
            dependencies: dependencies
                .iter()
                .map(|(slug, version_requirement)| ModuleDependencyConstraint {
                    slug: (*slug).into(),
                    version_requirement: (*version_requirement).into(),
                })
                .collect(),
        }
    }

    #[tokio::test]
    async fn pubgrub_selects_a_compatible_transitive_release() {
        let mut catalog = Catalog::default();
        catalog.0.insert(
            "app".into(),
            vec![candidate("app", "1.0.0", &[("base", "^2")])],
        );
        catalog.0.insert(
            "base".into(),
            vec![
                candidate("base", "1.5.0", &[]),
                candidate("base", "2.1.0", &[]),
            ],
        );
        let result = resolve_module_dependencies(
            &catalog,
            ModuleResolutionRequest {
                graph_revision: 9,
                runtime_abi: "v1".into(),
                platform_version: "1.2.3".into(),
                scope: ModuleResolutionScope::Platform,
                root_dependencies: vec![ModuleDependencyConstraint {
                    slug: "app".into(),
                    version_requirement: "^1".into(),
                }],
            },
        )
        .await
        .expect("resolution succeeds");
        assert_eq!(result.lock_graph.nodes.len(), 2);
        assert!(
            result
                .lock_graph
                .nodes
                .iter()
                .any(|node| node.version == "2.1.0")
        );
    }

    #[tokio::test]
    async fn resolution_conflict_has_a_stable_transport_contract() {
        let error = resolve_module_dependencies(
            &Catalog::default(),
            ModuleResolutionRequest {
                graph_revision: 1,
                runtime_abi: "v1".into(),
                platform_version: "1.2.3".into(),
                scope: ModuleResolutionScope::Platform,
                root_dependencies: vec![ModuleDependencyConstraint {
                    slug: "missing".into(),
                    version_requirement: "^1".into(),
                }],
            },
        )
        .await
        .expect_err("missing release must conflict");
        let conflict = error.conflict().expect("stable conflict data");
        assert_eq!(conflict.code, "DEPENDENCY_CONFLICT");
        assert_eq!(conflict.involved_slugs, vec!["missing"]);
        assert!(!conflict.message.contains("pubgrub"));
    }

    #[tokio::test]
    async fn provider_excludes_platform_incompatible_candidates_before_pubgrub() {
        let mut catalog = Catalog::default();
        let mut incompatible = candidate("platform_dep", "2.0.0", &[]);
        incompatible.platform_compatibility = "^2.0".into();
        catalog.0.insert(
            "platform_dep".into(),
            vec![incompatible, candidate("platform_dep", "1.0.0", &[])],
        );

        let result = resolve_module_dependencies(
            &catalog,
            ModuleResolutionRequest {
                graph_revision: 2,
                runtime_abi: "v1".into(),
                platform_version: "1.2.3".into(),
                scope: ModuleResolutionScope::Platform,
                root_dependencies: vec![ModuleDependencyConstraint {
                    slug: "platform_dep".into(),
                    version_requirement: ">=1".into(),
                }],
            },
        )
        .await
        .expect("compatible platform release is selected");

        assert_eq!(result.lock_graph.nodes.len(), 1);
        assert_eq!(result.lock_graph.nodes[0].version, "1.0.0");
    }

    #[tokio::test]
    async fn malformed_platform_facts_fail_closed() {
        let error = resolve_module_dependencies(
            &Catalog::default(),
            ModuleResolutionRequest {
                graph_revision: 3,
                runtime_abi: "v1".into(),
                platform_version: "not-semver".into(),
                scope: ModuleResolutionScope::Platform,
                root_dependencies: Vec::new(),
            },
        )
        .await
        .expect_err("invalid deployment platform version must fail closed");
        assert!(matches!(
            error,
            ModuleResolutionError::InvalidPlatformVersion(version) if version == "not-semver"
        ));

        let mut catalog = Catalog::default();
        let mut candidate = candidate("invalid_platform", "1.0.0", &[]);
        candidate.platform_compatibility = "not-a-range".into();
        catalog.0.insert("invalid_platform".into(), vec![candidate]);
        let error = resolve_module_dependencies(
            &catalog,
            ModuleResolutionRequest {
                graph_revision: 4,
                runtime_abi: "v1".into(),
                platform_version: "1.2.3".into(),
                scope: ModuleResolutionScope::Platform,
                root_dependencies: vec![ModuleDependencyConstraint {
                    slug: "invalid_platform".into(),
                    version_requirement: "^1".into(),
                }],
            },
        )
        .await
        .expect_err("a solve with only a malformed candidate must conflict");
        assert_eq!(
            error.conflict().map(|conflict| conflict.code.as_str()),
            Some("DEPENDENCY_CONFLICT")
        );
        assert!(error.diagnostics().iter().any(|diagnostic| {
            diagnostic.code == "INVALID_PLATFORM_COMPATIBILITY"
                && diagnostic.involved_slugs == vec!["invalid_platform"]
        }));
    }

    #[tokio::test]
    async fn malformed_candidate_is_skipped_for_a_valid_release() {
        let mut catalog = Catalog::default();
        let mut malformed = candidate("app", "2.0.0", &[]);
        malformed.platform_compatibility = "not-a-range".into();
        catalog.0.insert(
            "app".into(),
            vec![malformed, candidate("app", "1.0.0", &[])],
        );

        let result = resolve_module_dependencies(
            &catalog,
            ModuleResolutionRequest {
                graph_revision: 5,
                runtime_abi: "v1".into(),
                platform_version: "1.2.3".into(),
                scope: ModuleResolutionScope::Platform,
                root_dependencies: vec![ModuleDependencyConstraint {
                    slug: "app".into(),
                    version_requirement: ">=1".into(),
                }],
            },
        )
        .await
        .expect("valid release remains resolvable");

        assert_eq!(result.lock_graph.nodes.len(), 1);
        assert_eq!(result.lock_graph.nodes[0].version, "1.0.0");
        assert!(result.conflicts.iter().any(|diagnostic| {
            diagnostic.code == "INVALID_PLATFORM_COMPATIBILITY"
                && diagnostic.involved_slugs == vec!["app"]
        }));
    }

    fn request(constraints: &[(&str, &str)]) -> ModuleResolutionRequest {
        ModuleResolutionRequest {
            graph_revision: 1,
            runtime_abi: "v1".into(),
            platform_version: "1.2.3".into(),
            scope: ModuleResolutionScope::Platform,
            root_dependencies: constraints
                .iter()
                .map(|(slug, requirement)| ModuleDependencyConstraint {
                    slug: (*slug).into(),
                    version_requirement: (*requirement).into(),
                })
                .collect(),
        }
    }

    #[tokio::test]
    async fn exact_requirement_accepts_build_metadata_without_losing_release_identity() {
        let mut catalog = Catalog::default();
        catalog
            .0
            .insert("app".into(), vec![candidate("app", "1.0.0+build.1", &[])]);

        let result = resolve_module_dependencies(&catalog, request(&[("app", "=1.0.0")]))
            .await
            .expect("SemVer exact requirement ignores build metadata");
        assert_eq!(result.lock_graph.nodes[0].version, "1.0.0+build.1");
    }

    #[tokio::test]
    async fn transitive_exact_requirement_uses_the_same_semver_matching() {
        let mut catalog = Catalog::default();
        catalog.0.insert(
            "app".into(),
            vec![candidate("app", "1.0.0", &[("base", "=2.0.0")])],
        );
        catalog
            .0
            .insert("base".into(), vec![candidate("base", "2.0.0+release", &[])]);

        let result = resolve_module_dependencies(&catalog, request(&[("app", "*")]))
            .await
            .expect("transitive exact requirement ignores build metadata");
        assert_eq!(result.lock_graph.nodes.len(), 2);
        assert!(
            result
                .lock_graph
                .nodes
                .iter()
                .any(|node| node.slug == "base" && node.version == "2.0.0+release")
        );
    }

    #[tokio::test]
    async fn another_constraint_cannot_admit_a_version_outside_a_strict_requirement() {
        let mut catalog = Catalog::default();
        catalog
            .0
            .insert("app".into(), vec![candidate("app", "1.0.0+build.1", &[])]);

        let error = resolve_module_dependencies(
            &catalog,
            request(&[("app", ">=1.0.0"), ("app", ">1.0.0")]),
        )
        .await
        .expect_err("build metadata does not increase semantic version precedence");
        assert_eq!(
            error.conflict().map(|conflict| conflict.code.as_str()),
            Some("DEPENDENCY_CONFLICT")
        );
    }

    #[tokio::test]
    async fn valid_requirement_at_maximum_version_does_not_overflow() {
        let mut catalog = Catalog::default();
        catalog.0.insert(
            "app".into(),
            vec![candidate("app", "18446744073709551615.0.0", &[])],
        );

        let result =
            resolve_module_dependencies(&catalog, request(&[("app", "^18446744073709551615")]))
                .await
                .expect("valid SemVer constraint needs no synthetic successor number");
        assert_eq!(
            result.lock_graph.nodes[0].version,
            "18446744073709551615.0.0"
        );
    }

    #[tokio::test]
    async fn self_dependent_candidate_does_not_poison_valid_release() {
        let mut catalog = Catalog::default();
        catalog.0.insert(
            "app".into(),
            vec![
                candidate("app", "2.0.0", &[("app", "*")]),
                candidate("app", "1.0.0", &[]),
            ],
        );

        let result = resolve_module_dependencies(&catalog, request(&[("app", "*")]))
            .await
            .expect("malformed candidate must not poison the valid release");
        assert_eq!(result.lock_graph.nodes[0].version, "1.0.0");
        assert!(result.conflicts.iter().any(|diagnostic| {
            diagnostic.code == "INVALID_CANDIDATE" && diagnostic.involved_slugs == vec!["app"]
        }));
    }

    #[tokio::test]
    async fn malformed_digest_candidate_does_not_poison_valid_release() {
        let mut invalid = candidate("app", "2.0.0", &[]);
        invalid.node.manifest_digest = "latest".into();
        let mut catalog = Catalog::default();
        catalog
            .0
            .insert("app".into(), vec![invalid, candidate("app", "1.0.0", &[])]);

        let result = resolve_module_dependencies(&catalog, request(&[("app", "*")]))
            .await
            .expect("valid release remains resolvable");
        assert_eq!(result.lock_graph.nodes[0].version, "1.0.0");
        assert!(result.conflicts.iter().any(|diagnostic| {
            diagnostic.code == "INVALID_CANDIDATE" && diagnostic.involved_slugs == vec!["app"]
        }));
    }

    #[test]
    fn invalid_dependency_slug_is_rejected_before_catalog_access() {
        for slug in ["", " app", "App", "__rustok_module_root__", "a/b"] {
            let constraint = ModuleDependencyConstraint {
                slug: slug.into(),
                version_requirement: "*".into(),
            };
            assert!(matches!(
                validate_constraint(&constraint),
                Err(ModuleResolutionError::InvalidCandidate(_))
            ));
        }
    }

    #[test]
    fn empty_version_requirement_is_not_an_implicit_wildcard() {
        let constraint = ModuleDependencyConstraint {
            slug: "app".into(),
            version_requirement: String::new(),
        };
        assert!(matches!(
            validate_constraint(&constraint),
            Err(ModuleResolutionError::UnsupportedRequirement(requirement)) if requirement.is_empty()
        ));
    }

    #[test]
    fn solver_ranges_match_canonical_semver_across_admitted_versions() {
        let versions = [
            "0.0.0",
            "0.0.3",
            "0.0.4",
            "0.2.3",
            "0.2.9",
            "0.3.0",
            "0.5.0",
            "1.0.0",
            "1.0.0+build.1",
            "1.2.0",
            "1.2.99",
            "1.3.0",
            "2.0.0",
        ];
        let candidates: BTreeMap<_, _> = versions
            .iter()
            .map(|version| {
                (
                    Version::parse(version).unwrap(),
                    candidate("app", version, &[]),
                )
            })
            .collect();
        let releases = BTreeMap::from([("app".to_owned(), candidates)]);
        for raw in [
            "*",
            "^0",
            "^0.0",
            "^0.0.3",
            "^0.2.3",
            "~1.2",
            "1",
            "=1.0.0",
            ">1.0.0",
            "<=1.0.0",
            ">=1.0, <2",
        ] {
            let constraint = ModuleDependencyConstraint {
                slug: "app".into(),
                version_requirement: raw.into(),
            };
            let requirement = validate_constraint(&constraint).unwrap();
            let ranges = constraints_for(&releases, &[constraint]).unwrap();
            let (_, range) = ranges.into_iter().next().unwrap();
            for version in versions {
                let version = Version::parse(version).unwrap();
                assert_eq!(
                    range.contains(&version),
                    requirement.matches(&version),
                    "{raw} against {version}",
                );
            }
        }
    }

    #[test]
    fn constraint_queue_is_deduplicated_and_bounded_before_growth() {
        let mut queue = VecDeque::new();
        let mut requested = BTreeSet::new();
        for index in 0..MAX_RESOLUTION_CONSTRAINTS {
            let constraint = ModuleDependencyConstraint {
                slug: format!("module_{index}"),
                version_requirement: "*".into(),
            };
            enqueue_constraint(&mut queue, &mut requested, &constraint).unwrap();
            enqueue_constraint(&mut queue, &mut requested, &constraint).unwrap();
        }
        assert_eq!(queue.len(), MAX_RESOLUTION_CONSTRAINTS);
        let overflow = ModuleDependencyConstraint {
            slug: "overflow".into(),
            version_requirement: "*".into(),
        };
        assert!(matches!(
            enqueue_constraint(&mut queue, &mut requested, &overflow),
            Err(ModuleResolutionError::SnapshotTooLarge(_))
        ));
        assert_eq!(queue.len(), MAX_RESOLUTION_CONSTRAINTS);
    }
}
