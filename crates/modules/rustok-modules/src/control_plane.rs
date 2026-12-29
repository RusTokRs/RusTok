use sea_orm::DatabaseConnection;
use std::{
    collections::{BTreeSet, HashSet},
    sync::Arc,
};

use rustok_core::ModuleRegistry;
use rustok_sandbox::SandboxResult;
use rustok_secrets::SecretResolverRegistry;

use crate::{
    AdmissionReverificationPolicyRevision, ArtifactAdmissionReverificationService,
    ArtifactBlobStore, ArtifactDataCopier, ArtifactDataCopyAuthorizer,
    ArtifactDataExportAuthorizer, ArtifactDataObjectMigrationAuthorizer,
    ArtifactDataObjectMigrationService, ArtifactDataPostPurgeRecoveryService,
    ArtifactDataPurgeAuthorizer, ArtifactDataPurgePreviewService, ArtifactDataQuotaPolicy,
    ArtifactDataRecoveryReadinessService, ArtifactDataSnapshotAuthorizer,
    ArtifactDataSnapshotCollectionAuthorizer, ArtifactDataSnapshotIntentService,
    ArtifactDataSnapshotRetentionAuthorizer, ArtifactEventDeliveryConfig,
    ArtifactEventDeliveryError, ArtifactLifecycleExecutor, ArtifactMcpCapabilityBrokerResolver,
    ArtifactMcpInvoker, ArtifactQueueDrainService, ArtifactRegistry,
    ArtifactScheduleDeliveryConfig, ArtifactScheduleDeliveryError, ArtifactSecretAuthorizer,
    ArtifactSecretHandleAuthorizer, ArtifactSecretUseAuthorizer, ArtifactSecretValueConsumer,
    ArtifactSettingsPurgePreviewService, ArtifactSettingsRecoveryAuthorizer,
    ArtifactSettingsRecoveryCipher, ControlPlaneInfrastructure, DurableArtifactBlobStore,
    ExecutorReadinessProbe, ExecutorReadinessService, ExternalPrebuiltIngressService,
    ModuleArtifactNodeReconciliationAuthorizer, ModuleArtifactNodeTopologyResolver,
    ModuleArtifactSecurityAuthorizer, ModuleDefinitionCatalog, ModuleDefinitionError,
    ModuleEffectivePolicy, ModuleEffectivePolicyMaintenanceInput, ModuleLifecycleDbWriter,
    ModuleStaticDistributionAuthorizer, ModuleStaticDistributionReleaseAuthorizer,
    ModuleStaticDistributionReleaseVerifier, ModuleStaticDistributionRolloutAuthorizer,
    ModuleStaticDistributionWorkerAuthorizer, ModuleStaticPromotionAuthorizer,
    OciReleaseAdmissionService, ReleaseAdmissionIntentJournal,
    SeaOrmArtifactBindingExecutionAuditReader, SeaOrmArtifactBindingIdempotencyStore,
    SeaOrmArtifactDataCapabilityBrokerResolver, SeaOrmArtifactDataExportService,
    SeaOrmArtifactDataObjectCapabilityBrokerResolver, SeaOrmArtifactDataObjectGcService,
    SeaOrmArtifactDataPurgeService, SeaOrmArtifactDataSnapshotCollectionService,
    SeaOrmArtifactDataSnapshotRetentionService, SeaOrmArtifactDataSnapshotService,
    SeaOrmArtifactEventCapabilityBrokerResolver, SeaOrmArtifactEventSubscriptionProjector,
    SeaOrmArtifactExecutionObserver, SeaOrmArtifactHttpCapabilityBrokerResolver,
    SeaOrmArtifactInstallationStore, SeaOrmArtifactNodeReadiness,
    SeaOrmArtifactSandboxPolicyResolver, SeaOrmArtifactScheduleDeliveryQueue,
    SeaOrmArtifactSecretCapabilityBrokerResolver, SeaOrmArtifactSecretHandlePolicy,
    SeaOrmArtifactSecretService, SeaOrmArtifactSecretUseService,
    SeaOrmArtifactSettingsRecoveryService, SeaOrmExecutorPoolRegistry,
    SeaOrmModuleArtifactNodeAgentService, SeaOrmModuleArtifactNodeReconciliationService,
    SeaOrmModuleArtifactSecurityResolver, SeaOrmModuleArtifactSecurityService,
    SeaOrmModuleBuildService, SeaOrmModuleCompositionService, SeaOrmModuleGovernanceService,
    SeaOrmModulePolicyRevisionConsumer, SeaOrmModulePromotionService,
    SeaOrmModuleStaticDistributionAgentService, SeaOrmModuleStaticDistributionBootstrapService,
    SeaOrmModuleStaticDistributionReleaseService, SeaOrmModuleStaticDistributionRolloutService,
    SeaOrmModuleStaticDistributionService, SeaOrmModuleStaticDistributionWorkerService,
    SeaOrmModuleTransitionService, StorageArtifactBlobStore, TrustVerifier,
};
use rustok_storage::StorageRuntime;

/// Owner composition root for module control-plane services backed by one
/// database connection. Hosts obtain domain services through this facade rather
/// than constructing storage adapters at arbitrary call sites.
#[derive(Clone)]
pub struct ModuleControlPlane {
    db: DatabaseConnection,
    infrastructure: ControlPlaneInfrastructure,
    legacy_worker: crate::storage_cutover::LegacyWorkerRegistration,
}

/// Owner query service for effective module availability in one host
/// composition. It uses the same durable override source as lifecycle writes.
pub struct EffectivePolicyService<'a> {
    lifecycle: ModuleLifecycleDbWriter<'a>,
}

impl<'a> EffectivePolicyService<'a> {
    /// Returns the canonical explainable decision set and its deterministic
    /// revision. Hosts must retain this evidence instead of reconstructing
    /// availability from the enabled-module projection.
    pub async fn resolve(
        &self,
        tenant_id: uuid::Uuid,
    ) -> Result<ModuleEffectivePolicy, crate::ModuleLifecycleDbWriterError> {
        self.lifecycle.effective_policy(tenant_id).await
    }

