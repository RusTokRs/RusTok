//! Explicitly deployment-authorized marketplace admission, with distinct tenant and host authority.
//! No caller supplies OCI egress, verifier policy, or sandbox grants.
use std::{collections::BTreeSet, sync::Arc};

use rustok_api::{
    AuthContext, AuthPrincipalContext, HostAuthority, HostAuthorityContext,
    module_marketplace::{
        ArtifactAdmissionConfirmation, ArtifactAdmissionDependencyView,
        ArtifactAdmissionPreviewView, ArtifactAdmissionReceiptView,
    },
};
use rustok_modules::{
    ArtifactAdmissionCommand, ArtifactAdmissionLimits, ArtifactAdmissionReceiptRequest,
    ArtifactAdmissionResult, ArtifactOperatorAuthorizer, ArtifactRegistry,
    ArtifactServingAuthorization, ArtifactServingPolicy, ArtifactVerificationEvidence,
    ControlPlaneInfrastructure, InstalledModuleArtifact, ModuleArtifactPackage,
    ModuleCommandContext, ModuleControlPlane, ModuleInstallationError, ModuleInstallationScope,
    OciArtifactReference, OciDistributionArtifactRegistry, PublishedArtifactDependencyReview,
    TrustPolicyRevision,
};
use rustok_rbac::RbacArtifactPermissionCatalog;
use rustok_sandbox::{CapabilityGrant, SandboxLimits, SandboxPolicy};
use rustok_verification_transport::{GrpcArtifactRegistry, GrpcTrustVerifier};
use rustok_worker_transport::MutualTlsClientConfig;
use serde::Deserialize;
use uuid::Uuid;

use crate::{
    error::{Error, Result, http_error},
    services::{
        artifact_security::{
            ArtifactSecurityAuthorizationError, ServerArtifactSecurityAuthorizer,
            artifact_security_authority_provider, authorize_artifact_security_operator,
        },
        event_bus::transactional_event_bus_from_context,
        server_runtime_context::ServerRuntimeContext,
    },
};

const MAX_POLICY_BYTES: usize = 1024 * 1024;
const MAX_REGISTRIES: usize = 32;
const MAX_RELEASE_POLICIES: usize = 512;
const MAX_CONCURRENT_INITIAL_ADMISSIONS: usize = 2;

#[derive(Clone)]
struct InitialAdmissionConfig {
    endpoint: String,
    tls: MutualTlsClientConfig,
    policy: Arc<InitialAdmissionPolicy>,
    private_registry: Option<PrivateRegistryConfig>,
    admission_slots: Arc<tokio::sync::Semaphore>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct InitialAdmissionPolicy {
    trust_policy_revision: u64,
    capability_policy_revision: u64,
    registries: Vec<AllowedRegistry>,
    releases: Vec<ApprovedReleasePolicy>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct AllowedRegistry {
    registry_id: String,
    host: String,
    #[serde(default)]
    access: RegistryAccess,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RegistryAccess {
    #[default]
    Anonymous,
    Private,
}

#[derive(Clone)]
struct PrivateRegistryConfig {
    endpoint: String,
    tls: MutualTlsClientConfig,
}

enum InitialAdmissionRegistry {
    Anonymous(OciDistributionArtifactRegistry),
    Private(GrpcArtifactRegistry),
}

#[async_trait::async_trait]
impl ArtifactRegistry for InitialAdmissionRegistry {
    async fn fetch(
        &self,
        reference: &OciArtifactReference,
        limits: ArtifactAdmissionLimits,
    ) -> std::result::Result<ModuleArtifactPackage, ModuleInstallationError> {
        match self {
            Self::Anonymous(registry) => registry.fetch(reference, limits).await,
            Self::Private(registry) => registry.fetch(reference, limits).await,
        }
    }
}

fn validate_worker_endpoint(endpoint: &str) -> std::result::Result<(), ()> {
    let url = url::Url::parse(endpoint).map_err(|_| ())?;
    if url.scheme() != "https"
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(());
    }
    Ok(())
}

/// One explicit release approval for one installation scope. An empty grant list is an
/// explicit deny-all policy, not a silent fallback from descriptor claims.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApprovedReleasePolicy {
    // A missing tenant_id is invalid; only an explicit null approves platform scope.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    tenant_id: Option<Uuid>,
    slug: String,
    version: String,
    manifest_digest: String,
    payload_digest: String,
    capability_grant_revision: u64,
    /// Explicit tenant-effect approval of an already-admitted platform
    /// fallback. Never grants authority to admit or activate platform scope.
    #[serde(default)]
    allow_platform_fallback: bool,
    /// Explicit authorization to select this platform release as the globally
    /// inherited default. Admission alone does not authorize selection.
    #[serde(default)]
    allow_platform_serving: bool,
    grants: Vec<CapabilityGrant>,
    limits: SandboxLimits,
}

#[derive(Clone)]
struct RuntimeInitialAdmissionConfig(Option<Arc<InitialAdmissionConfig>>);

impl InitialAdmissionConfig {
    fn load() -> std::result::Result<Option<Self>, ()> {
        let endpoint = match std::env::var("RUSTOK_MODULE_INITIAL_ADMISSION_VERIFICATION_ENDPOINT")
        {
            Ok(value) => value,
            Err(std::env::VarError::NotPresent) => {
                // A private pull endpoint alone is never an admission configuration.
                return match std::env::var("RUSTOK_MODULE_INITIAL_ADMISSION_REGISTRY_ENDPOINT") {
                    Err(std::env::VarError::NotPresent) => Ok(None),
                    _ => Err(()),
                };
            }
            Err(_) => return Err(()),
        };
        validate_worker_endpoint(&endpoint)?;
        let policy =
            std::env::var("RUSTOK_MODULE_INITIAL_ADMISSION_POLICY_JSON").map_err(|_| ())?;
        let policy = Arc::new(InitialAdmissionPolicy::parse(&policy)?);
        let tls =
            MutualTlsClientConfig::from_env_prefix("RUSTOK_MODULE_INITIAL_ADMISSION_VERIFICATION")
                .map_err(|_| ())?;
        let private_endpoint =
            match std::env::var("RUSTOK_MODULE_INITIAL_ADMISSION_REGISTRY_ENDPOINT") {
                Ok(value) => Some(value),
                Err(std::env::VarError::NotPresent) => None,
                Err(_) => return Err(()),
            };
        let private_registry = match policy.private_registry_endpoint(private_endpoint)? {
            Some(endpoint) => Some(PrivateRegistryConfig {
                endpoint,
                tls: MutualTlsClientConfig::from_env_prefix(
                    "RUSTOK_MODULE_INITIAL_ADMISSION_REGISTRY",
                )
                .map_err(|_| ())?,
            }),
            None => None,
        };
        Ok(Some(Self {
            endpoint,
            tls,
            policy,
            private_registry,
            admission_slots: Arc::new(tokio::sync::Semaphore::new(
                MAX_CONCURRENT_INITIAL_ADMISSIONS,
            )),
        }))
    }

