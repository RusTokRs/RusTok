#![doc = include_str!("../CRATE_API.md")]

pub mod module;

#[cfg(test)]
mod contract_tests;

mod artifact_capability_router;
mod artifact_cas;
mod artifact_node_reconciliation;
mod artifact_retirement;
mod artifact_schema;
mod artifact_settings;
mod artifact_settings_recovery;
mod authoring;
mod backend;
mod binding_idempotency;
mod build;
mod build_surface;
mod capability_events;
mod capability_http;
mod claim_heartbeat;
mod collection_absence;
mod composition;
mod conflict_fences;
mod control_plane;
mod data;
pub mod data_backfill;
pub mod data_copier;
pub mod data_object_migration;
pub mod data_post_purge_recovery;
mod data_snapshot;
pub mod data_snapshot_intents;
pub mod data_snapshot_readiness;
mod data_snapshot_scan;
mod data_snapshot_version_executor;
mod data_snapshot_version_history;
pub mod data_upgrade;
mod definition;
mod delivery_descriptor;
mod delivery_lease;
mod dependency;
mod dispatcher;
mod distribution;
mod distribution_bootstrap;
mod distribution_release;
mod distribution_rollout;
mod event_delivery;
mod execution_audit;
mod executor;
mod executor_pool_registry;
pub mod executor_readiness;
pub mod external_prebuilt_ingress;
#[cfg(any(test, feature = "test-support"))]
pub mod gc;
mod governance;
mod idempotency;
mod infrastructure;
mod installation;
mod installation_selection;
mod lifecycle;
mod lifecycle_writer;
mod marketplace;
mod marketplace_content;
mod mcp;
mod migration_preflight;
pub mod migrations;
mod native_build_evidence;
mod native_candidate_admission;
mod native_candidate_lease;
mod native_candidate_publication;
mod native_owner_assignments;
mod native_release_qualification;
mod native_release_test_evidence;
mod native_server_inventory;
#[cfg(feature = "oci-distribution")]
mod native_server_registry;
mod native_server_signature;
pub use native_build_evidence::{
    MAX_NATIVE_SERVER_BUILD_EVIDENCE_BYTES, NATIVE_SERVER_BUILD_EVIDENCE_MEDIA_TYPE,
    NativeBuildInputPolicyEntry, NativeServerBuildEvidenceReference, native_build_input_set_digest,
    native_server_build_cargo_args, native_server_build_evidence_descriptor,
    native_server_observed_build_inputs_digest, validate_native_server_build_evidence,
};
pub use native_candidate_admission::{
    NativeCandidateBuildAdmission, NativeCandidateBuildAdmissionAuthorizer,
    NativeCandidateBuildAdmissionCommand, NativeCandidateBuildAdmissionError,
    NativeCandidateSource, NativeCandidateSourceAuthorizer, NativeCandidateSourceReader,
    SeaOrmNativeCandidateBuildAdmissionService,
};
pub use native_candidate_lease::{
    NativeCandidateLease, NativeCandidateLeaseAuthorizer, NativeCandidateLeaseError,
    NativeCandidateLeaseRequest, NativeCandidateLeaseService, NativeCandidateWork,
    NativeCandidateWorkDescriptor,
};
pub use native_candidate_publication::{
    NativeServerPublicationAuthority, NativeServerPublicationAuthorizer,
    NativeServerPublicationCommand, NativeServerPublicationConfirmation,
    NativeServerPublicationError, NativeServerPublicationIntent, NativeServerPublicationReceipt,
    NativeServerPublicationService, NativeServerPublicationVerification,
    NativeServerPublicationVerifier,
};
pub use native_owner_assignments::{
    NativeOwnerAssignment, NativeOwnerAssignmentAuthorizer, NativeOwnerAssignmentIdentity,
    NativeOwnerAuthorityRegistry, NativeOwnerGrants, NativeOwnerPeerBinding,
    NativeOwnerRegistryError,
};
pub use native_release_qualification::{
    MAX_NATIVE_RELEASE_BUNDLE_BYTES, NATIVE_RELEASE_BUNDLE_MEDIA_TYPE,
    NativeReleaseAdmissionAuthorizer, NativeReleaseAdmissionCommand, NativeReleaseAdmissionReceipt,
    NativeReleaseBundlePayload, NativeReleaseBundlePublication,
    NativeReleaseBundlePublicationAuthorizer, NativeReleaseBundleReference,
    NativeReleaseBundleVerifier, NativeReleaseEvidenceDocuments, NativeReleaseEvidenceVerifier,
    NativeReleaseExecutableReader, NativeReleaseInstallBinding, NativeReleaseInstallGrant,
    NativeReleaseInstallRegistry, NativeReleaseInstallRequest, NativeReleaseInstallSelection,
    NativeReleaseInstallService, NativeReleasePreparedTarget, NativeReleaseQualification,
    NativeReleaseQualificationAuthority, NativeReleaseQualificationAuthorizer,
    NativeReleaseQualificationCommand, NativeReleaseQualificationService,
};
pub use native_release_test_evidence::{
    MAX_NATIVE_RELEASE_TEST_EVIDENCE_BYTES, MAX_NATIVE_RELEASE_TEST_TRANSCRIPT_BYTES,
    NATIVE_RELEASE_TEST_EVIDENCE_MEDIA_TYPE, NativeReleaseRoleSelection, NativeReleaseTestEvidence,
    NativeReleaseTestEvidenceReference, native_release_test_cargo_args, native_release_test_cases,
    native_release_test_evidence_descriptor, native_release_test_roles,
    validate_native_release_test_transcript,
};
pub use native_server_inventory::{
    NATIVE_IGGY_LAYER_MEDIA_TYPE, NATIVE_SERVER_CONFIG_MEDIA_TYPE, NATIVE_SERVER_LAYER_MEDIA_TYPE,
    NativeServerBuildIdentity, NativeServerFile, NativeServerInventory, NativeServerInventoryError,
    verify_native_server_inventory,
};
#[cfg(feature = "oci-distribution")]
pub use native_server_registry::{
    NativeServerSignatureBundleReader, NativeServerSignatureDecision,
    NativeServerSignatureVerifier, OciNativeServerPublicationVerifier,
    OciNativeServerSignatureBundleReader,
};
pub use native_server_signature::{
    MAX_NATIVE_SERVER_SIGNATURE_BUNDLE_BYTES, NATIVE_SERVER_SIGNATURE_MEDIA_TYPE,
    NativeServerSignatureDescriptor, native_server_signature_descriptor,
    native_server_signature_payload, validate_native_server_signature_bundle,
};
#[cfg(feature = "oci-distribution")]
mod oci;
pub mod oci_admission;

/// Owns a private staged artifact across async cancellation and errors.
pub(crate) struct ArtifactStagingFile {
    path: Option<std::path::PathBuf>,
}

impl ArtifactStagingFile {
    pub(crate) fn from_path(path: std::path::PathBuf) -> Self {
        Self { path: Some(path) }
    }

    pub(crate) fn for_payload(payload: &ArtifactPayloadSource) -> Option<Self> {
        match payload {
            ArtifactPayloadSource::TemporaryFile(path) => Some(Self::from_path(path.clone())),
            ArtifactPayloadSource::Bytes(_) => None,
        }
    }

    #[cfg(all(test, feature = "oci-distribution"))]
    pub(crate) fn new(stage_id: uuid::Uuid) -> Self {
        Self {
            path: Some(std::env::temp_dir().join(format!("rustok-artifact-stage-{stage_id}"))),
        }
    }

    #[cfg(feature = "oci-distribution")]
    pub(crate) fn path(&self) -> &std::path::Path {
        // INVARIANT: staging path is guaranteed present until persist() takes it
        self.path
            .as_deref()
            .expect("staging path is available until it is persisted")
    }

    #[cfg(feature = "oci-distribution")]
    pub(crate) fn persist(mut self) -> std::path::PathBuf {
        // INVARIANT: staging path is guaranteed present until persist() takes it
        self.path
            .take()
            .expect("staging path is available until it is persisted")
    }
}