    pub async fn resolve_for_maintenance(
        &self,
        tenant_id: uuid::Uuid,
        maintenance: ModuleEffectivePolicyMaintenanceInput,
    ) -> Result<ModuleEffectivePolicy, crate::ModuleLifecycleDbWriterError> {
        self.lifecycle
            .effective_policy_for_maintenance(tenant_id, maintenance)
            .await
    }

    pub async fn resolve_enabled(
        &self,
        tenant_id: uuid::Uuid,
    ) -> Result<HashSet<String>, crate::ModuleLifecycleDbWriterError> {
        Ok(self.resolve(tenant_id).await?.into_enabled_modules())
    }

    pub async fn tenant_override_snapshots(
        &self,
        tenant_id: uuid::Uuid,
        limit: u32,
    ) -> Result<Vec<crate::TenantModuleOverrideSnapshot>, crate::ModuleLifecycleDbWriterError> {
        self.lifecycle
            .tenant_override_snapshots(tenant_id, limit)
            .await
    }

    /// Returns the owner-issued browser-safe static lifecycle state for
    /// explicit overrides of modules in the serving composition.
    pub async fn static_tenant_module_views(
        &self,
        tenant_id: uuid::Uuid,
        limit: u32,
        installed_module_slugs: &BTreeSet<String>,
    ) -> Result<Vec<rustok_api::StaticTenantModuleView>, crate::ModuleLifecycleDbWriterError> {
        self.lifecycle
            .static_tenant_module_views(tenant_id, limit, installed_module_slugs)
            .await
    }
}

impl ModuleControlPlane {
    pub fn new(db: DatabaseConnection) -> Self {
        let infrastructure = ControlPlaneInfrastructure::for_database(db.clone());
        Self::with_infrastructure(db, infrastructure)
    }

    pub fn with_infrastructure(
        db: DatabaseConnection,
        infrastructure: ControlPlaneInfrastructure,
    ) -> Self {
        Self {
            db,
            infrastructure,
            legacy_worker: Default::default(),
        }
    }

    pub fn infrastructure(&self) -> ControlPlaneInfrastructure {
        self.infrastructure.clone()
    }

    pub fn catalog(
        &self,
        registry: &ModuleRegistry,
    ) -> Result<ModuleDefinitionCatalog, ModuleDefinitionError> {
        ModuleDefinitionCatalog::from_static_registry(registry)
    }

    pub fn static_distribution_catalog(
        &self,
        registry: &ModuleRegistry,
        release: &crate::ModuleStaticDistributionRelease,
    ) -> Result<ModuleDefinitionCatalog, ModuleDefinitionError> {
        ModuleDefinitionCatalog::from_static_distribution(registry, release)
    }

    pub fn composition(&self) -> SeaOrmModuleCompositionService {
        SeaOrmModuleCompositionService::new(self.db.clone())
    }

    pub fn build(&self) -> SeaOrmModuleBuildService {
        SeaOrmModuleBuildService::with_infrastructure(self.db.clone(), self.infrastructure.clone())
    }

    /// Release and publication operations share the one transactional
    /// governance aggregate service.
    pub fn publication(&self) -> SeaOrmModuleGovernanceService {
        SeaOrmModuleGovernanceService::with_infrastructure(
            self.db.clone(),
            self.infrastructure.clone(),
        )
    }

    /// Returns the platform-scoped owner service for reviewed static promotion.
    /// It records evidence for distribution tooling and cannot compile or load
    /// native code in the running server.
    pub fn promotion<A>(&self, authorizer: A) -> SeaOrmModulePromotionService<A>
    where
        A: ModuleStaticPromotionAuthorizer,
    {
        SeaOrmModulePromotionService::with_infrastructure(
            self.db.clone(),
            authorizer,
            self.infrastructure.clone(),
        )
    }

    /// Returns the platform-scoped owner for immutable reviewed native-module
    /// composition snapshots. Every accepted change queues a new distribution
    /// build intent and cannot mutate the running server composition.
    pub fn static_distribution<A>(&self, authorizer: A) -> SeaOrmModuleStaticDistributionService<A>
    where
        A: ModuleStaticDistributionAuthorizer,
    {
        SeaOrmModuleStaticDistributionService::with_infrastructure(
            self.db.clone(),
            authorizer,
            self.infrastructure.clone(),
        )
    }

    /// Server-side intake for exact native composition candidates. Its durable
    /// records are not visible to the existing promoted-module worker.
    pub fn native_candidate_build_admission<A>(
        &self,
        authorizer: A,
        source_cas: rustok_build_source::CasArchiveStore,
    ) -> crate::SeaOrmNativeCandidateBuildAdmissionService<A>
    where
        A: crate::NativeCandidateBuildAdmissionAuthorizer,
    {
        crate::SeaOrmNativeCandidateBuildAdmissionService::new(
            self.db.clone(),
            authorizer,
            source_cas,
        )
    }

    /// Reads checked inputs for a native worker's preparation step. Does not
    /// claim the build or authorize signing or activation.
    pub fn native_candidate_source_reader<A>(
        &self,
        authorizer: A,
        source_cas: rustok_build_source::CasArchiveStore,
    ) -> crate::NativeCandidateSourceReader<A>
    where
        A: crate::NativeCandidateSourceAuthorizer,
    {
        crate::NativeCandidateSourceReader::new(self.db.clone(), authorizer, source_cas)
    }

    /// Issues work from native intake only, independent of promoted builds.
    pub fn native_candidate_leases<A>(
        &self,
        authorizer: A,
        source_cas: rustok_build_source::CasArchiveStore,
    ) -> crate::NativeCandidateLeaseService<A>
    where
        A: crate::NativeCandidateLeaseAuthorizer,
    {
        crate::NativeCandidateLeaseService::new(self.db.clone(), authorizer, source_cas)
    }

    /// Records one independently verified native server publication against an
    /// exact still-live candidate lease; never changes serving composition.
    pub fn native_server_publication<A, V>(
        &self,
        authorizer: A,
        verifier: V,
        source_cas: rustok_build_source::CasArchiveStore,
    ) -> crate::NativeServerPublicationService<A, V>
    where
        A: crate::NativeServerPublicationAuthorizer,
        V: crate::NativeServerPublicationVerifier,
    {
        crate::NativeServerPublicationService::new(
            self.db.clone(),
            authorizer,
            verifier,
            source_cas,
        )
    }

