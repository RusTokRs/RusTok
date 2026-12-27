use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use rustok_api::{
    RegistryFollowUpGateLifecycle, RegistryGovernanceActionLifecycle, RegistryPublishStatus,
    RegistryValidationStageLifecycle,
};
use rustok_core::ModuleRegistry;
use semver::Version;
use serde::{Deserialize, Serialize};
use unicase::UniCase;
use unicode_normalization::UnicodeNormalization;
use utoipa::ToSchema;
use uuid::Uuid;

use rustok_modules::{
    MODULE_MARKETPLACE_CONTENT_FORMAT, MODULE_MARKETPLACE_CONTENT_TRUST,
    ModuleMarketplaceArtifactOrigin, ModuleMarketplaceArtifactRelease,
    ModuleMarketplaceEvidenceKind, ModuleMarketplaceEvidenceReference,
    ModuleMarketplaceRuntimeKind,
};

use crate::modules::{
    CatalogManifestModule, CatalogModuleVersion, ManifestManager, ModuleSettingSpec,
    ModulesManifest,
};
use crate::services::server_runtime_context::ServerRuntimeContext;

pub const REGISTRY_CATALOG_SCHEMA_VERSION: u32 = 1;
pub const REGISTRY_MUTATION_SCHEMA_VERSION: u32 = 1;
const REGISTRY_CATALOG_PATH: &str = "/catalog";
const REGISTRY_CATALOG_MODULE_PATH: &str = "/catalog/{slug}";
const REGISTRY_PUBLISH_PATH: &str = "/v2/catalog/publish";
const REGISTRY_PUBLISH_STATUS_PATH: &str = "/v2/catalog/publish/{request_id}";
const REGISTRY_PUBLISH_ARTIFACT_PATH: &str = "/v2/catalog/publish/{request_id}/artifact";
const REGISTRY_PUBLISH_EXTERNAL_STAGE_PATH: &str =
    "/v2/catalog/publish/{request_id}/external-prebuilt-stage";
const REGISTRY_PUBLISH_PLATFORM_BUILD_STAGE_PATH: &str =
    "/v2/catalog/publish/{request_id}/platform-build-stage";
const REGISTRY_PUBLISH_AUTHOR_SIGNATURE_PATH: &str =
    "/v2/catalog/publish/{request_id}/author-signature";
const REGISTRY_PUBLISH_VALIDATE_PATH: &str = "/v2/catalog/publish/{request_id}/validate";
const REGISTRY_PUBLISH_STAGE_REPORT_PATH: &str = "/v2/catalog/publish/{request_id}/stages";
const REGISTRY_PUBLISH_APPROVE_PATH: &str = "/v2/catalog/publish/{request_id}/approve";
const REGISTRY_PUBLISH_REJECT_PATH: &str = "/v2/catalog/publish/{request_id}/reject";
const REGISTRY_PUBLISH_REQUEST_CHANGES_PATH: &str =
    "/v2/catalog/publish/{request_id}/request-changes";
const REGISTRY_PUBLISH_HOLD_PATH: &str = "/v2/catalog/publish/{request_id}/hold";
const REGISTRY_PUBLISH_RESUME_PATH: &str = "/v2/catalog/publish/{request_id}/resume";
const REGISTRY_RUNNER_CLAIM_PATH: &str = "/v2/catalog/runner/claim";
const REGISTRY_RUNNER_HEARTBEAT_PATH: &str = "/v2/catalog/runner/{claim_id}/heartbeat";
const REGISTRY_RUNNER_COMPLETE_PATH: &str = "/v2/catalog/runner/{claim_id}/complete";
const REGISTRY_RUNNER_FAIL_PATH: &str = "/v2/catalog/runner/{claim_id}/fail";
const REGISTRY_OWNER_TRANSFER_PATH: &str = "/v2/catalog/owner-transfer";
const REGISTRY_YANK_PATH: &str = "/v2/catalog/yank";
const REGISTRY_UNYANK_PATH: &str = "/v2/catalog/unyank";

#[derive(Debug, Clone, Default)]
pub struct MarketplaceCatalogQuery {
    pub search: Option<String>,
    pub category: Option<String>,
    pub tag: Option<String>,
    pub(crate) registry_locale: MarketplaceRegistryLocale,
}

/// Canonical outbound language preference. The same value keys the cached
/// representation and is sent to the registry; raw browser headers stay local.
#[derive(Debug, Clone, Default)]
pub(crate) struct MarketplaceRegistryLocale(Option<String>);

impl MarketplaceRegistryLocale {
    pub(super) fn new(preferred: Option<&str>, fallback: Option<&str>) -> Self {
        let preferred = preferred.and_then(|locale| rustok_api::RuntimeLocale::new(locale).ok());
        let fallback = fallback.and_then(|locale| rustok_api::RuntimeLocale::new(locale).ok());
        Self(match (preferred, fallback) {
            (Some(preferred), Some(fallback)) if preferred != fallback => {
                Some(format!("{preferred}, {fallback};q=0.9"))
            }
            (Some(locale), _) | (None, Some(locale)) => Some(locale.into_inner()),
            (None, None) => None,
        })
    }

    pub(super) fn accept_language(&self) -> Option<&str> {
        self.0.as_deref()
    }
}

#[async_trait]
pub trait MarketplaceCatalogProvider: Send + Sync {
    fn provider_key(&self) -> &str;

    // Provider identity is a configurable display/cache key, not local authority.
    fn is_local_manifest(&self) -> bool {
        false
    }

    fn health_snapshot(&self) -> MarketplaceProviderHealthSnapshot {
        MarketplaceProviderHealthSnapshot {
            provider: self.provider_key().to_string(),
            status: MarketplaceProviderHealthStatus::Ready,
            last_success_unix_ms: None,
            consecutive_failures: 0,
        }
    }

    async fn list_modules(
        &self,
        manifest: &ModulesManifest,
        registry: &ModuleRegistry,
        query: &MarketplaceCatalogQuery,
    ) -> anyhow::Result<Vec<CatalogManifestModule>>;