    async fn registry_for(
        &self,
        reference: &OciArtifactReference,
    ) -> Result<InitialAdmissionRegistry> {
        match self.policy.registry_access(&reference.registry)? {
            RegistryAccess::Anonymous => Ok(InitialAdmissionRegistry::Anonymous(
                OciDistributionArtifactRegistry::strict_anonymous().map_err(map_owner_error)?,
            )),
            RegistryAccess::Private => {
                let config = self.private_registry.as_ref().ok_or_else(unavailable)?;
                let endpoint = tonic::transport::Endpoint::from_shared(config.endpoint.clone())
                    .map_err(|_| unavailable())?;
                let registry =
                    GrpcArtifactRegistry::connect_with_tls(endpoint, config.tls.tls_config())
                        .await
                        .map_err(map_owner_error)?;
                Ok(InitialAdmissionRegistry::Private(registry))
            }
        }
    }

    async fn verifier(&self) -> Result<Arc<GrpcTrustVerifier>> {
        let endpoint = tonic::transport::Endpoint::from_shared(self.endpoint.clone())
            .map_err(|_| unavailable())?;
        let verifier = GrpcTrustVerifier::connect_with_tls(endpoint, self.tls.tls_config())
            .await
            .map_err(|_| unavailable())?;
        verifier
            .check_readiness()
            .await
            .map_err(|_| unavailable())?;
        Ok(Arc::new(verifier))
    }
}

/// Validate opt-in deployment configuration before an application host serves
/// requests; no request-time environment lookup can change that authority.
pub(crate) fn initialize(ctx: &ServerRuntimeContext) -> Result<()> {
    if ctx.shared_get::<RuntimeInitialAdmissionConfig>().is_some() {
        return Ok(());
    }
    let config = InitialAdmissionConfig::load()
        .map_err(|()| {
            Error::Message(
                "Invalid deployment-owned initial artifact admission configuration".into(),
            )
        })?
        .map(Arc::new);
    if config.is_some() && ctx.shared_get::<rustok_storage::StorageRuntime>().is_none() {
        return Err(Error::Message(
            "Configured initial artifact admission requires durable storage".into(),
        ));
    }
    ctx.shared_get_or_insert(RuntimeInitialAdmissionConfig(config));
    Ok(())
}

fn configured(ctx: &ServerRuntimeContext) -> Result<Arc<InitialAdmissionConfig>> {
    ctx.shared_get::<RuntimeInitialAdmissionConfig>()
        .and_then(|config| config.0)
        .ok_or_else(unavailable)
}

fn positive_revision(value: u64) -> bool {
    value > 0 && value <= i64::MAX as u64
}

fn canonical_digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|value| {
        value.len() == 64
            && value
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

fn valid_selection(slug: &str, version: &str) -> bool {
    rustok_api::is_valid_module_slug(slug)
        && version.len() <= 128
        && semver::Version::parse(version).is_ok()
}

fn reserved_native_slug(slug: &str) -> bool {
    static RESERVED: std::sync::LazyLock<BTreeSet<&'static str>> = std::sync::LazyLock::new(|| {
        crate::modules::manifest::builtin_module_catalog()
            .into_keys()
            .collect()
    });
    RESERVED.contains(slug)
}

fn valid_registry_host(host: &str) -> bool {
    OciArtifactReference::validate_registry_host(host).is_ok()
}

impl InitialAdmissionPolicy {
    fn parse(raw: &str) -> std::result::Result<Self, ()> {
        if raw.len() > MAX_POLICY_BYTES {
            return Err(());
        }
        let policy: Self = serde_json::from_str(raw).map_err(|_| ())?;
        let mut registry_ids = BTreeSet::new();
        let mut registry_access = std::collections::BTreeMap::new();
        let mut releases = BTreeSet::new();
        if !positive_revision(policy.trust_policy_revision)
            || !positive_revision(policy.capability_policy_revision)
            || policy.registries.is_empty()
            || policy.registries.len() > MAX_REGISTRIES
            || policy.releases.is_empty()
            || policy.releases.len() > MAX_RELEASE_POLICIES
        {
            return Err(());
        }
        for registry in &policy.registries {
            if rustok_modules::normalize_module_registry_id(&registry.registry_id).as_deref()
                != Some(registry.registry_id.as_str())
                || !valid_registry_host(&registry.host)
                || !registry_ids.insert(&registry.registry_id)
                || registry_access
                    .insert(&registry.host, registry.access)
                    .is_some_and(|previous| previous != registry.access)
            {
                return Err(());
            }
        }
        for release in &policy.releases {
            if release.tenant_id.is_some_and(|id| id.is_nil())
                || (release.tenant_id.is_none() && release.allow_platform_fallback)
                || (release.tenant_id.is_some() && release.allow_platform_serving)
                || !valid_selection(&release.slug, &release.version)
                || reserved_native_slug(&release.slug)
                || !canonical_digest(&release.manifest_digest)
                || !canonical_digest(&release.payload_digest)
                || !positive_revision(release.capability_grant_revision)
                || !releases.insert((release.tenant_id, &release.slug, &release.version))
            {
                return Err(());
            }
        }
        Ok(policy)
    }

    fn requires_private_registry(&self) -> bool {
        self.registries
            .iter()
            .any(|registry| registry.access == RegistryAccess::Private)
    }

    fn private_registry_endpoint(
        &self,
        endpoint: Option<String>,
    ) -> std::result::Result<Option<String>, ()> {
        match (self.requires_private_registry(), endpoint) {
            (true, Some(endpoint)) => {
                validate_worker_endpoint(&endpoint)?;
                Ok(Some(endpoint))
            }
            (false, None) => Ok(None),
            _ => Err(()),
        }
    }