    /// Independently qualify a native candidate using the durable server
    /// receipt and current role/dependency policy. No installation or
    /// release-ledger mutation is available from this service.
    pub fn native_release_qualification<A, V>(
        &self,
        authorizer: A,
        verifier: V,
        source_cas: rustok_build_source::CasArchiveStore,
    ) -> crate::NativeReleaseQualificationService<A, V>
    where
        A: crate::NativeReleaseQualificationAuthorizer,
        V: crate::NativeReleaseEvidenceVerifier,
    {
        crate::NativeReleaseQualificationService::new(
            self.db.clone(),
            authorizer,
            verifier,
            source_cas,
        )
    }

    /// Owner-only installation preflight of an exact admitted native release.
    /// This is independent of the builder's current grant and lease. No
    /// installer or deployment mutation is executed by preflight.
    pub fn native_release_installation<V>(
        &self,
        verifier: V,
        source_cas: rustok_build_source::CasArchiveStore,
    ) -> crate::NativeReleaseInstallService<V>
    where
        V: crate::NativeServerPublicationVerifier
            + crate::NativeReleaseEvidenceVerifier
            + crate::NativeReleaseBundleVerifier,
    {
        crate::NativeReleaseInstallService::new(self.db.clone(), verifier, source_cas)
    }

    /// Returns the separately authorized worker boundary for claiming,
    /// heartbeating, and completing immutable static distribution build intents.
    pub fn static_distribution_worker<A>(
        &self,
        authorizer: A,
    ) -> SeaOrmModuleStaticDistributionWorkerService<A>
    where
        A: ModuleStaticDistributionWorkerAuthorizer,
    {
        SeaOrmModuleStaticDistributionWorkerService::with_infrastructure(
            self.db.clone(),
            authorizer,
            self.infrastructure.clone(),
        )
    }

    /// Returns the separately authorized release owner for admitting one
    /// successfully completed immutable distribution build. Activation records
    /// a verified release head and never mutates the running server composition.
    pub fn static_distribution_release<A, V>(
        &self,
        authorizer: A,
        verifier: V,
    ) -> SeaOrmModuleStaticDistributionReleaseService<A, V>
    where
        A: ModuleStaticDistributionReleaseAuthorizer,
        V: ModuleStaticDistributionReleaseVerifier,
    {
        SeaOrmModuleStaticDistributionReleaseService::with_infrastructure(
            self.db.clone(),
            authorizer,
            verifier,
            self.infrastructure.clone(),
        )
    }

    /// Returns the sole-owner fresh-target bootstrap importer. It only admits
    /// one signed base preparation while both release and preparation heads are
    /// empty; later lifecycle always uses the normal release owner.
    pub fn static_distribution_bootstrap(
        &self,
        public_key_base64: String,
    ) -> SeaOrmModuleStaticDistributionBootstrapService {
        SeaOrmModuleStaticDistributionBootstrapService::with_infrastructure(
            self.db.clone(),
            self.infrastructure.clone(),
            public_key_base64,
        )
    }

    /// Topology selection is required by rollout requests, not by operator
    /// inspection or authorization of an already selected native drain.
    pub fn static_distribution_rollout<A, T>(
        &self,
        authorizer: A,
        topology: T,
    ) -> SeaOrmModuleStaticDistributionRolloutService<A, T>
    where
        A: ModuleStaticDistributionRolloutAuthorizer,
    {
        SeaOrmModuleStaticDistributionRolloutService::with_infrastructure(
            self.db.clone(),
            authorizer,
            topology,
            self.infrastructure.clone(),
        )
    }

    /// Exposes only lease and observation operations to an independently
    /// authenticated native deployment agent transport.
    pub fn static_distribution_agent(&self) -> SeaOrmModuleStaticDistributionAgentService {
        SeaOrmModuleStaticDistributionAgentService::with_infrastructure(
            self.db.clone(),
            self.infrastructure.clone(),
        )
    }

    /// Returns the owner of dynamic artifact/sandbox node assignments. It is a
    /// durable control-plane ledger: workers only claim and report one exact
    /// admitted installation and cannot derive desired state from local cache,
    /// sandbox state, or a product/AI subsystem.
    pub fn artifact_node_reconciliation<A, T>(
        &self,
        authorizer: A,
        topology: T,
    ) -> SeaOrmModuleArtifactNodeReconciliationService<A, T>
    where
        A: ModuleArtifactNodeReconciliationAuthorizer,
        T: ModuleArtifactNodeTopologyResolver,
    {
        SeaOrmModuleArtifactNodeReconciliationService::with_infrastructure(
            self.db.clone(),
            authorizer,
            topology,
            self.infrastructure.clone(),
        )
    }

    /// Returns the narrow owner port intended solely for authenticated node
    /// agents. This process-facing projection cannot create desired topology or
    /// read reconciliation state, so deployment transport composition never
    /// acquires the control-plane authoring surface.
    pub fn artifact_node_agent(&self) -> SeaOrmModuleArtifactNodeAgentService {
        SeaOrmModuleArtifactNodeAgentService::with_infrastructure(
            self.db.clone(),
            self.infrastructure.clone(),
        )
    }

    /// Returns the read-only runtime gate for one configured server node. The
    /// gate permits only the exact installation identity held by the durable
    /// observed reconciliation head; it does not consult a sandbox cache or
    /// derive deployment state from a product or AI subsystem.
    pub fn artifact_node_readiness(
        &self,
        node_id: uuid::Uuid,
    ) -> Result<SeaOrmArtifactNodeReadiness, crate::ModuleArtifactNodeReconciliationError> {
        SeaOrmArtifactNodeReadiness::new(self.db.clone(), node_id)
    }

    pub fn installation(&self) -> SeaOrmArtifactInstallationStore {
        SeaOrmArtifactInstallationStore::with_infrastructure(
            self.db.clone(),
            self.infrastructure.clone(),
        )
    }

    /// Authenticated tenant serving entry; receipt replay does not require a
    /// currently configured policy, a new selection does.
    pub fn authorized_artifact_serving(
        &self,
        authority: crate::ArtifactServingAuthorization,
    ) -> SeaOrmArtifactInstallationStore {
        self.installation().with_serving_authorization(authority)
    }