impl Drop for ArtifactStagingFile {
    fn drop(&mut self) {
        if let Some(path) = self.path.as_ref()
            && let Err(error) = std::fs::remove_file(path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(
                path = %path.display(),
                error = %error,
                "Failed cleanup of artifact staging file during drop"
            );
        }
    }
}

#[cfg(feature = "test-support")]
pub mod admission_test_fixture;
mod lifecycle_transition_fence;
#[cfg(feature = "oci-distribution")]
mod oci_transport;
mod operation_store;
mod operational_maintenance;
pub mod operations_tool;
pub mod operator;
mod policy;
mod policy_cache;
mod policy_revision_consumer;
mod policy_transition_event;
mod presets;
mod promotion;
mod publication_evidence;
mod publish_validation;
pub mod queue_drain;
mod reconciliation;
mod recovery;
mod release_admission_journal;
mod release_preparation;
mod resolution;
mod retention;
mod runtime;
mod runtime_handles;
mod schedule_delivery;
mod schedule_materializer;
mod secrets;
mod security_epoch;
mod security_state;
mod settings_claim;
mod settings_guard;
mod settings_transition_fence;
pub mod source_object;
mod static_package;
mod static_settings_localization;
mod static_settings_reader;
mod static_settings_schema_archive;
mod static_settings_source_locale;
pub mod static_settings_translation_read;
mod storage_cutover;
mod storage_process;
pub mod translation;
pub use static_settings_reader::{DatabaseStaticModuleSettingsReader, postgres_discovery_tenants};
mod transition_coordinator;
mod transition_receipts;
mod transition_service;
mod transition_store;
mod trust;
#[cfg(any(test, feature = "test-support"))]
pub mod wave_rollout;

pub use source_object::{
    MAX_SOURCE_OBJECT_BYTES, SourceObjectError, SourceObjectRetentionHold, SourceObjectStore,
    SourceReceipt,
};

pub use conflict_fences::{ConflictFenceSet, ConflictKey, ConflictKeyKind};
pub use data_copier::{
    ArtifactDataCopier, ArtifactDataCopyAuthorization, ArtifactDataCopyAuthorizer,
    ArtifactDataCopyError, ArtifactDataCopyReceipt, ArtifactDataCopyRequest,
    ArtifactDataCopyReservation,
};
pub use data_object_migration::{
    ArtifactDataObjectMigrationAuthorizer, ArtifactDataObjectMigrationError,
    ArtifactDataObjectMigrationReceipt, ArtifactDataObjectMigrationRequest,
    ArtifactDataObjectMigrationService,
};
pub use data_post_purge_recovery::{
    ArtifactDataPostPurgeRecoveryService, ArtifactDataRecoveryAuthorizationContext,
    ArtifactDataRecoveryAuthorizer, PostPurgeRecoveryCutoverReceipt,
    PostPurgeRecoveryCutoverRequest, PostPurgeRecoveryError, PrepareRecoveryRequest,
    StagedRecoveryReceipt,
};
pub use data_snapshot_intents::{
    ArtifactDataSnapshotIntentService, ReconciledSnapshotIntentsReceipt, SnapshotCopyKind,
    SnapshotIntentError,
};
pub use data_snapshot_readiness::{
    ArtifactDataRecoveryReadinessAttestation, ArtifactDataRecoveryReadinessService,
    ArtifactDataSnapshotReadiness, PlatformPostgresRecoveryEvidence, PostgresRecoveryEvidenceError,
    RecoveryReadinessError, SnapshotReadinessError,
};
pub use data_upgrade::{
    DataUpgradeDecision, DataUpgradeEvidence, DataUpgradePhase, evaluate_data_upgrade_decision,
};
pub use executor_pool_registry::{
    ExecutorPoolRegistration, ExecutorPoolRegistryError, SeaOrmExecutorPoolRegistry,
};
pub use executor_readiness::{
    CachedPreparedPayload, DEFAULT_EXECUTOR_READINESS_RECEIPT_TTL_SECONDS,
    DEFAULT_VERIFIED_PAYLOAD_CACHE_MAX_BYTES, DEFAULT_VERIFIED_PAYLOAD_CACHE_MAX_ENTRIES,
    EvaluateReadinessCommand, ExecutorPoolIdentity, ExecutorReadinessError, ExecutorReadinessProbe,
    ExecutorReadinessService, ExecutorSmokeProbeOutcome, ExecutorSmokeProbeRequest,
    ExecutorSmokeReceipt, MAX_EXECUTOR_READINESS_RECEIPT_TTL_SECONDS, OwnerPlacementPolicy,
    ReleaseReadinessTarget, RuntimeFingerprint, VerifiedPayloadCache,
};
#[cfg(any(test, feature = "test-support"))]
pub use gc::{
    ArtifactDataObjectGcAdapter, BrowserAssetGcAdapter, BuildAttemptGcAdapter, BuildAttemptStatus,
    DiagnosticLogGcAdapter, EncryptedSettingsRecoveryPointGcAdapter, GcAdapter,
    GcCollectionReceipt, GcCoordinator, GcError, GcExecutionToken, GcFinalRecheckDecision,
    GcTargetKind, GcTombstoneRecord, GcTombstoneStatus, NodeSlotGcAdapter, OciArtifactGcAdapter,
    OperationsToolGcAdapter, PlatformExecutableCasGcAdapter, SnapshotRestoreCopyGcAdapter,
    SourceCasGcAdapter,
};
pub use migration_preflight::{
    MigrationPreflightInput, MigrationPreflightReceipt, UpdateMode, evaluate_migration_preflight,
};
pub use operations_tool::{
    AuthorizeOperationsToolPredecessorRecoveryCommand, CURRENT_OPERATIONS_TOOL_PROTOCOL,
    OPERATIONS_TOOL_RELEASE_CONTRACT, OperationsToolAssignment, OperationsToolComponent,
    OperationsToolError, OperationsToolMaintenanceOperation, OperationsToolProtocolMatrix,
    OperationsToolRelease, OperationsToolReleasePayload, OperationsToolService,
    OperationsToolSupervisorObservationStatus, OperationsToolSupervisorReport,
    StartOperationsToolMaintenanceCommand, VerifiedOperationsToolRelease,
};
pub use operator::{
    CanonicalPresentationState, ContainmentOutcome, ModuleBlastRadius, ModuleOperatorError,
    ModuleOperatorService, ModuleReleaseCoordinate, ModuleStatusProjection, ModuleSupportBundle,
    ModuleVersionDiff, TransitionEligibility, TransitionPreviewProjection,
};
pub use queue_drain::{
    ArtifactQueueDrainAuthorizer, ArtifactQueueDrainError, ArtifactQueueDrainReceipt,
    ArtifactQueueDrainRequest, ArtifactQueueDrainService,
};
pub use release_admission_journal::{
    MAX_STALE_UNFINISHED_INTENTS_PER_SCAN, ReleaseAdmissionIntentJournal,
    ReleaseAdmissionIntentRecord, ReleaseAdmissionJournalError,
};
pub use retention::{
    ArtifactObjectState, MAX_EXPIRED_RETENTION_HOLDS_PER_REAP, RetentionError, RetentionHoldKind,
    RetentionHoldLedger, RetentionHoldReapReport, RetentionHoldRecord, RetentionTarget,
};
pub use security_epoch::{
    GlobalSecurityEpoch, SeaOrmSecurityEpochStore, SecurityEpochConflictError, SecurityEpochRecord,
    SecurityEpochRegistry, SecurityEpochStoreError,
};
pub use settings_guard::{
    SettingsCompatibilityGuard, SettingsGuardError, SettingsGuardState,
    validate_settings_intersection,
};
pub use transition_coordinator::{
    ModuleTransitionCheckpoint, ModuleTransitionCoordinator, ModuleTransitionFinalizeCommand,
    ModuleTransitionState, StartTransitionInput, TransitionCoordinatorError,
};
pub use transition_receipts::{
    TransitionApplyReceipt, TransitionCancellationReceipt, TransitionConfirmationReceipt,
    TransitionPreviewReceipt, TransitionReceiptError, TransitionRollbackReceipt,
};
pub use transition_service::{
    GovernedArtifactTransitionCommand, GovernedArtifactTransitionError,
    GovernedArtifactTransitionReceipt, ModuleTransitionFinalizeReceipt,
    ModuleTransitionServiceError, ModuleTransitionWatchdogPage, SeaOrmModuleTransitionService,
    evaluate_transition_watchdog, reap_expired_retention_holds,
};
pub use transition_store::{
    MODULE_TRANSITION_WATCHDOG_PAGE_SIZE, ModuleTransitionWatchdogCursor, RetentionHoldReapCursor,
    RetentionHoldStore, TransitionCheckpointStore, TransitionStoreError,
};
#[cfg(any(test, feature = "test-support"))]
pub use wave_rollout::{
    WaveAssignmentPhase, WaveCohort, WaveNodeAssignment, WaveRollbackReceipt,
    WaveRolloutCoordinator, WaveRolloutError, WaveRolloutState,
};