    async fn get_module(
        &self,
        manifest: &ModulesManifest,
        registry: &ModuleRegistry,
        _query: &MarketplaceCatalogQuery,
        slug: &str,
    ) -> anyhow::Result<Option<CatalogManifestModule>> {
        let default_query = MarketplaceCatalogQuery::default();
        Ok(self
            .list_modules(manifest, registry, &default_query)
            .await?
            .into_iter()
            .find(|module| module.slug.eq_ignore_ascii_case(slug)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MarketplaceProviderHealthStatus {
    Disabled,
    Unknown,
    Ready,
    Degraded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MarketplaceProviderHealthSnapshot {
    pub provider: String,
    pub status: MarketplaceProviderHealthStatus,
    pub last_success_unix_ms: Option<u64>,
    pub consecutive_failures: u64,
}

const LOCAL_MANIFEST_PROVIDER_KEY: &str = "local-manifest";

pub struct LocalManifestMarketplaceProvider;

#[async_trait]
impl MarketplaceCatalogProvider for LocalManifestMarketplaceProvider {
    fn provider_key(&self) -> &str {
        LOCAL_MANIFEST_PROVIDER_KEY
    }

    fn is_local_manifest(&self) -> bool {
        true
    }

    async fn list_modules(
        &self,
        manifest: &ModulesManifest,
        _registry: &ModuleRegistry,
        query: &MarketplaceCatalogQuery,
    ) -> anyhow::Result<Vec<CatalogManifestModule>> {
        let modules = ManifestManager::catalog_modules(manifest).map_err(anyhow::Error::from)?;
        Ok(filter_catalog_modules(modules, query))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryCatalogResponse {
    #[serde(default = "default_registry_catalog_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub modules: Vec<RegistryCatalogModule>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryCatalogModule {
    pub slug: String,
    #[serde(default = "default_registry_source")]
    pub source: String,
    #[serde(rename = "crate", alias = "crate_name")]
    pub crate_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(default)]
    pub banner_url: Option<String>,
    #[serde(default)]
    pub screenshots: Vec<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default = "default_marketplace_content_format")]
    pub content_format: String,
    #[serde(default = "default_marketplace_content_trust")]
    pub content_trust: String,
    #[serde(default)]
    pub git: Option<String>,
    #[serde(default)]
    pub rev: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default = "default_registry_ownership")]
    pub ownership: String,
    #[serde(default = "default_registry_trust_level")]
    pub trust_level: String,
    #[serde(default)]
    pub rustok_min_version: Option<String>,
    #[serde(default)]
    pub rustok_max_version: Option<String>,
    #[serde(default)]
    pub publisher: Option<String>,
    #[serde(default)]
    pub checksum_sha256: Option<String>,
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub versions: Vec<RegistryCatalogVersion>,
    #[serde(default)]
    pub recommended_admin_surfaces: Vec<String>,
    #[serde(default)]
    pub showcase_admin_surfaces: Vec<String>,
    #[serde(default)]
    pub settings_schema: HashMap<String, ModuleSettingSpec>,
}

impl RegistryCatalogModule {
    #[cfg(test)]
    fn into_catalog_module(self) -> CatalogManifestModule {
        let publisher = normalize_optional_registry_publisher(self.publisher);
        let checksum_sha256 = normalize_optional_registry_checksum(self.checksum_sha256);
        let versions = normalize_registry_versions(
            self.versions
                .into_iter()
                .map(RegistryCatalogVersion::into_catalog_version)
                .collect::<anyhow::Result<Vec<_>>>()
                .expect("registry catalog test fixture must have valid artifact releases"),
        );

        CatalogManifestModule {
            slug: self.slug,
            source: self.source,
            crate_name: self.crate_name,
            name: self.name,
            category: self.category,
            tags: self.tags,
            icon_url: self.icon_url,
            banner_url: self.banner_url,
            screenshots: self.screenshots,
            version: self.version,
            description: self.description,
            git: self.git,
            rev: self.rev,
            path: self.path,
            required: self.required,
            depends_on: self.depends_on,
            ownership: self.ownership,
            trust_level: self.trust_level,
            rustok_min_version: self.rustok_min_version,
            rustok_max_version: self.rustok_max_version,
            publisher,
            checksum_sha256,
            signature: self.signature,
            versions,
            has_admin_ui: false,
            has_storefront_ui: false,
            ui_classification: "no-ui".to_string(),
            recommended_admin_surfaces: self.recommended_admin_surfaces,
            showcase_admin_surfaces: self.showcase_admin_surfaces,
            settings_schema: self.settings_schema,
        }
    }

    pub fn from_catalog_module(module: CatalogManifestModule) -> Self {
        let CatalogManifestModule {
            slug,
            source: _source,
            crate_name,
            name,
            category,
            tags,
            icon_url,
            banner_url,
            screenshots,
            version,
            description,
            git: _git,
            rev: _rev,
            path: _path,
            required,
            depends_on,
            ownership,
            trust_level,
            rustok_min_version,
            rustok_max_version,
            publisher,
            checksum_sha256,
            signature,
            versions,
            has_admin_ui: _,
            has_storefront_ui: _,
            ui_classification: _,
            recommended_admin_surfaces,
            showcase_admin_surfaces,
            settings_schema,
        } = module;

        let versions = if versions.is_empty() {
            version
                .clone()
                .map(|version| {
                    vec![RegistryCatalogVersion {
                        version,
                        changelog: None,
                        yanked: false,
                        published_at: None,
                        checksum_sha256: checksum_sha256.clone(),
                        signature: signature.clone(),
                        artifact: None,
                    }]
                })
                .unwrap_or_default()
        } else {
            versions
                .into_iter()
                .map(RegistryCatalogVersion::from_catalog_version)
                .collect()
        };
        let mut catalog_versions = Vec::with_capacity(versions.len());
        for version in versions {
            match version.into_catalog_version() {
                Ok(catalog_version) => catalog_versions.push(catalog_version),
                Err(error) => {
                    tracing::warn!(%error, "Ignoring invalid marketplace catalog version during normalization");
                }
            }
        }
        let versions = normalize_registry_versions(catalog_versions)
            .into_iter()
            .map(RegistryCatalogVersion::from_catalog_version)
            .collect();

        Self {
            slug,
            source: default_registry_source(),
            crate_name,
            name,
            category,
            tags,
            icon_url,
            banner_url,
            screenshots,
            version,
            description,
            content_format: default_marketplace_content_format(),
            content_trust: default_marketplace_content_trust(),
            git: None,
            rev: None,
            path: None,
            required,
            depends_on,
            ownership,
            trust_level,
            rustok_min_version,
            rustok_max_version,
            publisher: normalize_optional_registry_publisher(publisher),
            checksum_sha256: normalize_optional_registry_checksum(checksum_sha256),
            signature,
            versions,
            recommended_admin_surfaces,
            showcase_admin_surfaces,
            settings_schema,
        }
    }
}

fn default_marketplace_content_format() -> String {
    MODULE_MARKETPLACE_CONTENT_FORMAT.to_string()
}

fn default_marketplace_content_trust() -> String {
    MODULE_MARKETPLACE_CONTENT_TRUST.to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryCatalogVersion {
    pub version: String,
    #[serde(default)]
    pub changelog: Option<String>,
    #[serde(default)]
    pub yanked: bool,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub checksum_sha256: Option<String>,
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub artifact: Option<RegistryCatalogArtifactRelease>,
}

impl RegistryCatalogVersion {
    pub(crate) fn into_catalog_version(self) -> anyhow::Result<CatalogModuleVersion> {
        Ok(CatalogModuleVersion {
            version: self.version,
            changelog: self.changelog,
            yanked: self.yanked,
            published_at: normalize_optional_registry_published_at(self.published_at),
            checksum_sha256: normalize_optional_registry_checksum(self.checksum_sha256),
            signature: self.signature,
            artifact: self
                .artifact
                .map(RegistryCatalogArtifactRelease::into_owner)
                .transpose()?,
        })
    }

    fn from_catalog_version(version: CatalogModuleVersion) -> Self {
        Self {
            version: version.version,
            changelog: version.changelog,
            yanked: version.yanked,
            published_at: normalize_optional_registry_published_at(version.published_at),
            checksum_sha256: normalize_optional_registry_checksum(version.checksum_sha256),
            signature: version.signature,
            artifact: version
                .artifact
                .map(RegistryCatalogArtifactRelease::from_owner),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryCatalogArtifactRelease {
    pub registry_id: String,
    pub repository: String,
    pub origin: String,
    pub runtime_kind: String,
    pub oci_manifest_digest: String,
    pub payload_digest: String,
    pub descriptor_digest: String,
    pub source_reference: String,
    pub source_digest: String,
    pub evidence: Vec<RegistryCatalogEvidenceReference>,
}

impl RegistryCatalogArtifactRelease {
    pub(crate) fn into_owner(self) -> anyhow::Result<ModuleMarketplaceArtifactRelease> {
        let release = ModuleMarketplaceArtifactRelease {
            registry_id: self.registry_id,
            repository: self.repository,
            origin: parse_artifact_origin(&self.origin)?,
            runtime_kind: parse_runtime_kind(&self.runtime_kind)?,
            oci_manifest_digest: self.oci_manifest_digest,
            payload_digest: self.payload_digest,
            descriptor_digest: self.descriptor_digest,
            source_reference: self.source_reference,
            source_digest: self.source_digest,
            evidence: self
                .evidence
                .into_iter()
                .map(RegistryCatalogEvidenceReference::into_owner)
                .collect::<anyhow::Result<Vec<_>>>()?,
        };
        release.validate().map_err(anyhow::Error::from)?;
        Ok(release)
    }

    fn from_owner(release: ModuleMarketplaceArtifactRelease) -> Self {
        Self {
            registry_id: release.registry_id,
            repository: release.repository,
            origin: artifact_origin_slug(release.origin).to_string(),
            runtime_kind: runtime_kind_slug(release.runtime_kind).to_string(),
            oci_manifest_digest: release.oci_manifest_digest,
            payload_digest: release.payload_digest,
            descriptor_digest: release.descriptor_digest,
            source_reference: release.source_reference,
            source_digest: release.source_digest,
            evidence: release
                .evidence
                .into_iter()
                .map(RegistryCatalogEvidenceReference::from_owner)
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryCatalogEvidenceReference {
    pub kind: String,
    pub reference: String,
    pub digest: String,
}

impl RegistryCatalogEvidenceReference {
    fn into_owner(self) -> anyhow::Result<ModuleMarketplaceEvidenceReference> {
        Ok(ModuleMarketplaceEvidenceReference {
            kind: parse_evidence_kind(&self.kind)?,
            reference: self.reference,
            digest: self.digest,
        })
    }

    fn from_owner(evidence: ModuleMarketplaceEvidenceReference) -> Self {
        Self {
            kind: evidence_kind_slug(evidence.kind).to_string(),
            reference: evidence.reference,
            digest: evidence.digest,
        }
    }
}

fn parse_artifact_origin(value: &str) -> anyhow::Result<ModuleMarketplaceArtifactOrigin> {
    match value {
        "platform_built" => Ok(ModuleMarketplaceArtifactOrigin::PlatformBuilt),
        "external_prebuilt" => Ok(ModuleMarketplaceArtifactOrigin::ExternalPrebuilt),
        "alloy_authored" => Ok(ModuleMarketplaceArtifactOrigin::AlloyAuthored),
        _ => anyhow::bail!("registry artifact origin is invalid"),
    }
}

fn artifact_origin_slug(value: ModuleMarketplaceArtifactOrigin) -> &'static str {
    match value {
        ModuleMarketplaceArtifactOrigin::PlatformBuilt => "platform_built",
        ModuleMarketplaceArtifactOrigin::ExternalPrebuilt => "external_prebuilt",
        ModuleMarketplaceArtifactOrigin::AlloyAuthored => "alloy_authored",
    }
}

fn parse_runtime_kind(value: &str) -> anyhow::Result<ModuleMarketplaceRuntimeKind> {
    match value {
        "rhai" => Ok(ModuleMarketplaceRuntimeKind::Rhai),
        "wasm_component" => Ok(ModuleMarketplaceRuntimeKind::WasmComponent),
        "sidecar" => Ok(ModuleMarketplaceRuntimeKind::Sidecar),
        _ => anyhow::bail!("registry artifact runtime kind is invalid"),
    }
}

fn runtime_kind_slug(value: ModuleMarketplaceRuntimeKind) -> &'static str {
    match value {
        ModuleMarketplaceRuntimeKind::Rhai => "rhai",
        ModuleMarketplaceRuntimeKind::WasmComponent => "wasm_component",
        ModuleMarketplaceRuntimeKind::Sidecar => "sidecar",
    }
}

fn parse_evidence_kind(value: &str) -> anyhow::Result<ModuleMarketplaceEvidenceKind> {
    match value {
        "author_signature" => Ok(ModuleMarketplaceEvidenceKind::AuthorSignature),
        "build_service_attestation" => Ok(ModuleMarketplaceEvidenceKind::BuildServiceAttestation),
        "sbom" => Ok(ModuleMarketplaceEvidenceKind::Sbom),
        "provenance" => Ok(ModuleMarketplaceEvidenceKind::Provenance),
        "platform_admission" => Ok(ModuleMarketplaceEvidenceKind::PlatformAdmission),
        "marketplace_approval" => Ok(ModuleMarketplaceEvidenceKind::MarketplaceApproval),
        _ => anyhow::bail!("registry artifact evidence kind is invalid"),
    }
}

fn evidence_kind_slug(value: ModuleMarketplaceEvidenceKind) -> &'static str {
    match value {
        ModuleMarketplaceEvidenceKind::AuthorSignature => "author_signature",
        ModuleMarketplaceEvidenceKind::BuildServiceAttestation => "build_service_attestation",
        ModuleMarketplaceEvidenceKind::Sbom => "sbom",
        ModuleMarketplaceEvidenceKind::Provenance => "provenance",
        ModuleMarketplaceEvidenceKind::PlatformAdmission => "platform_admission",
        ModuleMarketplaceEvidenceKind::MarketplaceApproval => "marketplace_approval",
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RegistryMutationResponse {
    pub action: String,
    pub dry_run: bool,
    pub accepted: bool,
    pub request_id: Option<String>,
    pub status: Option<String>,
    /// Original settled request revision (review, approval, validation enqueue
    /// or stage report), never a later read. Legacy enqueue may omit it.
    #[serde(
        rename = "resultingRequestRevision",
        skip_serializing_if = "Option::is_none"
    )]
    pub resulting_request_revision: Option<i64>,
    pub slug: String,
    pub version: String,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
    pub next_step: Option<String>,
}

/// Exact confirmed attachment, not a projection of a newer request state.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RegistryArtifactUploadResponse {
    pub request_id: String,
    pub slug: String,
    pub version: String,
    pub status: String,
    pub accepted: bool,
    #[serde(rename = "attachmentRevision")]
    pub attachment_revision: i64,
    #[serde(rename = "checksumSha256")]
    pub checksum_sha256: String,
    #[serde(rename = "artifactSize")]
    pub artifact_size: i64,
    #[serde(rename = "contentType")]
    pub content_type: String,
    #[serde(rename = "reuploadedAfterChangesRequested")]
    pub reuploaded_after_changes_requested: bool,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RegistryPublishStatusResponse {
    pub request_id: String,
    /// Monotonically increasing publish-request aggregate revision for a
    /// subsequent compare-and-swap mutation.
    pub revision: i64,
    #[serde(rename = "attachmentRevision")]
    pub attachment_revision: Option<i64>,
    pub slug: String,
    pub version: String,
    pub status: String,
    #[serde(rename = "artifactOrigin")]
    pub artifact_origin: String,
    pub accepted: bool,
    pub warnings: Vec<String>,
    pub errors: Vec<String>,
    #[serde(rename = "followUpGates")]
    pub follow_up_gates: Vec<RegistryPublishStatusFollowUpGate>,
    #[serde(rename = "validationStages")]
    pub validation_stages: Vec<RegistryPublishStatusValidationStage>,
    #[serde(rename = "approvalOverrideRequired")]
    pub approval_override_required: bool,
    #[serde(rename = "approvalPublisherId")]
    pub approval_publisher_id: Option<String>,
    #[serde(rename = "approvalOverrideReasonCodes")]
    pub approval_override_reason_codes: Vec<String>,
    #[serde(rename = "governanceActions")]
    pub governance_actions: Vec<RegistryGovernanceAction>,
    pub next_step: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RegistryGovernanceAction {
    pub key: String,
    #[serde(rename = "reasonRequired")]
    pub reason_required: bool,
    #[serde(rename = "reasonCodeRequired")]
    pub reason_code_required: bool,
    #[serde(rename = "reasonCodes")]
    pub reason_codes: Vec<String>,
    pub destructive: bool,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RegistryPublishStatusFollowUpGate {
    pub key: String,
    pub status: String,
    pub detail: String,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RegistryPublishStatusValidationStage {
    pub key: String,
    pub status: String,
    pub detail: String,
    #[serde(rename = "attemptNumber")]
    pub attempt_number: i32,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
    #[serde(rename = "startedAt")]
    pub started_at: Option<String>,
    #[serde(rename = "finishedAt")]
    pub finished_at: Option<String>,
    #[serde(rename = "executionMode")]
    pub execution_mode: String,
    pub runnable: bool,
    #[serde(rename = "requiresManualConfirmation")]
    pub requires_manual_confirmation: bool,
    #[serde(rename = "allowedTerminalReasonCodes")]
    pub allowed_terminal_reason_codes: Vec<String>,
    #[serde(rename = "suggestedPassReasonCode")]
    pub suggested_pass_reason_code: Option<String>,
    #[serde(rename = "suggestedFailureReasonCode")]
    pub suggested_failure_reason_code: Option<String>,
    #[serde(rename = "suggestedBlockedReasonCode")]
    pub suggested_blocked_reason_code: Option<String>,
}

impl From<RegistryPublishStatus> for RegistryPublishStatusResponse {
    fn from(status: RegistryPublishStatus) -> Self {
        Self {
            request_id: status.request_id,
            revision: status.revision,
            attachment_revision: status.attachment_revision,
            slug: status.slug,
            version: status.version,
            status: status.status,
            artifact_origin: status.artifact_origin,
            accepted: status.accepted,
            warnings: status.warnings,
            errors: status.errors,
            follow_up_gates: status.follow_up_gates.into_iter().map(Into::into).collect(),
            validation_stages: status
                .validation_stages
                .into_iter()
                .map(Into::into)
                .collect(),
            approval_override_required: status.approval_override_required,
            approval_publisher_id: status.approval_publisher_id,
            approval_override_reason_codes: status.approval_override_reason_codes,
            governance_actions: status
                .governance_actions
                .into_iter()
                .map(Into::into)
                .collect(),
            next_step: status.next_step,
        }
    }
}

impl From<RegistryGovernanceActionLifecycle> for RegistryGovernanceAction {
    fn from(action: RegistryGovernanceActionLifecycle) -> Self {
        Self {
            key: action.key,
            reason_required: action.reason_required,
            reason_code_required: action.reason_code_required,
            reason_codes: action.reason_codes,
            destructive: action.destructive,
        }
    }
}

impl From<RegistryFollowUpGateLifecycle> for RegistryPublishStatusFollowUpGate {
    fn from(gate: RegistryFollowUpGateLifecycle) -> Self {
        Self {
            key: gate.key,
            status: gate.status,
            detail: gate.detail,
            updated_at: gate.updated_at,
        }
    }
}

impl From<RegistryValidationStageLifecycle> for RegistryPublishStatusValidationStage {
    fn from(stage: RegistryValidationStageLifecycle) -> Self {
        Self {
            key: stage.key,
            status: stage.status,
            detail: stage.detail,
            attempt_number: stage.attempt_number,
            updated_at: stage.updated_at,
            started_at: stage.started_at,
            finished_at: stage.finished_at,
            execution_mode: stage.execution_mode,
            runnable: stage.runnable,
            requires_manual_confirmation: stage.requires_manual_confirmation,
            allowed_terminal_reason_codes: stage.allowed_terminal_reason_codes,
            suggested_pass_reason_code: stage.suggested_pass_reason_code,
            suggested_failure_reason_code: stage.suggested_failure_reason_code,
            suggested_blocked_reason_code: stage.suggested_blocked_reason_code,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryPublishValidationRequest {
    /// Required on live validation admission; must be the reviewed status.
    #[serde(default, rename = "expectedRequestRevision")]
    pub expected_request_revision: Option<i64>,
    /// Explicit retry of a reviewed rejected request. The owner checks the
    /// durable rejection origin and never trusts this flag as authority.
    #[serde(default, rename = "retryRejected")]
    pub retry_rejected: bool,
    #[serde(default = "default_registry_mutation_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub dry_run: bool,
}

/// Operator-only input for staging an external prebuilt artifact. Exactly one
/// source form is accepted: a reproducible reference plus digest, or an
/// explicit source-absence reason.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryExternalPrebuiltStageRequest {
    #[serde(default, rename = "expectedRequestRevision")]
    pub expected_request_revision: Option<i64>,
    #[serde(default = "default_registry_mutation_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub dry_run: bool,
    /// Digest of the uploaded author-signed JSON metadata bundle.
    #[serde(rename = "artifactDigest")]
    pub artifact_digest: String,
    #[serde(rename = "artifactRegistry")]
    pub artifact_registry: String,
    #[serde(rename = "artifactRepository")]
    pub artifact_repository: String,
    #[serde(rename = "artifactManifestDigest")]
    pub artifact_manifest_digest: String,
    #[serde(rename = "payloadDigest")]
    pub payload_digest: String,
    #[serde(rename = "descriptorDigest")]
    pub descriptor_digest: String,
    #[serde(default, rename = "sourceReference")]
    pub source_reference: Option<String>,
    #[serde(default, rename = "sourceDigest")]
    pub source_digest: Option<String>,
    #[serde(default, rename = "sourceAbsenceReason")]
    pub source_absence_reason: Option<String>,
    #[serde(rename = "provenanceReference")]
    pub provenance_reference: String,
    #[serde(rename = "provenanceDigest")]
    pub provenance_digest: String,
    #[serde(rename = "provenancePolicyRevision")]
    pub provenance_policy_revision: String,
    #[serde(rename = "quarantineReviewReference")]
    pub quarantine_review_reference: String,
    #[serde(rename = "quarantinePolicyRevision")]
    pub quarantine_policy_revision: String,
    #[serde(rename = "idempotencyKey")]
    pub idempotency_key: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryExternalPrebuiltStageResponse {
    #[serde(rename = "attachmentRevision")]
    pub attachment_revision: Option<i64>,
    #[serde(rename = "stageRevision")]
    pub stage_revision: Option<i64>,
    #[serde(rename = "requestRevision")]
    pub request_revision: i64,
    #[serde(default = "default_registry_mutation_schema_version")]
    pub schema_version: u32,
    #[serde(rename = "requestId")]
    pub request_id: String,
    pub slug: String,
    pub version: String,
    pub status: String,
    #[serde(rename = "stagingId")]
    pub staging_id: Option<String>,
    pub created: bool,
    #[serde(rename = "dryRun")]
    pub dry_run: bool,
    pub next_step: Option<String>,
}

/// Operator-only input for binding one completed tenant-scoped platform build
/// to the current uploaded artifact. The tenant is intentionally derived from
/// the authenticated session rather than accepted from this payload.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryPlatformBuildStageRequest {
    #[serde(default, rename = "expectedRequestRevision")]
    pub expected_request_revision: Option<i64>,
    #[serde(default = "default_registry_mutation_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(rename = "buildRequestId")]
    pub build_request_id: Uuid,
    #[serde(rename = "idempotencyKey")]
    pub idempotency_key: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryPlatformBuildStageResponse {
    #[serde(rename = "attachmentRevision")]
    pub attachment_revision: Option<i64>,
    #[serde(rename = "stageRevision")]
    pub stage_revision: Option<i64>,
    #[serde(rename = "requestRevision")]
    pub request_revision: i64,
    #[serde(default = "default_registry_mutation_schema_version")]
    pub schema_version: u32,
    #[serde(rename = "requestId")]
    pub request_id: String,
    pub slug: String,
    pub version: String,
    pub status: String,
    #[serde(rename = "stagingId")]
    pub staging_id: Option<String>,
    pub created: bool,
    #[serde(rename = "dryRun")]
    pub dry_run: bool,
    pub next_step: Option<String>,
}

/// Authenticated evidence for an author's signature over the artifact that is
/// currently attached to a registry publish request. The owner derives that
/// artifact digest; the body supplies only immutable signature facts.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegistryAuthorSignatureEvidenceRequest {
    #[serde(default, rename = "expectedRequestRevision")]
    pub expected_request_revision: Option<i64>,
    #[serde(default = "default_registry_mutation_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(rename = "evidenceReference")]
    pub evidence_reference: String,
    #[serde(rename = "signatureDigestSha256")]
    pub signature_digest_sha256: String,
    #[serde(rename = "signerIdentity")]
    pub signer_identity: String,
    #[serde(rename = "policyRevision")]
    pub policy_revision: String,
    #[serde(rename = "idempotencyKey")]
    pub idempotency_key: Uuid,
}

/// Exact author-evidence operation receipt; preview publishes no evidence ID.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RegistryAuthorSignatureEvidenceResponse {
    pub request_id: String,
    pub attachment_revision: Option<i64>,
    pub request_revision: i64,
    pub evidence_id: Option<String>,
    pub recorded: bool,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RegistryValidationStageReportRequest {
    #[serde(default, rename = "expectedRequestRevision")]
    pub expected_request_revision: Option<i64>,
    #[serde(default = "default_registry_mutation_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub dry_run: bool,
    pub stage: String,
    pub status: String,
    pub reason_code: Option<String>,
    #[serde(default)]
    pub requeue: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryPublishDecisionRequest {
    /// Stable publisher identity from the reviewed approval status; required on live approval.
    #[serde(default, rename = "expectedPublisherId")]
    pub expected_publisher_id: Option<String>,
    /// Required for all live publish-request decisions, including approval. The
    /// caller must supply the revision it reviewed, not a fresh server read.
    #[serde(default, rename = "expectedRequestRevision")]
    pub expected_request_revision: Option<i64>,
    #[serde(default = "default_registry_mutation_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub dry_run: bool,
    pub reason: Option<String>,
    pub reason_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryRunnerClaimRequest {
    #[serde(default = "default_registry_mutation_schema_version")]
    pub schema_version: u32,
    pub runner_id: String,
    #[serde(default, rename = "supportedStages")]
    pub supported_stages: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryRunnerHeartbeatRequest {
    #[serde(default = "default_registry_mutation_schema_version")]
    pub schema_version: u32,
    pub runner_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryRunnerCompletionRequest {
    #[serde(default = "default_registry_mutation_schema_version")]
    pub schema_version: u32,
    pub runner_id: String,
    #[serde(rename = "expectedRequestRevision")]
    pub expected_request_revision: i64,
    pub detail: Option<String>,
    pub reason_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryRunnerClaimResponse {
    pub accepted: bool,
    pub claim: Option<RegistryRunnerClaimPayload>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryRunnerClaimPayload {
    #[serde(rename = "claimId")]
    pub claim_id: String,
    #[serde(rename = "requestId")]
    pub request_id: String,
    #[serde(rename = "requestRevision")]
    pub request_revision: i64,
    pub slug: String,
    pub version: String,
    #[serde(rename = "stageKey")]
    pub stage_key: String,
    #[serde(rename = "executionMode")]
    pub execution_mode: String,
    pub runnable: bool,
    #[serde(rename = "requiresManualConfirmation")]
    pub requires_manual_confirmation: bool,
    #[serde(default, rename = "allowedTerminalReasonCodes")]
    pub allowed_terminal_reason_codes: Vec<String>,
    #[serde(default, rename = "suggestedPassReasonCode")]
    pub suggested_pass_reason_code: Option<String>,
    #[serde(default, rename = "suggestedFailureReasonCode")]
    pub suggested_failure_reason_code: Option<String>,
    #[serde(default, rename = "suggestedBlockedReasonCode")]
    pub suggested_blocked_reason_code: Option<String>,
    #[serde(rename = "artifactChecksumSha256")]
    pub artifact_checksum_sha256: String,
    #[serde(rename = "crateName")]
    pub crate_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryRunnerMutationResponse {
    pub accepted: bool,
    #[serde(rename = "claimId")]
    pub claim_id: String,
    pub status: String,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryOwnerTransferRequest {
    #[serde(default, rename = "expectedRevision")]
    pub expected_revision: Option<i64>,
    #[serde(default = "default_registry_mutation_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub dry_run: bool,
    pub slug: String,
    pub new_owner_user_id: Uuid,
    pub reason: Option<String>,
    pub reason_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryPublishRequest {
    #[serde(default = "default_registry_mutation_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub dry_run: bool,
    pub module: RegistryPublishModuleRequest,
}

/// Immutable artifact provenance selected at publish-request creation. There
/// is intentionally no default: callers must choose the platform-build,
/// external-prebuilt, or Alloy-authored review path explicitly.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RegistryPublishArtifactOrigin {
    PlatformBuilt,
    ExternalPrebuilt,
    AlloyAuthored,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryPublishModuleRequest {
    pub slug: String,
    pub version: String,
    pub crate_name: String,
    pub default_locale: String,
    pub name: String,
    pub description: String,
    pub ownership: String,
    pub trust_level: String,
    pub license: String,
    pub entry_type: Option<String>,
    #[serde(rename = "artifactOrigin")]
    pub artifact_origin: RegistryPublishArtifactOrigin,
    #[serde(default)]
    pub marketplace: RegistryPublishMarketplaceRequest,
    #[serde(default)]
    pub ui_packages: RegistryPublishUiPackagesRequest,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct RegistryPublishMarketplaceRequest {
    pub category: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct RegistryPublishUiPackagesRequest {
    pub admin: Option<RegistryPublishUiPackageRequest>,
    pub storefront: Option<RegistryPublishUiPackageRequest>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryPublishUiPackageRequest {
    pub crate_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryYankRequest {
    #[serde(default, rename = "expectedRevision")]
    pub expected_revision: Option<i64>,
    #[serde(default = "default_registry_mutation_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub dry_run: bool,
    pub slug: String,
    pub version: String,
    pub reason: Option<String>,
    pub reason_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RegistryUnyankRequest {
    #[serde(default, rename = "expectedRevision")]
    pub expected_revision: Option<i64>,
    #[serde(default = "default_registry_mutation_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub dry_run: bool,
    pub slug: String,
    pub version: String,
    pub reason: Option<String>,
    pub reason_code: Option<String>,
}

#[derive(Clone)]
pub struct SharedMarketplaceCatalogService(pub Arc<MarketplaceCatalogService>);

#[derive(Debug)]
pub(super) struct MarketplaceCatalogCandidate {
    pub(super) module: CatalogManifestModule,
    pub(super) local_manifest: bool,
}

pub struct MarketplaceCatalogService {
    providers: Vec<Arc<dyn MarketplaceCatalogProvider>>,
}

impl MarketplaceCatalogService {
    pub fn new(providers: Vec<Arc<dyn MarketplaceCatalogProvider>>) -> Self {
        Self { providers }
    }

    pub fn local_only() -> Self {
        Self::new(vec![Arc::new(LocalManifestMarketplaceProvider)])
    }

    pub(super) async fn list_candidates(
        &self,
        manifest: &ModulesManifest,
        registry: &ModuleRegistry,
        query: &MarketplaceCatalogQuery,
    ) -> anyhow::Result<Vec<MarketplaceCatalogCandidate>> {
        let mut modules_by_slug = HashMap::<String, (Option<&str>, CatalogManifestModule)>::new();
        let unfiltered = MarketplaceCatalogQuery::default();
        for provider in self.local_providers() {
            for module in provider
                .list_modules(manifest, registry, &unfiltered)
                .await?
            {
                modules_by_slug
                    .entry(module.slug.clone())
                    .or_insert((None, module));
            }
        }

        for provider in self.remote_providers() {
            let provider_key = provider.provider_key();
            for module in provider.list_modules(manifest, registry, query).await? {
                match modules_by_slug.entry(module.slug.clone()) {
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert((Some(provider_key), module));
                    }
                    std::collections::hash_map::Entry::Occupied(entry) => {
                        if let Some(existing_provider) = entry.get().0 {
                            anyhow::bail!(
                                "marketplace slug collision for `{}` between providers `{}` and `{}`",
                                entry.key(),
                                existing_provider,
                                provider_key
                            );
                        }
                    }
                }
            }
        }

        // Local ownership is settled before filtering. Keep locally owned
        // candidates for the name/description search after release projection.
        let facets = CatalogFacets::new(query);
        let mut modules = modules_by_slug
            .into_values()
            .filter_map(|(provider, module)| {
                let local_manifest = provider.is_none();
                (!local_manifest || facets.matches(&module)).then_some(
                    MarketplaceCatalogCandidate {
                        module,
                        local_manifest,
                    },
                )
            })
            .collect::<Vec<_>>();
        modules.sort_by(|left, right| left.module.slug.cmp(&right.module.slug));
        Ok(modules)
    }

    pub async fn get_module(
        &self,
        manifest: &ModulesManifest,
        registry: &ModuleRegistry,
        query: &MarketplaceCatalogQuery,
        slug: &str,
    ) -> anyhow::Result<Option<CatalogManifestModule>> {
        for provider in self.local_providers() {
            if let Some(module) = provider.get_module(manifest, registry, query, slug).await? {
                return Ok(Some(module));
            }
        }

        let mut remote_match: Option<(&str, CatalogManifestModule)> = None;
        for provider in self.remote_providers() {
            if let Some(module) = provider.get_module(manifest, registry, query, slug).await? {
                if let Some((existing_provider, _)) = remote_match {
                    anyhow::bail!(
                        "marketplace slug collision for `{slug}` between providers `{existing_provider}` and `{}`",
                        provider.provider_key()
                    );
                }
                remote_match = Some((provider.provider_key(), module));
            }
        }

        Ok(remote_match.map(|(_, module)| module))
    }

    fn local_providers(&self) -> impl Iterator<Item = &dyn MarketplaceCatalogProvider> {
        self.providers
            .iter()
            .map(Arc::as_ref)
            .filter(|provider| provider.is_local_manifest())
    }

    fn remote_providers(&self) -> impl Iterator<Item = &dyn MarketplaceCatalogProvider> {
        self.providers
            .iter()
            .map(Arc::as_ref)
            .filter(|provider| !provider.is_local_manifest())
    }

    pub fn provider_keys(&self) -> Vec<String> {
        self.providers
            .iter()
            .map(|provider| provider.provider_key().to_string())
            .collect()
    }

    pub(crate) fn remote_provider_health(
        &self,
    ) -> impl Iterator<Item = MarketplaceProviderHealthSnapshot> + '_ {
        self.remote_providers()
            .map(|provider| provider.health_snapshot())
    }
}

pub fn marketplace_catalog_from_context(
    ctx: &ServerRuntimeContext,
) -> Arc<MarketplaceCatalogService> {
    ctx.shared_get_or_insert_with(|| {
        SharedMarketplaceCatalogService(Arc::new(MarketplaceCatalogService::local_only()))
    })
    .0
}

pub fn registry_catalog_path() -> &'static str {
    REGISTRY_CATALOG_PATH
}

pub fn registry_catalog_module_path() -> &'static str {
    REGISTRY_CATALOG_MODULE_PATH
}

pub fn registry_publish_path() -> &'static str {
    REGISTRY_PUBLISH_PATH
}

pub fn registry_publish_status_path() -> &'static str {
    REGISTRY_PUBLISH_STATUS_PATH
}

pub fn registry_publish_artifact_path() -> &'static str {
    REGISTRY_PUBLISH_ARTIFACT_PATH
}

pub fn registry_publish_external_stage_path() -> &'static str {
    REGISTRY_PUBLISH_EXTERNAL_STAGE_PATH
}

pub fn registry_publish_platform_build_stage_path() -> &'static str {
    REGISTRY_PUBLISH_PLATFORM_BUILD_STAGE_PATH
}

pub fn registry_publish_author_signature_path() -> &'static str {
    REGISTRY_PUBLISH_AUTHOR_SIGNATURE_PATH
}

pub fn registry_publish_validate_path() -> &'static str {
    REGISTRY_PUBLISH_VALIDATE_PATH
}

pub fn registry_publish_stage_report_path() -> &'static str {
    REGISTRY_PUBLISH_STAGE_REPORT_PATH
}

pub fn registry_publish_approve_path() -> &'static str {
    REGISTRY_PUBLISH_APPROVE_PATH
}

pub fn registry_publish_reject_path() -> &'static str {
    REGISTRY_PUBLISH_REJECT_PATH
}

pub fn registry_publish_request_changes_path() -> &'static str {
    REGISTRY_PUBLISH_REQUEST_CHANGES_PATH
}

pub fn registry_publish_hold_path() -> &'static str {
    REGISTRY_PUBLISH_HOLD_PATH
}

pub fn registry_publish_resume_path() -> &'static str {
    REGISTRY_PUBLISH_RESUME_PATH
}

pub fn registry_runner_claim_path() -> &'static str {
    REGISTRY_RUNNER_CLAIM_PATH
}

pub fn registry_runner_heartbeat_path() -> &'static str {
    REGISTRY_RUNNER_HEARTBEAT_PATH
}

pub fn registry_runner_complete_path() -> &'static str {
    REGISTRY_RUNNER_COMPLETE_PATH
}

pub fn registry_runner_fail_path() -> &'static str {
    REGISTRY_RUNNER_FAIL_PATH
}

pub fn registry_owner_transfer_path() -> &'static str {
    REGISTRY_OWNER_TRANSFER_PATH
}

pub fn registry_yank_path() -> &'static str {
    REGISTRY_YANK_PATH
}

pub fn registry_unyank_path() -> &'static str {
    REGISTRY_UNYANK_PATH
}

pub fn registry_catalog_from_modules(
    modules: Vec<CatalogManifestModule>,
) -> RegistryCatalogResponse {
    let mut modules = modules
        .into_iter()
        .map(RegistryCatalogModule::from_catalog_module)
        .collect::<Vec<_>>();
    modules.sort_by(|left, right| left.slug.cmp(&right.slug));

    RegistryCatalogResponse {
        schema_version: REGISTRY_CATALOG_SCHEMA_VERSION,
        modules,
    }
}

fn catalog_filter_key(value: &str) -> String {
    if value.is_ascii() {
        return value.to_ascii_lowercase();
    }
    // Normalize canonically equivalent spellings without removing accents,
    // and fold Unicode case independently of the server's locale.
    let decomposed: String = value.nfd().collect();
    UniCase::unicode(decomposed)
        .to_folded_case()
        .nfc()
        .collect()
}

fn catalog_filter_term(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(catalog_filter_key)
}

pub(super) struct CatalogTextSearch(Option<String>);

impl CatalogTextSearch {
    pub(super) fn new(term: Option<&str>) -> Self {
        Self(catalog_filter_term(term))
    }