    /// Owner-backed dependency review. Host authorization and policy selection
    /// precede this read; the reviewed digest is revalidated during admission.
    pub async fn review_artifact_dependencies(
        &self,
        request: crate::ArtifactDependencyReviewRequest,
    ) -> Result<crate::ArtifactDependencyReview, crate::ModuleInstallationError> {
        self.installation().review_dependencies(request).await
    }

    /// Review an exact active marketplace release without accepting a caller
    /// supplied OCI host, manifest or descriptor. The host still authorizes
    /// scope, registry egress and sandbox policy before invoking the installer.
    pub async fn review_published_artifact_dependencies(
        &self,
        slug: &str,
        version: &str,
        scope: crate::ModuleInstallationScope,
        graph_revision: u64,
        trust_policy: crate::TrustPolicyRevision,
    ) -> Result<crate::PublishedArtifactDependencyReview, crate::ModuleInstallationError> {
        self.installation()
            .review_published_dependencies(slug, version, scope, graph_revision, trust_policy)
            .await
    }

    /// Composes initial admission with the canonical owner store and the
    /// supplied host registry, CAS, verifier and RBAC owner port.
    pub fn artifact_installer<R, B, P>(
        &self,
        registry: R,
        blobs: B,
        verifier: Arc<dyn TrustVerifier>,
        trust_policy: crate::TrustPolicyRevision,
        permission_registrar: P,
    ) -> crate::ModuleInstaller<R, SeaOrmArtifactInstallationStore, B, P>
    where
        R: ArtifactRegistry,
        B: DurableArtifactBlobStore,
        P: rustok_api::ArtifactPermissionRegistrationPort,
    {
        crate::ModuleInstaller::new(
            registry,
            self.installation(),
            blobs,
            verifier,
            trust_policy,
            permission_registrar,
        )
        .with_infrastructure(self.infrastructure.clone())
    }

    /// Production host entry: bind a request-scoped owner transaction
    /// authorizer rather than trusting a permission checked before OCI I/O.
    pub fn authorized_artifact_installer<R, B, P>(
        &self,
        registry: R,
        blobs: B,
        verifier: Arc<dyn TrustVerifier>,
        trust_policy: crate::TrustPolicyRevision,
        permission_registrar: P,
        authorizer: Arc<dyn crate::ArtifactOperatorAuthorizer>,
    ) -> crate::ModuleInstaller<R, SeaOrmArtifactInstallationStore, B, P>
    where
        R: ArtifactRegistry,
        B: DurableArtifactBlobStore,
        P: rustok_api::ArtifactPermissionRegistrationPort,
    {
        crate::ModuleInstaller::new(
            registry,
            self.installation().with_operator_authorizer(authorizer),
            blobs,
            verifier,
            trust_policy,
            permission_registrar,
        )
        .with_infrastructure(self.infrastructure.clone())
    }

    /// Exact scoped receipt replay, including permission repair, before any
    /// live registry, current catalog, or verification-worker lookup.
    pub async fn replay_published_artifact_admission<
        P: rustok_api::ArtifactPermissionRegistrationPort,
    >(
        &self,
        request: crate::ArtifactAdmissionReceiptRequest,
        permission_registrar: P,
        authorizer: Arc<dyn crate::ArtifactOperatorAuthorizer>,
    ) -> Result<Option<crate::ArtifactAdmissionResult>, crate::ModuleInstallationError> {
        let store = self.installation().with_operator_authorizer(authorizer);
        let Some(replay) = store.find_admission_receipt_for_selection(&request).await? else {
            return Ok(None);
        };
        Ok(Some(
            crate::installation::complete_admission_permission_registration(
                &store,
                &permission_registrar,
                replay.result,
                &request.scope,
                &replay.descriptor,
            )
            .await,
        ))
    }

    /// Returns the owner-run reverification boundary bound to the isolated
    /// verifier and the policy revisions currently selected by the host.
    /// Admission evidence is never accepted through this factory or its
    /// command type.
    pub fn admission_reverification(
        &self,
        verifier: Arc<dyn TrustVerifier>,
        trust_policy: AdmissionReverificationPolicyRevision,
    ) -> ArtifactAdmissionReverificationService {
        ArtifactAdmissionReverificationService::new(self.installation(), verifier, trust_policy)
    }

    /// Returns the durable owner for transition reads and convergence writes.
    pub fn authorized_artifact_transitions(
        &self,
        authority: crate::ArtifactServingAuthorization,
    ) -> SeaOrmModuleTransitionService {
        self.transitions().with_serving_authorization(authority)
    }

    pub fn transitions(&self) -> SeaOrmModuleTransitionService {
        SeaOrmModuleTransitionService::with_infrastructure(
            self.db.clone(),
            self.infrastructure.clone(),
        )
    }

    /// Returns the durable release-admission intent journal for staging reservations and recovery.
    pub fn release_admission_journal(&self) -> ReleaseAdmissionIntentJournal {
        ReleaseAdmissionIntentJournal
    }

    /// Returns the owner record copier with mandatory current maintenance policy.
    /// A page receipt does not authorize full-migration acceptance or serving CAS.
    pub fn artifact_data_copier<A: ArtifactDataCopyAuthorizer>(
        &self,
        authorizer: A,
    ) -> ArtifactDataCopier<A> {
        ArtifactDataCopier::new(self.db.clone(), authorizer)
    }

    /// Platform-only serving maintenance; the caller must supply a current
    /// transaction-bound operational authorization implementation.
    pub fn operational_maintenance<A: crate::OperationalMaintenanceAuthorizer>(
        &self,
        authorizer: A,
    ) -> crate::OperationalMaintenanceService<A> {
        crate::OperationalMaintenanceService::new(self.db.clone(), authorizer)
    }

    /// Returns the bounded drain service for predecessor-incompatible or decommissioned queues.
    pub fn queue_drain<A: crate::ArtifactQueueDrainAuthorizer>(
        &self,
        authorizer: A,
    ) -> ArtifactQueueDrainService<A> {
        ArtifactQueueDrainService::new(self.db.clone(), authorizer)
    }

