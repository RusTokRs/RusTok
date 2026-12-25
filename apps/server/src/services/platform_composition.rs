use rustok_api::manifest_hash::{canonical_manifest_snapshot_json, hash_manifest_snapshot};
use rustok_api::module_composition::{ModuleDeploymentSurfaceView, ModuleDeploymentView};
use sea_orm::{ActiveEnum, DatabaseConnection, DatabaseTransaction, DbErr};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::modules::{
    DeploymentSurfaceContract, InstalledManifestModule, ManifestDiff, ManifestError,
    ManifestManager, ModulesManifest, NativePresetPreview, NativePresetPreviewError,
};
use rustok_api::{ModuleCompositionSnapshotView, PortError, StaticInstalledModuleView};
use rustok_build::build::Model as Build;
use rustok_build::{BuildEventPublisher, BuildRequest, BuildService};
use rustok_modules::{
    ModuleCommandContext, ModuleCompositionBuildAdmission, ModuleCompositionBuildEnqueueError,
    ModuleCompositionBuildEnqueueResult, ModuleCompositionBuildEnqueuer,
    ModuleCompositionBuildLease, ModuleCompositionError, ModuleCompositionOperation,
    ModuleCompositionSnapshot, ModuleCompositionUpdate, ModuleControlPlane, ModuleDefinitionError,
    ModulePresetSelection, SeaOrmModuleCompositionService, SharedStaticInstalledModuleReader,
    StaticInstalledModuleReader, StaticInstalledModuleReaderError,
};
use std::sync::Arc;

use super::server_runtime_context::ServerRuntimeContext;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlatformCompositionSnapshot {
    pub revision: i64,
    pub manifest_hash: String,
    pub manifest: ModulesManifest,
}

impl From<PlatformCompositionSnapshot> for ModuleCompositionSnapshotView {
    fn from(snapshot: PlatformCompositionSnapshot) -> Self {
        Self {
            revision: snapshot.revision,
        }
    }
}