    pub(super) fn is_active(&self) -> bool {
        self.0.is_some()
    }

    pub(super) fn matches(
        &self,
        slug: &str,
        name: Option<&str>,
        description: Option<&str>,
    ) -> bool {
        self.0.as_deref().is_none_or(|search| {
            catalog_filter_key(slug).contains(search)
                || [name, description]
                    .into_iter()
                    .flatten()
                    .any(|value| catalog_filter_key(value).contains(search))
        })
    }
}

struct CatalogFacets {
    category: Option<String>,
    tag: Option<String>,
}

impl CatalogFacets {
    fn new(query: &MarketplaceCatalogQuery) -> Self {
        Self {
            category: catalog_filter_term(query.category.as_deref()),
            tag: catalog_filter_term(query.tag.as_deref()),
        }
    }

    fn matches(&self, module: &CatalogManifestModule) -> bool {
        self.category.as_deref().is_none_or(|category| {
            module
                .category
                .as_deref()
                .is_some_and(|value| catalog_filter_key(value) == category)
        }) && self.tag.as_deref().is_none_or(|tag| {
            module
                .tags
                .iter()
                .any(|value| catalog_filter_key(value) == tag)
        })
    }
}

pub(crate) fn filter_catalog_modules(
    modules: Vec<CatalogManifestModule>,
    query: &MarketplaceCatalogQuery,
) -> Vec<CatalogManifestModule> {
    let search = CatalogTextSearch::new(query.search.as_deref());
    let facets = CatalogFacets::new(query);
    modules
        .into_iter()
        .filter(|module| {
            facets.matches(module)
                && search.matches(
                    &module.slug,
                    module.name.as_deref(),
                    module.description.as_deref(),
                )
        })
        .collect()
}

fn compare_registry_versions(
    left: &CatalogModuleVersion,
    right: &CatalogModuleVersion,
) -> Ordering {
    left.yanked
        .cmp(&right.yanked)
        .then_with(|| compare_registry_semver_desc(&left.version, &right.version))
        .then_with(|| right.published_at.cmp(&left.published_at))
        .then_with(|| right.version.cmp(&left.version))
}

fn compare_registry_semver_desc(left: &str, right: &str) -> Ordering {
    match (Version::parse(left), Version::parse(right)) {
        (Ok(left), Ok(right)) => right.cmp(&left),
        (Ok(_), Err(_)) => Ordering::Less,
        (Err(_), Ok(_)) => Ordering::Greater,
        (Err(_), Err(_)) => Ordering::Equal,
    }
}

#[cfg(test)]
fn validate_registry_schema_version(schema_version: u32) -> anyhow::Result<()> {
    if schema_version == REGISTRY_CATALOG_SCHEMA_VERSION {
        return Ok(());
    }

    anyhow::bail!(
        "Unsupported registry catalog schema_version={schema_version}; expected {}",
        REGISTRY_CATALOG_SCHEMA_VERSION
    );
}

pub fn validate_registry_mutation_schema_version(schema_version: u32) -> anyhow::Result<()> {
    if schema_version == REGISTRY_MUTATION_SCHEMA_VERSION {
        return Ok(());
    }

    anyhow::bail!(
        "Unsupported registry mutation schema_version={schema_version}; expected {}",
        REGISTRY_MUTATION_SCHEMA_VERSION
    );
}

fn default_registry_source() -> String {
    "registry".to_string()
}

fn default_registry_catalog_schema_version() -> u32 {
    REGISTRY_CATALOG_SCHEMA_VERSION
}

fn default_registry_mutation_schema_version() -> u32 {
    REGISTRY_MUTATION_SCHEMA_VERSION
}

fn default_registry_ownership() -> String {
    "third_party".to_string()
}

fn default_registry_trust_level() -> String {
    "unverified".to_string()
}

fn normalize_optional_registry_publisher(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn normalize_optional_registry_checksum(value: Option<String>) -> Option<String> {
    let value = value?.trim().to_ascii_lowercase();
    (value.len() == 64 && value.chars().all(|ch| ch.is_ascii_hexdigit())).then_some(value)
}

fn normalize_optional_registry_published_at(value: Option<String>) -> Option<String> {
    let value = value?.trim().to_string();
    if value.is_empty() {
        return None;
    }

    DateTime::parse_from_rfc3339(&value).ok().map(|value| {
        value
            .with_timezone(&Utc)
            .to_rfc3339_opts(SecondsFormat::Secs, true)
    })
}

fn normalize_registry_versions(
    mut versions: Vec<CatalogModuleVersion>,
) -> Vec<CatalogModuleVersion> {
    for version in &mut versions {
        version.published_at =
            normalize_optional_registry_published_at(version.published_at.take());
        version.checksum_sha256 =
            normalize_optional_registry_checksum(version.checksum_sha256.take());
    }

    versions.sort_by(compare_registry_versions);
    versions
}

#[cfg(test)]
pub(super) fn catalog_test_module(
    slug: &str,
    source: &str,
    crate_name: &str,
) -> CatalogManifestModule {
    CatalogManifestModule {
        slug: slug.to_string(),
        source: source.to_string(),
        crate_name: crate_name.to_string(),
        name: None,
        category: None,
        tags: Vec::new(),
        icon_url: None,
        banner_url: None,
        screenshots: Vec::new(),
        version: None,
        description: None,
        git: None,
        rev: None,
        path: None,
        required: false,
        depends_on: Vec::new(),
        ownership: "third_party".to_string(),
        trust_level: "unverified".to_string(),
        rustok_min_version: None,
        rustok_max_version: None,
        publisher: None,
        checksum_sha256: None,
        signature: None,
        versions: Vec::new(),
        has_admin_ui: false,
        has_storefront_ui: false,
        ui_classification: "no-ui".to_string(),
        recommended_admin_surfaces: Vec::new(),
        showcase_admin_surfaces: Vec::new(),
        settings_schema: HashMap::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_catalog_lookup_reuses_one_runtime_provider_chain() {
        let ctx = ServerRuntimeContext::new(
            sea_orm::DatabaseConnection::default(),
            crate::common::settings::RustokSettings::default(),
        );
        let barrier = std::sync::Barrier::new(8);
        let catalogs = std::thread::scope(|scope| {
            let callers: Vec<_> = (0..8)
                .map(|_| {
                    let ctx = &ctx;
                    let barrier = &barrier;
                    scope.spawn(move || {
                        barrier.wait();
                        marketplace_catalog_from_context(ctx)
                    })
                })
                .collect();
            callers
                .into_iter()
                .map(|caller| caller.join().unwrap())
                .collect::<Vec<_>>()
        });
        let published = marketplace_catalog_from_context(&ctx);
        for catalog in catalogs {
            assert!(Arc::ptr_eq(&catalog, &published));
        }
    }

    use crate::modules::ModulesManifest;

    #[test]
    fn publish_status_response_preserves_the_complete_validation_stage_contract() {
        let response = RegistryPublishStatusResponse::from(RegistryPublishStatus {
            request_id: "request-1".to_string(),
            revision: 4,
            attachment_revision: Some(2),
            slug: "forum".to_string(),
            version: "1.2.3".to_string(),
            status: "validating".to_string(),
            artifact_origin: "platform_built".to_string(),
            accepted: true,
            warnings: Vec::new(),
            errors: Vec::new(),
            follow_up_gates: vec![RegistryFollowUpGateLifecycle {
                key: "platform_build".to_string(),
                status: "pending".to_string(),
                detail: "Awaiting build".to_string(),
                updated_at: "2026-09-08T00:00:00Z".to_string(),
            }],
            validation_stages: vec![RegistryValidationStageLifecycle {
                key: "targeted_tests".to_string(),
                status: "running".to_string(),
                detail: "Executing targeted tests".to_string(),
                attempt_number: 2,
                updated_at: "2026-09-08T00:00:00Z".to_string(),
                started_at: Some("2026-09-08T00:00:00Z".to_string()),
                finished_at: None,
                execution_mode: "remote".to_string(),
                runnable: true,
                requires_manual_confirmation: false,
                allowed_terminal_reason_codes: vec!["test_failure".to_string()],
                suggested_pass_reason_code: None,
                suggested_failure_reason_code: Some("test_failure".to_string()),
                suggested_blocked_reason_code: None,
            }],
            approval_override_required: false,
            approval_publisher_id: None,
            approval_override_reason_codes: Vec::new(),
            governance_actions: vec![RegistryGovernanceActionLifecycle {
                key: "hold".to_string(),
                reason_required: true,
                reason_code_required: true,
                reason_codes: vec!["release_window".to_string()],
                destructive: false,
            }],
            next_step: None,
        });

        assert_eq!(response.attachment_revision, Some(2));
        let stage = response
            .validation_stages
            .first()
            .expect("validation stage");
        assert_eq!(stage.execution_mode, "remote");
        assert!(stage.runnable);
        assert_eq!(
            stage.allowed_terminal_reason_codes,
            vec!["test_failure".to_string()]
        );
        assert_eq!(
            stage.suggested_failure_reason_code.as_deref(),
            Some("test_failure")
        );
    }

    #[test]
    fn validation_stage_report_rejects_removed_detail_field() {
        let result =
            serde_json::from_value::<RegistryValidationStageReportRequest>(serde_json::json!({
                "stage": "targeted_tests",
                "status": "passed",
                "detail": "deprecated ignored input",
                "reason_code": "test_failure",
            }));

        assert!(result.is_err());
    }

    #[test]
    fn remote_terminal_requires_the_revision_issued_with_its_claim() {
        let terminal =
            serde_json::from_value::<RegistryRunnerCompletionRequest>(serde_json::json!({
                "runner_id": "runner-1",
                "expectedRequestRevision": 6,
                "detail": null,
                "reason_code": "local_runner_passed",
            }))
            .expect("terminal request");
        assert_eq!(terminal.expected_request_revision, 6);

        let missing_revision =
            serde_json::from_value::<RegistryRunnerCompletionRequest>(serde_json::json!({
                "runner_id": "runner-1",
                "detail": null,
                "reason_code": "local_runner_passed",
            }));
        assert!(missing_revision.is_err());
    }

    struct TestProvider {
        key: &'static str,
        local: bool,
        modules: Vec<CatalogManifestModule>,
    }

    #[async_trait]
    impl MarketplaceCatalogProvider for TestProvider {
        fn provider_key(&self) -> &str {
            self.key
        }

        fn is_local_manifest(&self) -> bool {
            self.local
        }

        async fn list_modules(
            &self,
            _manifest: &ModulesManifest,
            _registry: &ModuleRegistry,
            query: &MarketplaceCatalogQuery,
        ) -> anyhow::Result<Vec<CatalogManifestModule>> {
            Ok(filter_catalog_modules(self.modules.clone(), query))
        }
    }

    #[tokio::test]
    async fn provider_order_keeps_first_provider_as_canonical_slug_source() {
        let service = MarketplaceCatalogService::new(vec![
            Arc::new(TestProvider {
                key: "local-manifest",
                local: true,
                modules: vec![
                    catalog_test_module("blog", "path", "rustok-blog"),
                    catalog_test_module("forum", "path", "rustok-forum"),
                ],
            }),
            Arc::new(TestProvider {
                key: "registry",
                local: false,
                modules: vec![
                    catalog_test_module("blog", "registry", "community-blog"),
                    catalog_test_module("seo", "registry", "rustok-seo"),
                ],
            }),
        ]);

        let modules = service
            .list_candidates(
                &ModulesManifest::default(),
                &ModuleRegistry::new(),
                &MarketplaceCatalogQuery::default(),
            )
            .await
            .expect("catalog providers should resolve");

        assert_eq!(
            modules
                .iter()
                .map(|candidate| candidate.module.slug.as_str())
                .collect::<Vec<_>>(),
            vec!["blog", "forum", "seo"]
        );
        assert!(modules[0].local_manifest);
        assert_eq!(modules[0].module.source, "path");
        assert_eq!(modules[0].module.crate_name, "rustok-blog");
    }

    #[tokio::test]
    async fn remote_slug_collisions_fail_closed() {
        let service = MarketplaceCatalogService::new(vec![
            Arc::new(TestProvider {
                key: LOCAL_MANIFEST_PROVIDER_KEY,
                local: false,
                modules: vec![catalog_test_module("shared", "registry", "alpha-shared")],
            }),
            Arc::new(TestProvider {
                key: "registry-beta",
                local: false,
                modules: vec![catalog_test_module("shared", "registry", "beta-shared")],
            }),
            Arc::new(TestProvider {
                key: LOCAL_MANIFEST_PROVIDER_KEY,
                local: true,
                modules: Vec::new(),
            }),
        ]);

        assert_eq!(
            service
                .remote_provider_health()
                .map(|health| health.provider)
                .collect::<Vec<_>>(),
            [LOCAL_MANIFEST_PROVIDER_KEY, "registry-beta"],
        );
        let error = service
            .list_candidates(
                &ModulesManifest::default(),
                &ModuleRegistry::new(),
                &MarketplaceCatalogQuery::default(),
            )
            .await
            .expect_err("remote slug collision must fail closed");

        assert!(error.to_string().contains(LOCAL_MANIFEST_PROVIDER_KEY));
        assert!(error.to_string().contains("registry-beta"));

        let detail_error = service
            .get_module(
                &ModulesManifest::default(),
                &ModuleRegistry::new(),
                &MarketplaceCatalogQuery::default(),
                "shared",
            )
            .await
            .expect_err("a remote provider name does not grant local precedence");
        assert!(
            detail_error
                .to_string()
                .contains(LOCAL_MANIFEST_PROVIDER_KEY)
        );
        assert!(detail_error.to_string().contains("registry-beta"));
    }

    #[tokio::test]
    async fn provider_order_keeps_first_provider_for_single_module_lookup() {
        let service = MarketplaceCatalogService::new(vec![
            Arc::new(TestProvider {
                key: "local-manifest",
                local: true,
                modules: vec![catalog_test_module("blog", "path", "rustok-blog")],
            }),
            Arc::new(TestProvider {
                key: "registry",
                local: false,
                modules: vec![catalog_test_module("blog", "registry", "community-blog")],
            }),
        ]);

        let module = service
            .get_module(
                &ModulesManifest::default(),
                &ModuleRegistry::new(),
                &MarketplaceCatalogQuery::default(),
                "blog",
            )
            .await
            .expect("catalog providers should resolve")
            .expect("module should resolve");

        assert_eq!(module.source, "path");
        assert_eq!(module.crate_name, "rustok-blog");
    }

    #[tokio::test]
    async fn catalog_list_keeps_local_slug_authority_when_only_remotes_match() {
        let local = catalog_test_module("blog", "path", "rustok-blog");
        let matches = |slug, crate_name| {
            let mut module = catalog_test_module(slug, "registry", crate_name);
            module.name = Some("Community translations".into());
            module
        };
        let service = MarketplaceCatalogService::new(vec![
            Arc::new(TestProvider {
                key: "registry-alpha",
                local: false,
                modules: vec![
                    matches("blog", "alpha-blog"),
                    matches("seo", "community-seo"),
                    catalog_test_module("stats", "registry", "community-stats"),
                ],
            }),
            Arc::new(TestProvider {
                key: "registry-beta",
                local: false,
                modules: vec![matches("blog", "beta-blog")],
            }),
            Arc::new(TestProvider {
                key: LOCAL_MANIFEST_PROVIDER_KEY,
                local: true,
                modules: vec![local],
            }),
        ]);
        let manifest = ModulesManifest::default();
        let registry = ModuleRegistry::new();
        let query = MarketplaceCatalogQuery {
            search: Some("Translations".into()),
            ..Default::default()
        };
        let modules = service
            .list_candidates(&manifest, &registry, &query)
            .await
            .unwrap();
        assert_eq!(
            modules
                .iter()
                .map(|candidate| candidate.module.slug.as_str())
                .collect::<Vec<_>>(),
            ["blog", "seo"]
        );
        assert!(modules[0].local_manifest);
        assert!(!modules[1].local_manifest);
        let module = service
            .get_module(&manifest, &registry, &query, "blog")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(module.crate_name, "rustok-blog");
    }

    #[tokio::test]
    async fn catalog_list_matches_unicode_facets_without_prefiltering_local_text() {
        let mut matching = catalog_test_module("blog", "path", "rustok-blog");
        matching.name = Some("Журнал".into());
        matching.category = Some("Café".into());
        matching.tags = vec!["Straße".into()];
        let mut other = matching.clone();
        other.slug = "other".into();
        other.tags = vec!["Hauptstraße".into()];
        let service = MarketplaceCatalogService::new(vec![Arc::new(TestProvider {
            key: LOCAL_MANIFEST_PROVIDER_KEY,
            local: true,
            modules: vec![matching, other],
        })]);

        let modules = service
            .list_candidates(
                &ModulesManifest::default(),
                &ModuleRegistry::new(),
                &MarketplaceCatalogQuery {
                    search: Some("Metadata from the release projection".into()),
                    category: Some("CAFE\u{0301}".into()),
                    tag: Some("STRASSE".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(modules.len(), 1);
        assert_eq!(modules[0].module.slug, "blog");
        assert!(modules[0].local_manifest);
    }

    #[test]
    fn registry_catalog_module_defaults_to_registry_metadata() {
        let module = RegistryCatalogModule {
            slug: "seo".to_string(),
            source: default_registry_source(),
            crate_name: "rustok-seo".to_string(),
            name: Some("SEO".to_string()),
            category: Some("marketing".to_string()),
            tags: vec!["marketing".to_string(), "seo".to_string()],
            icon_url: Some("https://cdn.example.test/modules/seo/icon.svg".to_string()),
            banner_url: Some("https://cdn.example.test/modules/seo/banner.png".to_string()),
            screenshots: vec![
                "https://cdn.example.test/modules/seo/screenshot-1.png".to_string(),
                "https://cdn.example.test/modules/seo/screenshot-2.png".to_string(),
            ],
            version: Some("1.2.0".to_string()),
            description: Some("SEO tools".to_string()),
            content_format: default_marketplace_content_format(),
            content_trust: default_marketplace_content_trust(),
            git: None,
            rev: None,
            path: None,
            required: false,
            depends_on: vec!["content".to_string()],
            ownership: default_registry_ownership(),
            trust_level: default_registry_trust_level(),
            rustok_min_version: None,
            rustok_max_version: None,
            publisher: Some("RusTok Labs".to_string()),
            checksum_sha256: Some(
                "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
            ),
            signature: Some("sig-1".to_string()),
            versions: vec![RegistryCatalogVersion {
                version: "1.2.0".to_string(),
                changelog: Some("Initial release".to_string()),
                yanked: false,
                published_at: Some("2026-03-08T00:00:00Z".to_string()),
                checksum_sha256: Some(
                    "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_string(),
                ),
                signature: Some("sig-1".to_string()),
                artifact: None,
            }],
            recommended_admin_surfaces: vec!["leptos-admin".to_string()],
            showcase_admin_surfaces: vec!["next-admin".to_string()],
            settings_schema: HashMap::new(),
        }
        .into_catalog_module();

        assert_eq!(module.source, "registry");
        assert_eq!(module.ownership, "third_party");
        assert_eq!(module.trust_level, "unverified");
        assert_eq!(module.crate_name, "rustok-seo");
        assert_eq!(module.name.as_deref(), Some("SEO"));
        assert_eq!(module.category.as_deref(), Some("marketing"));
        assert_eq!(module.tags, vec!["marketing", "seo"]);
        assert_eq!(
            module.icon_url.as_deref(),
            Some("https://cdn.example.test/modules/seo/icon.svg")
        );
        assert_eq!(
            module.banner_url.as_deref(),
            Some("https://cdn.example.test/modules/seo/banner.png")
        );
        assert_eq!(module.screenshots.len(), 2);
        assert_eq!(module.description.as_deref(), Some("SEO tools"));
        assert_eq!(module.publisher.as_deref(), Some("RusTok Labs"));
        assert_eq!(
            module.checksum_sha256.as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert_eq!(module.versions.len(), 1);
        assert_eq!(
            module.versions[0].checksum_sha256.as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
    }

    #[test]
    fn registry_catalog_from_modules_normalizes_registry_surface() {
        let response = registry_catalog_from_modules(vec![CatalogManifestModule {
            slug: "blog".to_string(),
            source: "path".to_string(),
            crate_name: "rustok-blog".to_string(),
            name: Some("Blog".to_string()),
            category: Some("content".to_string()),
            tags: vec!["content".to_string(), "editorial".to_string()],
            icon_url: Some("https://cdn.example.test/modules/blog/icon.svg".to_string()),
            banner_url: Some("https://cdn.example.test/modules/blog/banner.png".to_string()),
            screenshots: vec!["https://cdn.example.test/modules/blog/screenshot-1.png".to_string()],
            version: Some("1.4.0".to_string()),
            description: Some("Blog module".to_string()),
            git: Some("https://example.test/blog.git".to_string()),
            rev: Some("abc123".to_string()),
            path: Some("../../crates/modules/rustok-blog".to_string()),
            required: false,
            depends_on: vec!["content".to_string()],
            ownership: "first_party".to_string(),
            trust_level: "verified".to_string(),
            rustok_min_version: Some("0.9.0".to_string()),
            rustok_max_version: None,
            publisher: Some("RusTok Labs".to_string()),
            checksum_sha256: Some(
                "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string(),
            ),
            signature: Some("sig123".to_string()),
            versions: Vec::new(),
            has_admin_ui: false,
            has_storefront_ui: false,
            ui_classification: "no-ui".to_string(),
            recommended_admin_surfaces: vec!["leptos-admin".to_string()],
            showcase_admin_surfaces: vec!["next-admin".to_string()],
            settings_schema: HashMap::new(),
        }]);

        let module = response
            .modules
            .into_iter()
            .next()
            .expect("catalog response should contain module");

        assert_eq!(response.schema_version, REGISTRY_CATALOG_SCHEMA_VERSION);
        assert_eq!(module.source, "registry");
        assert_eq!(module.name.as_deref(), Some("Blog"));
        assert_eq!(module.category.as_deref(), Some("content"));
        assert_eq!(module.tags, vec!["content", "editorial"]);
        assert_eq!(
            module.icon_url.as_deref(),
            Some("https://cdn.example.test/modules/blog/icon.svg")
        );
        assert_eq!(
            module.banner_url.as_deref(),
            Some("https://cdn.example.test/modules/blog/banner.png")
        );
        assert_eq!(
            module.screenshots,
            vec!["https://cdn.example.test/modules/blog/screenshot-1.png"]
        );
        assert_eq!(module.description.as_deref(), Some("Blog module"));
        assert_eq!(module.path, None);
        assert_eq!(module.git, None);
        assert_eq!(module.rev, None);
        assert_eq!(module.versions.len(), 1);
        assert_eq!(module.versions[0].version, "1.4.0");
        assert_eq!(
            module.checksum_sha256.as_deref(),
            Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
        );
    }

    #[test]
    fn registry_catalog_response_deserializes_internal_contract() {
        let payload = serde_json::json!({
            "schema_version": 1,
            "modules": [
                {
                    "slug": "seo",
                    "crate": "rustok-seo",
                    "name": "SEO",
                    "category": "marketing",
                    "tags": ["marketing", "seo"],
                    "icon_url": "https://cdn.example.test/modules/seo/icon.svg",
                    "banner_url": "https://cdn.example.test/modules/seo/banner.png",
                    "screenshots": [
                        "https://cdn.example.test/modules/seo/screenshot-1.png"
                    ],
                    "version": "1.2.0",
                    "description": "SEO tools",
                    "depends_on": ["content"],
                    "publisher": "RusTok Labs",
                    "checksum_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "signature": "sig-1",
                    "recommended_admin_surfaces": ["leptos-admin"],
                    "versions": [
                        {
                            "version": "1.2.0",
                            "checksum_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                            "signature": "sig-1",
                            "published_at": "2026-03-08T00:00:00Z"
                        }
                    ]
                }
            ]
        });

        let response: RegistryCatalogResponse =
            serde_json::from_value(payload).expect("registry payload should deserialize");
        let module = response
            .modules
            .into_iter()
            .next()
            .expect("registry payload should contain module");

        assert_eq!(module.slug, "seo");
        assert_eq!(module.source, "registry");
        assert_eq!(module.crate_name, "rustok-seo");
        assert_eq!(module.name.as_deref(), Some("SEO"));
        assert_eq!(module.category.as_deref(), Some("marketing"));
        assert_eq!(module.tags, vec!["marketing", "seo"]);
        assert_eq!(
            module.icon_url.as_deref(),
            Some("https://cdn.example.test/modules/seo/icon.svg")
        );
        assert_eq!(
            module.banner_url.as_deref(),
            Some("https://cdn.example.test/modules/seo/banner.png")
        );
        assert_eq!(
            module.screenshots,
            vec!["https://cdn.example.test/modules/seo/screenshot-1.png"]
        );
        assert_eq!(module.description.as_deref(), Some("SEO tools"));
        assert_eq!(module.content_format, MODULE_MARKETPLACE_CONTENT_FORMAT);
        assert_eq!(module.content_trust, MODULE_MARKETPLACE_CONTENT_TRUST);
        assert_eq!(module.ownership, "third_party");
        assert_eq!(module.trust_level, "unverified");
        assert_eq!(module.publisher.as_deref(), Some("RusTok Labs"));
        assert_eq!(module.versions.len(), 1);
    }

    #[test]
    fn registry_catalog_module_drops_invalid_publish_metadata() {
        let module = RegistryCatalogModule {
            slug: "seo".to_string(),
            source: default_registry_source(),
            crate_name: "rustok-seo".to_string(),
            name: Some("SEO".to_string()),
            category: None,
            tags: Vec::new(),
            icon_url: None,
            banner_url: None,
            screenshots: Vec::new(),
            version: Some("1.2.0".to_string()),
            description: Some("SEO tools".to_string()),
            content_format: default_marketplace_content_format(),
            content_trust: default_marketplace_content_trust(),
            git: None,
            rev: None,
            path: None,
            required: false,
            depends_on: Vec::new(),
            ownership: default_registry_ownership(),
            trust_level: default_registry_trust_level(),
            rustok_min_version: None,
            rustok_max_version: None,
            publisher: Some("   ".to_string()),
            checksum_sha256: Some("not-a-checksum".to_string()),
            signature: Some("sig-1".to_string()),
            versions: vec![RegistryCatalogVersion {
                version: "1.2.0".to_string(),
                changelog: None,
                yanked: false,
                published_at: Some("2026-03-08T00:00:00Z".to_string()),
                checksum_sha256: Some("still-not-a-checksum".to_string()),
                signature: Some("sig-1".to_string()),
                artifact: None,
            }],
            recommended_admin_surfaces: Vec::new(),
            showcase_admin_surfaces: Vec::new(),
            settings_schema: HashMap::new(),
        }
        .into_catalog_module();

        assert_eq!(module.publisher, None);
        assert_eq!(module.checksum_sha256, None);
        assert_eq!(module.versions.len(), 1);
        assert_eq!(module.versions[0].checksum_sha256, None);
    }

    #[test]
    fn registry_catalog_module_normalizes_and_sorts_version_trail() {
        let module = RegistryCatalogModule {
            slug: "seo".to_string(),
            source: default_registry_source(),
            crate_name: "rustok-seo".to_string(),
            name: Some("SEO".to_string()),
            category: None,
            tags: Vec::new(),
            icon_url: None,
            banner_url: None,
            screenshots: Vec::new(),
            version: None,
            description: Some("SEO tools".to_string()),
            content_format: default_marketplace_content_format(),
            content_trust: default_marketplace_content_trust(),
            git: None,
            rev: None,
            path: None,
            required: false,
            depends_on: Vec::new(),
            ownership: default_registry_ownership(),
            trust_level: default_registry_trust_level(),
            rustok_min_version: None,
            rustok_max_version: None,
            publisher: Some("RusTok Labs".to_string()),
            checksum_sha256: None,
            signature: None,
            versions: vec![
                RegistryCatalogVersion {
                    version: "1.0.0".to_string(),
                    changelog: None,
                    yanked: false,
                    published_at: Some("2026-03-08T03:00:00+03:00".to_string()),
                    checksum_sha256: None,
                    signature: None,
                    artifact: None,
                },
                RegistryCatalogVersion {
                    version: "2.0.0".to_string(),
                    changelog: None,
                    yanked: false,
                    published_at: Some("2026-03-10T00:00:00Z".to_string()),
                    checksum_sha256: None,
                    signature: None,
                    artifact: None,
                },
                RegistryCatalogVersion {
                    version: "3.0.0".to_string(),
                    changelog: None,
                    yanked: true,
                    published_at: Some("not-a-date".to_string()),
                    checksum_sha256: None,
                    signature: None,
                    artifact: None,
                },
            ],
            recommended_admin_surfaces: Vec::new(),
            showcase_admin_surfaces: Vec::new(),
            settings_schema: HashMap::new(),
        }
        .into_catalog_module();

        assert_eq!(module.versions.len(), 3);
        assert_eq!(module.versions[0].version, "2.0.0");
        assert_eq!(module.versions[1].version, "1.0.0");
        assert_eq!(module.versions[2].version, "3.0.0");
        assert_eq!(
            module.versions[1].published_at.as_deref(),
            Some("2026-03-08T00:00:00Z")
        );
        assert_eq!(module.versions[2].published_at, None);
    }

    #[test]
    fn registry_schema_version_is_validated() {
        assert!(validate_registry_schema_version(1).is_ok());
        assert!(validate_registry_schema_version(2).is_err());
    }
}