    /// Returns the broker-owned object migration service for persistence revision changes.
    pub fn artifact_data_object_migration<A>(
        &self,
        storage: rustok_storage::StorageRuntime,
        authorizer: A,
    ) -> ArtifactDataObjectMigrationService<A>
    where
        A: ArtifactDataObjectMigrationAuthorizer,
    {
        ArtifactDataObjectMigrationService::new(self.db.clone(), storage, authorizer)
    }

    /// Returns the recovery readiness evaluation and attestation service for bounded snapshot readiness
    /// and platform PostgreSQL recovery evidence.
    pub fn artifact_data_recovery_readiness(&self) -> ArtifactDataRecoveryReadinessService {
        ArtifactDataRecoveryReadinessService::new(self.db.clone())
    }

    /// Returns the durable per-copy snapshot/restore intent and staging receipt service.
    pub fn artifact_data_snapshot_intents(
        &self,
        storage: StorageRuntime,
    ) -> ArtifactDataSnapshotIntentService {
        ArtifactDataSnapshotIntentService::new(self.db.clone(), storage)
    }

    /// Returns the post-purge artifact data recovery service for isolated staging and verified CAS cutover.
    pub fn artifact_data_post_purge_recovery<
        S: ArtifactDataSnapshotAuthorizer,
        A: crate::ArtifactDataRecoveryAuthorizer,
    >(
        &self,
        storage: StorageRuntime,
        snapshots: S,
        authorizer: A,
    ) -> ArtifactDataPostPurgeRecoveryService<S, A> {
        ArtifactDataPostPurgeRecoveryService::with_infrastructure(
            self.db.clone(),
            storage,
            snapshots,
            authorizer,
            self.infrastructure.clone(),
        )
    }

    /// Returns the OCI release admission service for admitting digest-pinned OCI packages
    /// into platform CAS with durable admission intent journaling.
    pub fn oci_release_admission(
        &self,
        blobs: Arc<dyn DurableArtifactBlobStore>,
        registry: Arc<dyn ArtifactRegistry>,
    ) -> OciReleaseAdmissionService {
        OciReleaseAdmissionService::new(self.db.clone(), blobs, registry)
            .with_infrastructure(self.infrastructure.clone())
    }

    /// Returns the external prebuilt ingress service for admitting dynamic external packages
    /// with independently verified ownership, lineage, signature, SBOM, provenance,
    /// ABI/capability, and policy evidence.
    pub fn external_prebuilt_ingress(
        &self,
        blobs: Arc<dyn DurableArtifactBlobStore>,
        registry: Arc<dyn ArtifactRegistry>,
    ) -> ExternalPrebuiltIngressService {
        ExternalPrebuiltIngressService::new(self.db.clone(), blobs, registry)
            .with_infrastructure(self.infrastructure.clone())
    }

    /// Returns the executor readiness service for authenticated prefetch, verified
    /// caching, owner-selected placement enforcement, and smoke readiness evaluation
    /// across executor pools and generations.
    pub fn executor_readiness(
        &self,
        blobs: Arc<dyn ArtifactBlobStore>,
        probe: Arc<dyn ExecutorReadinessProbe>,
    ) -> ExecutorReadinessService {
        ExecutorReadinessService::new(self.db.clone(), blobs, probe)
            .with_infrastructure(self.infrastructure.clone())
    }

    /// Returns the durable executor-pool identity registry. Hosts register
    /// each pool they actually composed so the monotonic pool generation
    /// survives restarts and advances whenever the fingerprint, placement,
    /// or placement attestation changes.
    pub fn executor_pool_registry(&self) -> SeaOrmExecutorPoolRegistry {
        SeaOrmExecutorPoolRegistry::new(self.db.clone())
    }

    /// Returns the unified operator service for release projections, preview generation,
    /// status reporting, and diagnostic support bundle retrieval.
    pub fn operator(&self) -> crate::operator::ModuleOperatorService {
        crate::operator::ModuleOperatorService::new(self.db.clone())
    }

    /// Returns the platform security owner for immutable artifact release
    /// quarantine and terminal emergency revocation. Registry yanking remains
    /// a separate discovery/install lifecycle.
    pub fn artifact_security<A>(&self, authorizer: A) -> SeaOrmModuleArtifactSecurityService<A>
    where
        A: ModuleArtifactSecurityAuthorizer,
    {
        SeaOrmModuleArtifactSecurityService::with_infrastructure(
            self.db.clone(),
            authorizer,
            self.infrastructure.clone(),
        )
    }

    pub fn artifact_security_resolver(&self) -> SeaOrmModuleArtifactSecurityResolver {
        SeaOrmModuleArtifactSecurityResolver::new(self.db.clone())
    }

    pub fn artifact_sandbox_policy(&self) -> SeaOrmArtifactSandboxPolicyResolver {
        SeaOrmArtifactSandboxPolicyResolver::new(self.db.clone())
    }

    /// Trusted platform maintenance only. Starting this irreversible drain
    /// blocks new durable CAS admissions; it does not stop external effects.
    pub fn artifact_storage_cutover(&self) -> crate::ArtifactStorageCutoverService {
        crate::ArtifactStorageCutoverService::new(
            self.db.clone(),
            self.infrastructure.clone(),
            self.legacy_worker.clone(),
        )
    }

    /// Returns the platform-storage-backed admitted artifact CAS using this
    /// facade's identity source for private staging objects.
    pub fn artifact_blob_store(&self, storage: StorageRuntime) -> StorageArtifactBlobStore {
        StorageArtifactBlobStore::with_legacy_effect_authority(
            storage,
            self.infrastructure.clone(),
            self.artifact_storage_cutover(),
        )
    }

    /// Same-client generation composition retained for isolated verification
    /// and compatibility. It does NOT establish provider credential isolation
    /// and must not serve as a credential-fenced cutover composition.
    pub fn artifact_blob_generation_store(
        &self,
        storage: StorageRuntime,
    ) -> StorageArtifactBlobStore {
        StorageArtifactBlobStore::with_generation_authority(
            storage.clone(),
            storage,
            self.infrastructure.clone(),
            self.installation(),
        )
    }