    fn registry_access(&self, host: &str) -> Result<RegistryAccess> {
        self.registries
            .iter()
            .find(|registry| registry.host == host)
            .map(|registry| registry.access)
            .ok_or_else(|| {
                Error::Forbidden("Registry is outside deployment admission policy".into())
            })
    }

    fn select(
        &self,
        tenant_id: Option<Uuid>,
        slug: &str,
        version: &str,
    ) -> Result<&ApprovedReleasePolicy> {
        self.releases
            .iter()
            .find(|release| {
                release.tenant_id == tenant_id && release.slug == slug && release.version == version
            })
            .ok_or_else(|| {
                Error::Forbidden(
                    "No deployment-approved policy for this scope and published release".into(),
                )
            })
    }

    fn trust_policy(&self, release: &ApprovedReleasePolicy) -> TrustPolicyRevision {
        TrustPolicyRevision {
            trust_policy_revision: self.trust_policy_revision,
            capability_policy_revision: self.capability_policy_revision,
            capability_grant_revision: release.capability_grant_revision,
        }
    }

    fn command(
        &self,
        release: &ApprovedReleasePolicy,
        preview: PublishedArtifactDependencyReview,
        context: ModuleCommandContext,
    ) -> Result<ArtifactAdmissionCommand> {
        if context.tenant_id != release.tenant_id
            || preview.descriptor.slug != release.slug
            || preview.descriptor.version != release.version
            || preview.descriptor.module_kind != rustok_modules::ArtifactModuleKind::Optional
            || preview.descriptor.payload_kind
                == rustok_modules::ArtifactPayloadKind::StaticPromoted
            || preview.reference.digest != release.manifest_digest
            || preview.descriptor.artifact_digest != release.payload_digest
            || !self.registries.iter().any(|registry| {
                registry.registry_id == preview.registry_id
                    && registry.host == preview.reference.registry
            })
            || reserved_native_slug(&preview.descriptor.slug)
            || preview
                .dependency_review
                .dependency_lock
                .nodes
                .iter()
                .any(|node| reserved_native_slug(&node.slug))
        {
            return Err(Error::Forbidden(
                "Published release or dependency is outside deployment admission policy".into(),
            ));
        }
        let command = ArtifactAdmissionCommand {
            reference: preview.reference,
            scope: installation_scope(release.tenant_id),
            dependency_lock: preview.dependency_review.dependency_lock,
            platform_version: env!("CARGO_PKG_VERSION").into(),
            dependency_review_digest: Some(preview.dependency_review.review_digest),
            sandbox_policy: SandboxPolicy {
                grants: release.grants.clone(),
                limits: release.limits,
            },
            context,
        };
        command
            .validate_policy_for_descriptor(&preview.descriptor)
            .map_err(map_owner_error)?;
        Ok(command)
    }
}

fn unavailable() -> Error {
    http_error(rustok_web::HttpError::service_unavailable(
        "artifact_admission_unavailable",
        "Initial artifact admission is not configured or temporarily unavailable",
    ))
}

fn map_owner_error(error: ModuleInstallationError) -> Error {
    match error {
        ModuleInstallationError::OperatorAuthorizationDenied => {
            Error::Forbidden("Current artifact admission authority required".into())
        }
        ModuleInstallationError::AdmissionRevisionConflict(_)
        | ModuleInstallationError::DependencyLock(_)
        | ModuleInstallationError::DependencyResolution(_)
        | ModuleInstallationError::RegistryIdentityMismatch { .. }
        | ModuleInstallationError::InvalidSandboxPolicy(_)
        | ModuleInstallationError::UndeclaredCapability(_)
        | ModuleInstallationError::VerificationMismatch(_)
        | ModuleInstallationError::StaticPromotionRequired => {
            Error::Conflict("Published artifact or its reviewed admission policy changed".into())
        }
        ModuleInstallationError::Registry(_) | ModuleInstallationError::TrustVerification(_) => {
            unavailable()
        }
        _ => Error::InternalServerError,
    }
}

fn map_authorization_error(error: ArtifactSecurityAuthorizationError) -> Error {
    match error {
        ArtifactSecurityAuthorizationError::DirectSessionRequired
        | ArtifactSecurityAuthorizationError::ModulesManageRequired => {
            Error::Forbidden("A direct session with modules:manage is required".into())
        }
        ArtifactSecurityAuthorizationError::PermissionCheckFailed => Error::InternalServerError,
    }
}

fn installation_scope(tenant_id: Option<Uuid>) -> ModuleInstallationScope {
    match tenant_id {
        Some(tenant_id) => ModuleInstallationScope::Tenant { tenant_id },
        None => ModuleInstallationScope::Platform,
    }
}

fn context(actor_id: Uuid, tenant_id: Option<Uuid>, idempotency_key: Uuid) -> ModuleCommandContext {
    ModuleCommandContext {
        actor_id,
        tenant_id,
        trace_id: format!("artifact-initial-admission:{idempotency_key}"),
        correlation_id: idempotency_key,
        idempotency_key,
    }
}

pub(crate) fn control_plane(ctx: &ServerRuntimeContext) -> ModuleControlPlane {
    ModuleControlPlane::with_infrastructure(
        ctx.db_clone(),
        ControlPlaneInfrastructure::for_database(ctx.db_clone())
            .with_transactional_event_writer(Arc::new(transactional_event_bus_from_context(ctx))),
    )
}

async fn authorize(
    ctx: &ServerRuntimeContext,
    auth: &AuthContext,
    principal: AuthPrincipalContext,
    tenant_id: Uuid,
) -> std::result::Result<Arc<dyn ArtifactOperatorAuthorizer>, ArtifactSecurityAuthorizationError> {
    authorize_artifact_security_operator(ctx.db(), auth, principal, tenant_id).await?;
    let provider = artifact_security_authority_provider(ctx)?;
    let authorizer =
        ServerArtifactSecurityAuthorizer::new(provider, auth, principal, tenant_id).await?;
    Ok(Arc::new(authorizer))
}

/// Host authority is independent from a tenant session and exclusively scoped to
/// the authenticated request task. Host credentials are deployment-owned, not
/// mutable database memberships; their authenticated evidence must survive all
/// three owner authorization boundaries without being converted to tenant RBAC.
struct PlatformArtifactOperatorAuthorizer {
    authority: HostAuthorityContext,
}