pub use artifact_capability_router::{
    ArtifactCapabilityBrokerResolver, ArtifactCapabilityBrokerResolverRouter,
    ArtifactCapabilityExecution, ArtifactCapabilityScope, ArtifactSqlEffectAuthorizer,
    ArtifactSqlEffectCommitGuard, ArtifactSqlEffectFence, ResolvingArtifactCapabilityBroker,
    lock_granted_artifact_capability_on, resolve_granted_artifact_capability,
};
pub use artifact_cas::StorageArtifactBlobStore;
pub use artifact_node_reconciliation::{
    ArtifactServingClosure, MODULE_ARTIFACT_NODE_ASSIGNMENT_LEASE_SECONDS,
    ModuleArtifactNodeAgentPort, ModuleArtifactNodeAssignment,
    ModuleArtifactNodeAssignmentClaimCommand, ModuleArtifactNodeAssignmentHeartbeatCommand,
    ModuleArtifactNodeAssignmentHeartbeatReceipt, ModuleArtifactNodeAssignmentReport,
    ModuleArtifactNodeAssignmentReportReceipt, ModuleArtifactNodeAssignmentTarget,
    ModuleArtifactNodeAssignmentWorkItem, ModuleArtifactNodeInstallationScope,
    ModuleArtifactNodeReconciliation, ModuleArtifactNodeReconciliationAuthorizer,
    ModuleArtifactNodeReconciliationError, ModuleArtifactNodeReconciliationReceipt,
    ModuleArtifactNodeReconciliationRequest, ModuleArtifactNodeReconciliationStatus,
    ModuleArtifactNodeReconciliationWorkIdentity, ModuleArtifactNodeTopologyResolveError,
    ModuleArtifactNodeTopologyResolver, ModuleArtifactNodeTopologySnapshot,
    SeaOrmArtifactNodeReadiness, SeaOrmModuleArtifactNodeAgentService,
    SeaOrmModuleArtifactNodeReconciliationService, module_artifact_node_topology_digest,
};
pub use artifact_settings_recovery::{
    ArtifactSettingsPurgePreview, ArtifactSettingsPurgePreviewService,
    ArtifactSettingsPurgeRequest, ArtifactSettingsPurgeResult,
    ArtifactSettingsRecoveryAuthorizationContext, ArtifactSettingsRecoveryAuthorizer,
    ArtifactSettingsRecoveryBindRequest, ArtifactSettingsRecoveryBindResult,
    ArtifactSettingsRecoveryCipher, ArtifactSettingsRecoveryCipherContext,
    ArtifactSettingsRecoveryCiphertext, ArtifactSettingsRecoveryCollectionCandidate,
    ArtifactSettingsRecoveryCollectionCursor, ArtifactSettingsRecoveryCollectionPolicy,
    ArtifactSettingsRecoveryCollectionRequest, ArtifactSettingsRecoveryCollectionResult,
    ArtifactSettingsRecoveryCommand, ArtifactSettingsRecoveryError, ArtifactSettingsRecoveryPoint,
    ArtifactSettingsRecoveryPointCreateRequest, ArtifactSettingsRecoveryPolicy,
    ArtifactSettingsRecoveryRetention, ArtifactSettingsRecoveryRetentionUpdate,
    ArtifactSettingsRecoveryRetentionUpdateRequest, ArtifactSettingsRecoveryRetentionUpdateResult,
    ArtifactSettingsRecoveryRewrapRequest, ArtifactSettingsRecoveryRewrapResult,
    ArtifactSettingsRecoverySourceContext, ArtifactSettingsRestoreRequest,
    ArtifactSettingsRestoreResult, SeaOrmArtifactSettingsRecoveryService,
    VaultSettingsRecoveryCipher,
};
pub use authoring::{
    MODULE_AUTHORING_BUILD_MAX_ARCHIVE_BYTES, MODULE_AUTHORING_BUILD_MAX_SOURCE_BYTES,
    MODULE_AUTHORING_BUILD_MAX_SOURCE_ENTRIES, ModuleAuthoringBuildCommand,
    ModuleAuthoringBuildControl, ModuleAuthoringBuildError, ModuleAuthoringBuildSubmission,
    ModuleAuthoringPublishCommand, ModuleAuthoringPublishControl, ModuleAuthoringPublishError,
    ModuleAuthoringPublishSubmission, ModuleAuthoringSourceArchiveBuilder,
    PreparedModuleSourceArchive, SeaOrmModuleAuthoringBuildService,
    SeaOrmModuleAuthoringPublishService, SharedModuleAuthoringBuildControl,
    SharedModuleAuthoringPublishControl,
};
pub use binding_idempotency::{
    ArtifactBindingIdempotencyClaim, ArtifactBindingIdempotencyError,
    ArtifactBindingIdempotencyRequest, SeaOrmArtifactBindingIdempotencyStore,
    artifact_binding_request_digest,
};
pub use build::{
    MAX_BUILD_INVENTORY_ROWS, MAX_BUILD_SETTLEMENT_ROWS, MODULE_BUILD_COMPONENT_TARGET,
    MODULE_BUILD_CONSUMER_GROUP, MODULE_BUILD_PROTOCOL_VERSION, MODULE_BUILD_RUNTIME_ABI,
    MODULE_BUILD_SANDBOX_SCENARIO_PATH, MODULE_BUILD_WIT_VERSION, MODULE_BUILD_WIT_WORLD,
    ModuleBuildAuthoring, ModuleBuildClaimedRequest, ModuleBuildCompletedResult,
    ModuleBuildComponentInterface, ModuleBuildDependencyPolicy, ModuleBuildDiagnostic,
    ModuleBuildDiagnosticStage, ModuleBuildEvidence, ModuleBuildExecutionClaim,
    ModuleBuildExecutionFence, ModuleBuildFailureCode, ModuleBuildLimits, ModuleBuildMetrics,
    ModuleBuildNetworkPolicy, ModuleBuildNextAction, ModuleBuildObligation,
    ModuleBuildObligationPage, ModuleBuildObligationState, ModuleBuildOutcome,
    ModuleBuildProtocolError, ModuleBuildPublicationReceipt, ModuleBuildRequest, ModuleBuildResult,
    ModuleBuildResultReader, ModuleBuildResultRecord, ModuleBuildScenario,
    ModuleBuildSettlementError, ModuleBuildSignatureAuthority, ModuleBuildSource,
    ModuleBuildSubmission, ModuleBuildToolchain, ModuleBuildValidationOutcome,
    ModuleBuildValidationProfile, ModuleBuildValidationResult, ModuleBuildWitContract,
    ModuleBuildWorker, ModuleBuildWorkerReadiness, SeaOrmModuleBuildService,
};
pub use build_surface::{
    PlatformAdminBuildSurfaceContract, PlatformBuildSurfaceContract,
    PlatformBuildSurfaceValidationError, PlatformStorefrontBuildSurfaceContract,
    is_standalone_storefront, validate_platform_build_surface_contract,
};
pub use capability_events::{
    ArtifactEventCapabilityBroker, SeaOrmArtifactEventCapabilityBrokerResolver,
};
pub use capability_http::{
    ArtifactHttpCapabilityBroker, SeaOrmArtifactHttpCapabilityBrokerResolver,
};
pub use composition::{
    ACTIVE_MODULE_COMPOSITION_ID, DatabaseActiveModuleCompositionReader,
    ModuleCompositionBuildAdmission, ModuleCompositionBuildEnqueueError,
    ModuleCompositionBuildEnqueueResult, ModuleCompositionBuildEnqueuer,
    ModuleCompositionBuildLease, ModuleCompositionBuildReceipt, ModuleCompositionError,
    ModuleCompositionIdentity, ModuleCompositionOperation, ModuleCompositionSnapshot,
    ModuleCompositionUpdate, SeaOrmModuleCompositionService, SharedStaticInstalledModuleReader,
    SharedStaticModuleRegistryReader, StaticInstalledModuleReader,
    StaticInstalledModuleReaderError, StaticModuleRegistryQuery, StaticModuleRegistryReader,
    StaticModuleRegistryReaderError,
};
pub use control_plane::{EffectivePolicyService, ModuleControlPlane};
pub use data::direct_write_reconciliation::{
    ArtifactDataDirectWriteReconciliationService, DirectWriteDisposition, DirectWriteKind,
    DirectWriteReconciliationAuthorizer, DirectWriteReconciliationReceipt,
    DirectWriteReconciliationRequest, DirectWriteReservationIdentity,
};
pub use data::{
    ArtifactBindingDataUpgradeHook, ArtifactDataAccess, ArtifactDataAuthorizer,
    ArtifactDataBatchWrite, ArtifactDataBroker, ArtifactDataDeleteRequest,
    ArtifactDataDeleteResult, ArtifactDataError, ArtifactDataExportAuthorizer,
    ArtifactDataExportRequest, ArtifactDataExportResult, ArtifactDataIndexQuery,
    ArtifactDataMigrationCheckpointStore, ArtifactDataNamespace, ArtifactDataObject,
    ArtifactDataObjectBroker, ArtifactDataObjectContent, ArtifactDataObjectDeleteRequest,
    ArtifactDataObjectDeleteResult, ArtifactDataObjectGcCursor, ArtifactDataObjectGcResult,
    ArtifactDataObjectPage, ArtifactDataObjectUpload, ArtifactDataObjectUploadChunk,
    ArtifactDataObjectUploadCompleteRequest, ArtifactDataObjectUploadReapResult,
    ArtifactDataObjectUploadSession, ArtifactDataObjectUploadSessionRequest, ArtifactDataPage,
    ArtifactDataPageRequest, ArtifactDataPurgeAuthorizationContext, ArtifactDataPurgeAuthorizer,
    ArtifactDataPurgePreview, ArtifactDataPurgePreviewService, ArtifactDataPurgeRequest,
    ArtifactDataPurgeResult, ArtifactDataQuota, ArtifactDataQuotaPolicy, ArtifactDataRecord,
    ArtifactDataSchemaValidator, ArtifactDataScope, ArtifactDataUpgradeApplier,
    ArtifactDataUpgradeApplyRequest, ArtifactDataUpgradeApplyResult, ArtifactDataUpgradeHook,
    ArtifactDataUpgradeInput, ArtifactDataUpgradePlan, ArtifactDataUpgradePlanner,
    ArtifactDataUpgradeRecord, ArtifactDataUpgradeRequest, ArtifactDataWrite,
    FixedArtifactDataQuotaPolicy, SeaOrmArtifactDataBroker, SeaOrmArtifactDataCapabilityBroker,
    SeaOrmArtifactDataCapabilityBrokerResolver, SeaOrmArtifactDataExportService,
    SeaOrmArtifactDataObjectBroker, SeaOrmArtifactDataObjectCapabilityBroker,
    SeaOrmArtifactDataObjectCapabilityBrokerResolver, SeaOrmArtifactDataObjectGcService,
    SeaOrmArtifactDataObjectUploadService, SeaOrmArtifactDataPurgeService,
    SeaOrmArtifactDataSchemaValidator, validate_artifact_data_key, validate_artifact_data_prefix,
};
pub use data_snapshot::{
    ArtifactDataRestoreCancelRequest, ArtifactDataRestoreCancellation,
    ArtifactDataRestoreCleanupAbsence, ArtifactDataRestoreCleanupAuthorization,
    ArtifactDataRestoreCleanupAuthorizer, ArtifactDataRestoreCleanupEvidence,
    ArtifactDataRestoreCleanupPreflight, ArtifactDataRestoreDeleteIdentity,
    ArtifactDataRestoreDeleteReconciliation, ArtifactDataRestoreDeleteReconciliationReceipt,
    ArtifactDataRestoreDrain, ArtifactDataRestoreRequest, ArtifactDataRestoreResult,
    ArtifactDataRestoreVersionAttempt, ArtifactDataRestoreVersionIdentity,
    ArtifactDataRestoreVersionReceipt, ArtifactDataRestoreVersionSettlement, ArtifactDataSnapshot,
    ArtifactDataSnapshotAuthorizer, ArtifactDataSnapshotCollectionAuthorizer,
    ArtifactDataSnapshotCollectionCandidate, ArtifactDataSnapshotCollectionPolicy,
    ArtifactDataSnapshotCollectionRequest, ArtifactDataSnapshotCollectionResult,
    ArtifactDataSnapshotCollectionRule, ArtifactDataSnapshotCreateRequest,
    ArtifactDataSnapshotRetention, ArtifactDataSnapshotRetentionAuthorizer,
    ArtifactDataSnapshotRetentionUpdateRequest, SeaOrmArtifactDataSnapshotCollectionService,
    SeaOrmArtifactDataSnapshotRetentionService, SeaOrmArtifactDataSnapshotService,
    SnapshotArtifactDataSnapshotCollectionPolicy,
};
pub use data_snapshot_version_executor::{
    AwsRestoreVersionCredential, AwsRestoreVersionExecution, AwsRestoreVersionExecutor,
    AwsRestoreVersionInstallation,
};
pub use data_snapshot_version_history::{
    ArtifactDataRestoreVersionHistoryImport, ArtifactDataRestoreVersionJournalExport,
};
pub use definition::{
    ModuleDefinition, ModuleDefinitionCatalog, ModuleDefinitionError, ModuleDefinitionKind,
    ModuleDefinitionSource,
};
pub use dependency::{
    ModuleDependencyLockError, ModuleDependencyLockGraph, ModuleDependencyLockNode,
};
pub use dispatcher::{
    ARTIFACT_BINDING_DISPATCH_ENVELOPE_VERSION, ArtifactBindingDispatch,
    ArtifactBindingDispatchEnvelope, ArtifactBindingDispatchEnvelopeError,
    ArtifactBindingDispatchError, ArtifactBindingExecutionContext, ArtifactBindingExecutor,
    ArtifactCommandBindingRequest, ArtifactEventBindingOutcome, ArtifactExecutionAdmission,
    ArtifactHttpBindingRequest, ArtifactInstallationTarget, ArtifactLifecycleExecutor,
    ModuleDispatchError, ModuleExecutionDispatcher, ModuleLifecycleHookPhase,
    dispatch_artifact_command_binding, dispatch_artifact_http_binding,
    find_artifact_command_binding, find_artifact_http_binding, find_artifact_ui_action_binding,
};
pub use distribution::{
    ModuleStaticDistributionAuthorizer, ModuleStaticDistributionBuild,
    ModuleStaticDistributionBuildCommand, ModuleStaticDistributionBuildEvidence,
    ModuleStaticDistributionBuildReceipt, ModuleStaticDistributionBuildStatus,
    ModuleStaticDistributionClaimCommand, ModuleStaticDistributionCompletionCommand,
    ModuleStaticDistributionCompletionOutcome, ModuleStaticDistributionCompletionReceipt,
    ModuleStaticDistributionError, ModuleStaticDistributionExecutor,
    ModuleStaticDistributionExecutorError, ModuleStaticDistributionExecutorMode,
    ModuleStaticDistributionExecutorReadiness, ModuleStaticDistributionFailure,
    ModuleStaticDistributionHeartbeatCommand, ModuleStaticDistributionHeartbeatReceipt,
    ModuleStaticDistributionItem, ModuleStaticDistributionPreparationSource,
    ModuleStaticDistributionRole, ModuleStaticDistributionRoleArtifact,
    ModuleStaticDistributionSelection, ModuleStaticDistributionState,
    ModuleStaticDistributionWorkItem, ModuleStaticDistributionWorkerAuthorizer,
    SeaOrmModuleStaticDistributionService, SeaOrmModuleStaticDistributionWorkerService,
    module_static_distribution_composition_digest,
};
pub use distribution_bootstrap::{
    MODULE_STATIC_DISTRIBUTION_BOOTSTRAP_RECEIPT_CONTRACT,
    ModuleStaticDistributionBootstrapImportCommand, ModuleStaticDistributionBootstrapImportReceipt,
    ModuleStaticDistributionBootstrapPreparation, ModuleStaticDistributionBootstrapReceipt,
    ModuleStaticDistributionBootstrapReceiptError, ModuleStaticDistributionBootstrapReceiptPayload,
    SeaOrmModuleStaticDistributionBootstrapService,
    VerifiedModuleStaticDistributionBootstrapReceipt,
};
pub use distribution_release::{
    ModuleStaticDistributionAdmissionCommand, ModuleStaticDistributionAdmissionReceipt,
    ModuleStaticDistributionInstallBinding, ModuleStaticDistributionRelease,
    ModuleStaticDistributionReleaseAdmission, ModuleStaticDistributionReleaseAuthorizer,
    ModuleStaticDistributionReleaseError, ModuleStaticDistributionReleaseState,
    ModuleStaticDistributionReleaseStatus, ModuleStaticDistributionReleaseVerificationRequest,
    ModuleStaticDistributionReleaseVerifier, ModuleStaticDistributionReleaseVerifyError,
    ModuleStaticDistributionRevocationCommand, ModuleStaticDistributionRevocationReceipt,
    SeaOrmModuleStaticDistributionReleaseService, resolve_static_distribution_install_binding,
};
pub use distribution_rollout::{
    ModuleStaticDistributionAgentPort, ModuleStaticDistributionAssignment,
    ModuleStaticDistributionAssignmentClaimCommand,
    ModuleStaticDistributionAssignmentHeartbeatCommand,
    ModuleStaticDistributionAssignmentHeartbeatReceipt, ModuleStaticDistributionAssignmentReport,
    ModuleStaticDistributionAssignmentReportReceipt, ModuleStaticDistributionAssignmentWorkItem,
    ModuleStaticDistributionRecoveryRequest, ModuleStaticDistributionRollout,
    ModuleStaticDistributionRolloutAssignment, ModuleStaticDistributionRolloutAuthorizer,
    ModuleStaticDistributionRolloutError, ModuleStaticDistributionRolloutReceipt,
    ModuleStaticDistributionRolloutRequest, ModuleStaticDistributionRolloutStatus,
    ModuleStaticDistributionRolloutWorkIdentity, ModuleStaticDistributionTopologyResolveError,
    ModuleStaticDistributionTopologyResolver, ModuleStaticDistributionTopologySnapshot,
    ModuleStaticDistributionTransitionKind, ModuleStaticNativeActivationCommand,
    ModuleStaticNativeActivationPlan, ModuleStaticNativeActivationReceipt,
    ModuleStaticNativeDrainAuthorizationCommand, ModuleStaticNativeDrainClaimCommand,
    ModuleStaticNativeDrainPlan, ModuleStaticNativeDrainWorkItem,
    ModuleStaticNativeIngressAuthorizationCommand, ModuleStaticNativeIngressClaimCommand,
    ModuleStaticNativeIngressHandoff, ModuleStaticNativeIngressObservation,
    ModuleStaticNativeIngressObservationCommand, ModuleStaticNativeIngressObservationReceipt,
    ModuleStaticNativeIngressPlan, ModuleStaticNativeIngressRequest,
    ModuleStaticNativeIngressWorkItem, ModuleStaticNativeLaunchAuthorizationCommand,
    ModuleStaticNativeLaunchBootCommand, ModuleStaticNativeLaunchBootReceipt,
    ModuleStaticNativeLaunchClaimCommand, ModuleStaticNativeLaunchPlan,
    ModuleStaticNativeLaunchWorkItem, ModuleStaticNativePredecessorDrainCommand,
    ModuleStaticNativePredecessorDrainReceipt, ModuleStaticNativeReadinessObservation,
    ModuleStaticNativeReadinessStatus, ModuleStaticNativeRecoveryCutoverPlan,
    ModuleStaticNativeRecoveryDrainWorkItem, ModuleStaticNativeRecoveryExit,
    ModuleStaticNativeServingAuthorizationCommand, ModuleStaticNativeServingHandoff,
    ModuleStaticNativeServingLease, ModuleStaticNativeServingPlan,
    ModuleStaticNativeServingReadCommand, ModuleStaticNativeServingRenewCommand,
    ModuleStaticNativeTrafficAuthorizationCommand, ModuleStaticNativeTrafficCommand,
    ModuleStaticNativeTrafficHandoff, ModuleStaticNativeTrafficPlan,
    ModuleStaticNativeTrafficWindow, ModuleStaticNativeUpdateStage,
    ModuleStaticNativeWorkerAuthorizationCommand, ModuleStaticNativeWorkerConsumeCommand,
    ModuleStaticNativeWorkerPlan, ObservedStaticDistributionRollout,
    SeaOrmModuleStaticDistributionAgentService, SeaOrmModuleStaticDistributionRolloutService,
    confirm_native_recovery_serving_continuity, confirm_native_serving_continuity,
    consume_native_recovery_traffic, consume_native_recovery_worker_admission,
    consume_native_traffic, consume_native_worker_admission, inspect_native_recovery_cutover,
    module_static_distribution_topology_digest, record_native_launch_boot,
    record_native_recovery_launch_boot, revalidate_native_recovery_traffic,
    revalidate_native_traffic, verify_native_recovery_serving_lease, verify_native_serving_lease,
};
pub use event_delivery::{
    ARTIFACT_EVENT_DELIVERY_WORKER, ArtifactEventDeliveryCompletion, ArtifactEventDeliveryConfig,
    ArtifactEventDeliveryError, ArtifactEventDeliveryOutcome, ArtifactEventDeliveryReceipt,
    ArtifactEventDeliveryRequest, ArtifactEventDeliverySource, ArtifactEventDeliveryWorkAdapter,
    ArtifactEventDeliveryWorkItem, ArtifactEventDeliveryWorkRegistration,
    ArtifactEventProjectionTransport, SeaOrmArtifactEventDeliveryQueue,
    SeaOrmArtifactEventSubscriptionProjector,
};
pub use execution_audit::{
    ArtifactBindingExecutionAuditError, SeaOrmArtifactBindingExecutionAuditReader,
    SeaOrmArtifactExecutionObserver,
};
pub use executor::{ModuleLifecycleExecutionError, ModuleLifecycleToggleResult};
pub(crate) use executor::{ModuleLifecycleToggleRequest, execute_module_toggle};
pub use external_prebuilt_ingress::{
    ExternalAbiCapabilityEvidence, ExternalLineageEvidence, ExternalPolicyEvidence,
    ExternalPrebuiltIngressCommand, ExternalPrebuiltIngressError, ExternalPrebuiltIngressEvidence,
    ExternalPrebuiltIngressReceipt, ExternalPrebuiltIngressService, ExternalProvenanceEvidence,
    ExternalPublisherEvidence, ExternalSbomEvidence, ExternalSignatureEvidence,
};
pub use governance::upload::read_verified_publish_artifact;
pub use governance::{
    ALLOY_PUBLICATION_SMOKE_TEST_PATH, ModuleAlloyAuthoredStageCommand,
    ModuleAlloyAuthoredStageResult, ModuleAlloyPublicationSource,
    ModuleAuthorSignatureEvidenceCommand, ModuleBuildServiceAttestationCommand,
    ModuleExternalArtifactIdentity, ModuleExternalPrebuiltStageCommand,
    ModuleExternalPrebuiltStageResult, ModuleExternalPublicationSource,
    ModuleExternalSourceEvidence, ModuleGovernanceAction, ModuleGovernanceActorContext,
    ModuleGovernanceAutomatedCheck, ModuleGovernanceError, ModuleGovernanceErrorCategory,
    ModuleGovernanceEventPayload, ModuleGovernanceEventSnapshot, ModuleGovernanceGateSnapshot,
    ModuleGovernanceLifecycleSnapshot, ModuleGovernanceModerationPolicy,
    ModuleGovernanceOwnerSnapshot, ModuleGovernanceOwnerTransition,
    ModuleGovernancePublishArtifactDownloadSnapshot, ModuleGovernancePublishArtifactUploadSlot,
    ModuleGovernancePublishRequestNextAction, ModuleGovernancePublishRequestStatusSnapshot,
    ModuleGovernanceReleaseSnapshot, ModuleGovernanceRequestAuthorizationSnapshot,
    ModuleGovernanceRequestSnapshot, ModuleGovernanceValidationStageSnapshot,
    ModuleOwnerTransferCommand, ModulePlatformAdmissionCommand, ModulePlatformPublicationSource,
    ModulePublicationArtifactOrigin, ModulePublicationEvidenceResult,
    ModulePublishApprovalOverride, ModulePublishArtifactAttachCommand,
    ModulePublishArtifactAttachResult, ModulePublishPlatformBuildStageCommand,
    ModulePublishPlatformBuildStageResult, ModulePublishRequestChangesCommand,
    ModulePublishRequestCreateCommand, ModulePublishRequestDecisionResult,
    ModulePublishRequestHoldCommand, ModulePublishRequestPublicationCommand,
    ModulePublishRequestRejectCommand, ModulePublishRequestResumeCommand,
    ModulePublishValidationContract, ModulePublishedArtifactContract, ModulePublishedRhaiWorkspace,
    ModuleReleaseUnyankCommand, ModuleReleaseUnyankResult, ModuleReleaseYankCommand,
    ModuleReleaseYankResult, ModuleRemoteValidationClaim, ModuleRemoteValidationClaimCommand,
    ModuleRemoteValidationHeartbeatCommand, ModuleRemoteValidationRunnerSnapshot,
    ModuleRemoteValidationStageTransition, ModuleRemoteValidationTerminalCommand,
    ModuleRemoteValidationTerminalOutcome, ModuleValidationJobClaimCommand,
    ModuleValidationJobClaimIdentity, ModuleValidationJobClaimResult,
    ModuleValidationJobEnqueueCommand, ModuleValidationJobEnqueueResult,
    ModuleValidationJobResultCommand, ModuleValidationJobResultOutcome,
    ModuleValidationJobRetryCommand, ModuleValidationJobWorkItem,
    ModuleValidationStageReportCommand, ModuleValidationStageReportResult,
    REGISTRY_APPROVE_OVERRIDE_REASON_CODES, REGISTRY_EXTERNAL_SOURCE_ABSENCE_REASON_CODES,
    REGISTRY_HOLD_REASON_CODES, REGISTRY_OWNER_TRANSFER_REASON_CODES, REGISTRY_REJECT_REASON_CODES,
    REGISTRY_REQUEST_CHANGES_REASON_CODES, REGISTRY_RESUME_REASON_CODES,
    REGISTRY_UNYANK_REASON_CODES, REGISTRY_VALIDATION_STAGE_REASON_CODES,
    REGISTRY_YANK_REASON_CODES, SeaOrmModuleGovernanceService,
    alloy_publication_smoke_scenario_digest,
};
pub use infrastructure::{ControlPlaneClock, ControlPlaneIdGenerator, ControlPlaneInfrastructure};
#[cfg(any(test, feature = "test-support"))]
pub use installation::InMemoryArtifactBlobStore;
pub use installation::LegacyBlobCopyReceipt;
pub use installation::{
    ARTIFACT_BLOB_GC_CLAIM_LEASE_SECONDS, ARTIFACT_BLOB_GC_GRACE_PERIOD_SECONDS,
    ARTIFACT_BLOB_PUBLICATION_RESERVATION_LEASE_SECONDS, ArtifactActivationRequest,
    ArtifactActivationResult, ArtifactAdmissionCommand, ArtifactAdmissionLimits,
    ArtifactAdmissionReceiptRequest, ArtifactAdmissionReconciler, ArtifactAdmissionReplay,
    ArtifactAdmissionResult, ArtifactAdmissionReverificationCandidate,
    ArtifactAdmissionReverificationCommand, ArtifactAdmissionReverificationPage,
    ArtifactAdmissionReverificationService, ArtifactAdmissionStage, ArtifactAdmissionStatus,
    ArtifactAdmissionStore, ArtifactBlobGcCandidate, ArtifactBlobGcCandidateState,
    ArtifactBlobGcCandidateStore, ArtifactBlobGcClaimOutcome, ArtifactBlobGcMarkOutcome,
    ArtifactBlobGcReport, ArtifactBlobRetentionPolicy, ArtifactBlobRetentionRule,
    ArtifactBlobStore, ArtifactDeactivationRequest, ArtifactDeactivationResult,
    ArtifactDependencyReview, ArtifactDependencyReviewRequest, ArtifactMigrationCheckpointRequest,
    ArtifactMigrationRollbackMode, ArtifactOperatorAuthorizer, ArtifactPayloadSource,
    ArtifactPermissionRegistrationStatus, ArtifactRegistry, ArtifactRollbackRequest,
    ArtifactRollbackResult, ArtifactSelectionGeneration, ArtifactServingAuthorization,
    ArtifactServingPolicy, ArtifactTenantDisableRequest, ArtifactTenantDisableResult,
    ArtifactTenantEnableRequest, ArtifactTenantEnableResult, ArtifactTenantLifecycleSnapshot,
    ArtifactUninstallRequest, ArtifactUninstallResult, ArtifactVerificationEvidence,
    DurableArtifactBlobStore, InstalledModuleArtifact, ModuleArtifactPackage,
    ModuleInstallationError, ModuleInstallationScope, ModuleInstaller, OciArtifactReference,
    PublishedArtifactDependencyReview, SeaOrmArtifactBlobRetentionPolicy,
    SeaOrmArtifactInstallationStore, SeaOrmArtifactSandboxPolicyResolver,
    SnapshotArtifactBlobRetentionPolicy, StagedArtifactBlob, TransitionRollbackRequest,
};
pub use lifecycle::{ModuleOperationIssue, ModuleOperationRecoveryAction, ModuleOperationStatus};
pub use lifecycle_writer::{
    ModuleLifecycleDbWriter, ModuleLifecycleDbWriterError, ModuleLifecycleRecoveryCommand,
    ModuleLifecycleSettingsCommand, ModuleLifecycleSettingsResult, ModuleLifecycleToggleCommand,
    NativeModuleAssignment, NativeModuleGrant, NativeModuleGrantCommand, PreparedStaticSettings,
    SharedStaticModuleLifecycleReader, StaticModuleLifecycleReader,
    StaticModuleLifecycleReaderError, StaticSettingRequirement, StaticSettingsPreparation,
    TenantModuleOverrideSnapshot,
};
pub use marketplace::{
    MODULE_MARKETPLACE_DEFAULT_LIMIT, MODULE_MARKETPLACE_MAX_LIMIT,
    ModuleMarketplaceArtifactOrigin, ModuleMarketplaceArtifactRelease,
    ModuleMarketplaceArtifactReleaseError, ModuleMarketplaceCatalog, ModuleMarketplaceEntry,
    ModuleMarketplaceError, ModuleMarketplaceEvidenceKind, ModuleMarketplaceEvidenceReference,
    ModuleMarketplaceQuery, ModuleMarketplaceRuntimeKind, ModuleMarketplaceVersion,
    ModuleMarketplaceViewer, SharedModuleMarketplaceCatalog, normalize_module_marketplace_slug,
    normalize_module_registry_id,
};
pub use marketplace_content::{
    MODULE_MARKETPLACE_CONTENT_FORMAT, MODULE_MARKETPLACE_CONTENT_TRUST,
    MODULE_MARKETPLACE_DESCRIPTION_MAX_CHARS, MODULE_MARKETPLACE_NAME_MAX_CHARS,
    ModuleMarketplaceContentError, ModuleMarketplaceContentProjection,
};
pub use mcp::{
    ArtifactMcpCallRequest, ArtifactMcpCapabilityBroker, ArtifactMcpCapabilityBrokerResolver,
    ArtifactMcpError, ArtifactMcpInvoker,
};
#[cfg(feature = "oci-distribution")]
pub use oci::{
    MODULE_ARTIFACT_DESCRIPTOR_MEDIA_TYPE, MODULE_ARTIFACT_RELEASE_LINEAGE_MEDIA_TYPE,
    MODULE_ARTIFACT_TEST_EVIDENCE_MEDIA_TYPE, OCI_EMPTY_CONFIG_MEDIA_TYPE, OciArtifactEvidence,
    OciArtifactPublicationBundle, OciArtifactPublicationError, OciArtifactPublicationTarget,
    OciArtifactPublisher, OciBuildPublicationArtifact, OciBuildPublicationBlob,
    OciDistributionArtifactPublisher, OciDistributionArtifactRegistry, OciRegistryProxyMode,
    OciRegistryTransportPolicy, OciRhaiWorkspacePublicationProvenance,
};
pub use oci_admission::{
    OciAdmissionReceipt, OciReleaseAdmissionCommand, OciReleaseAdmissionError,
    OciReleaseAdmissionService,
};
#[cfg(feature = "oci-distribution")]
pub use oci_transport::OciTransportError;
pub use operation_store::{
    MAX_STALE_MODULE_OPERATIONS_PER_REAP, ModuleOperationJournal, ModuleOperationReapCursor,
    ModuleOperationRecord, ModuleOperationRecordOutcome, ModuleOperationRequest,
    ModuleOperationSnapshot, ModuleOperationStoreError, StaleModuleOperationReapReport,
    StaticTenantLifecycleClaim, StaticTenantLifecycleSnapshot, StaticTenantLifecycleStore,
    StaticTenantLifecycleStoreError, TenantModuleSettingsRecord, TenantModuleStateRecord,
};
pub(crate) use operation_store::{
    TenantModuleSettingsRequest, TenantModuleStateRequest, TenantModuleStateStore,
};
pub use operational_maintenance::{
    OperationalMaintenanceAuthority, OperationalMaintenanceAuthorizer, OperationalMaintenanceError,
    OperationalMaintenanceScope, OperationalMaintenanceService, OperationalMaintenanceState,
    ReplaceOperationalMaintenanceCommand,
};
pub use policy::{
    EffectivePolicyCacheIdentity, ModuleEffectivePolicy, ModuleEffectivePolicyCoRequisite,
    ModuleEffectivePolicyDecision, ModuleEffectivePolicyDenialReason, ModuleEffectivePolicyError,
    ModuleEffectivePolicyFact, ModuleEffectivePolicyMaintenanceInput, ModuleEffectivePolicyReader,
    ModuleEffectivePolicyReaderError, ModulePolicyRevisionApplyOutcome, ModulePolicyRevisionGate,
    ModulePolicyRevisionGateError, ModulePolicyRevisionTransition, ModuleToggleValidationError,
    SharedModuleEffectivePolicyReader, TenantModuleOverride, validate_module_toggle,
};
pub use policy_cache::{
    DEFAULT_POLICY_CACHE_MAX_AGE_SECONDS, DEFAULT_POLICY_CACHE_MAX_ENTRIES,
    ModuleEffectivePolicyCache, PolicyCacheReadStamp,
};
pub use policy_revision_consumer::{
    ModulePolicyRevisionConsumerError, ModulePolicyRevisionCursorState,
    SeaOrmModulePolicyRevisionConsumer,
};
pub use policy_transition_event::{
    ModuleEffectivePolicyTransitionCoordinator, ModuleEffectivePolicyTransitionCoordinatorError,
    ModuleEffectivePolicyTransitionPublisher, ModuleEffectivePolicyTransitionPublisherError,
};
pub use presets::{
    ModulePreset, ModulePresetCatalog, ModulePresetCatalogError, ModulePresetId,
    ModulePresetOption, ModulePresetReason, ModulePresetSelection, ModulePresetSelectionError,
    module_preset_catalog,
};
pub use promotion::{
    ModuleStaticPromotion, ModuleStaticPromotionApprovalCommand,
    ModuleStaticPromotionApprovalEvidence, ModuleStaticPromotionAuthorizer,
    ModuleStaticPromotionError, ModuleStaticPromotionEvidence, ModuleStaticPromotionReceipt,
    ModuleStaticPromotionRequestCommand, ModuleStaticPromotionStatus, SeaOrmModulePromotionService,
};
pub use publication_evidence::{
    ModuleAlloyPublicationEvidenceCommand, ModuleAlloyPublicationEvidenceError,
    ModuleAlloyPublicationEvidenceOwner, ModuleAlloyPublicationEvidenceProducer,
    ModuleExternalPublicationEvidenceCommand, ModuleExternalPublicationEvidenceError,
    ModuleExternalPublicationEvidenceOwner, ModuleExternalPublicationEvidenceProducer,
    ModulePlatformPublicationEvidenceCommand, ModulePlatformPublicationEvidenceError,
    ModulePlatformPublicationEvidenceOwner, ModulePlatformPublicationEvidenceProducer,
    ModulePlatformPublicationEvidenceResult, ModulePublicationArtifactRegistryProvider,
    ModulePublicationRegistryError,
};
pub use publish_validation::{
    MODULE_PUBLISH_ALLOY_WORKSPACE_MAX_BYTES, MODULE_PUBLISH_ARTIFACT_MANIFEST_MAX_BYTES,
    MODULE_PUBLISH_ARTIFACT_MAX_BYTES, MODULE_PUBLISH_BUNDLE_CONTENT_TYPE,
    MODULE_PUBLISH_BUNDLE_TYPE, ModulePublishBundleFiles, ModulePublishBundleValidation,
    build_external_module_publish_bundle, build_module_publish_bundle,
    external_artifact_identity_from_bundle, validate_module_publish_artifact,
    validate_module_publish_bundle,
};
pub use reconciliation::{
    ModuleDesiredObservedState, ModuleReconciliationEvidence, ModuleReconciliationFailure,
    ModuleReconciliationPhase,
};
pub use recovery::{ModuleOperationRecoveryError, ModuleOperationRecoveryPlan};
pub use release_preparation::{
    ReleasePreparation, ReleasePreparationError, ReleasePreparationState,
    SanitizedPreparationEvidence,
};
pub use resolution::{
    ModuleResolutionCandidate, ModuleResolutionConflict, ModuleResolutionError,
    ModuleResolutionProvider, ModuleResolutionProviderKind, ModuleResolutionRequest,
    ModuleResolutionResult, ModuleResolutionScope, resolve_module_dependencies,
};
pub use runtime::{
    ArtifactEffectivePolicyResolveError, ArtifactEffectivePolicyResolver,
    ArtifactExecutionLeaseGuard, ArtifactInstallationResolveError, ArtifactInstallationResolver,
    ArtifactRuntime, ArtifactRuntimeError, ArtifactRuntimeLifecycleExecutor,
    ArtifactRuntimeReadinessProbe, ArtifactSandboxPolicyResolveError,
    ArtifactSandboxPolicyResolver, VerifiedArtifactNodeCache,
};
pub use runtime_handles::{
    ArtifactDeliveryTenantSource, ArtifactDeliveryTenantSourceError, SharedArtifactBindingExecutor,
    SharedArtifactDeliveryTenantSource,
};
pub use rustok_build_source::SourceTreeFile;
pub use rustok_modules_ports::{
    ArtifactDataIndexField, ArtifactDataIndexValueType, ArtifactLocalizationCatalog,
    ArtifactModuleKind, ArtifactOrigin, ArtifactPayloadKind, ArtifactPermissionDescriptor,
    ArtifactPersistenceContract, ArtifactRelease, ArtifactReleaseDraft, ArtifactReleaseRef,
    ArtifactSchemaDocument, ArtifactSourceLineage, ArtifactUiAuditPolicy, ArtifactUiContribution,
    ArtifactUiContributionContent, ArtifactUiProjectionError,
    MAX_MODULE_ARTIFACT_SOURCE_MANIFEST_BYTES, MODULE_ARTIFACT_DESCRIPTOR_SCHEMA_VERSION,
    MODULE_ARTIFACT_RHAI_SOURCE_MEDIA_TYPE, MODULE_ARTIFACT_SIDECAR_MEDIA_TYPE,
    MODULE_ARTIFACT_SOURCE_MANIFEST_FILE, MODULE_ARTIFACT_STATIC_PROMOTION_MEDIA_TYPE,
    MODULE_ARTIFACT_WASM_COMPONENT_MEDIA_TYPE, ModuleArtifactDescriptor, ModuleArtifactError,
    ModuleArtifactSourceManifest, ModuleArtifactSourceManifestError, ModuleBindingIdempotency,
    ModuleDependencyConstraint, ModuleHttpBinding, ModuleHttpMethod, ModuleHttpStreamingPolicy,
    ModuleRuntimeBinding, ModuleRuntimeBindingKind, ModuleScheduleBinding,
    ModuleScheduleDeduplication, ModuleScheduleMisfirePolicy, ModuleScheduleOverlapPolicy,
    canonical_artifact_descriptor_digest, canonical_schema_digest, schedule_binding_digest,
};
pub use rustok_modules_ports::{
    ControlPlaneRevision, ModuleCommandContext, ModuleControlPlaneError,
    ModuleControlPlaneSnapshot, ModuleErrorCode, ModuleSnapshotKind, RevisionedModuleCommand,
};
pub use schedule_delivery::{
    ARTIFACT_SCHEDULE_DELIVERY_WORKER, ArtifactScheduleDeliveryConfig,
    ArtifactScheduleDeliveryError, ArtifactScheduleDeliveryOutcome,
    ArtifactScheduleDeliveryReceipt, ArtifactScheduleDeliveryRequest,
    ArtifactScheduleDeliveryWorkAdapter, ArtifactScheduleDeliveryWorkItem,
    ArtifactScheduleDeliveryWorkRegistration, SeaOrmArtifactScheduleDeliveryQueue,
};
pub use schedule_materializer::{
    ArtifactScheduleMaterializationConfig, ArtifactScheduleMaterializationError,
    ArtifactScheduleMaterializationReport, ArtifactScheduleMaterializer,
};
pub use secrets::{
    ArtifactSecretAuthorizer, ArtifactSecretBindingRequest, ArtifactSecretConsumerError,
    ArtifactSecretError, ArtifactSecretHandle, ArtifactSecretHandleAuthorizer,
    ArtifactSecretHandleRequest, ArtifactSecretPolicy, ArtifactSecretScope,
    ArtifactSecretUseAuthorizer, ArtifactSecretUseContext, ArtifactSecretUseReceipt,
    ArtifactSecretUseRequest, ArtifactSecretValueConsumer, RegistryArtifactSecretAuthorizer,
    SeaOrmArtifactSecretCapabilityBroker, SeaOrmArtifactSecretCapabilityBrokerResolver,
    SeaOrmArtifactSecretHandlePolicy, SeaOrmArtifactSecretHandleService,
    SeaOrmArtifactSecretService, SeaOrmArtifactSecretUseService,
};
pub use security_state::{
    ArtifactRegistryExecutionAuthority, ModuleArtifactRegistryReleaseStatus,
    ModuleArtifactSecurityAuthorizer, ModuleArtifactSecurityCommand, ModuleArtifactSecurityError,
    ModuleArtifactSecurityReceipt, ModuleArtifactSecuritySnapshot, ModuleArtifactSecurityStatus,
    SeaOrmModuleArtifactSecurityResolver, SeaOrmModuleArtifactSecurityService,
};
pub use static_package::{
    StaticModuleCatalogContract, StaticModuleCatalogValidationError,
    StaticModuleEntrypointContract, StaticModuleEntrypointValidationError, StaticModuleEntrypoints,
    StaticModuleHttpProvidesContract, StaticModuleHttpProvidesValidationError,
    StaticModulePackageContract, StaticModulePackageValidationError,
    StaticModulePlatformVersionError, StaticModuleTopologyContract, StaticModuleTopologyModule,
    StaticModuleTopologyValidationError, StaticModuleUiClassificationError,
    StaticModuleUiI18nContract, StaticModuleUiI18nResolved, StaticModuleUiI18nValidationError,
    is_valid_static_module_slug, resolve_static_module_entrypoints,
    resolve_static_module_ui_classification, static_module_platform_version_is_compatible,
    validate_static_module_catalog_contract, validate_static_module_http_provides_contract,
    validate_static_module_package_contract, validate_static_module_registry_contracts,
    validate_static_module_topology_contract, validate_static_module_ui_i18n_contract,
};
pub use static_settings_localization::{
    StaticLocalizedSettingApplyCommand, StaticLocalizedSettingRecord,
    StaticSettingsLocalizationError, StaticSettingsLocalizationRegistry,
    StaticSettingsLocalizationService, StaticSettingsLocalizedSourceSnapshot,
};
pub use static_settings_source_locale::{
    StaticSettingsAuthoritativeSourceSnapshot, StaticSettingsSourceLocaleAssignCommand,
    StaticSettingsSourceLocaleError, StaticSettingsSourceLocaleRecord,
    StaticSettingsSourceLocaleService,
};
pub use storage_cutover::{
    ArtifactStorageCutoverPhase, ArtifactStorageCutoverService, ArtifactStorageCutoverStatus,
    AwsStoragePrincipalChange, AwsStoragePrincipalChangeAction,
    AwsStoragePrincipalChangeAuthorizer, AwsStoragePrincipalEvidence,
    AwsStoragePrincipalEvidenceKind, AwsStoragePrincipalEvidenceVerifier,
    AwsStoragePrincipalHistory, AwsStoragePrincipalHistoryAuthorizer,
    AwsStoragePrincipalHistoryEntry, AwsStoragePrincipalHistoryPurpose, AwsStsBootstrapCredentials,
    AwsStsCli, AwsStsGenerationCredential, AwsStsGenerationPlan, AwsStsRestoreVersionIssuer,
    LegacyCasEffectIdentity, LegacyCasEffectKind, LegacyCasReconciliation,
    LegacyCasReconciliationDisposition, LegacyCasReconciliationReceipt,
    LegacyCredentialFenceAttestation, LegacyCredentialFencePlan, LegacyCredentialFencePlanReceipt,
    LegacyCredentialFenceReceipt, LegacyWorkerShutdownAttestation, LegacyWorkerShutdownReceipt,
    LegacyWorkerShutdownSource, StorageCredentialDispatchOutcome, StorageCredentialDispatchRecord,
    StorageCredentialIssuance, StorageCredentialIssuanceReceipt, StorageCredentialIssuanceRecord,
    StorageCredentialProvider, StorageCredentialProviderError, StorageCredentialSettlement,
    StorageCredentialSettlementReceipt, StoragePrincipalPurpose, StoragePrincipalRecord,
    StoragePrincipalRegistration, StoragePrincipalRegistrationReceipt, StoragePrincipalRetirement,
    StoragePrincipalRetirementReceipt, UnacknowledgedLegacyWorker,
};
pub use trust::{
    ALLOY_WORKSPACE_PUBLICATION_BUILD_TYPE, ALLOY_WORKSPACE_PUBLICATION_BUILDER_ID,
    ALLOY_WORKSPACE_PUBLICATION_SOURCE_REF, ALLOY_WORKSPACE_PUBLICATION_SOURCE_URI,
    AdmissionReverificationPolicyRevision, COSIGN_OCI_TAGGED_EVIDENCE_FLAG,
    TrustAlloyWorkspaceProvenance, TrustEvidenceKind, TrustEvidenceReference, TrustPolicyRevision,
    TrustVerificationDecision, TrustVerificationError, TrustVerificationRequest, TrustVerifier,
};

pub use module::ModulesModule;