    /// Explicit maintenance composition: legacy reads and private staging use
    /// one client, generation reads/writes/GC use another. The deployment
    /// must establish the same logical storage placement and distinct
    /// provider permissions; different handles alone do not prove IAM/ACL
    /// separation. No automatic live cutover or credentials are provisioned.
    pub fn artifact_blob_generation_store_with_separate_storage(
        &self,
        legacy_and_staging: StorageRuntime,
        generation: StorageRuntime,
    ) -> Result<StorageArtifactBlobStore, crate::ModuleInstallationError> {
        if std::sync::Arc::ptr_eq(&legacy_and_staging.objects, &generation.objects)
            || legacy_and_staging.kind != generation.kind
        {
            return Err(crate::ModuleInstallationError::Blob(
                "separate generation CAS requires distinct storage clients of the same backend kind".into(),
            ));
        }
        Ok(StorageArtifactBlobStore::with_generation_authority(
            legacy_and_staging,
            generation,
            self.infrastructure.clone(),
            self.installation(),
        ))
    }

    /// Returns the two-phase published-blob garbage collector over the
    /// platform CAS and the durable admission store. Each pass still needs
    /// a retention decision from [`Self::artifact_blob_retention_policy`];
    /// the reconciler itself never infers deletability from inventory alone.
    pub fn artifact_blob_reconciler(
        &self,
        storage: StorageRuntime,
    ) -> crate::ArtifactAdmissionReconciler<StorageArtifactBlobStore, SeaOrmArtifactInstallationStore>
    {
        crate::ArtifactAdmissionReconciler::new(
            self.artifact_blob_store(storage),
            self.installation(),
        )
    }

    /// Loads the production blob-retention snapshot from the durable
    /// persisted CAS digest projection. Reload per reconciliation pass; a load
    /// failure must abort the pass rather than delete on partial hold
    /// knowledge.
    pub async fn artifact_blob_retention_policy(
        &self,
    ) -> Result<crate::SeaOrmArtifactBlobRetentionPolicy, crate::ModuleInstallationError> {
        crate::SeaOrmArtifactBlobRetentionPolicy::load_persisted(&self.db).await
    }

    /// Returns the owner-scoped structured-data capability resolver for exact
    /// admitted artifact executions.
    pub fn artifact_data_capability(&self) -> SeaOrmArtifactDataCapabilityBrokerResolver {
        SeaOrmArtifactDataCapabilityBrokerResolver::new(self.db.clone())
    }

    /// Returns the same owner capability with a deployment-owned quota policy.
    /// The policy receives the exact policy-revisioned namespace only after
    /// installation and capability admission have succeeded.
    pub fn artifact_data_capability_with_quota_policy(
        &self,
        quota_policy: Arc<dyn ArtifactDataQuotaPolicy>,
    ) -> SeaOrmArtifactDataCapabilityBrokerResolver {
        SeaOrmArtifactDataCapabilityBrokerResolver::with_quota_policy(self.db.clone(), quota_policy)
    }

    /// Returns the owner-scoped private-object capability resolver. Storage is
    /// deployment infrastructure; the returned resolver never exposes it to a
    /// sandbox guest.
    pub fn artifact_data_object_capability(
        &self,
        storage: StorageRuntime,
    ) -> SeaOrmArtifactDataObjectCapabilityBrokerResolver {
        SeaOrmArtifactDataObjectCapabilityBrokerResolver::with_infrastructure(
            self.db.clone(),
            storage,
            self.infrastructure.clone(),
        )
    }

    /// Returns the private-object capability with the same exact deployment
    /// quota policy used for structured data.
    pub fn artifact_data_object_capability_with_quota_policy(
        &self,
        storage: StorageRuntime,
        quota_policy: Arc<dyn ArtifactDataQuotaPolicy>,
    ) -> SeaOrmArtifactDataObjectCapabilityBrokerResolver {
        SeaOrmArtifactDataObjectCapabilityBrokerResolver::with_infrastructure_and_quota_policy(
            self.db.clone(),
            storage,
            self.infrastructure.clone(),
            quota_policy,
        )
    }

    /// Returns the owner-scoped outbound HTTP capability resolver for exact
    /// admitted artifact executions under `platform.http`.
    pub fn artifact_http_capability(
        &self,
    ) -> SandboxResult<SeaOrmArtifactHttpCapabilityBrokerResolver> {
        SeaOrmArtifactHttpCapabilityBrokerResolver::new(self.db.clone())
    }

    /// Returns the owner-scoped outbound HTTP capability resolver with custom request timeout.
    pub fn artifact_http_capability_with_timeout(
        &self,
        timeout: std::time::Duration,
    ) -> SandboxResult<SeaOrmArtifactHttpCapabilityBrokerResolver> {
        SeaOrmArtifactHttpCapabilityBrokerResolver::with_timeout(self.db.clone(), timeout)
    }

    /// Returns the owner-scoped domain event publisher capability resolver for
    /// exact admitted artifact executions under `platform.events`.
    pub fn artifact_events_capability(&self) -> SeaOrmArtifactEventCapabilityBrokerResolver {
        SeaOrmArtifactEventCapabilityBrokerResolver::with_infrastructure(
            self.db.clone(),
            self.infrastructure.clone(),
        )
    }

    /// Returns the owner persistence adapter for redacted artifact execution
    /// audit evidence.
    pub fn artifact_execution_audit(&self) -> SeaOrmArtifactExecutionObserver {
        SeaOrmArtifactExecutionObserver::new(self.db.clone())
    }

    /// Returns the tenant-scoped reader for redacted audit evidence belonging
    /// to one exact admitted artifact binding.
    pub fn artifact_binding_execution_audit(&self) -> SeaOrmArtifactBindingExecutionAuditReader {
        SeaOrmArtifactBindingExecutionAuditReader::new(self.db.clone())
    }

    /// Returns the owner projector that turns a durable platform event into
    /// exact admitted artifact event deliveries.
    pub fn artifact_event_projector(
        &self,
        config: ArtifactEventDeliveryConfig,
    ) -> Result<SeaOrmArtifactEventSubscriptionProjector, ArtifactEventDeliveryError> {
        SeaOrmArtifactEventSubscriptionProjector::with_infrastructure(
            self.db.clone(),
            config,
            self.infrastructure.clone(),
        )
    }