#[derive(Debug, Error)]
pub enum PlatformCompositionError {
    #[error(transparent)]
    Owner(#[from] ModuleCompositionError),
    #[error(transparent)]
    Definition(#[from] ModuleDefinitionError),
    #[error(transparent)]
    Database(#[from] DbErr),
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error("Failed to serialize platform manifest: {0}")]
    Serialize(String),
    #[error("Failed to deserialize platform manifest: {0}")]
    Deserialize(String),
    #[error("module effective-policy resolution failed: {0}")]
    EffectivePolicy(String),
    #[error("Platform manifest revision conflict: expected {expected}, current {current}")]
    RevisionConflict { expected: i64, current: i64 },
}

#[derive(Debug, Error)]
pub enum PlatformCompositionBuildError {
    #[error(transparent)]
    Composition(#[from] PlatformCompositionError),
    #[error("Failed to enqueue build: {0}")]
    Build(String),
}

pub struct PlatformCompositionBuildResult {
    pub snapshot: PlatformCompositionSnapshot,
    pub build: Build,
    pub replayed: bool,
}

/// Host-authenticated intent to change the active platform-native module set.
/// The composition adapter obtains the durable snapshot, applies the static
/// manifest adapter, and delegates the revision-guarded write to the owner.
#[derive(Debug, Clone, Serialize)]
pub enum PlatformCompositionModuleChange {
    Install {
        module_slug: String,
        version: String,
    },
    Uninstall {
        module_slug: String,
    },
    Upgrade {
        module_slug: String,
        version: String,
    },
}

impl PlatformCompositionModuleChange {
    fn is_candidate(&self) -> bool {
        // No native membership mutation is allowed to fall back to replacing
        // the serving snapshot just because its requested root is unsupported.
        matches!(self, Self::Install { .. } | Self::Uninstall { .. })
    }

    fn apply_to_manifest(
        &self,
        manifest: &mut ModulesManifest,
    ) -> Result<(ManifestDiff, String), ManifestError> {
        let mut next = manifest.clone();
        let result = match self {
            Self::Install {
                module_slug,
                version,
            } => (
                ManifestManager::install_builtin_module(
                    &mut next,
                    module_slug,
                    Some(version.clone()),
                )?,
                format!("install module {module_slug}"),
            ),
            Self::Uninstall { module_slug } => (
                ManifestManager::uninstall_module(&mut next, module_slug)?,
                format!("uninstall module {module_slug}"),
            ),
            Self::Upgrade {
                module_slug,
                version,
            } => (
                ManifestManager::upgrade_module(&mut next, module_slug, version.clone())?,
                format!("upgrade module {module_slug}"),
            ),
        };
        if self.is_candidate() {
            ManifestManager::validate_native_membership_delta(manifest, &next)?;
        }
        *manifest = next;
        Ok(result)
    }
}

/// Review of one verified durable composition, not a write permit.
#[derive(Debug)]
pub struct PlatformPresetPreview {
    pub revision: i64,
    pub manifest_hash: String,
    pub preview: NativePresetPreview,
}

#[derive(Debug, Error)]
pub enum PlatformPresetPreviewError {
    #[error(transparent)]
    Composition(#[from] PlatformCompositionError),
    #[error(transparent)]
    Preview(#[from] NativePresetPreviewError),
}

impl PlatformPresetPreview {
    fn require_review(
        &self,
        expected_revision: i64,
        expected_manifest_hash: &str,
        expected_review_hash: &str,
    ) -> Result<(), PlatformPresetPreviewError> {
        if self.revision != expected_revision {
            return Err(PlatformCompositionError::RevisionConflict {
                expected: expected_revision,
                current: self.revision,
            }
            .into());
        }
        if self.manifest_hash != expected_manifest_hash
            || self.preview.review_hash != expected_review_hash
        {
            return Err(NativePresetPreviewError::StaleReview.into());
        }
        Ok(())
    }
}

pub(crate) struct PlatformCompositionDependencyPreview {
    pub revision: i64,
    pub impact: crate::modules::manifest::ModuleDependencyImpact,
    pub blocked_error: Option<ManifestError>,
}

fn validate_build_manifest(
    manifest: &ModulesManifest,
    registry: &rustok_core::ModuleRegistry,
    candidate: bool,
) -> Result<(), ManifestError> {
    ManifestManager::validate(manifest)?;
    ManifestManager::validate_deployment_selection(manifest)?;
    if candidate {
        ManifestManager::validate_candidate_build_selection(manifest)?;
    } else {
        ManifestManager::validate_with_registry(manifest, registry)?;
    }
    Ok(())
}

/// Context supplied by an authenticated host transport. It intentionally
/// carries no manifest or digest: those are derived by the platform adapter
/// and composition owner respectively.
#[derive(Debug, Clone)]
pub struct PlatformCompositionModuleMutation {
    pub context: ModuleCommandContext,
    pub expected_revision: i64,
    pub change: PlatformCompositionModuleChange,
}

/// Trusted host intent after an operator has reviewed the exact additive
/// selection. The caller must enforce the same platform build/module
/// management authorization as for native membership changes. This is not
/// an HTTP/GraphQL input type and cannot carry a client-supplied manifest.
#[derive(Debug, Clone)]
pub struct PlatformPresetMutation {
    pub context: ModuleCommandContext,
    pub expected_revision: i64,
    pub expected_manifest_hash: String,
    pub expected_review_hash: String,
    pub selection: ModulePresetSelection,
}

#[derive(Debug, Error)]
pub enum PlatformPresetConfirmationError {
    #[error(transparent)]
    Review(#[from] PlatformPresetPreviewError),
    #[error(transparent)]
    Build(#[from] PlatformCompositionBuildError),
    #[error("the reviewed preset selection has no missing modules")]
    NoAdditions,
    #[error(transparent)]
    Blocked(#[from] ManifestError),
}

impl PlatformPresetConfirmationError {
    fn receipt_failure(&self) -> PortError {
        match self {
            Self::Review(PlatformPresetPreviewError::Composition(error)) => {
                composition_failure(error)
            }
            Self::Review(PlatformPresetPreviewError::Preview(
                NativePresetPreviewError::StaleReview,
            )) => PortError::conflict("modules.composition_stale_preset_review", self.to_string()),
            Self::Review(PlatformPresetPreviewError::Preview(
                NativePresetPreviewError::PackageChanged(_)
                | NativePresetPreviewError::Manifest(ManifestError::ModulePackageRead { .. }),
            )) => PortError::unavailable("modules.composition_unavailable", self.to_string()),
            Self::Review(PlatformPresetPreviewError::Preview(
                NativePresetPreviewError::ReviewHash(_),
            )) => PortError::invariant_violation("modules.composition_invariant", self.to_string()),
            Self::Build(error) => composition_operation_failure(error),
            Self::NoAdditions
            | Self::Blocked(_)
            | Self::Review(PlatformPresetPreviewError::Preview(_)) => {
                PortError::validation("modules.composition_invalid_mutation", self.to_string())
            }
        }
    }
}

pub struct PlatformCompositionBuildService;

pub struct PlatformCompositionBuildCommand {
    pub context: ModuleCommandContext,
    pub expected_revision: i64,
    pub manifest: ModulesManifest,
    pub manifest_diff: ManifestDiff,
    pub reason: String,
}

#[derive(Serialize)]
struct PlatformCompositionBuildReceiptRequest<'a> {
    context: &'a ModuleCommandContext,
    expected_revision: i64,
    manifest: &'a ModulesManifest,
    manifest_changes: &'a [String],
    reason: &'a str,
}

struct ServerCompositionBuildEnqueuer {
    candidate_base_hash: Option<String>,
    manifest: ModulesManifest,
    manifest_diff: ManifestDiff,
    requested_by: String,
    reason: String,
}

#[async_trait::async_trait]
impl ModuleCompositionBuildEnqueuer for ServerCompositionBuildEnqueuer {
    type Output = Build;

    async fn enqueue(
        &self,
        transaction: &DatabaseTransaction,
        snapshot: &ModuleCompositionSnapshot,
    ) -> Result<Self::Output, ModuleCompositionBuildEnqueueError> {
        let binding = self.candidate_base_hash.as_ref().map(|base_manifest_hash| {
            rustok_build::BuildCandidateBinding {
                base_revision: snapshot.revision,
                base_manifest_hash: base_manifest_hash.clone(),
                target_manifest_hash: snapshot.manifest_hash.clone(),
            }
        });
        let request = BuildRequest {
            manifest_ref: binding.as_ref().map_or_else(
                || format!("platform_state:{}", snapshot.revision),
                |binding| binding.manifest_ref(),
            ),
            manifest_revision: snapshot.revision,
            manifest_snapshot: snapshot.manifest.clone(),
            artifact_identity: snapshot.manifest_hash.clone(),
            requested_by: self.requested_by.clone(),
            reason: Some(self.reason.clone()),
            modules_delta: self.manifest_diff.summary(),
            modules: ManifestManager::build_modules(&self.manifest),
            profile: ManifestManager::deployment_profile(&self.manifest),
            execution_plan: ManifestManager::build_execution_plan(&self.manifest),
        };
        let (build, _created) = if let Some(binding) = binding {
            BuildService::request_candidate_on_connection(transaction, request, binding).await
        } else {
            BuildService::request_build_on_connection(transaction, request).await
        }
        .map_err(|error| ModuleCompositionBuildEnqueueError::Store(error.to_string()))?;
        Ok(build)
    }
}

pub struct PlatformCompositionService;

/// Server adapter that exposes the active static composition through the
/// owner-owned browser-safe installed-module port.
#[derive(Clone)]
pub struct ServerStaticInstalledModuleReader {
    db: DatabaseConnection,
}

impl ServerStaticInstalledModuleReader {
    pub fn shared(db: DatabaseConnection) -> SharedStaticInstalledModuleReader {
        SharedStaticInstalledModuleReader(Arc::new(Self { db }))
    }
}

#[async_trait::async_trait]
impl StaticInstalledModuleReader for ServerStaticInstalledModuleReader {
    async fn list(
        &self,
    ) -> Result<Vec<StaticInstalledModuleView>, StaticInstalledModuleReaderError> {
        PlatformCompositionService::installed_modules(&self.db)
            .await
            .map_err(|error| {
                tracing::error!(
                    error = %error,
                    "failed to resolve the static installed-module projection"
                );
                StaticInstalledModuleReaderError::Unavailable
            })
    }
}

impl PlatformCompositionService {
    pub async fn active_snapshot(
        db: &DatabaseConnection,
    ) -> Result<PlatformCompositionSnapshot, PlatformCompositionError> {
        Self::snapshot_from_owner(Self::active_owner_snapshot(db).await?)
    }

    /// Resolve the verified owner snapshot before adapting the manifest.
    /// Serving policy retains this exact revision, not a second manifest read.
    pub(super) async fn active_owner_snapshot(
        db: &DatabaseConnection,
    ) -> Result<ModuleCompositionSnapshot, PlatformCompositionError> {
        let owner = ModuleControlPlane::new(db.clone()).composition();
        let snapshot = match owner.active_snapshot().await {
            Ok(snapshot) => snapshot,
            Err(ModuleCompositionError::MissingActiveComposition) => {
                let bootstrap = Self::bootstrap_manifest()?;
                ManifestManager::validate(&bootstrap)?;
                ManifestManager::validate_with_registry(
                    &bootstrap,
                    &crate::modules::build_registry(),
                )?;
                let bootstrap_json = Self::manifest_snapshot_json(&bootstrap)?;
                owner
                    .ensure_active_snapshot(&bootstrap_json, "bootstrap")
                    .await?
            }
            Err(error) => return Err(error.into()),
        };
        Ok(snapshot)
    }

    pub async fn active_manifest(
        db: &DatabaseConnection,
    ) -> Result<ModulesManifest, PlatformCompositionError> {
        Ok(Self::active_snapshot(db).await?.manifest)
    }

    /// Returns the bounded browser-safe composition projection after the host
    /// has ensured the owner snapshot is initialized.
    pub async fn active_snapshot_view(
        db: &DatabaseConnection,
    ) -> Result<ModuleCompositionSnapshotView, PlatformCompositionError> {
        Self::active_snapshot(db).await.map(Into::into)
    }

    /// Read-only topology indication. Never initializes a missing composition.
    pub async fn deployment_view(
        db: &DatabaseConnection,
        runtime: Option<&ServerRuntimeContext>,
    ) -> Result<Option<ModuleDeploymentView>, PlatformCompositionError> {
        let owner = ModuleControlPlane::new(db.clone()).composition();
        let snapshot = match owner.active_snapshot().await {
            Ok(snapshot) => Self::snapshot_from_owner(snapshot)?,
            Err(ModuleCompositionError::MissingActiveComposition) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let host = runtime.and_then(|runtime| {
            runtime
                .shared_get::<DeploymentSurfaceContract>()
                .map(|surfaces| {
                    (
                        runtime.settings().runtime.host_mode.as_str().to_owned(),
                        surfaces,
                    )
                })
        });
        Ok(Some(deployment_view(snapshot, host)))
    }

    /// Read an existing verified owner snapshot without bootstrapping.
    pub async fn preview_additive_presets(
        db: &DatabaseConnection,
        registry: &rustok_core::ModuleRegistry,
        selection: &ModulePresetSelection,
    ) -> Result<PlatformPresetPreview, PlatformPresetPreviewError> {
        let owner = ModuleControlPlane::new(db.clone()).composition();
        let snapshot = Self::snapshot_from_owner(
            owner
                .active_snapshot()
                .await
                .map_err(PlatformCompositionError::from)?,
        )?;
        Self::preview_additive_snapshot(&snapshot, registry, selection)
    }

    fn preview_additive_snapshot(
        snapshot: &PlatformCompositionSnapshot,
        registry: &rustok_core::ModuleRegistry,
        selection: &ModulePresetSelection,
    ) -> Result<PlatformPresetPreview, PlatformPresetPreviewError> {
        ManifestManager::validate_with_registry(&snapshot.manifest, registry)
            .map_err(PlatformCompositionError::from)?;
        let preview = ManifestManager::preview_additive_presets(&snapshot.manifest, selection)?;
        Ok(PlatformPresetPreview {
            revision: snapshot.revision,
            manifest_hash: snapshot.manifest_hash.clone(),
            preview,
        })
    }

    /// Read-only recheck. Candidate admission consumes these identities
    /// under the existing owner fence.
    pub async fn recheck_additive_preset_review(
        db: &DatabaseConnection,
        registry: &rustok_core::ModuleRegistry,
        selection: &ModulePresetSelection,
        expected_revision: i64,
        expected_manifest_hash: &str,
        expected_review_hash: &str,
    ) -> Result<PlatformPresetPreview, PlatformPresetPreviewError> {
        let current = Self::preview_additive_presets(db, registry, selection).await?;
        current.require_review(
            expected_revision,
            expected_manifest_hash,
            expected_review_hash,
        )?;
        Ok(current)
    }

    /// Compute the plan against one existing owner revision without bootstrapping,
    /// enqueuing a build, or changing the installed set.
    pub(crate) async fn dependency_preview(
        db: &DatabaseConnection,
        registry: &rustok_core::ModuleRegistry,
        change: &PlatformCompositionModuleChange,
    ) -> Result<PlatformCompositionDependencyPreview, PlatformCompositionError> {
        let owner = ModuleControlPlane::new(db.clone()).composition();
        let snapshot = Self::snapshot_from_owner(owner.active_snapshot().await?)?;
        if change.is_candidate() {
            ManifestManager::validate_with_registry(&snapshot.manifest, registry)?;
        }
        let mut target = snapshot.manifest;
        let impact = match change {
            PlatformCompositionModuleChange::Install { module_slug, .. } => {
                ManifestManager::preview_install_dependencies(&target, module_slug)?
            }
            PlatformCompositionModuleChange::Uninstall { module_slug } => {
                ManifestManager::preview_uninstall_dependencies(&target, module_slug)?
            }
            PlatformCompositionModuleChange::Upgrade { .. } => {
                // Upgrades use their own lifecycle; this preview is only for membership changes.
                return Err(ManifestError::InvalidBuildSurface(
                    "Dependency preview expects an install or uninstall".to_owned(),
                )
                .into());
            }
        };
        let blocked_error = if impact.blocking_dependents.is_empty() {
            change
                .apply_to_manifest(&mut target)
                .and_then(|_| validate_build_manifest(&target, registry, change.is_candidate()))
                .err()
        } else {
            None
        };
        Ok(PlatformCompositionDependencyPreview {
            revision: snapshot.revision,
            impact,
            blocked_error,
        })
    }

    /// Returns the installed platform-native module projection from the
    /// durable active composition. GraphQL and native transports must not
    /// inspect the manifest directly.
    pub async fn installed_modules(
        db: &DatabaseConnection,
    ) -> Result<Vec<StaticInstalledModuleView>, PlatformCompositionError> {
        let manifest = Self::active_manifest(db).await?;
        Ok(ManifestManager::installed_modules(&manifest)
            .into_iter()
            .map(static_installed_module_view)
            .collect())
    }

    pub fn manifest_snapshot_json(
        manifest: &ModulesManifest,
    ) -> Result<serde_json::Value, PlatformCompositionError> {
        canonical_manifest_snapshot_json(manifest)
            .map_err(|err| PlatformCompositionError::Serialize(err.to_string()))
    }

    pub fn manifest_hash(manifest: &ModulesManifest) -> Result<String, PlatformCompositionError> {
        Ok(hash_manifest_snapshot(&Self::manifest_snapshot_json(
            manifest,
        )?))
    }

    pub(super) fn snapshot_from_owner(
        snapshot: ModuleCompositionSnapshot,
    ) -> Result<PlatformCompositionSnapshot, PlatformCompositionError> {
        let manifest = serde_json::from_value(snapshot.manifest)
            .map_err(|err| PlatformCompositionError::Deserialize(err.to_string()))?;
        Ok(PlatformCompositionSnapshot {
            revision: snapshot.revision,
            manifest_hash: snapshot.manifest_hash,
            manifest,
        })
    }

    fn bootstrap_manifest() -> Result<ModulesManifest, PlatformCompositionError> {
        Self::read_bootstrap_manifest(
            &ManifestManager::manifest_path(),
            std::env::var_os("RUSTOK_MODULES_MANIFEST").is_some(),
        )
    }

    fn read_bootstrap_manifest(
        path: &std::path::Path,
        explicit: bool,
    ) -> Result<ModulesManifest, PlatformCompositionError> {
        let raw = match std::fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(error) if !explicit && error.kind() == std::io::ErrorKind::NotFound => {
                return toml::from_str(include_str!("../../../../modules.toml")).map_err(|error| {
                    ManifestError::Parse {
                        path: "embedded modules.toml".into(),
                        error: error.to_string(),
                    }
                    .into()
                });
            }
            Err(error) => {
                return Err(ManifestError::Read {
                    path: path.display().to_string(),
                    error: error.to_string(),
                }
                .into());
            }
        };
        toml::from_str(&raw).map_err(|error| {
            ManifestError::Parse {
                path: path.display().to_string(),
                error: error.to_string(),
            }
            .into()
        })
    }
}

fn deployment_view(
    snapshot: PlatformCompositionSnapshot,
    host: Option<(String, DeploymentSurfaceContract)>,
) -> ModuleDeploymentView {
    let (host_mode, host_profile, embedded_admin, embedded_storefront) =
        host.map_or((None, None, None, None), |(mode, surfaces)| {
            (
                Some(mode),
                Some(surfaces.profile.to_value()),
                Some(surfaces.embed_admin),
                Some(surfaces.embed_storefront),
            )
        });
    let configured_profile = ManifestManager::deployment_profile(&snapshot.manifest).to_value();
    let build = snapshot.manifest.build;
    let embed_storefront = build.server.embed_storefront;
    ModuleDeploymentView {
        composition_revision: snapshot.revision,
        host_mode,
        host_profile,
        configured_profile,
        embedded_admin,
        embedded_storefront,
        admin: deployment_surface(
            "admin".to_owned(),
            &build.admin.stack,
            &build.admin.public_url,
            !build.server.embed_admin && !build.admin.stack.is_empty(),
        ),
        storefronts: build
            .storefront
            .into_iter()
            .map(|storefront| {
                let standalone =
                    rustok_modules::is_standalone_storefront(embed_storefront, &storefront.stack);
                deployment_surface(
                    storefront.id,
                    &storefront.stack,
                    &storefront.public_url,
                    standalone,
                )
            })
            .collect(),
    }
}

fn deployment_surface(
    id: String,
    stack: &str,
    public_url: &str,
    configured_standalone: bool,
) -> ModuleDeploymentSurfaceView {
    let stack = match stack.trim().to_ascii_lowercase().as_str() {
        "leptos" => Some("Leptos".to_owned()),
        "next" => Some("Next.js".to_owned()),
        _ => None,
    };
    let public_origin = url::Url::parse(public_url.trim()).ok().and_then(|url| {
        (matches!(url.scheme(), "http" | "https")
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none())
        .then(|| url.origin().ascii_serialization())
    });
    ModuleDeploymentSurfaceView {
        id,
        stack,
        public_origin,
        configured_standalone,
    }
}

fn static_installed_module_view(module: InstalledManifestModule) -> StaticInstalledModuleView {
    StaticInstalledModuleView {
        slug: module.slug,
        source: module.source,
        crate_name: module.crate_name,
        version: module.version,
        required: module.required,
        dependencies: module.depends_on,
    }
}

impl PlatformCompositionBuildService {
    /// Confirm a reviewed additive selection as one immutable build candidate.
    /// The existing owner receipt is admitted before re-reading the base so
    /// exact terminal retries replay even after deployment changes. A new
    /// request cannot bypass the active revision/hash or candidate policy.
    pub async fn apply_preset_mutation_and_request_build(
        db: &DatabaseConnection,
        event_publisher: Arc<dyn BuildEventPublisher>,
        registry: &rustok_core::ModuleRegistry,
        mutation: PlatformPresetMutation,
    ) -> Result<PlatformCompositionBuildResult, PlatformPresetConfirmationError> {
        let operation = ModuleCompositionOperation {
            context: mutation.context.clone(),
            expected_revision: mutation.expected_revision,
        };
        // Owner binds actor and revision; bind operation kind, exact reviewed
        // hashes and selection as well. Never bind mutable trace metadata.
        let request = (
            "additive_preset_v1",
            &mutation.expected_manifest_hash,
            &mutation.expected_review_hash,
            &mutation.selection,
        );
        let owner = ModuleControlPlane::new(db.clone()).composition();
        let lease = match owner
            .admit_build_operation::<Build, _>(&operation, &request)
            .await
            .map_err(PlatformCompositionError::from)
            .map_err(PlatformCompositionBuildError::from)?
        {
            ModuleCompositionBuildAdmission::Replay(result) => {
                return Ok(Self::finalize_build_request(event_publisher, result).await?);
            }
            ModuleCompositionBuildAdmission::Run(lease) => lease,
        };

        let prepared = async {
            let snapshot = PlatformCompositionService::snapshot_from_owner(
                owner
                    .active_snapshot()
                    .await
                    .map_err(PlatformCompositionError::from)
                    .map_err(PlatformPresetPreviewError::from)?,
            )
            .map_err(PlatformPresetPreviewError::from)?;
            // Reject stale base before package reads or candidate planning.
            if snapshot.revision != mutation.expected_revision {
                return Err(PlatformPresetPreviewError::Composition(
                    PlatformCompositionError::RevisionConflict {
                        expected: mutation.expected_revision,
                        current: snapshot.revision,
                    },
                )
                .into());
            }
            if snapshot.manifest_hash != mutation.expected_manifest_hash {
                return Err(PlatformPresetPreviewError::Preview(
                    NativePresetPreviewError::StaleReview,
                )
                .into());
            }
            let reviewed = PlatformCompositionService::preview_additive_snapshot(
                &snapshot,
                registry,
                &mutation.selection,
            )?;
            reviewed.require_review(
                mutation.expected_revision,
                &mutation.expected_manifest_hash,
                &mutation.expected_review_hash,
            )?;
            Self::prepare_preset_candidate(snapshot, reviewed.preview, mutation.context)
        }
        .await;

        let (command, base_hash) = match prepared {
            Ok(command) => command,
            Err(error) => {
                owner
                    .fail_build_operation(lease, &error.receipt_failure())
                    .await
                    .map_err(PlatformCompositionError::from)
                    .map_err(PlatformCompositionBuildError::from)?;
                return Err(error);
            }
        };
        // Always use the candidate branch: a preset must never replace the
        // serving composition merely because its build has been queued.
        Ok(Self::run_admitted_build(
            event_publisher,
            registry,
            &owner,
            lease,
            command,
            Some(base_hash),
        )
        .await?)
    }

    fn prepare_preset_candidate(
        snapshot: PlatformCompositionSnapshot,
        preview: NativePresetPreview,
        context: ModuleCommandContext,
    ) -> Result<(PlatformCompositionBuildCommand, String), PlatformPresetConfirmationError> {
        if preview.added_modules.is_empty() {
            return Err(PlatformPresetConfirmationError::NoAdditions);
        }
        if let Some(blocker) = preview.build_blocker {
            return Err(blocker.into());
        }
        let mut manifest_diff = ManifestDiff::default();
        for slug in &preview.added_modules {
            let spec = preview
                .modules
                .get(slug)
                .ok_or_else(|| ManifestError::UnknownModule(slug.clone()))?;
            manifest_diff
                .changes
                .extend(ManifestDiff::added(slug, spec.version.as_deref()).changes);
        }
        let mut manifest = snapshot.manifest;
        // Exact membership from the trusted recalculation, not from a client.
        // Keep all base settings, defaults and build topology unchanged.
        manifest.modules = preview.modules.into_iter().collect();
        Ok((
            PlatformCompositionBuildCommand {
                context,
                expected_revision: snapshot.revision,
                manifest,
                manifest_diff,
                reason: "install reviewed module preset selection".to_owned(),
            },
            snapshot.manifest_hash,
        ))
    }

    /// Adapts a native module mutation and enqueues its build. Managed native
    /// membership changes prepare a candidate without mutating the serving composition.
    pub async fn apply_module_mutation_and_request_build(
        db: &DatabaseConnection,
        event_publisher: std::sync::Arc<dyn BuildEventPublisher>,
        registry: &rustok_core::ModuleRegistry,
        mutation: PlatformCompositionModuleMutation,
    ) -> Result<PlatformCompositionBuildResult, PlatformCompositionBuildError> {
        let operation = ModuleCompositionOperation {
            context: mutation.context.clone(),
            expected_revision: mutation.expected_revision,
        };
        let owner = ModuleControlPlane::new(db.clone()).composition();
        let lease = match owner
            .admit_build_operation::<Build, _>(&operation, &mutation.change)
            .await
            .map_err(PlatformCompositionError::from)?
        {
            ModuleCompositionBuildAdmission::Replay(result) => {
                return Self::finalize_build_request(event_publisher, result).await;
            }
            ModuleCompositionBuildAdmission::Run(lease) => lease,
        };

        let candidate = mutation.change.is_candidate();
        let (command, base_manifest_hash) =
            match Self::adapt_module_mutation(&owner, registry, mutation).await {
                Ok(command) => command,
                Err(error) => return Self::fail_admitted_operation(&owner, lease, error).await,
            };
        Self::run_admitted_build(
            event_publisher,
            registry,
            &owner,
            lease,
            command,
            candidate.then_some(base_manifest_hash),
        )
        .await
    }

    #[tracing::instrument(
        skip(db, event_publisher, registry, command),
        fields(expected_revision = %command.expected_revision, reason = %command.reason),
        err
    )]
    pub async fn update_manifest_and_request_build(
        db: &DatabaseConnection,
        event_publisher: std::sync::Arc<dyn BuildEventPublisher>,
        registry: &rustok_core::ModuleRegistry,
        command: PlatformCompositionBuildCommand,
    ) -> Result<PlatformCompositionBuildResult, PlatformCompositionBuildError> {
        let operation = ModuleCompositionOperation {
            context: command.context.clone(),
            expected_revision: command.expected_revision,
        };
        let receipt_request = PlatformCompositionBuildReceiptRequest {
            context: &command.context,
            expected_revision: command.expected_revision,
            manifest: &command.manifest,
            manifest_changes: &command.manifest_diff.changes,
            reason: &command.reason,
        };
        let owner = ModuleControlPlane::new(db.clone()).composition();
        let lease = match owner
            .admit_build_operation::<Build, _>(&operation, &receipt_request)
            .await
            .map_err(PlatformCompositionError::from)?
        {
            ModuleCompositionBuildAdmission::Replay(result) => {
                return Self::finalize_build_request(event_publisher, result).await;
            }
            ModuleCompositionBuildAdmission::Run(lease) => lease,
        };
        Self::run_admitted_build(event_publisher, registry, &owner, lease, command, None).await
    }

    async fn adapt_module_mutation(
        owner: &SeaOrmModuleCompositionService,
        registry: &rustok_core::ModuleRegistry,
        mutation: PlatformCompositionModuleMutation,
    ) -> Result<(PlatformCompositionBuildCommand, String), PlatformCompositionBuildError> {
        // Match the read-only preview: an operator command must not bootstrap
        // a missing serving composition as a side effect of a failed request.
        let snapshot = PlatformCompositionService::snapshot_from_owner(
            owner
                .active_snapshot()
                .await
                .map_err(PlatformCompositionError::from)?,
        )?;
        if snapshot.revision != mutation.expected_revision {
            return Err(PlatformCompositionError::RevisionConflict {
                expected: mutation.expected_revision,
                current: snapshot.revision,
            }
            .into());
        }
        if mutation.change.is_candidate() {
            ManifestManager::validate_with_registry(&snapshot.manifest, registry)
                .map_err(PlatformCompositionError::from)?;
        }
        let base_manifest_hash = snapshot.manifest_hash;
        let mut manifest = snapshot.manifest;
        let (manifest_diff, reason) = mutation
            .change
            .apply_to_manifest(&mut manifest)
            .map_err(PlatformCompositionError::from)?;
        Ok((
            PlatformCompositionBuildCommand {
                context: mutation.context,
                expected_revision: mutation.expected_revision,
                manifest,
                manifest_diff,
                reason,
            },
            base_manifest_hash,
        ))
    }

    async fn run_admitted_build(
        event_publisher: std::sync::Arc<dyn BuildEventPublisher>,
        registry: &rustok_core::ModuleRegistry,
        owner: &SeaOrmModuleCompositionService,
        lease: ModuleCompositionBuildLease,
        command: PlatformCompositionBuildCommand,
        candidate_base_hash: Option<String>,
    ) -> Result<PlatformCompositionBuildResult, PlatformCompositionBuildError> {
        let PlatformCompositionBuildCommand {
            context,
            expected_revision,
            manifest,
            manifest_diff,
            reason,
        } = command;
        let prepared = async {
            validate_build_manifest(&manifest, registry, candidate_base_hash.is_some())?;
            if candidate_base_hash.is_none() {
                let base = PlatformCompositionService::snapshot_from_owner(
                    owner
                        .active_snapshot()
                        .await
                        .map_err(PlatformCompositionError::from)?,
                )?;
                if base.revision != expected_revision {
                    return Err(PlatformCompositionError::Owner(
                        ModuleCompositionError::RevisionConflict {
                            expected: expected_revision,
                            current: base.revision,
                        },
                    ));
                }
                // The raw manifest/build adapter and version-only upgrades
                // cannot be used to bypass the reviewed membership path.
                // The owner's subsequent revision CAS fences this read.
                if base.manifest.modules.len() != manifest.modules.len()
                    || !manifest
                        .modules
                        .keys()
                        .all(|slug| base.manifest.modules.contains_key(slug))
                {
                    return Err(ManifestError::InvalidBuildSurface(
                        "Native membership changes require a reviewed candidate build".to_owned(),
                    )
                    .into());
                }
            }
            PlatformCompositionService::manifest_snapshot_json(&manifest)
        }
        .await;
        let manifest_json = match prepared {
            Ok(manifest_json) => manifest_json,
            Err(error) => {
                return Self::fail_admitted_operation(owner, lease, error.into()).await;
            }
        };
        let enqueuer = ServerCompositionBuildEnqueuer {
            candidate_base_hash,
            manifest,
            manifest_diff,
            requested_by: context.actor_id.to_string(),
            reason,
        };
        let update = ModuleCompositionUpdate {
            operation: ModuleCompositionOperation {
                context,
                expected_revision,
            },
            manifest: manifest_json,
        };
        let owner_result = if let Some(base_hash) = enqueuer.candidate_base_hash.as_deref() {
            owner
                .enqueue_candidate_build(update, base_hash, &enqueuer, lease)
                .await
        } else {
            owner
                .replace_active_snapshot_and_enqueue(update, &enqueuer, lease)
                .await
        }
        .map_err(PlatformCompositionError::from)?;
        Self::finalize_build_request(event_publisher, owner_result).await
    }

    async fn finalize_build_request(
        event_publisher: std::sync::Arc<dyn BuildEventPublisher>,
        owner_result: ModuleCompositionBuildEnqueueResult<Build>,
    ) -> Result<PlatformCompositionBuildResult, PlatformCompositionBuildError> {
        let result = PlatformCompositionBuildResult {
            snapshot: PlatformCompositionService::snapshot_from_owner(owner_result.snapshot)?,
            build: owner_result.output,
            replayed: owner_result.replayed,
        };
        // Build persistence is owner-transactional, while hub and bus delivery
        // are intentionally at-least-once notifications. Re-emitting on a
        // terminal replay repairs a prior post-commit delivery failure without
        // queueing another immutable build record.
        event_publisher
            .publish(rustok_build::BuildEvent::BuildRequested {
                build_id: result.build.id,
                requested_by: result.build.requested_by.clone(),
            })
            .await
            .map_err(|error| PlatformCompositionBuildError::Build(error.to_string()))?;
        Ok(result)
    }

    async fn fail_admitted_operation(
        owner: &SeaOrmModuleCompositionService,
        lease: ModuleCompositionBuildLease,
        error: PlatformCompositionBuildError,
    ) -> Result<PlatformCompositionBuildResult, PlatformCompositionBuildError> {
        let terminal_error = composition_operation_failure(&error);
        owner
            .fail_build_operation(lease, &terminal_error)
            .await
            .map_err(PlatformCompositionError::from)?;
        Err(error)
    }
}

fn composition_operation_failure(error: &PlatformCompositionBuildError) -> PortError {
    match error {
        PlatformCompositionBuildError::Composition(error) => composition_failure(error),
        PlatformCompositionBuildError::Build(_) => {
            PortError::unavailable("modules.composition_unavailable", error.to_string())
        }
    }
}

fn composition_failure(error: &PlatformCompositionError) -> PortError {
    match error {
        PlatformCompositionError::Manifest(_) | PlatformCompositionError::Definition(_) => {
            PortError::validation("modules.composition_invalid_mutation", error.to_string())
        }
        PlatformCompositionError::RevisionConflict { .. } => {
            PortError::conflict("modules.composition_revision_conflict", error.to_string())
        }
        PlatformCompositionError::Database(_)
        | PlatformCompositionError::EffectivePolicy(_)
        | PlatformCompositionError::Owner(_) => {
            PortError::unavailable("modules.composition_unavailable", error.to_string())
        }
        PlatformCompositionError::Serialize(_) | PlatformCompositionError::Deserialize(_) => {
            PortError::invariant_violation("modules.composition_invariant", error.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn bootstrap_only_falls_back_when_the_implicit_default_is_missing() {
        let directory = tempfile::tempdir().unwrap();
        let manifest = directory.path().join("modules.toml");
        assert!(
            super::PlatformCompositionService::read_bootstrap_manifest(&manifest, false).is_ok()
        );
        assert!(matches!(
            super::PlatformCompositionService::read_bootstrap_manifest(&manifest, true),
            Err(super::PlatformCompositionError::Manifest(
                super::ManifestError::Read { .. }
            ))
        ));
        std::fs::write(&manifest, "[invalid").unwrap();
        assert!(matches!(
            super::PlatformCompositionService::read_bootstrap_manifest(&manifest, false),
            Err(super::PlatformCompositionError::Manifest(
                super::ManifestError::Parse { .. }
            ))
        ));
    }

    use super::static_installed_module_view;
    use crate::modules::InstalledManifestModule;
    use rustok_api::manifest_hash::hash_manifest_snapshot;

    #[tokio::test]
    async fn deployment_view_does_not_bootstrap_an_empty_composition() {
        use super::PlatformCompositionService;
        use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};

        let db = Database::connect("sqlite::memory:").await.unwrap();
        db.execute_unprepared(
            "CREATE TABLE platform_state (id TEXT PRIMARY KEY, revision INTEGER, \
             manifest_hash TEXT, manifest_json TEXT)",
        )
        .await
        .unwrap();

        assert!(
            PlatformCompositionService::deployment_view(&db, None)
                .await
                .unwrap()
                .is_none()
        );
        let count = db
            .query_one_raw(Statement::from_string(
                DbBackend::Sqlite,
                "SELECT COUNT(*) AS count FROM platform_state",
            ))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(count.try_get::<i64>("", "count").unwrap(), 0);
    }

    #[test]
    fn deployment_view_distinguishes_the_host_from_all_configured_frontends() {
        use super::{PlatformCompositionSnapshot, deployment_view};
        use crate::modules::manifest::StorefrontBuildConfig;
        use crate::modules::{DeploymentSurfaceContract, ModulesManifest};
        use rustok_build::DeploymentProfile;

        let mut manifest = ModulesManifest::default();
        manifest.build.server.embed_admin = true;
        manifest.build.server.embed_storefront = true;
        manifest.build.admin.stack = "next".to_owned();
        manifest.build.admin.public_url =
            "https://admin.example.test/private?secret=value".to_owned();
        manifest.build.storefront = vec![
            StorefrontBuildConfig {
                id: "retail".to_owned(),
                stack: "leptos".to_owned(),
                public_url: "https://retail.example.test".to_owned(),
                ..Default::default()
            },
            StorefrontBuildConfig {
                id: "wholesale".to_owned(),
                stack: "next".to_owned(),
                public_url: "https://user:secret@wholesale.example.test".to_owned(),
                ..Default::default()
            },
        ];
        let snapshot = PlatformCompositionSnapshot {
            revision: 7,
            manifest_hash: "owner-only".to_owned(),
            manifest,
        };
        let runtime = DeploymentSurfaceContract {
            profile: DeploymentProfile::HeadlessApi,
            embed_admin: false,
            embed_storefront: false,
        };
        let view = deployment_view(snapshot.clone(), Some(("api".to_owned(), runtime)));
        assert_eq!(view.composition_revision, 7);
        assert_eq!(view.host_mode.as_deref(), Some("api"));
        assert_eq!(view.host_profile.as_deref(), Some("headless-api"));
        assert_eq!(view.configured_profile, "monolith");
        assert!(!view.admin.configured_standalone);
        assert_eq!(view.embedded_admin, Some(false));
        assert_eq!(view.embedded_storefront, Some(false));
        assert_eq!(view.admin.stack.as_deref(), Some("Next.js"));
        assert_eq!(
            view.admin.public_origin.as_deref(),
            Some("https://admin.example.test")
        );
        assert_eq!(view.storefronts.len(), 2);
        assert_eq!(view.storefronts[0].id, "retail");
        assert_eq!(view.storefronts[1].id, "wholesale");
        assert!(!view.storefronts[0].configured_standalone);
        assert!(view.storefronts[1].configured_standalone);
        assert!(view.storefronts[1].public_origin.is_none());
        let serialized = serde_json::to_string(&view).unwrap();
        assert!(!serialized.contains("secret") && !serialized.contains("owner-only"));

        let mut standalone = snapshot;
        standalone.manifest.build.server.embed_admin = false;
        standalone.manifest.build.server.embed_storefront = false;
        let unknown = deployment_view(standalone, None);
        assert_eq!(unknown.configured_profile, "headless-api");
        assert!(unknown.admin.configured_standalone);
        assert!(
            unknown
                .storefronts
                .iter()
                .all(|surface| surface.configured_standalone)
        );
        assert!(unknown.host_mode.is_none() && unknown.host_profile.is_none());
        assert!(unknown.embedded_admin.is_none() && unknown.embedded_storefront.is_none());
    }

    #[test]
    fn additive_review_rejects_revision_aba_and_changed_hashes() {
        use super::{
            NativePresetPreview, NativePresetPreviewError, PlatformCompositionError,
            PlatformPresetPreview, PlatformPresetPreviewError,
        };
        let reviewed = PlatformPresetPreview {
            revision: 9,
            manifest_hash: "base".into(),
            preview: NativePresetPreview {
                candidate_manifest: Default::default(),
                modules: Default::default(),
                reasons: Default::default(),
                versions: Default::default(),
                retained_modules: Default::default(),
                added_modules: Default::default(),
                review_hash: "review".into(),
                build_blocker: None,
            },
        };
        assert!(reviewed.require_review(9, "base", "review").is_ok());
        assert!(matches!(
            reviewed.require_review(7, "base", "review"),
            Err(PlatformPresetPreviewError::Composition(
                PlatformCompositionError::RevisionConflict {
                    expected: 7,
                    current: 9
                }
            ))
        ));
        for (base, review) in [("changed", "review"), ("base", "changed")] {
            assert!(matches!(
                reviewed.require_review(9, base, review),
                Err(PlatformPresetPreviewError::Preview(
                    NativePresetPreviewError::StaleReview
                ))
            ));
        }
    }

    #[test]
    fn stale_preset_confirmation_is_a_terminal_conflict() {
        use super::{
            NativePresetPreviewError, PlatformPresetConfirmationError, PlatformPresetPreviewError,
        };
        let error = PlatformPresetConfirmationError::Review(PlatformPresetPreviewError::Preview(
            NativePresetPreviewError::StaleReview,
        ));
        assert!(!error.receipt_failure().retryable);
    }

    #[test]
    fn manifest_snapshot_hash_is_sha256_hex() {
        let hash = hash_manifest_snapshot(&serde_json::json!({
            "modules": {"catalog": {"enabled": true}}
        }));
        assert_eq!(hash.len(), 64);
        assert!(hash.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn manifest_snapshot_hash_changes_when_snapshot_changes() {
        let left = hash_manifest_snapshot(&serde_json::json!({"a": 1}));
        let right = hash_manifest_snapshot(&serde_json::json!({"a": 2}));
        assert_ne!(left, right);
    }

    #[test]
    fn manifest_snapshot_hash_is_stable_for_different_object_key_order() {
        let left = hash_manifest_snapshot(&serde_json::json!({
            "modules": {"catalog": {"enabled": true}, "pricing": {"enabled": false}},
            "profile": "default",
            "settings": {"b": 1, "a": 2}
        }));
        let right = hash_manifest_snapshot(&serde_json::json!({
            "settings": {"a": 2, "b": 1},
            "profile": "default",
            "modules": {"pricing": {"enabled": false}, "catalog": {"enabled": true}}
        }));
        assert_eq!(left, right);
    }

    #[test]
    fn installed_module_view_redacts_private_manifest_locators() {
        let view = static_installed_module_view(InstalledManifestModule {
            slug: "catalog".to_string(),
            source: "git".to_string(),
            crate_name: "rustok-catalog".to_string(),
            version: Some("1.2.3".to_string()),
            git: Some("https://example.invalid/catalog.git".to_string()),
            rev: Some("deadbeef".to_string()),
            path: Some("crates/modules/rustok-catalog".to_string()),
            required: false,
            depends_on: vec!["content".to_string()],
        });

        assert_eq!(
            serde_json::to_value(view).expect("installed module view serializes"),
            serde_json::json!({
                "slug": "catalog",
                "source": "git",
                "crateName": "rustok-catalog",
                "version": "1.2.3",
                "required": false,
                "dependencies": ["content"],
            })
        );
    }
}