impl PlatformArtifactOperatorAuthorizer {
    fn new(authority: HostAuthorityContext) -> Result<Self> {
        if !authority.allows(HostAuthority::Manage)
            || rustok_api::current_host_authority() != Some(authority)
        {
            return Err(Error::Forbidden("Host manage authority required".into()));
        }
        Ok(Self { authority })
    }

    fn require(
        &self,
        scope: &ModuleInstallationScope,
        context: &ModuleCommandContext,
    ) -> std::result::Result<(), ModuleInstallationError> {
        if *scope != ModuleInstallationScope::Platform
            || context.tenant_id.is_some()
            || context.actor_id != self.authority.actor_id()
            || !self.authority.allows(HostAuthority::Manage)
            || rustok_api::current_host_authority() != Some(self.authority)
        {
            return Err(ModuleInstallationError::OperatorAuthorizationDenied);
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl ArtifactOperatorAuthorizer for PlatformArtifactOperatorAuthorizer {
    async fn authorize_identity(
        &self,
        _tx: &sea_orm::DatabaseTransaction,
        scope: &ModuleInstallationScope,
        context: &ModuleCommandContext,
    ) -> std::result::Result<(), ModuleInstallationError> {
        self.require(scope, context)
    }

    async fn authorize_operator(
        &self,
        _tx: &sea_orm::DatabaseTransaction,
        scope: &ModuleInstallationScope,
        context: &ModuleCommandContext,
    ) -> std::result::Result<(), ModuleInstallationError> {
        self.require(scope, context)
    }

    async fn ensure_authority_at_commit(
        &self,
        _tx: &sea_orm::DatabaseTransaction,
        scope: &ModuleInstallationScope,
        context: &ModuleCommandContext,
    ) -> std::result::Result<(), ModuleInstallationError> {
        self.require(scope, context)
    }
}

pub async fn preview_platform(
    ctx: &ServerRuntimeContext,
    authority: HostAuthorityContext,
    slug: &str,
    version: &str,
) -> Result<ArtifactAdmissionPreviewView> {
    PlatformArtifactOperatorAuthorizer::new(authority)?;
    if !valid_selection(slug, version) {
        return Err(Error::BadRequest("Invalid module slug or version".into()));
    }
    preview_scoped(
        ctx,
        context(authority.actor_id(), None, Uuid::new_v4()),
        slug,
        version,
    )
    .await
}

pub async fn confirm_platform(
    ctx: &ServerRuntimeContext,
    authority: HostAuthorityContext,
    input: ArtifactAdmissionConfirmation,
) -> Result<ArtifactAdmissionReceiptView> {
    let authorizer = Arc::new(PlatformArtifactOperatorAuthorizer::new(authority)?);
    validate_confirmation(&input)?;
    let command_context = context(authority.actor_id(), None, input.idempotency_key);
    confirm_scoped(ctx, command_context, authorizer, input).await
}

/// Deployment approval is an immutable runtime snapshot. No caller supplies
/// policy revisions, registry hosts, grant constraints, or resource limits.
struct DeploymentServingPolicy {
    tenant_id: Option<Uuid>,
    policy: Arc<InitialAdmissionPolicy>,
}

impl ArtifactServingPolicy for DeploymentServingPolicy {
    fn authorize_selection(
        &self,
        artifact: &InstalledModuleArtifact,
        verification: &ArtifactVerificationEvidence,
        sandbox_policy: &SandboxPolicy,
    ) -> std::result::Result<(), ModuleInstallationError> {
        let policy = &self.policy;
        let release = policy
            .select(
                self.tenant_id,
                &artifact.release.slug,
                &artifact.release.version,
            )
            .map_err(|_| ModuleInstallationError::ServingPolicyDenied)?;
        let scope_approved = match (self.tenant_id, &artifact.scope) {
            (Some(expected), ModuleInstallationScope::Tenant { tenant_id }) => {
                *tenant_id == expected
            }
            (Some(_), ModuleInstallationScope::Platform) => release.allow_platform_fallback,
            (None, ModuleInstallationScope::Platform) => release.allow_platform_serving,
            (None, ModuleInstallationScope::Tenant { .. }) => false,
        };
        if !scope_approved
            || reserved_native_slug(&artifact.release.slug)
            || artifact.descriptor.module_kind != rustok_modules::ArtifactModuleKind::Optional
            || artifact.descriptor.payload_kind
                == rustok_modules::ArtifactPayloadKind::StaticPromoted
            || artifact.reference.digest != release.manifest_digest
            || artifact.release.digest != release.payload_digest
            || !policy
                .registries
                .iter()
                .any(|registry| registry.host == artifact.reference.registry)
            || verification.trust_policy_revision != policy.trust_policy_revision
            || verification.capability_policy_revision != policy.capability_policy_revision
            || artifact.capability_grant_revision != release.capability_grant_revision
            || sandbox_policy.grants != release.grants
            || sandbox_policy.limits != release.limits
        {
            return Err(ModuleInstallationError::ServingPolicyDenied);
        }
        Ok(())
    }
}

pub(crate) async fn serving_authorization(
    ctx: &ServerRuntimeContext,
    auth: &AuthContext,
    principal: AuthPrincipalContext,
    tenant_id: Uuid,
) -> std::result::Result<ArtifactServingAuthorization, ArtifactSecurityAuthorizationError> {
    let operator = authorize(ctx, auth, principal, tenant_id).await?;
    // A disabled deployment policy must not suppress terminal receipt recovery.
    // The owner denies a fresh serving mutation when this is absent.
    Ok(ArtifactServingAuthorization {
        operator,
        policy: serving_policy(ctx, Some(tenant_id)),
    })
}

fn serving_policy(
    ctx: &ServerRuntimeContext,
    tenant_id: Option<Uuid>,
) -> Option<Arc<dyn ArtifactServingPolicy>> {
    ctx.shared_get::<RuntimeInitialAdmissionConfig>()
        .and_then(|config| config.0)
        .map(|config| {
            Arc::new(DeploymentServingPolicy {
                tenant_id,
                policy: Arc::clone(&config.policy),
            }) as Arc<dyn ArtifactServingPolicy>
        })
}

pub(crate) fn platform_serving_authorization(
    ctx: &ServerRuntimeContext,
    authority: HostAuthorityContext,
) -> Result<ArtifactServingAuthorization> {
    Ok(ArtifactServingAuthorization {
        operator: Arc::new(PlatformArtifactOperatorAuthorizer::new(authority)?),
        policy: serving_policy(ctx, None),
    })
}

pub(crate) fn platform_command_context(
    authority: HostAuthorityContext,
    idempotency_key: Uuid,
) -> ModuleCommandContext {
    let mut command = context(authority.actor_id(), None, idempotency_key);
    command.trace_id = format!("platform-artifact-lifecycle:{idempotency_key}");
    command
}

async fn prepare(
    owner: &ModuleControlPlane,
    policy: &InitialAdmissionPolicy,
    context: ModuleCommandContext,
    slug: &str,
    version: &str,
) -> Result<(ArtifactAdmissionCommand, String, TrustPolicyRevision)> {
    let tenant_id = context.tenant_id;
    let release = policy.select(tenant_id, slug, version)?;
    let trust = policy.trust_policy(release);
    let preview = owner
        .review_published_artifact_dependencies(
            slug,
            version,
            installation_scope(tenant_id),
            1,
            trust,
        )
        .await
        .map_err(map_owner_error)?;
    let payload_digest = preview.descriptor.artifact_digest.clone();
    let command = policy.command(release, preview, context)?;
    Ok((command, payload_digest, trust))
}

pub async fn preview(
    ctx: &ServerRuntimeContext,
    tenant_id: Uuid,
    auth: &AuthContext,
    principal: AuthPrincipalContext,
    slug: &str,
    version: &str,
) -> Result<ArtifactAdmissionPreviewView> {
    if !valid_selection(slug, version) {
        return Err(Error::BadRequest("Invalid module slug or version".into()));
    }
    // Preview is a read, but the same direct-session permission floor applies.
    authorize_artifact_security_operator(ctx.db(), auth, principal, tenant_id)
        .await
        .map_err(map_authorization_error)?;
    preview_scoped(
        ctx,
        context(auth.user_id, Some(tenant_id), Uuid::new_v4()),
        slug,
        version,
    )
    .await
}

async fn preview_scoped(
    ctx: &ServerRuntimeContext,
    command_context: ModuleCommandContext,
    slug: &str,
    version: &str,
) -> Result<ArtifactAdmissionPreviewView> {
    let config = configured(ctx)?;
    let owner = control_plane(ctx);
    let (command, payload_digest, trust) =
        prepare(&owner, &config.policy, command_context, slug, version).await?;
    Ok(ArtifactAdmissionPreviewView {
        slug: slug.into(),
        version: version.into(),
        manifest_digest: command.reference.digest.clone(),
        payload_digest,
        confirmation_digest: command.request_digest().map_err(map_owner_error)?,
        dependencies: command
            .dependency_lock
            .nodes
            .iter()
            .map(|node| ArtifactAdmissionDependencyView {
                slug: node.slug.clone(),
                version: node.version.clone(),
                manifest_digest: node.manifest_digest.clone(),
                payload_digest: node.payload_digest.clone(),
            })
            .collect(),
        granted_capabilities: command
            .sandbox_policy
            .grants
            .iter()
            .map(|grant| grant.name.as_str().to_string())
            .collect(),
        trust_policy_revision: trust.trust_policy_revision.to_string(),
        capability_policy_revision: trust.capability_policy_revision.to_string(),
        capability_grant_revision: trust.capability_grant_revision.to_string(),
    })
}

fn receipt_view(result: ArtifactAdmissionResult) -> ArtifactAdmissionReceiptView {
    ArtifactAdmissionReceiptView {
        installation_id: result.installation_id,
        created: result.created,
        permission_registration: result.permission_registration.as_str().into(),
    }
}

pub async fn confirm(
    ctx: &ServerRuntimeContext,
    tenant_id: Uuid,
    auth: &AuthContext,
    principal: AuthPrincipalContext,
    input: ArtifactAdmissionConfirmation,
) -> Result<ArtifactAdmissionReceiptView> {
    validate_confirmation(&input)?;
    let authorizer = authorize(ctx, auth, principal, tenant_id)
        .await
        .map_err(map_authorization_error)?;
    let command_context = context(auth.user_id, Some(tenant_id), input.idempotency_key);
    confirm_scoped(ctx, command_context, authorizer, input).await
}

fn validate_confirmation(input: &ArtifactAdmissionConfirmation) -> Result<()> {
    if !valid_selection(&input.slug, &input.version)
        || !canonical_digest(&input.confirmation_digest)
        || input.idempotency_key.is_nil()
    {
        return Err(Error::BadRequest(
            "Invalid artifact admission confirmation".into(),
        ));
    }
    Ok(())
}

async fn confirm_scoped(
    ctx: &ServerRuntimeContext,
    command_context: ModuleCommandContext,
    authorizer: Arc<dyn ArtifactOperatorAuthorizer>,
    input: ArtifactAdmissionConfirmation,
) -> Result<ArtifactAdmissionReceiptView> {
    let owner = control_plane(ctx);
    let registrar = RbacArtifactPermissionCatalog::new(ctx.db_clone());
    // Terminal replay does not need current listing, configured OCI endpoint,
    // storage, or an online verifier; it still requires current authority.
    if let Some(receipt) = owner
        .replay_published_artifact_admission(
            ArtifactAdmissionReceiptRequest {
                scope: installation_scope(command_context.tenant_id),
                context: command_context.clone(),
                slug: input.slug.clone(),
                version: input.version.clone(),
                request_digest: input.confirmation_digest.clone(),
            },
            registrar.clone(),
            Arc::clone(&authorizer),
        )
        .await
        .map_err(map_owner_error)?
    {
        return Ok(receipt_view(receipt));
    }
    let config = configured(ctx)?;
    let (command, _, trust) = prepare(
        &owner,
        &config.policy,
        command_context,
        &input.slug,
        &input.version,
    )
    .await?;
    if command.request_digest().map_err(map_owner_error)? != input.confirmation_digest {
        return Err(Error::Conflict(
            "Artifact admission preview is stale; review again".into(),
        ));
    }
    // Per-host limit before external I/O. Receipt recovery above never waits
    // for a download permit. The request timeout drops this RAII permit.
    let _slot = config.admission_slots.try_acquire().map_err(|_| {
        http_error(rustok_web::HttpError::service_unavailable(
            "artifact_admission_busy",
            "Artifact admission is busy; retry the same confirmation",
        ))
    })?;
    let storage = ctx
        .shared_get::<rustok_storage::StorageRuntime>()
        .ok_or_else(unavailable)?;
    let verifier = config.verifier().await?;
    // Exact deployment policy chooses one reader before any OCI access.
    // Private errors can never fall back to anonymous registry access.
    let registry = config.registry_for(&command.reference).await?;
    let installer = owner.authorized_artifact_installer(
        registry,
        owner.artifact_blob_store(storage),
        verifier,
        trust,
        registrar,
        authorizer,
    );
    Ok(receipt_view(
        installer.admit(command).await.map_err(map_owner_error)?,
    ))
}

#[cfg(test)]
#[path = "artifact_initial_admission_mounted_tests.rs"]
mod mounted_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn artifact_initial_admission_policy(tenant: Uuid) -> serde_json::Value {
        serde_json::json!({
            "trust_policy_revision": 3, "capability_policy_revision": 5,
            "registries": [{"registry_id":"official","host":"registry.example"}],
            "releases": [{
                "tenant_id":tenant, "slug":"test_published_module", "version":"1.0.0",
                "manifest_digest":format!("sha256:{}", "a".repeat(64)),
                "payload_digest":format!("sha256:{}", "b".repeat(64)),
                "capability_grant_revision":7, "grants":[],
                "limits":SandboxLimits::default(),
            }]
        })
    }

    fn preview_fixture() -> PublishedArtifactDependencyReview {
        PublishedArtifactDependencyReview {
            reference: rustok_modules::OciArtifactReference {
                registry: "registry.example".into(),
                repository: "modules/test".into(),
                digest: format!("sha256:{}", "a".repeat(64)),
            },
            descriptor: rustok_modules::ModuleArtifactDescriptor {
                schema_version: rustok_modules::MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
                slug: "test_published_module".into(),
                version: "1.0.0".into(),
                payload_kind: rustok_modules::ArtifactPayloadKind::Rhai,
                module_kind: rustok_modules::ArtifactModuleKind::Optional,
                runtime_abi: "rustok:module/runtime@1".into(),
                platform_compatibility: "^0.1".into(),
                required_features: vec![],
                artifact_digest: format!("sha256:{}", "b".repeat(64)),
                entrypoint: "main".into(),
                capabilities: vec![rustok_sandbox::CapabilityName::new("platform.events").unwrap()],
                bindings: vec![],
                dependencies: vec![],
                permissions: vec![],
                schema_documents: vec![],
                settings_schema_digest: None,
                data_schema_digest: None,
                localization_catalogs: vec![],
                ui_contributions: vec![],
                persistence_contract: None,
            },
            registry_id: "official".into(),
            payload_media_type: "application/vnd.rustok.rhai.source.v1".into(),
            dependency_review: rustok_modules::ArtifactDependencyReview {
                dependency_lock: rustok_modules::ModuleDependencyLockGraph::create(1, vec![])
                    .unwrap(),
                review_digest: format!("sha256:{}", "c".repeat(64)),
            },
        }
    }

    #[test]
    fn artifact_serving_policy_matches_current_exact_deployment_approval() {
        let tenant = Uuid::new_v4();
        let preview = preview_fixture();
        let policy = Arc::new(
            InitialAdmissionPolicy::parse(&artifact_initial_admission_policy(tenant).to_string())
                .unwrap(),
        );
        let serving = DeploymentServingPolicy {
            tenant_id: Some(tenant),
            policy: policy.clone(),
        };
        let artifact = InstalledModuleArtifact {
            installation_id: Uuid::new_v4(),
            data_owner_id: Uuid::new_v4(),
            namespace_instance_id: None,
            secret_instance_id: None,
            settings_instance_id: Uuid::new_v4(),
            scope: ModuleInstallationScope::Tenant { tenant_id: tenant },
            reference: preview.reference.clone(),
            release: rustok_modules::ArtifactReleaseRef {
                slug: preview.descriptor.slug.clone(),
                version: preview.descriptor.version.clone(),
                digest: preview.descriptor.artifact_digest.clone(),
            },
            descriptor: preview.descriptor,
            payload_media_type: preview.payload_media_type.clone(),
            dependency_lock: preview.dependency_review.dependency_lock,
            capability_grant_revision: 7,
            installed_at: chrono::Utc::now(),
        };
        let evidence = ArtifactVerificationEvidence {
            manifest_digest: artifact.reference.digest.clone(),
            payload_digest: artifact.release.digest.clone(),
            media_type: artifact.payload_media_type.clone(),
            signer_identity: "approved".into(),
            trust_policy_revision: 3,
            capability_policy_revision: 5,
            signature_verified: true,
            provenance_verified: true,
            sbom_verified: true,
            license_policy_verified: true,
            vulnerability_policy_verified: true,
            evidence: vec![],
            verified_at: chrono::Utc::now(),
        };
        let allowed = SandboxPolicy::default();
        assert!(
            serving
                .authorize_selection(&artifact, &evidence, &allowed)
                .is_ok()
        );
        let mut stale = evidence.clone();
        stale.trust_policy_revision = 2;
        assert!(matches!(
            serving.authorize_selection(&artifact, &stale, &allowed),
            Err(ModuleInstallationError::ServingPolicyDenied)
        ));
        // Existing tenant-only deployment configuration is default-deny for
        // a platform fallback; opt-in must match this exact release and tenant.
        let mut wrong_artifact = artifact.clone();
        wrong_artifact.scope = ModuleInstallationScope::Platform;
        assert!(matches!(
            serving.authorize_selection(&wrong_artifact, &evidence, &allowed),
            Err(ModuleInstallationError::ServingPolicyDenied)
        ));
        let mut global_policy = artifact_initial_admission_policy(tenant);
        global_policy["releases"][0]["tenant_id"] = serde_json::Value::Null;
        let admission_only = DeploymentServingPolicy {
            tenant_id: None,
            policy: Arc::new(InitialAdmissionPolicy::parse(&global_policy.to_string()).unwrap()),
        };
        assert!(
            admission_only
                .authorize_selection(&wrong_artifact, &evidence, &allowed)
                .is_err()
        );
        global_policy["releases"][0]["allow_platform_serving"] = serde_json::json!(true);
        let global = DeploymentServingPolicy {
            tenant_id: None,
            policy: Arc::new(InitialAdmissionPolicy::parse(&global_policy.to_string()).unwrap()),
        };
        assert!(
            global
                .authorize_selection(&wrong_artifact, &evidence, &allowed)
                .is_ok()
        );
        assert!(
            global
                .authorize_selection(&artifact, &evidence, &allowed)
                .is_err()
        );
        assert!(
            global
                .authorize_selection(&wrong_artifact, &stale, &allowed)
                .is_err()
        );
        assert!(
            serving
                .authorize_selection(&wrong_artifact, &evidence, &allowed)
                .is_err()
        );
        global_policy["releases"][0]["tenant_id"] = serde_json::json!(tenant);
        assert!(InitialAdmissionPolicy::parse(&global_policy.to_string()).is_err());
        let mut fallback_policy = artifact_initial_admission_policy(tenant);
        fallback_policy["releases"][0]["allow_platform_fallback"] = serde_json::json!(true);
        let fallback_serving = DeploymentServingPolicy {
            tenant_id: Some(tenant),
            policy: Arc::new(InitialAdmissionPolicy::parse(&fallback_policy.to_string()).unwrap()),
        };
        assert!(
            fallback_serving
                .authorize_selection(&wrong_artifact, &evidence, &allowed)
                .is_ok()
        );
        let mut stale_fallback = wrong_artifact.clone();
        stale_fallback.capability_grant_revision = 6;
        assert!(matches!(
            fallback_serving.authorize_selection(&stale_fallback, &evidence, &allowed),
            Err(ModuleInstallationError::ServingPolicyDenied)
        ));
        wrong_artifact = artifact.clone();
        wrong_artifact.capability_grant_revision = 6;
        assert!(
            serving
                .authorize_selection(&wrong_artifact, &evidence, &allowed)
                .is_err()
        );
        wrong_artifact = artifact.clone();
        wrong_artifact.reference.registry = "other.example".into();
        assert!(
            serving
                .authorize_selection(&wrong_artifact, &evidence, &allowed)
                .is_err()
        );
        let mut wrong_limits = allowed.clone();
        wrong_limits.limits.wall_clock_ms += 1;
        assert!(
            serving
                .authorize_selection(&artifact, &evidence, &wrong_limits)
                .is_err()
        );
        let mut wrong_grants = allowed.clone();
        wrong_grants.grants = serde_json::from_value(
            serde_json::json!([{"name":"platform.events","constraints":{}}]),
        )
        .unwrap();
        assert!(
            serving
                .authorize_selection(&artifact, &evidence, &wrong_grants)
                .is_err()
        );
        let foreign = DeploymentServingPolicy {
            tenant_id: Some(Uuid::new_v4()),
            policy,
        };
        assert!(
            foreign
                .authorize_selection(&artifact, &evidence, &allowed)
                .is_err()
        );
    }

    #[test]
    fn artifact_initial_admission_requires_exact_tenant_registry_release_policy() {
        let tenant = Uuid::new_v4();
        let source = artifact_initial_admission_policy(tenant);
        let policy = InitialAdmissionPolicy::parse(&source.to_string()).unwrap();
        assert!(
            policy
                .select(Some(Uuid::new_v4()), "test_published_module", "1.0.0")
                .is_err()
        );
        assert!(
            policy
                .select(Some(tenant), "test_published_module", "2.0.0")
                .is_err()
        );
        let release = policy
            .select(Some(tenant), "test_published_module", "1.0.0")
            .unwrap();
        let context = ModuleCommandContext {
            actor_id: Uuid::new_v4(),
            tenant_id: Some(tenant),
            trace_id: "test".into(),
            correlation_id: Uuid::new_v4(),
            idempotency_key: Uuid::new_v4(),
        };
        let approved = policy
            .command(release, preview_fixture(), context.clone())
            .unwrap();
        assert!(approved.sandbox_policy.grants.is_empty());
        let mut wrong_host = preview_fixture();
        wrong_host.reference.registry = "other.example".into();
        assert!(
            policy
                .command(release, wrong_host, context.clone())
                .is_err()
        );
        let mut wrong_registry = preview_fixture();
        wrong_registry.registry_id = "other".into();
        assert!(
            policy
                .command(release, wrong_registry, context.clone())
                .is_err()
        );
        let mut wrong_manifest = preview_fixture();
        wrong_manifest.reference.digest = format!("sha256:{}", "d".repeat(64));
        assert!(
            policy
                .command(release, wrong_manifest, context.clone())
                .is_err()
        );
        let mut core = preview_fixture();
        core.descriptor.module_kind = rustok_modules::ArtifactModuleKind::Core;
        assert!(policy.command(release, core, context.clone()).is_err());
        let mut wrong_payload = preview_fixture();
        wrong_payload.descriptor.artifact_digest = format!("sha256:{}", "c".repeat(64));
        assert!(
            policy
                .command(release, wrong_payload, context.clone())
                .is_err()
        );
        // Even a configuration change under the same grant revision changes
        // the exact bytes covered by the confirmation.
        let mut changed = source.clone();
        changed["releases"][0]["grants"] =
            serde_json::json!([{"name":"platform.events","constraints":{}}]);
        let changed = InitialAdmissionPolicy::parse(&changed.to_string()).unwrap();
        let release = changed
            .select(Some(tenant), "test_published_module", "1.0.0")
            .unwrap();
        let changed = changed
            .command(release, preview_fixture(), context)
            .unwrap();
        assert_ne!(
            approved.request_digest().unwrap(),
            changed.request_digest().unwrap()
        );
    }

    #[test]
    fn artifact_initial_admission_platform_approval_is_explicit_and_distinct() {
        let tenant = Uuid::new_v4();
        let source = artifact_initial_admission_policy(tenant);
        let parsed = InitialAdmissionPolicy::parse(&source.to_string()).unwrap();
        assert!(
            parsed
                .select(None, "test_published_module", "1.0.0")
                .is_err()
        );

        let mut platform = source.clone();
        platform["releases"][0]["tenant_id"] = serde_json::Value::Null;
        let parsed = InitialAdmissionPolicy::parse(&platform.to_string()).unwrap();
        let release = parsed
            .select(None, "test_published_module", "1.0.0")
            .unwrap();
        assert!(
            parsed
                .select(Some(tenant), "test_published_module", "1.0.0")
                .is_err()
        );
        let actor = Uuid::new_v4();
        let identity = Uuid::new_v4();
        let scoped = context(actor, None, identity);
        let admitted = parsed
            .command(release, preview_fixture(), scoped.clone())
            .unwrap();
        assert_eq!(admitted.scope, ModuleInstallationScope::Platform);
        assert_eq!(admitted.context.tenant_id, None);
        assert!(
            parsed
                .command(
                    release,
                    preview_fixture(),
                    context(actor, Some(tenant), identity)
                )
                .is_err()
        );

        let tenant_policy = InitialAdmissionPolicy::parse(&source.to_string()).unwrap();
        let tenant_release = tenant_policy
            .select(Some(tenant), "test_published_module", "1.0.0")
            .unwrap();
        let tenant_admitted = tenant_policy
            .command(
                tenant_release,
                preview_fixture(),
                context(actor, Some(tenant), identity),
            )
            .unwrap();
        assert_ne!(
            tenant_admitted.request_digest().unwrap(),
            admitted.request_digest().unwrap()
        );
        assert!(
            tenant_policy
                .command(tenant_release, preview_fixture(), scoped)
                .is_err()
        );
        let mut missing = platform.clone();
        missing["releases"][0]
            .as_object_mut()
            .unwrap()
            .remove("tenant_id");
        assert!(InitialAdmissionPolicy::parse(&missing.to_string()).is_err());
        platform["releases"][0]["allow_platform_fallback"] = serde_json::json!(true);
        assert!(InitialAdmissionPolicy::parse(&platform.to_string()).is_err());
    }

    #[tokio::test]
    async fn artifact_initial_admission_platform_authority_is_actor_and_request_bound() {
        let actor = Uuid::new_v4();
        let manage = HostAuthorityContext::manage(actor).unwrap();
        let read = HostAuthorityContext::read(actor).unwrap();
        let mut command = context(actor, None, Uuid::new_v4());
        let scope = ModuleInstallationScope::Platform;
        assert!(PlatformArtifactOperatorAuthorizer::new(manage).is_err());
        rustok_api::with_host_authority_scope(Some(read), async {
            assert!(PlatformArtifactOperatorAuthorizer::new(read).is_err());
            assert!(PlatformArtifactOperatorAuthorizer::new(manage).is_err());
        })
        .await;
        let authorizer = rustok_api::with_host_authority_scope(Some(manage), async {
            let authorizer = PlatformArtifactOperatorAuthorizer::new(manage).unwrap();
            assert!(authorizer.require(&scope, &command).is_ok());
            assert!(
                authorizer
                    .require(
                        &ModuleInstallationScope::Tenant {
                            tenant_id: Uuid::new_v4()
                        },
                        &command
                    )
                    .is_err()
            );
            command.tenant_id = Some(Uuid::new_v4());
            assert!(authorizer.require(&scope, &command).is_err());
            command.tenant_id = None;
            command.actor_id = Uuid::new_v4();
            assert!(authorizer.require(&scope, &command).is_err());
            command.actor_id = actor;
            authorizer
        })
        .await;
        assert!(authorizer.require(&scope, &command).is_err());
        let foreign = HostAuthorityContext::manage(Uuid::new_v4()).unwrap();
        rustok_api::with_host_authority_scope(Some(foreign), async {
            assert!(authorizer.require(&scope, &command).is_err());
        })
        .await;
    }

    #[test]
    fn artifact_initial_admission_private_registry_route_is_explicit_and_unambiguous() {
        let tenant = Uuid::new_v4();
        let mut policy = artifact_initial_admission_policy(tenant);
        let anonymous = InitialAdmissionPolicy::parse(&policy.to_string()).unwrap();
        assert!(!anonymous.requires_private_registry());
        assert!(anonymous.private_registry_endpoint(None).unwrap().is_none());
        assert!(
            anonymous
                .private_registry_endpoint(Some("https://pull.example".into()))
                .is_err()
        );
        assert_eq!(
            anonymous.registry_access("registry.example").unwrap(),
            RegistryAccess::Anonymous
        );
        assert!(anonymous.registry_access("other.example").is_err());
        policy["registries"][0]["access"] = serde_json::json!("private");
        let private = InitialAdmissionPolicy::parse(&policy.to_string()).unwrap();
        assert!(private.requires_private_registry());
        assert!(private.private_registry_endpoint(None).is_err());
        assert!(
            private
                .private_registry_endpoint(Some("http://pull.example".into()))
                .is_err()
        );
        assert!(
            private
                .private_registry_endpoint(Some("https://pull.example".into()))
                .unwrap()
                .is_some()
        );
        assert_eq!(
            private.registry_access("registry.example").unwrap(),
            RegistryAccess::Private
        );
        policy["registries"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "registry_id": "mirror", "host": "registry.example", "access": "anonymous"
            }));
        assert!(InitialAdmissionPolicy::parse(&policy.to_string()).is_err());
        for endpoint in [
            "http://registry.example",
            "https://user@registry.example",
            "https://registry.example/path",
        ] {
            assert!(validate_worker_endpoint(endpoint).is_err());
        }
        assert!(validate_worker_endpoint("https://registry.example:9443").is_ok());
    }