    /// Returns the owner store for HTTP/command binding idempotency leases and
    /// replay responses.
    pub fn artifact_binding_idempotency(&self) -> SeaOrmArtifactBindingIdempotencyStore {
        SeaOrmArtifactBindingIdempotencyStore::with_infrastructure(
            self.db.clone(),
            self.infrastructure.clone(),
        )
    }

    /// Returns the owner queue for immutable artifact Schedule delivery slots.
    pub fn artifact_schedule_delivery(
        &self,
        config: ArtifactScheduleDeliveryConfig,
    ) -> Result<SeaOrmArtifactScheduleDeliveryQueue, ArtifactScheduleDeliveryError> {
        SeaOrmArtifactScheduleDeliveryQueue::with_infrastructure(
            self.db.clone(),
            config,
            self.infrastructure.clone(),
        )
    }

    /// Returns the owner-only, audited structured-data export service. Its
    /// host-supplied authorizer remains responsible for operator, retention,
    /// and legal-hold policy before the owner transaction starts.
    pub fn artifact_data_export<A>(&self, authorizer: A) -> SeaOrmArtifactDataExportService<A>
    where
        A: ArtifactDataExportAuthorizer,
    {
        SeaOrmArtifactDataExportService::with_infrastructure(
            self.db.clone(),
            authorizer,
            self.infrastructure.clone(),
        )
    }

    /// Returns the retention-aware owner service for unreachable private data
    /// object bytes. The retention decision remains an explicit operation input.
    pub fn artifact_data_object_gc(
        &self,
        storage: StorageRuntime,
    ) -> SeaOrmArtifactDataObjectGcService {
        SeaOrmArtifactDataObjectGcService::new(self.db.clone(), storage)
    }

    /// Host-only logical absence reconciliation, composed with an independent
    /// terminal evidence policy. No deletion or permissive default is wired.
    pub fn artifact_data_direct_write_reconciliation<
        A: crate::DirectWriteReconciliationAuthorizer,
    >(
        &self,
        storage: StorageRuntime,
        authorizer: A,
    ) -> crate::ArtifactDataDirectWriteReconciliationService<A> {
        crate::ArtifactDataDirectWriteReconciliationService::new(
            self.db.clone(),
            storage,
            authorizer,
        )
    }

    /// Returns the owner-only irreversible namespace purge service.
    pub fn artifact_data_purge<A>(&self, authorizer: A) -> SeaOrmArtifactDataPurgeService<A>
    where
        A: ArtifactDataPurgeAuthorizer,
    {
        SeaOrmArtifactDataPurgeService::with_infrastructure(
            self.db.clone(),
            authorizer,
            self.infrastructure.clone(),
        )
    }

    /// Returns the owner-backed read projection for a destructive data-purge
    /// preview. It derives the namespace from an exact installation and never
    /// exposes a caller-selectable data scope.
    pub fn artifact_data_purge_preview(&self) -> ArtifactDataPurgePreviewService {
        ArtifactDataPurgePreviewService::new(self.db.clone())
    }

    /// Returns the separately authorized, KMS-backed owner service for dynamic
    /// artifact-settings recovery, retention, rewrap, purge, restore,
    /// continuity binding, and collection. It has no guest path and cannot be
    /// combined with structured artifact-data deletion.
    pub fn artifact_settings_recovery<A, C>(
        &self,
        authorizer: A,
        cipher: C,
    ) -> SeaOrmArtifactSettingsRecoveryService<A, C>
    where
        A: ArtifactSettingsRecoveryAuthorizer,
        C: ArtifactSettingsRecoveryCipher,
    {
        SeaOrmArtifactSettingsRecoveryService::with_infrastructure(
            self.db.clone(),
            authorizer,
            cipher,
            std::sync::Arc::new(crate::artifact_schema::ArtifactSchemaValidatorCache::default()),
            self.infrastructure.clone(),
        )
    }

    /// Returns the owner-backed read projection for a destructive settings
    /// purge preview. The apply service independently repeats every lifecycle,
    /// recovery, and retention condition inside its write transaction.
    pub fn artifact_settings_purge_preview(&self) -> ArtifactSettingsPurgePreviewService {
        ArtifactSettingsPurgePreviewService::new(self.db.clone())
    }

    /// Returns the owner-only durable namespace snapshot/restore service.
    /// Snapshot object bytes remain private platform storage and restore cannot
    /// clear a purge tombstone or replace a non-empty namespace.
    pub fn artifact_data_snapshot<A>(
        &self,
        storage: StorageRuntime,
        authorizer: A,
    ) -> SeaOrmArtifactDataSnapshotService<A>
    where
        A: ArtifactDataSnapshotAuthorizer,
    {
        SeaOrmArtifactDataSnapshotService::with_infrastructure(
            self.db.clone(),
            storage,
            authorizer,
            self.infrastructure.clone(),
        )
    }

    /// Returns the CAS-guarded owner service for extending snapshot retention
    /// or applying/releasing legal hold. Retention can never be shortened.
    pub fn artifact_data_snapshot_retention<A>(
        &self,
        authorizer: A,
    ) -> SeaOrmArtifactDataSnapshotRetentionService<A>
    where
        A: ArtifactDataSnapshotRetentionAuthorizer,
    {
        SeaOrmArtifactDataSnapshotRetentionService::with_infrastructure(
            self.db.clone(),
            authorizer,
            self.infrastructure.clone(),
        )
    }

    /// Returns the bounded snapshot collector. Each pass still requires an
    /// explicit fail-closed policy snapshot before ready data can enter the
    /// durable collecting state.
    pub fn artifact_data_snapshot_collection<A>(
        &self,
        storage: StorageRuntime,
        authorizer: A,
    ) -> SeaOrmArtifactDataSnapshotCollectionService<A>
    where
        A: ArtifactDataSnapshotCollectionAuthorizer,
    {
        SeaOrmArtifactDataSnapshotCollectionService::with_infrastructure(
            self.db.clone(),
            storage,
            authorizer,
            self.infrastructure.clone(),
        )
    }

    /// Returns the owner-only logical secret-binding service. The supplied
    /// authorizer is responsible for resolver-registry, lifecycle, and RBAC
    /// policy; the service persists only redacted resolver references.
    pub fn artifact_secret_bindings<A>(&self, authorizer: A) -> SeaOrmArtifactSecretService<A>
    where
        A: ArtifactSecretAuthorizer,
    {
        SeaOrmArtifactSecretService::with_infrastructure(
            self.db.clone(),
            authorizer,
            self.infrastructure.clone(),
        )
    }

    /// Returns the dynamic `platform.secrets` resolver for exact admitted
    /// artifact executions. It can return only logical handles and never a
    /// resolver key or secret value to the sandbox.
    pub fn artifact_secret_capability<A>(
        &self,
        authorizer: A,
    ) -> SeaOrmArtifactSecretCapabilityBrokerResolver<A>
    where
        A: ArtifactSecretHandleAuthorizer + Clone,
    {
        SeaOrmArtifactSecretCapabilityBrokerResolver::new(self.db.clone(), authorizer)
    }

    /// Returns the owner policy that authorizes sandbox-visible secret-handle
    /// acquisition against the exact admitted installation and policy revision.
    pub fn artifact_secret_handle_policy(&self) -> SeaOrmArtifactSecretHandlePolicy {
        SeaOrmArtifactSecretHandlePolicy::new(self.db.clone())
    }

    /// Returns the owner resolver for `platform.mcp`. The host supplies only
    /// its audited, alias-bound invocation port; installation scope and grants
    /// remain owner-derived inside the resolver.
    pub fn artifact_mcp_capability<I>(&self, invoker: I) -> ArtifactMcpCapabilityBrokerResolver<I>
    where
        I: ArtifactMcpInvoker + Clone,
    {
        ArtifactMcpCapabilityBrokerResolver::new(self.db.clone(), invoker)
    }

    /// Composes a host-only secret value-use boundary. The selected consumer is
    /// fixed here and receives a `SecretString` borrow; callers receive only the
    /// redacted owner receipt.
    pub fn artifact_secret_use<A, C>(
        &self,
        resolvers: SecretResolverRegistry,
        authorizer: A,
        consumer: C,
    ) -> SeaOrmArtifactSecretUseService<A, C>
    where
        A: ArtifactSecretUseAuthorizer,
        C: ArtifactSecretValueConsumer,
    {
        SeaOrmArtifactSecretUseService::new(self.db.clone(), resolvers, authorizer, consumer)
    }

    /// Reads tenant-owned recovery evidence without resolving the active distribution.
    pub async fn recovery_plan(
        &self,
        tenant_id: uuid::Uuid,
        operation_id: uuid::Uuid,
    ) -> Result<crate::ModuleOperationRecoveryPlan, crate::ModuleOperationRecoveryError> {
        crate::recovery::module_operation_recovery_plan(&self.db, tenant_id, operation_id).await
    }

    /// Lists failed operations in the same owner journal, bounded before loading evidence.
    pub async fn failed_recovery_plans(
        &self,
        tenant_id: uuid::Uuid,
        module_slug: Option<&str>,
        limit: usize,
    ) -> Result<Vec<crate::ModuleOperationRecoveryPlan>, crate::ModuleOperationRecoveryError> {
        crate::recovery::failed_module_operation_recovery_plans(
            &self.db,
            tenant_id,
            module_slug,
            limit,
        )
        .await
    }

    pub fn lifecycle<'a>(
        &self,
        registry: &'a ModuleRegistry,
        default_enabled_modules: Vec<String>,
    ) -> ModuleLifecycleDbWriter<'a> {
        ModuleLifecycleDbWriter::with_infrastructure(
            self.db.clone(),
            registry,
            default_enabled_modules,
            self.infrastructure.clone(),
        )
    }

    /// Returns the lifecycle owner bound to one exact verified native
    /// distribution release. Promoted implementations retain their registry
    /// release and promotion identities instead of being flattened into
    /// platform-native definitions.
    pub fn static_distribution_lifecycle<'a>(
        &self,
        registry: &'a ModuleRegistry,
        release: &crate::ModuleStaticDistributionRelease,
        default_enabled_modules: Vec<String>,
    ) -> Result<ModuleLifecycleDbWriter<'a>, ModuleDefinitionError> {
        let catalog = self.static_distribution_catalog(registry, release)?;
        Ok(
            ModuleLifecycleDbWriter::static_distribution_with_infrastructure(
                self.db.clone(),
                catalog,
                registry,
                default_enabled_modules,
                self.infrastructure.clone(),
            ),
        )
    }

    /// Returns the artifact-only lifecycle/settings owner for a resolved
    /// immutable definition catalog. Dynamic settings therefore use the same
    /// facade infrastructure as lifecycle binding dispatch.
    pub fn artifact_lifecycle<'a>(
        &self,
        catalog: ModuleDefinitionCatalog,
        artifact_executor: &'a dyn ArtifactLifecycleExecutor,
        default_enabled_modules: Vec<String>,
    ) -> ModuleLifecycleDbWriter<'a> {
        ModuleLifecycleDbWriter::artifact_only_with_infrastructure(
            self.db.clone(),
            catalog,
            artifact_executor,
            default_enabled_modules,
            self.infrastructure.clone(),
        )
    }

    pub fn effective_policy<'a>(
        &self,
        registry: &'a ModuleRegistry,
        default_enabled_modules: Vec<String>,
    ) -> EffectivePolicyService<'a> {
        EffectivePolicyService {
            lifecycle: self.lifecycle(registry, default_enabled_modules),
        }
    }

    /// Returns the durable tenant-policy cursor owner. Hosts use this facade
    /// boundary when a transaction must serialize with lifecycle transitions.
    pub fn policy_revision_consumer(&self) -> SeaOrmModulePolicyRevisionConsumer {
        SeaOrmModulePolicyRevisionConsumer::new(self.db.clone())
    }

    pub fn static_distribution_effective_policy<'a>(
        &self,
        registry: &'a ModuleRegistry,
        release: &crate::ModuleStaticDistributionRelease,
        default_enabled_modules: Vec<String>,
    ) -> Result<EffectivePolicyService<'a>, ModuleDefinitionError> {
        Ok(EffectivePolicyService {
            lifecycle: self.static_distribution_lifecycle(
                registry,
                release,
                default_enabled_modules,
            )?,
        })
    }
}