    #[test]
    fn artifact_initial_admission_rejects_malformed_or_ambiguous_deployment_policy() {
        let tenant = Uuid::new_v4();
        let base = artifact_initial_admission_policy(tenant);
        let mut invalid = base.clone();
        invalid["registries"][0]["host"] = serde_json::json!("https://registry.example/path");
        assert!(InitialAdmissionPolicy::parse(&invalid.to_string()).is_err());
        let mut duplicate = base.clone();
        duplicate["releases"]
            .as_array_mut()
            .unwrap()
            .push(base["releases"][0].clone());
        assert!(InitialAdmissionPolicy::parse(&duplicate.to_string()).is_err());
        let mut missing_grants = base.clone();
        missing_grants["releases"][0]
            .as_object_mut()
            .unwrap()
            .remove("grants");
        assert!(InitialAdmissionPolicy::parse(&missing_grants.to_string()).is_err());
        let mut zero = base.clone();
        zero["trust_policy_revision"] = serde_json::json!(0);
        assert!(InitialAdmissionPolicy::parse(&zero.to_string()).is_err());
        let mut reserved = base;
        reserved["releases"][0]["slug"] = serde_json::json!("auth");
        assert!(InitialAdmissionPolicy::parse(&reserved.to_string()).is_err());
    }
}
